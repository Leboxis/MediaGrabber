use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};
use url::Url;

use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::models::{ExtractionResult, MediaItem, MediaType};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{model_filename, safe_dir_name, slugify};

const LISTING_DIV: &str = r#"id="list_videos_common_videos_list""#;
const PAGINATION_DIV: &str = r#"<div class="pagination">"#;
const ALBUM_ASYNC_QUERY: &str =
    "mode=async&function=get_block&block_id=album_view_album_view&load=more";

fn re_video_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:x-fetish\.tube|x-video\.tube)/video/(\d+)/([^/?#']*)").unwrap()
    })
}

fn re_model_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:x-fetish\.tube|x-video\.tube)/models/([^/?#]+)/?").unwrap()
    })
}

fn re_album_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:x-fetish\.tube|x-video\.tube)/albums/(\d+)/([^/?#]+)/?").unwrap()
    })
}

fn re_xmega_video_page() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)xmegadrive\.com/videos/([^/?#]+)/?").unwrap())
}

fn re_flash_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"video_id\s*:\s*'(\d+)'").unwrap())
}

fn re_flash_title() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"video_title\s*:\s*'((?:[^'\\]|\\.)*)'").unwrap())
}

fn re_flash_models() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"video_models\s*:\s*'((?:[^'\\]|\\.)*)'").unwrap())
}

fn re_flash_video_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"video_url\s*:\s*'([^']+)'").unwrap())
}

fn re_flash_alt_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(video_alt_url\d*)\s*:\s*'([^']+)'").unwrap())
}

fn re_flash_alt_text() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(video_alt_url\d*_text)\s*:\s*'([^']*)'").unwrap())
}

fn re_get_image() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)href="(https?://[^"]*(?:x-fetish\.tube|x-video\.tube)/get_image/[^"]+)""#)
            .unwrap()
    })
}

fn re_image_id() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)/(\d+)\.(?:jpg|jpeg|png|webp|gif)").unwrap())
}

fn re_album_show_more() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)Show More\s+(\d+)\s+Photos").unwrap())
}

fn re_album_data_from() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)data-from=["'](\d+)["']"#).unwrap())
}

fn re_album_data_total() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)data-total=["'](\d+)["']"#).unwrap())
}

fn re_album_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)href="(https?://[^"]*(?:x-fetish\.tube|x-video\.tube)/albums/\d+/[^"/]+/)""#,
        )
        .unwrap()
    })
}

fn re_video_link() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)href="(https?://[^"]*(?:x-fetish\.tube|x-video\.tube)/video/\d+/[^"]*)""#)
            .unwrap()
    })
}

fn re_height_p() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(\d{3,4})\s*p").unwrap())
}

fn re_height_num() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(2160|1440|1080|720|480|360|240)\b").unwrap())
}

fn re_4k() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b4k\b").unwrap())
}

fn re_2k() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b2k\b").unwrap())
}

fn unescape_js(s: &str) -> String {
    s.replace("\\'", "'")
        .replace("\\\"", "\"")
        .replace("\\\\", "\\")
}

fn origin_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{}://{h}", u.scheme())))
        .unwrap_or_else(|| "https://x-fetish.tube".to_string())
}

pub fn quality_height(label: &str) -> u32 {
    if let Some(c) = re_height_p().captures(label) {
        if let Ok(v) = c[1].parse::<u32>() {
            return v;
        }
    }
    if let Some(c) = re_height_num().captures(label) {
        if let Ok(v) = c[1].parse::<u32>() {
            return v;
        }
    }
    if re_4k().is_match(label) {
        return 2160;
    }
    if re_2k().is_match(label) {
        return 1440;
    }
    0
}

pub fn quality_rank(label: &str, url: &str) -> (u32, u8) {
    let h = quality_height(label);
    let height = if h > 0 { h } else { quality_height(url) };
    let bonus = if url.to_ascii_lowercase().contains(".mp4") {
        1
    } else {
        0
    };
    (height, bonus)
}

struct VideoInfo {
    id: String,
    title: String,
    models: String,
    qualities: HashMap<String, String>,
    best_label: String,
    best_url: String,
}

