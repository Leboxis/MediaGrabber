use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use async_trait::async_trait;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use regex::Regex;
use serde_json::{json, Value};

use crate::error::{AppError, AppResult};
use crate::hashing::sha256_bytes;
use crate::http_client::HttpSession;
use crate::models::{ExtractionResult, MediaItem, MediaType};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{safe_dir_name, sanitize_like_reference};

const HOST: &str = "cum.st";
const EDGE: &str = "https://cdn.cum.st";
const API: &str = "https://cum.st/api/v1";
const REF_TITLE_MAX: usize = 90;
const PAGE_SIZE: usize = 50;
const MAX_PAGES_SAFETY: usize = 2000;

const VIDEO_PREF: &[&str] = &[
    "original.mp4",
    "720p.mp4",
    "240p.mp4",
    "480p.mp4",
    "1080p.mp4",
];
const IMAGE_PREF: &[&str] = &[
    "original.jpg",
    "original.jpeg",
    "original.png",
    "original.webp",
];
const IMAGE_EXTS: &[&str] = &[".jpg", ".jpeg", ".png", ".webp", ".gif", ".avif"];

fn re_post() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)cum\.st/(?:[a-z]{2}/)?creators/([a-z0-9_-]+)/(\d+)/post/(\d+)").unwrap()
    })
}

fn re_creator() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)cum\.st/(?:[a-z]{2}/)?creators/([a-z0-9_-]+)/(\d+)").unwrap()
    })
}

fn re_query() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[?&](?:ppq|q)=([^&#]+)").unwrap())
}

fn variant_ext(variant: &str) -> &'static str {
    let ext = variant
        .rsplit('.')
        .next()
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default();
    IMAGE_EXTS
        .iter()
        .copied()
        .find(|&e| e == ext)
        .unwrap_or(".jpg")
}

fn media_url(sha: &str, variant: &str) -> String {
    format!("{EDGE}/media/{sha}/{variant}")
}

pub fn ref_title(caption: &str) -> String {
    let first = caption.split('\n').next().unwrap_or("").trim();
    let truncated: String = first.chars().take(REF_TITLE_MAX).collect();
    sanitize_like_reference(&truncated)
}

pub fn ref_id(sha: &str) -> String {
    let full = sha256_bytes(format!("cumst:{sha}").as_bytes());
    full.chars().take(24).collect()
}

pub fn ref_filename(caption: &str, sha: &str, ext: &str) -> String {
    let t = ref_title(caption);
    let title = if t.is_empty() {
        "sans-titre".to_string()
    } else {
        t
    };
    format!("{title} - {}{ext}", ref_id(sha))
}

fn pick_variant(variants: &[Value], kind: &str) -> (String, Option<u64>) {
    let prefs = if kind == "video" {
        VIDEO_PREF
    } else {
        IMAGE_PREF
    };
    if variants.is_empty() {
        return (prefs[0].to_string(), None);
    }
    let mut by_name: HashMap<String, Option<u64>> = HashMap::new();
    for v in variants {
        if let Some(name) = v.get("name").and_then(|n| n.as_str()) {
            by_name.insert(name.to_string(), v.get("bytes").and_then(|b| b.as_u64()));
        }
    }
    for &p in prefs {
        if let Some(sz) = by_name.get(p) {
            return (p.to_string(), *sz);
        }
    }
    if let Some((name, sz)) = variants
        .iter()
        .filter_map(|v| {
            let name = v.get("name")?.as_str()?.to_string();
            let sz = v.get("bytes").and_then(|b| b.as_u64());
            Some((name, sz))
        })
        .max_by_key(|(_, sz)| sz.unwrap_or(0))
    {
        return (name, sz);
    }
    (prefs[0].to_string(), None)
}

fn query_of(url: &str) -> String {
    re_query()
        .captures(url)
        .map(|c| {
            let raw = c[1].replace('+', " ");
            percent_decode_str(&raw).decode_utf8_lossy().into_owned()
        })
        .unwrap_or_default()
}

