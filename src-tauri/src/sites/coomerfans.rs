use std::collections::HashSet;
use std::sync::OnceLock;

use crate::error::{AppError, AppResult};
use crate::http_client::{HttpSession, RateLimiter};
use crate::models::{
    file_extension_lower, media_type_from_ext, ExtractionResult, MediaItem, MediaType,
};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{html_unescape, model_filename, sanitize_filename, slugify};
use async_trait::async_trait;
use futures_util::stream::{iter, StreamExt};
use regex::Regex;
use serde_json::json;

const ROOT: &str = "https://coomerfans.com";
const PARALLEL_POSTS: usize = 6;
const POST_RATE_PER_SEC: f64 = 10.0;

fn post_limiter() -> &'static RateLimiter {
    static LIMITER: OnceLock<RateLimiter> = OnceLock::new();
    LIMITER.get_or_init(|| RateLimiter::new(POST_RATE_PER_SEC))
}

fn re_profile() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)coomerfans\.com/u/([a-z0-9_-]+)/(\d+)(?:/([^/?#]+))?").unwrap()
    })
}

fn re_post() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)coomerfans\.com/p/(\d+)/(\d+)/([a-z0-9_-]+)").unwrap())
}

fn re_post_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"href="/p/(\d+)/(\d+)/([a-z0-9_-]+)""#).unwrap())
}

fn re_media_src() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)src="(https://img\d+\.coomerfans\.com/storage/[^"]+)""#).unwrap()
    })
}

fn re_next_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)<a\s+class="next"\s+href="([^"]+)""#).unwrap())
}

fn re_post_title() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)<div\s+class="post-wrap">.*?<h1>([^<]+)</h1>"#).unwrap())
}

fn re_profile_creator() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?s)<article\s+class="text-block model-info">.*?<h1>([^<]+)</h1>"#).unwrap()
    })
}

fn re_creator() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)<span\s+class="model-name">([^<]+)</span>"#).unwrap())
}

fn absolute_url(href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if let Some(rest) = href.strip_prefix('/') {
        format!("{ROOT}/{rest}")
    } else {
        format!("{ROOT}/{href}")
    }
}

fn storage_path(url: &str) -> String {
    let mut s = url.to_string();
    if let Some(i) = s.find('?') {
        s.truncate(i);
    }
    s
}

/// Stable identity of a media regardless of CDN host or signed query.
fn media_identity(url: &str) -> String {
    let path = storage_path(url);
    match path.find("/storage/") {
        Some(i) => path[i..].to_string(),
        None => path,
    }
}

fn media_key(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .split('.')
        .next()
        .unwrap_or(path)
        .to_string()
}

fn decode_media_url(raw: &str) -> String {
    html_unescape(raw.trim())
}

/// Collects media URLs from a post page. Prefers the `post-body` block when present
/// so unrelated images (e.g. the "More Creators" rail) are ignored.
fn post_ids_from_page(html: &str, seen: &mut HashSet<String>) -> Vec<String> {
    re_post_link()
        .captures_iter(html)
        .filter_map(|cap| {
            let post_id = cap[1].to_string();
            seen.insert(post_id.clone()).then_some(post_id)
        })
        .collect()
}

fn next_page_from(html: &str, current: &str) -> Option<String> {
    re_next_page()
        .captures(html)
        .map(|c| absolute_url(&c[1]))
        .filter(|u| u != current)
}