fn parse_video_page(html: &str, page_url: &str) -> AppResult<VideoInfo> {
    let vid = re_flash_id()
        .captures(html)
        .map(|c| c[1].to_string())
        .ok_or_else(|| {
            AppError::UnsupportedUrl(format!("flashvars introuvables dans {page_url}"))
        })?;
    let main_url = re_flash_video_url()
        .captures(html)
        .map(|c| c[1].to_string())
        .ok_or_else(|| {
            AppError::UnsupportedUrl(format!("flashvars introuvables dans {page_url}"))
        })?;

    let mut qualities: HashMap<String, String> = HashMap::new();
    qualities.insert("standard".to_string(), main_url);

    let mut alt_texts: HashMap<String, String> = HashMap::new();
    for cap in re_flash_alt_text().captures_iter(html) {
        let key = cap[1].trim_end_matches("_text").to_string();
        alt_texts.insert(key, cap[2].to_string());
    }

    for cap in re_flash_alt_url().captures_iter(html) {
        let key = cap[1].to_string();
        let u = cap[2].to_string();
        let label = alt_texts.get(&key).cloned().unwrap_or(key);
        if let Some(existing) = qualities.get(&label) {
            if quality_rank(&label, existing) >= quality_rank(&label, &u) {
                continue;
            }
        }
        qualities.insert(label, u);
    }

    let (best_label, best_url) = qualities
        .iter()
        .max_by_key(|(l, u)| quality_rank(l, u))
        .map(|(l, u)| (l.clone(), u.clone()))
        .ok_or_else(|| AppError::UnsupportedUrl(format!("aucune qualité dans {page_url}")))?;

    let title = re_flash_title()
        .captures(html)
        .map(|c| unescape_js(&c[1]))
        .unwrap_or_else(|| vid.clone());
    let models = re_flash_models()
        .captures(html)
        .map(|c| {
            unescape_js(&c[1])
                .split(',')
                .next()
                .unwrap_or("")
                .trim()
                .to_string()
        })
        .unwrap_or_default();

    Ok(VideoInfo {
        id: vid,
        title,
        models,
        qualities,
        best_label,
        best_url,
    })
}

fn listing_video_links(html: &str) -> Vec<String> {
    let scope = if let Some(start) = html.find(LISTING_DIV) {
        let rest = &html[start..];
        if let Some(end) = rest.find(PAGINATION_DIV) {
            &rest[..end]
        } else {
            rest
        }
    } else {
        html
    };

    let mut out = Vec::new();
    for cap in re_video_link().captures_iter(scope) {
        let link = cap[1].to_string();
        if !out.contains(&link) {
            out.push(link);
        }
    }
    out
}

fn model_video_item(site_id: &str, vp: &str, vid: &str, slug: &str) -> MediaItem {
    let mut item = MediaItem::new(site_id, format!("video:{vid}"), MediaType::Video, vp);
    item.referer = vp.to_string();
    item.filename = model_filename(slug, "", vid, &format!("{vid}.mp4"));
    item.subdir = slug.to_string();
    item
}

async fn extract_kvs_video(
    site_id: &str,
    url: &str,
    session: &HttpSession,
    subdir_override: Option<&str>,
    use_model_in_name: bool,
) -> AppResult<ExtractionResult> {
    let html = session.get_page(url).await?;
    let info = parse_video_page(&html, url)?;
    let subdir = match subdir_override {
        Some(s) => s.to_string(),
        None => {
            if info.models.is_empty() {
                "inconnu".to_string()
            } else {
                slugify(&info.models, 80)
            }
        }
    };
    let model_for_name = if use_model_in_name {
        info.models.as_str()
    } else {
        ""
    };
    let filename = model_filename(
        model_for_name,
        &info.title,
        &info.id,
        &format!("{}_{}.mp4", info.id, slugify(&info.title, 80)),
    );

    let mut item = MediaItem::new(site_id, format!("video:{}", info.id), MediaType::Video, url);
    item.url = Some(info.best_url.clone());
    item.referer = url.to_string();
    item.title = info.title.clone();
    item.filename = filename;
    item.subdir = subdir;
    item.metadata
        .insert("qualities".to_string(), json!(info.qualities));
    item.metadata
        .insert("quality".to_string(), json!(info.best_label));

    let q_list: Vec<&str> = info.qualities.keys().map(|s| s.as_str()).collect();
    let note = format!(
        "1 vidéo — qualité {} choisie (disponibles : {})",
        info.best_label,
        q_list.join(", ")
    );
    Ok(ExtractionResult {
        items: vec![item],
        pages_scanned: 1,
        note,
        total_bytes: 0,
    })
}