fn build_items_from_posts(
    posts: &[Value],
    service: &str,
    url: &str,
    folder: &str,
    options: &ExtractOptions,
) -> (Vec<MediaItem>, usize, usize, u64) {
    let mut items = Vec::new();
    let mut n_video = 0usize;
    let mut n_image = 0usize;
    let mut planned = 0u64;

    for post in posts {
        let pid = post
            .get("id")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        let caption = post
            .get("captionText")
            .or_else(|| post.get("caption"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let raw_title = post
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let title = if !raw_title.is_empty() {
            raw_title
        } else {
            caption
        };
        let published = post.get("published").cloned().unwrap_or(Value::Null);

        let Some(atts) = post.get("attachments").and_then(|v| v.as_array()) else {
            continue;
        };

        for att in atts {
            let Some(sha) = att
                .get("sha256")
                .or_else(|| att.get("storageKey"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let kind = att
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let variants = att
                .get("variants")
                .and_then(|v| v.as_array())
                .map(|a| a.as_slice())
                .unwrap_or(&[]);
            let declared = att.get("bytes").and_then(|v| v.as_u64());
            let variant_names: Vec<String> = variants
                .iter()
                .filter_map(|v| {
                    v.get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                })
                .collect();

            if kind == "video" {
                if !options.include_videos {
                    continue;
                }
                let (variant, vbytes) = pick_variant(variants, "video");
                let sz = vbytes.or(declared);
                n_video += 1;
                planned += sz.unwrap_or(0);

                let mut item =
                    MediaItem::new("cumst", format!("video:{sha}"), MediaType::Video, url);
                item.url = Some(media_url(sha, &variant));
                item.referer = url.to_string();
                item.title = if title.is_empty() {
                    format!("post {pid}")
                } else {
                    title.chars().take(120).collect()
                };
                item.filename = ref_filename(title, sha, ".mp4");
                item.subdir = folder.to_string();
                item.total_bytes = sz;
                item.metadata.insert("sha256".to_string(), json!(sha));
                item.metadata.insert("quality".to_string(), json!(variant));
                item.metadata
                    .insert("variants".to_string(), json!(variant_names));
                if let Some(b) = sz {
                    item.metadata.insert("declared_bytes".to_string(), json!(b));
                }
                item.metadata.insert("post_id".to_string(), json!(pid));
                item.metadata
                    .insert("published".to_string(), published.clone());
                item.metadata.insert("service".to_string(), json!(service));
                item.metadata
                    .insert("ref_id".to_string(), json!(ref_id(sha)));
                items.push(item);
            } else if kind == "image" {
                if !options.include_albums {
                    continue;
                }
                let (variant, vbytes) = pick_variant(variants, "image");
                let sz = vbytes.or(declared);
                let ext = variant_ext(&variant);
                n_image += 1;
                planned += sz.unwrap_or(0);

                let mut item =
                    MediaItem::new("cumst", format!("image:{sha}"), MediaType::Image, url);
                item.url = Some(media_url(sha, &variant));
                item.referer = url.to_string();
                item.title = if title.is_empty() {
                    format!("post {pid}")
                } else {
                    title.chars().take(120).collect()
                };
                item.filename = ref_filename(title, sha, ext);
                item.subdir = folder.to_string();
                item.total_bytes = sz;
                item.metadata.insert("sha256".to_string(), json!(sha));
                item.metadata.insert("quality".to_string(), json!(variant));
                item.metadata
                    .insert("variants".to_string(), json!(variant_names));
                if let Some(b) = sz {
                    item.metadata.insert("declared_bytes".to_string(), json!(b));
                }
                item.metadata.insert("post_id".to_string(), json!(pid));
                item.metadata
                    .insert("published".to_string(), published.clone());
                item.metadata.insert("service".to_string(), json!(service));
                item.metadata
                    .insert("ref_id".to_string(), json!(ref_id(sha)));
                items.push(item);
            }
        }
    }

    (items, n_video, n_image, planned)
}

pub struct CumStExtractor;

impl CumStExtractor {
    async fn profile(&self, service: &str, uid: &str, session: &HttpSession) -> Value {
        session
            .get_json(&format!("{API}/{service}/user/{uid}/profile"))
            .await
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}))
    }
}

#[async_trait]
impl SiteExtractor for CumStExtractor {
    fn site_id(&self) -> &'static str {
        "cumst"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &[HOST]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        if let Some(mp) = re_post().captures(url) {
            let service = mp[1].to_ascii_lowercase();
            let uid = &mp[2];
            let pid = &mp[3];
            let post = session
                .get_json(&format!("{API}/{service}/user/{uid}/post/{pid}"))
                .await
                .map_err(|e| {
                    AppError::UnsupportedUrl(format!("cum.st : post {pid} introuvable ({e})"))
                })?;
            if !post.is_object() || post.get("id").is_none() {
                return Err(AppError::UnsupportedUrl(format!(
                    "cum.st : réponse invalide pour le post {pid}"
                )));
            }
            let creator = match post.get("creator").filter(|c| c.is_object()) {
                Some(c)
                    if c.get("name").and_then(|v| v.as_str()).is_some()
                        || c.get("displayName").and_then(|v| v.as_str()).is_some() =>
                {
                    c.clone()
                }
                _ => self.profile(&service, uid, session).await,
            };
            let display = creator
                .get("displayName")
                .or_else(|| creator.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or(uid);
            let raw_name = creator
                .get("name")
                .or_else(|| creator.get("displayName"))
                .and_then(|v| v.as_str())
                .unwrap_or(uid);
            let folder = safe_dir_name(raw_name, 80);

            let (items, n_video, n_image, planned) =
                build_items_from_posts(&[post], &service, url, &folder, options);
            options.emit(items.clone());
            let note = format!(
                "{display} ({service}) — post {pid} : {n_video} vidéo(s), {n_image} image(s). Qualité source choisie. Volume annoncé : {:.2} Go",
                planned as f64 / (1024.0 * 1024.0 * 1024.0)
            );
            return Ok(ExtractionResult {
                items,
                pages_scanned: 1,
                note,
                total_bytes: planned,
            });
        }

        let m = re_creator().captures(url).ok_or_else(|| {
            AppError::UnsupportedUrl(format!(
                "URL cum.st non prise en charge : {url}\nFormats acceptés : https://cum.st/creators/<service>/<id> ou .../post/<post_id>"
            ))
        })?;
        let service = m[1].to_ascii_lowercase();
        let uid = m[2].to_string();

        let profile = self.profile(&service, &uid, session).await;
        let display = profile
            .get("displayName")
            .or_else(|| profile.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or(&uid)
            .to_string();
        let raw_name = profile
            .get("name")
            .or_else(|| profile.get("displayName"))
            .and_then(|v| v.as_str())
            .unwrap_or(&uid);
        let folder = safe_dir_name(raw_name, 80);
        let query = query_of(url);

        let mut all_items = Vec::new();
        let mut seen_posts = HashSet::new();
        let mut offset = 0usize;
        let mut page = 0usize;
        let mut total_posts: Option<usize> = None;
        let mut n_video = 0usize;
        let mut n_image = 0usize;
        let mut planned = 0u64;

        let mut interrupted = String::new();

        while page < MAX_PAGES_SAFETY {
            let mut api_url = format!(
                "{API}/{service}/user/{uid}/posts?o={offset}&n={PAGE_SIZE}&compact=0&sort=oldest"
            );
            if !query.is_empty() {
                let encoded = utf8_percent_encode(&query, NON_ALPHANUMERIC).to_string();
                api_url.push_str(&format!("&q={encoded}"));
            }
            let data = match session.get_json(&api_url).await {
                Ok(d) => d,
                Err(err) => {
                    if page == 0 {
                        return Err(err);
                    }
                    interrupted = format!(" (interrompu page {} : {err})", page + 1);
                    break;
                }
            };
            if !data.is_object() {
                break;
            }
            let batch = data
                .get("posts")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if total_posts.is_none() {
                total_posts = data
                    .get("total")
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize);
            }
            if batch.is_empty() {
                break;
            }

            let mut new_posts = Vec::new();
            for p in &batch {
                let pid = p
                    .get("id")
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default();
                if !pid.is_empty() && seen_posts.insert(pid) {
                    new_posts.push(p.clone());
                }
            }
            page += 1;
            offset += PAGE_SIZE;

            if new_posts.is_empty() {
                break;
            }
            let (page_items, nv, ni, pl) =
                build_items_from_posts(&new_posts, &service, url, &folder, options);
            n_video += nv;
            n_image += ni;
            planned += pl;
            options.emit(page_items.clone());
            all_items.extend(page_items);

            if let Some(tot) = total_posts {
                if offset >= tot {
                    break;
                }
            }
            if batch.len() < PAGE_SIZE {
                break;
            }
            if let Some(mp) = options.max_pages {
                if page >= mp {
                    break;
                }
            }
        }

        let tot_str = total_posts
            .map(|t| t.to_string())
            .unwrap_or_else(|| "?".to_string());
        let mut note = format!(
            "{display} ({service}) — {}/{tot_str} posts sur {page} page(s) : {n_video} vidéo(s), {n_image} image(s)",
            seen_posts.len()
        );
        if !query.is_empty() {
            note.push_str(&format!(" [filtre « {query} »]"));
        }
        note.push_str(&format!(
            ". Qualité source choisie. Volume annoncé : {:.2} Go",
            planned as f64 / (1024.0 * 1024.0 * 1024.0)
        ));
        if !interrupted.is_empty() {
            note.push_str(&interrupted);
        }
        if let Some(vc) = profile.get("videoCount").and_then(|v| v.as_u64()) {
            let ic = profile
                .get("imageCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            note.push_str(&format!(
                " (créateur complet : {vc} vidéos, {ic} images au total)"
            ));
        }

        Ok(ExtractionResult {
            items: all_items,
            pages_scanned: page,
            note,
            total_bytes: planned,
        })
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        let expired = item
            .metadata
            .remove("last_refresh_error")
            .and_then(|v| v.as_str().map(|s| s == "403"))
            .unwrap_or(false);
        let sha = item
            .meta_str("sha256")
            .or_else(|| item.meta_str("storageKey"))
            .map(|s| s.to_string())
            .ok_or_else(|| {
                AppError::UnsupportedUrl(format!("sha256 absent pour {}", item.media_id))
            })?;

        let known: Vec<String> = item
            .metadata
            .get("variants")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let prefs = if item.media_type == MediaType::Video {
            VIDEO_PREF
        } else {
            IMAGE_PREF
        };
        let mut candidates: Vec<String> = prefs
            .iter()
            .filter(|&&v| known.is_empty() || known.iter().any(|k| k == v))
            .map(|&v| v.to_string())
            .collect();
        if candidates.is_empty() {
            candidates.push(
                item.meta_str("quality")
                    .unwrap_or("original.mp4")
                    .to_string(),
            );
        }

        for (i, variant) in candidates.iter().enumerate() {
            let candidate = media_url(&sha, variant);
            if expired && item.url.as_deref() == Some(candidate.as_str()) {
                continue;
            }
            if let Ok(probe) = session.probe_range(&candidate, &item.referer).await {
                if i > 0 {
                    item.metadata.insert("quality".to_string(), json!(variant));
                    if item.media_type == MediaType::Image && item.url.is_none() {
                        let ext = variant_ext(variant);
                        if !item.filename.to_ascii_lowercase().ends_with(ext) {
                            item.filename = ref_filename(&item.title, &sha, ext);
                        }
                    }
                }
                if let Some(sz) = probe.total_size {
                    item.metadata
                        .insert("declared_bytes".to_string(), json!(sz));
                }
                item.url = Some(candidate.clone());
                return Ok(candidate);
            }
        }

        Err(AppError::UnsupportedUrl(format!(
            "aucune variante disponible pour {sha} ({})",
            item.media_id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_url_with_locale_prefix() {
        let c = re_post()
            .captures("https://cum.st/fr/creators/fansly/233663702098771968/post/779240643200299010")
            .expect("post URL with /fr/ must match");
        assert_eq!(&c[1], "fansly");
        assert_eq!(&c[2], "233663702098771968");
        assert_eq!(&c[3], "779240643200299010");
    }

    #[test]
    fn creator_url_with_locale_prefix() {
        let c = re_creator()
            .captures("https://cum.st/de/creators/onlyfans/14391707")
            .expect("creator URL with /de/ must match");
        assert_eq!(&c[1], "onlyfans");
        assert_eq!(&c[2], "14391707");
    }

    #[test]
    fn urls_without_locale_still_match() {
        assert!(re_post().is_match("https://cum.st/creators/onlyfans/352565787/post/2858650914"));
        assert!(re_creator().is_match("https://cum.st/creators/onlyfans/352565787"));
    }
}