fn media_urls(html: &str) -> Vec<String> {
    let mut scope = html;
    if let Some(start) = html.find(r#"<div class="post-body">"#) {
        let from = start + r#"<div class="post-body">"#.len();
        let tail = &html[from..];
        if let Some(end) = tail.find(r#"<div class="pagination"#) {
            scope = &tail[..end];
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in re_media_src().captures_iter(scope) {
        let url = decode_media_url(&cap[1]);
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

fn media_type_of(url: &str) -> MediaType {
    let path = storage_path(url);
    let ext = file_extension_lower(&path);
    media_type_from_ext(&ext)
}

fn build_item(
    url: &str,
    post_url: &str,
    post_id: &str,
    service: &str,
    uid: &str,
    creator: &str,
    title: &str,
    options: &ExtractOptions,
) -> Option<MediaItem> {
    let media_type = media_type_of(url);
    match media_type {
        MediaType::Video if !options.include_videos => return None,
        MediaType::Image if !options.include_albums => return None,
        MediaType::Other => return None,
        _ => {}
    }

    let path = storage_path(url);
    let key = media_key(&path);
    let filename_seed = path.rsplit('/').next().unwrap_or(&key);
    let filename = model_filename(creator, title, &key, &sanitize_filename(filename_seed, 120));
    let mut item = MediaItem::new("coomerfans", format!("file:{key}"), media_type, post_url);
    item.url = Some(url.to_string());
    item.referer = format!("{ROOT}/");
    item.title = title.chars().take(120).collect();
    item.filename = filename;
    item.subdir = format!("coomerfans/{}", slugify(creator, 80));
    item.metadata
        .insert("quality".to_string(), json!("originale"));
    item.metadata.insert("post_id".to_string(), json!(post_id));
    item.metadata.insert("service".to_string(), json!(service));
    item.metadata.insert("uid".to_string(), json!(uid));
    item.metadata.insert("creator".to_string(), json!(creator));
    item.metadata
        .insert("storage_path".to_string(), json!(media_identity(url)));
    Some(item)
}

fn parse_post(
    html: &str,
    post_url: &str,
    post_id: &str,
    service: &str,
    uid: &str,
    creator_hint: &str,
    options: &ExtractOptions,
) -> (Vec<MediaItem>, String) {
    let title = re_post_title()
        .captures(html)
        .map(|c| html_unescape(c[1].trim()))
        .unwrap_or_default();
    let creator = re_creator()
        .captures(html)
        .map(|c| html_unescape(c[1].trim()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| creator_hint.to_string());
    let label = if title.is_empty() {
        creator.clone()
    } else {
        title.clone()
    };

    let mut seen = HashSet::new();
    let items: Vec<MediaItem> = media_urls(html)
        .into_iter()
        .filter(|u| seen.insert(media_identity(u)))
        .filter_map(|u| {
            build_item(
                &u, post_url, post_id, service, uid, &creator, &label, options,
            )
        })
        .collect();
    (items, title)
}

fn find_fresh_url(
    html: &str,
    wanted: &str,
    expired: bool,
    current: Option<&str>,
) -> Option<String> {
    media_urls(html)
        .into_iter()
        .find(|url| media_identity(url) == wanted && (!expired || current != Some(url.as_str())))
}

pub struct CoomerfansExtractor;

#[async_trait]
impl SiteExtractor for CoomerfansExtractor {
    fn site_id(&self) -> &'static str {
        "coomerfans"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["coomerfans.com"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        if let Some(mp) = re_post().captures(url) {
            let post_id = mp[1].to_string();
            let uid = mp[2].to_string();
            let service = mp[3].to_ascii_lowercase();
            let html = session.get_page(url).await?;
            let (items, title) = parse_post(&html, url, &post_id, &service, &uid, &uid, options);
            options.emit(items.clone());
            let label = if title.is_empty() {
                post_id.clone()
            } else {
                title
            };
            let note = format!("CoomerFans — {label} : {} média(s)", items.len());
            return Ok(ExtractionResult {
                items,
                pages_scanned: 1,
                note,
                total_bytes: 0,
            });
        }

        let m = re_profile().captures(url).ok_or_else(|| {
            AppError::UnsupportedUrl(format!(
                "URL CoomerFans non prise en charge : {url}\nFormats attendus : {ROOT}/u/<service>/<id>[/<slug>] ou {ROOT}/p/<post>/<id>/<service>"
            ))
        })?;
        let service = m[1].to_ascii_lowercase();
        let uid = m[2].to_string();
        let slug = m.get(3).map(|s| s.as_str()).unwrap_or(&uid);

        let mut all_items = Vec::new();
        let mut seen_posts = HashSet::new();
        let mut seen_media = HashSet::new();
        let mut page = 0usize;
        let mut total_failed_posts = 0usize;
        let mut creator = slug.to_string();
        let mut next_url = url.to_string();

        loop {
            if let Some(max) = options.max_pages {
                if page >= max {
                    break;
                }
            }
            let html = match session.get_page(&next_url).await {
                Ok(h) => h,
                Err(err) if page > 0 => return Err(err),
                Err(err) => return Err(err),
            };
            page += 1;

            for regex in [re_creator(), re_profile_creator()] {
                if let Some(c) = regex.captures(&html) {
                    let name = html_unescape(c[1].trim());
                    if !name.is_empty() {
                        creator = name;
                        break;
                    }
                }
            }

            let mut batch = Vec::new();
            let post_ids = post_ids_from_page(&html, &mut seen_posts);
            let mut errors = Vec::new();
            let mut stream = iter(post_ids)
                .map(|post_id| {
                    let post_url = format!("{ROOT}/p/{post_id}/{uid}/{service}");
                    async move {
                        let post_html = session.get_page_limited(&post_url, post_limiter()).await;
                        (post_id, post_url, post_html)
                    }
                })
                .buffer_unordered(PARALLEL_POSTS);

            while let Some((post_id, post_url, post_html)) = stream.next().await {
                let post_html = match post_html {
                    Ok(h) => h,
                    Err(err) => {
                        errors.push(err);
                        continue;
                    }
                };
                let (items, _) = parse_post(
                    &post_html, &post_url, &post_id, &service, &uid, &creator, options,
                );
                for item in items {
                    if seen_media.insert(item.media_id.clone()) {
                        batch.push(item);
                    }
                }
            }
            let failed_posts = errors.len();
            total_failed_posts += failed_posts;
            if batch.is_empty() && all_items.is_empty() {
                if let Some(err) = errors.into_iter().next() {
                    return Err(err);
                }
            }

            if !batch.is_empty() {
                options.emit(batch.clone());
                all_items.extend(batch);
            }

            let Some(next) = next_page_from(&html, &next_url) else {
                break;
            };
            next_url = next;
        }

        let mut note = format!(
            "CoomerFans — {creator} ({service}) — {} média(s) sur {page} page(s)",
            all_items.len()
        );
        if total_failed_posts > 0 {
            note.push_str(&format!(" ({total_failed_posts} post(s) en échec)"));
        }
        Ok(ExtractionResult {
            items: all_items,
            pages_scanned: page,
            note,
            total_bytes: 0,
        })
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        let wanted = item
            .meta_str("storage_path")
            .map(|s| s.to_string())
            .ok_or_else(|| {
                AppError::UnsupportedUrl(format!("storage_path absent pour {}", item.media_id))
            })?;

        let expired = item
            .metadata
            .remove("last_refresh_error")
            .and_then(|v| v.as_str().map(|s| s == "403"))
            .unwrap_or(false);

        let html = session.get_page(&item.page_url).await?;
        if let Some(url) = find_fresh_url(&html, &wanted, expired, item.url.as_deref()) {
            item.url = Some(url.clone());
            return Ok(url);
        }

        Err(AppError::UnsupportedUrl(format!(
            "média {wanted} introuvable dans {}",
            item.page_url
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POST_HTML: &str = r#"
        <article class="text-block model-info">
            <figure><img src="https://coomerfans.com/istorage/291280.jpg" alt="ivorysoles"></figure>
            <span class="model-name">ivorysoles</span>
        </article>
        <div class="post-wrap">
            <h1>cherry red toes &amp; soles</h1>
            <span class="post-date">Added 2025-07-06 12:49:10 +0000 UTC</span>
            <div class="post-body">
                <img src="https://img5.coomerfans.com/storage/8/as/mq/2892ac-0198284a-2e07-7013-a637-41c712de057b.jpg" alt="photo">
                <div class="player-wrap"><div class="player">
                    <video><source src="https://img6.coomerfans.com/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4?e=1797894107&amp;hash=AY0hricYEwTwWtCOLkcxAA"></video>
                </div></div>
            </div>
        </div>
        <div class="pagination pagination-bottom"><nav><a href="/u/onlyfans/291280/ivorysoles">first</a></nav></div>
        <div class="thumbs-list"><img src="https://coomerfans.com/istorage/304576.jpg" alt="other"></div>
    "#;

    #[test]
    fn pagination_collects_every_post_including_partial_last_page() {
        let pages = [
            (
                r#"<a href="/p/101/1/onlyfans"></a><a href="/p/102/1/onlyfans"></a>"#,
                r#"<a class="next" href="/u/onlyfans/1/x?page=2">Next</a>"#,
            ),
            (
                r#"<a href="/p/102/1/onlyfans"></a><a href="/p/103/1/onlyfans"></a>"#,
                r#"<a class="next" href="/u/onlyfans/1/x?page=3">Next</a>"#,
            ),
            (r#"<a href="/p/104/1/onlyfans"></a>"#, ""),
        ];

        let mut seen = HashSet::new();
        let mut collected = Vec::new();
        let mut current = "https://coomerfans.com/u/onlyfans/1/x".to_string();
        for (body, next) in pages {
            let html = format!("{body}{next}");
            collected.extend(post_ids_from_page(&html, &mut seen));
            match next_page_from(&html, &current) {
                Some(u) => current = u,
                None => break,
            }
        }

        assert_eq!(collected, vec!["101", "102", "103", "104"]);
        assert_eq!(current, "https://coomerfans.com/u/onlyfans/1/x?page=3");
        assert!(next_page_from(
            r#"<a class="next" href="/u/onlyfans/1/x?page=2">Next</a>"#,
            "https://coomerfans.com/u/onlyfans/1/x?page=2"
        )
        .is_none());
    }

    #[test]
    fn recognizes_profile_and_post_urls() {
        let ex = CoomerfansExtractor;
        assert!(ex.can_handle("https://coomerfans.com/u/onlyfans/291280/ivorysoles"));
        assert!(ex.can_handle("https://coomerfans.com/u/patreon/42"));
        assert!(ex.can_handle("https://www.coomerfans.com/p/86568603/291280/onlyfans"));
        assert!(!ex.can_handle("https://example.com/u/onlyfans/1/x"));

        let p = re_profile()
            .captures("https://coomerfans.com/u/onlyfans/291280/ivorysoles?page=2")
            .unwrap();
        assert_eq!(&p[1], "onlyfans");
        assert_eq!(&p[2], "291280");
        assert_eq!(&p[3], "ivorysoles");

        let post = re_post()
            .captures("https://coomerfans.com/p/86568603/291280/onlyfans")
            .unwrap();
        assert_eq!(&post[1], "86568603");
        assert_eq!(&post[2], "291280");
        assert_eq!(&post[3], "onlyfans");
    }

    #[test]
    fn media_urls_are_decoded_and_scoped_to_post_body() {
        let urls = media_urls(POST_HTML);
        assert_eq!(urls.len(), 2);
        assert_eq!(
            urls[0],
            "https://img5.coomerfans.com/storage/8/as/mq/2892ac-0198284a-2e07-7013-a637-41c712de057b.jpg"
        );
        assert_eq!(
            urls[1],
            "https://img6.coomerfans.com/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4?e=1797894107&hash=AY0hricYEwTwWtCOLkcxAA"
        );
        assert_eq!(
            storage_path(&urls[1]),
            "https://img6.coomerfans.com/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4"
        );
    }

    #[test]
    fn post_builds_image_and_video_items() {
        let (items, title) = parse_post(
            POST_HTML,
            "https://coomerfans.com/p/86568603/291280/onlyfans",
            "86568603",
            "onlyfans",
            "291280",
            "ivorysoles",
            &ExtractOptions::default(),
        );
        assert_eq!(title, "cherry red toes & soles");
        assert_eq!(items.len(), 2);

        let image = &items[0];
        assert_eq!(image.site, "coomerfans");
        assert_eq!(image.media_type, MediaType::Image);
        assert_eq!(image.referer, "https://coomerfans.com/");
        assert_eq!(image.subdir, "coomerfans/ivorysoles");
        assert_eq!(image.meta_str("post_id"), Some("86568603"));
        assert_eq!(image.meta_str("service"), Some("onlyfans"));
        assert_eq!(image.meta_str("creator"), Some("ivorysoles"));
        assert!(image.filename.starts_with("ivorysoles - "));
        assert!(image.filename.ends_with(".jpg"), "{}", image.filename);

        let video = &items[1];
        assert_eq!(video.media_type, MediaType::Video);
        assert_eq!(
            video.media_id,
            "file:2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae"
        );
        assert!(video.filename.ends_with(".mp4"), "{}", video.filename);
        assert_eq!(
            video.meta_str("storage_path"),
            Some("/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4")
        );
    }

    #[test]
    fn filters_exclude_media_types() {
        let no_videos = ExtractOptions {
            include_videos: false,
            ..ExtractOptions::default()
        };
        let (items, _) = parse_post(
            POST_HTML,
            "p",
            "1",
            "onlyfans",
            "2",
            "ivorysoles",
            &no_videos,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].media_type, MediaType::Image);

        let no_images = ExtractOptions {
            include_albums: false,
            ..ExtractOptions::default()
        };
        let (items, _) = parse_post(
            POST_HTML,
            "p",
            "1",
            "onlyfans",
            "2",
            "ivorysoles",
            &no_images,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].media_type, MediaType::Video);
    }

    #[test]
    fn refresh_replaces_expired_signed_url() {
        let old = "https://img6.coomerfans.com/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4?e=100&amp;hash=old";
        let new = "https://img1.coomerfans.com/storage/8/ns/yt/2892ac-01982851-c8e9-7a22-bbf7-3226dae27bae.mp4?e=200&amp;hash=new";
        let html = format!(
            r#"<div class="post-body"><video><source src="{new}"></video></div><div class="pagination"></div>"#
        );
        let wanted = media_identity(old);

        let fresh = find_fresh_url(&html, &wanted, true, Some(old)).unwrap();
        assert_eq!(fresh, html_unescape(new));
        assert_eq!(media_identity(&fresh), wanted);

        let same = find_fresh_url(&html, &wanted, false, Some(old)).unwrap();
        assert_eq!(same, html_unescape(new));

        let html_old = format!(
            r#"<div class="post-body"><video><source src="{old}"></video></div><div class="pagination"></div>"#
        );
        let decoded_old = html_unescape(old);
        assert!(find_fresh_url(&html_old, &wanted, true, Some(&decoded_old)).is_none());
        assert!(find_fresh_url(
            &html,
            "https://img9.coomerfans.com/storage/autre.mp4",
            false,
            None
        )
        .is_none());
    }

    #[test]
    fn next_page_and_absolute_url() {
        let html = r#"<a class="next" href="/u/onlyfans/291280/ivorysoles?page=3">Next</a>"#;
        let href = &re_next_page().captures(html).unwrap()[1];
        assert_eq!(
            absolute_url(href),
            "https://coomerfans.com/u/onlyfans/291280/ivorysoles?page=3"
        );
        assert_eq!(
            absolute_url("https://other.example/x"),
            "https://other.example/x"
        );
    }
}