pub fn album_load_more_urls(album_url: &str, html: &str, max_pages: Option<usize>) -> Vec<String> {
    let cap_extra = max_pages.map(|mp| mp.saturating_sub(1));
    if cap_extra == Some(0) {
        return Vec::new();
    }
    let sep = if album_url.contains('?') { '&' } else { '?' };
    if let (Some(df), Some(dt)) = (
        re_album_data_from().captures(html),
        re_album_data_total().captures(html),
    ) {
        let start_from: usize = df[1].parse().unwrap_or(1);
        let total_pages: usize = dt[1].parse().unwrap_or(0);
        if total_pages >= start_from && total_pages > 0 {
            let mut urls = Vec::new();
            for from in start_from..=total_pages {
                if cap_extra.is_some_and(|lim| urls.len() >= lim) {
                    break;
                }
                urls.push(format!("{album_url}{sep}{ALBUM_ASYNC_QUERY}&from={from}"));
            }
            return urls;
        }
    }
    if html.contains("js-ajax-images") || re_album_show_more().is_match(html) {
        return vec![format!("{album_url}{sep}{ALBUM_ASYNC_QUERY}")];
    }
    Vec::new()
}

async fn extract_kvs_album(
    site_id: &str,
    url: &str,
    session: &HttpSession,
    options: &ExtractOptions,
    parent: Option<&str>,
) -> AppResult<ExtractionResult> {
    let cap = re_album_page()
        .captures(url)
        .ok_or_else(|| AppError::UnsupportedUrl(format!("URL album invalide : {url}")))?;
    let aid = cap[1].to_string();
    let aslug = safe_dir_name(&cap[2], 80);
    let subdir = match parent {
        Some(p) => p.to_string(),
        None => format!("albums/{aid}-{aslug}"),
    };

    let html = session.get_page(url).await?;
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let total_images = AtomicUsize::new(0usize);

    let mut collect = |page_html: &str, page_url: &str| -> Vec<MediaItem> {
        let mut batch = Vec::new();
        for cap in re_get_image().captures_iter(page_html) {
            let img_url = &cap[1];
            let Some(idm) = re_image_id().captures(img_url) else {
                continue;
            };
            let iid = idm[1].to_string();
            if !seen.insert(iid.clone()) {
                continue;
            }
            let mut item = MediaItem::new(
                site_id,
                format!("album:{aid}:img:{iid}"),
                MediaType::Image,
                page_url,
            );
            item.url = Some(img_url.to_string());
            item.referer = url.to_string();
            item.title = format!("{aslug} — image {iid}");
            item.filename = model_filename(
                parent.unwrap_or(&aslug),
                &aslug,
                &iid,
                &format!("{iid}.jpg"),
            );
            item.subdir = subdir.clone();
            batch.push(item);
            total_images.fetch_add(1, Ordering::Relaxed);
        }
        batch
    };

    let first_batch = collect(&html, url);
    if !first_batch.is_empty() {
        options.emit(first_batch.clone());
        items.extend(first_batch);
    }
    let mut pages = 1usize;

    for next_url in album_load_more_urls(url, &html, options.max_pages) {
        match session.get_page(&next_url).await {
            Ok(next_html) => {
                let batch = collect(&next_html, &next_url);
                if batch.is_empty() {
                    break;
                }
                options.emit(batch.clone());
                items.extend(batch);
                pages += 1;
            }
            Err(err) if err.status_code() == Some(404) => break,
            Err(err) => return Err(err),
        }
    }

    let got = total_images.load(Ordering::Relaxed);
    let mut note = format!("album {aid} : {got} images (pleine taille)");
    if let Some(more_cap) = re_album_show_more().captures(&html) {
        let declared: usize = more_cap[1].parse().unwrap_or(0);
        if got < declared {
            note.push_str(&format!(
                " — ATTENTION : attendu {declared} images (Show More {declared}), obtenu {got} sur {pages} page(s)"
            ));
        }
    }

    Ok(ExtractionResult {
        items,
        pages_scanned: pages,
        note,
        total_bytes: 0,
    })
}

async fn extract_kvs_model(
    site_id: &str,
    url: &str,
    session: &HttpSession,
    options: &ExtractOptions,
) -> AppResult<ExtractionResult> {
    let cap = re_model_page()
        .captures(url)
        .ok_or_else(|| AppError::UnsupportedUrl(format!("URL modèle invalide : {url}")))?;
    let slug = safe_dir_name(&cap[1], 80);
    let base = origin_of(url);

    let mut items = Vec::new();
    let mut notes = Vec::new();
    let mut vpages = 0usize;
    let mut apages = 0usize;

    if options.include_videos {
        let mut seen_links = Vec::new();
        let mut page = 1usize;
        loop {
            let u = if page > 1 {
                format!("{base}/models/{slug}/videos/{page}/")
            } else {
                format!("{base}/models/{slug}/videos/")
            };
            let html = match session.get_page(&u).await {
                Ok(h) => h,
                Err(err) if err.status_code() == Some(404) => break,
                Err(err) => return Err(err),
            };
            let links = listing_video_links(&html);
            let new_links: Vec<String> = links
                .into_iter()
                .filter(|l| !seen_links.contains(l))
                .collect();
            if new_links.is_empty() {
                break;
            }
            let mut batch = Vec::new();
            for vp in &new_links {
                if let Some(vc) = re_video_page().captures(vp) {
                    let it = model_video_item(site_id, vp, &vc[1], &slug);
                    batch.push(it.clone());
                    items.push(it);
                }
            }
            options.emit(batch);
            seen_links.extend(new_links);
            vpages = page;
            page += 1;
            if let Some(mp) = options.max_pages {
                if page > mp {
                    break;
                }
            }
        }
        notes.push(format!("{} vidéos ({vpages} pages)", seen_links.len()));
    }

    if options.include_albums {
        let mut seen_albums = Vec::new();
        let mut page = 1usize;
        loop {
            let u = if page > 1 {
                format!("{base}/models/{slug}/albums/{page}/")
            } else {
                format!("{base}/models/{slug}/albums/")
            };
            let html = match session.get_page(&u).await {
                Ok(h) => h,
                Err(err) if err.status_code() == Some(404) => break,
                Err(err) => return Err(err),
            };
            let mut links = Vec::new();
            for cap in re_album_link().captures_iter(&html) {
                let link = cap[1].to_string();
                if !links.contains(&link) {
                    links.push(link);
                }
            }
            let new_links: Vec<String> = links
                .into_iter()
                .filter(|l| !seen_albums.contains(l))
                .collect();
            if new_links.is_empty() {
                break;
            }
            seen_albums.extend(new_links);
            apages = page;
            page += 1;
            if let Some(mp) = options.max_pages {
                if page > mp {
                    break;
                }
            }
        }
        for ap in &seen_albums {
            let res = extract_kvs_album(site_id, ap, session, options, Some(&slug)).await?;
            items.extend(res.items);
        }
        notes.push(format!("{} albums ({apages} pages)", seen_albums.len()));
    }

    Ok(ExtractionResult {
        items,
        pages_scanned: vpages + apages,
        note: notes.join("; "),
        total_bytes: 0,
    })
}

async fn refresh_kvs_item(item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
    let token_expired = item
        .metadata
        .remove("last_refresh_error")
        .and_then(|v| v.as_str().map(|s| s == "403"))
        .unwrap_or(false);

    let mut tried: Vec<String> = item
        .metadata
        .get("tried_urls")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    if let Some(ref u) = item.url {
        if !tried.contains(u) {
            tried.push(u.clone());
        }
    }

    if !token_expired {
        if let Some(q_obj) = item.metadata.get("qualities").and_then(|v| v.as_object()) {
            let best_alt = q_obj
                .iter()
                .filter_map(|(label, val)| {
                    let u = val.as_str()?;
                    if !u.is_empty() && !tried.iter().any(|t| t == u) {
                        Some((label.clone(), u.to_string()))
                    } else {
                        None
                    }
                })
                .max_by_key(|(l, u)| quality_rank(l, u));

            if let Some((label, url)) = best_alt {
                tried.push(url.clone());
                item.metadata.insert("tried_urls".to_string(), json!(tried));
                item.metadata.insert("quality".to_string(), json!(label));
                item.url = Some(url.clone());
                return Ok(url);
            }
        }
    }

    let html = session.get_page(&item.page_url).await?;
    if item.media_id.starts_with("video:") {
        let info = parse_video_page(&html, &item.page_url)?;
        if item.title.is_empty() {
            item.title = info.title.clone();
            item.filename = model_filename(
                &info.models,
                &info.title,
                &info.id,
                &format!("{}_{}.mp4", info.id, slugify(&info.title, 80)),
            );
            if item.subdir.is_empty() {
                item.subdir = if info.models.is_empty() {
                    "inconnu".to_string()
                } else {
                    slugify(&info.models, 80)
                };
            }
        }
        item.metadata
            .insert("qualities".to_string(), json!(info.qualities));
        item.metadata
            .insert("quality".to_string(), json!(info.best_label));
        item.metadata.insert(
            "tried_urls".to_string(),
            Value::Array(vec![json!(info.best_url)]),
        );
        item.url = Some(info.best_url.clone());
        return Ok(info.best_url);
    }

    if item.media_id.starts_with("album:") {
        let iid = item.media_id.rsplit(':').next().unwrap_or("");
        for cap in re_get_image().captures_iter(&html) {
            let u = &cap[1];
            if let Some(idm) = re_image_id().captures(u) {
                if &idm[1] == iid {
                    item.url = Some(u.to_string());
                    return Ok(u.to_string());
                }
            }
        }
        return Err(AppError::UnsupportedUrl(format!(
            "image {iid} introuvable dans {}",
            item.page_url
        )));
    }

    Err(AppError::UnsupportedUrl(format!(
        "refresh non implémenté : {}",
        item.media_id
    )))
}

async fn extract_kvs_common(
    site_id: &str,
    url: &str,
    session: &HttpSession,
    options: &ExtractOptions,
) -> AppResult<ExtractionResult> {
    if re_video_page().is_match(url) {
        if !options.include_videos {
            return Ok(ExtractionResult {
                items: Vec::new(),
                pages_scanned: 0,
                note: "vidéo ignorée (filtre vidéos désactivé)".to_string(),
                total_bytes: 0,
            });
        }
        return extract_kvs_video(site_id, url, session, None, true).await;
    }
    if re_model_page().is_match(url) {
        return extract_kvs_model(site_id, url, session, options).await;
    }
    if re_album_page().is_match(url) {
        if !options.include_albums {
            return Ok(ExtractionResult {
                items: Vec::new(),
                pages_scanned: 0,
                note: "album ignoré (filtre images désactivé)".to_string(),
                total_bytes: 0,
            });
        }
        return extract_kvs_album(site_id, url, session, options, None).await;
    }
    Err(AppError::UnsupportedUrl(format!(
        "URL KVS non prise en charge : {url}"
    )))
}

pub struct XFetishExtractor;

#[async_trait]
impl SiteExtractor for XFetishExtractor {
    fn site_id(&self) -> &'static str {
        "xfetish"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["x-fetish.tube"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        extract_kvs_common(self.site_id(), url, session, options).await
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        refresh_kvs_item(item, session).await
    }
}

pub struct XVideoExtractor;

#[async_trait]
impl SiteExtractor for XVideoExtractor {
    fn site_id(&self) -> &'static str {
        "xvideo"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["x-video.tube"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        extract_kvs_common(self.site_id(), url, session, options).await
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        refresh_kvs_item(item, session).await
    }
}

pub struct XMegaDriveExtractor;

#[async_trait]
impl SiteExtractor for XMegaDriveExtractor {
    fn site_id(&self) -> &'static str {
        "xmegadrive"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["xmegadrive.com"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        if re_xmega_video_page().is_match(url) {
            if !options.include_videos {
                return Ok(ExtractionResult {
                    items: Vec::new(),
                    pages_scanned: 0,
                    note: "vidéo ignorée (filtre vidéos désactivé)".to_string(),
                    total_bytes: 0,
                });
            }
            return extract_kvs_video(self.site_id(), url, session, Some("xmegadrive"), false)
                .await;
        }
        Err(AppError::UnsupportedUrl(format!(
            "URL xmegadrive non prise en charge : {url}"
        )))
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        refresh_kvs_item(item, session).await
    }
}
