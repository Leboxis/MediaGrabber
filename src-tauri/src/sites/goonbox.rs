use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};

use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::models::{
    file_extension_lower, media_type_from_ext, ExtractionResult, MediaItem, MediaType,
};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{model_filename, sanitize_filename, slugify};

const ROOT: &str = "https://goonbox.cr";
const BATCH: usize = 24;

fn re_album() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)goonbox\.cr/a/([^/?#]+)").unwrap())
}

fn re_image() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)goonbox\.cr/img/([^/?#]+)").unwrap())
}

fn re_user() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)goonbox\.cr/u/([^/?#]+)").unwrap())
}

fn id_after_dot(raw: &str) -> &str {
    raw.rsplit('.').next().unwrap_or(raw)
}

fn resolve_redirect(redir: &str) -> String {
    if redir.starts_with("http://") || redir.starts_with("https://") {
        redir.to_string()
    } else if redir.starts_with('/') {
        format!("{ROOT}{redir}")
    } else {
        format!("{ROOT}/{redir}")
    }
}

fn build_item(
    img: &Value,
    album_title: &str,
    album_id: &str,
    page_url: &str,
    seen_names: &mut HashSet<String>,
) -> Option<MediaItem> {
    let orig_url = img.get("original_url")?.as_str()?.to_string();
    let encoded_id = img
        .get("encoded_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let orig_filename = img
        .get("original_filename")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let url_path = orig_url.split('?').next().unwrap_or(&orig_url);
    let url_name = url_path.rsplit('/').next().unwrap_or("sans_nom");
    let raw_name = if !orig_filename.is_empty() {
        orig_filename
    } else {
        url_name
    };

    let (stem, mut ext) = match raw_name.rfind('.') {
        Some(dot) if dot > 0 => (&raw_name[..dot], raw_name[dot + 1..].to_ascii_lowercase()),
        _ => (raw_name, String::new()),
    };
    if ext.is_empty() {
        if let Some(dot) = url_name.rfind('.') {
            ext = url_name[dot + 1..].to_ascii_lowercase();
        }
    }

    let safe_base = sanitize_filename(
        &if !ext.is_empty() && !stem.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
            format!("{stem}.{ext}")
        } else {
            stem.to_string()
        },
        120,
    );

    let item_title: String = if !orig_filename.is_empty() {
        orig_filename.chars().take(120).collect()
    } else {
        stem.chars().take(120).collect()
    };
    let native_id = if !encoded_id.is_empty() {
        encoded_id.clone()
    } else {
        stem.chars().take(24).collect()
    };

    let folder_label = if !album_title.is_empty() {
        album_title
    } else {
        album_id
    };
    let mut filename = model_filename(folder_label, &item_title, &native_id, &safe_base);

    if seen_names.contains(&filename.to_lowercase()) && !encoded_id.is_empty() {
        let dot_ext = file_extension_lower(&filename);
        let st = &filename[..filename.len().saturating_sub(dot_ext.len())];
        if !st.contains(&encoded_id) {
            filename = sanitize_filename(&format!("{st}-{encoded_id}{dot_ext}"), 160);
        }
    }
    seen_names.insert(filename.to_lowercase());

    let size = img.get("size_bytes").and_then(|v| v.as_u64());
    let mut item = MediaItem::new(
        "goonbox",
        format!("image:{native_id}"),
        media_type_from_ext(&ext),
        page_url,
    );
    item.url = Some(orig_url);
    item.referer = format!("{ROOT}/");
    item.title = item_title;
    item.filename = filename;
    item.subdir = format!(
        "goonbox/{}",
        slugify(
            if folder_label.is_empty() {
                "album"
            } else {
                folder_label
            },
            80
        )
    );
    item.total_bytes = size;
    item.metadata
        .insert("quality".to_string(), json!("originale"));
    item.metadata
        .insert("encoded_id".to_string(), json!(encoded_id));
    item.metadata
        .insert("album_id".to_string(), json!(album_id));
    item.metadata
        .insert("album_title".to_string(), json!(album_title));
    if let Some(sz) = size.filter(|&s| s > 0) {
        item.metadata.insert("size".to_string(), json!(sz));
        item.metadata
            .insert("declared_bytes".to_string(), json!(sz));
    }
    Some(item)
}

pub struct GoonboxExtractor;

#[async_trait]
impl SiteExtractor for GoonboxExtractor {
    fn site_id(&self) -> &'static str {
        "goonbox"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["goonbox.cr", "www.goonbox.cr"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let mut seen_names = HashSet::new();

        if let Some(mi) = re_image().captures(url) {
            let eid = id_after_dot(&mi[1]);
            let mut api_url = format!("{ROOT}/api/images/{eid}");
            let mut data = session.get_json(&api_url).await?;
            if let Some(redir) = data.get("redirect").and_then(|v| v.as_str()) {
                api_url = resolve_redirect(redir);
                data = session.get_json(&api_url).await?;
            }
            let mut items = Vec::new();
            if let Some(img) = data.get("image") {
                if let Some(it) = build_item(img, "", eid, url, &mut seen_names) {
                    if (it.media_type == MediaType::Video && options.include_videos)
                        || (it.media_type != MediaType::Video && options.include_albums)
                    {
                        items.push(it);
                    }
                }
            }
            options.emit(items.clone());
            let note = format!("goonbox — {} image(s). Qualité originale.", items.len());
            return Ok(ExtractionResult {
                items,
                pages_scanned: 1,
                note,
                total_bytes: 0,
            });
        }

        if let Some(ma) = re_album().captures(url) {
            let album_id = id_after_dot(&ma[1]).to_string();
            let mut base_url = format!("{ROOT}/api/albums/{album_id}");
            let mut page = 1usize;
            let mut album_title = String::new();
            let mut announced: Option<u64> = None;
            let mut items = Vec::new();
            let mut batch = Vec::new();

            let mut redirects = 0usize;
            const MAX_REDIRECTS: usize = 10;

            loop {
                let req_url = if page == 1 {
                    base_url.clone()
                } else {
                    format!("{base_url}/images?page={page}")
                };
                let data = session.get_json(&req_url).await?;
                if let Some(redir) = data.get("redirect").and_then(|v| v.as_str()) {
                    redirects += 1;
                    if redirects > MAX_REDIRECTS {
                        return Err(AppError::page_fetch(
                            format!("trop de redirections Goonbox pour l'album {album_id}"),
                            None,
                        ));
                    }
                    base_url = resolve_redirect(redir);
                    continue;
                }
                if let Some(album) = data.get("album").and_then(|v| v.as_object()) {
                    if let Some(t) = album.get("title").and_then(|v| v.as_str()) {
                        album_title = t.to_string();
                    }
                    if announced.is_none() {
                        announced = album.get("images_count").and_then(|v| v.as_u64());
                    }
                }
                if let Some(imgs) = data.get("images").and_then(|v| v.as_array()) {
                    for img in imgs {
                        let Some(it) =
                            build_item(img, &album_title, &album_id, url, &mut seen_names)
                        else {
                            continue;
                        };
                        if (it.media_type == MediaType::Video && !options.include_videos)
                            || (it.media_type != MediaType::Video && !options.include_albums)
                        {
                            continue;
                        }
                        batch.push(it.clone());
                        items.push(it);
                        if batch.len() >= BATCH {
                            options.emit(std::mem::take(&mut batch));
                        }
                    }
                }
                let pgn = data.get("pagination");
                let cur = pgn
                    .and_then(|p| p.get("current_page"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                let last = pgn
                    .and_then(|p| p.get("last_page"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                if cur >= last {
                    break;
                }
                if let Some(mp) = options.max_pages {
                    if page >= mp {
                        break;
                    }
                }
                page += 1;
            }
            options.emit(batch);
            let title_disp = if album_title.is_empty() {
                album_id.as_str()
            } else {
                album_title.as_str()
            };
            let ann = announced
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            let note = format!(
                "{title_disp} — {} image(s) ({ann} annoncées). Qualité originale.",
                items.len()
            );
            return Ok(ExtractionResult {
                items,
                pages_scanned: page,
                note,
                total_bytes: 0,
            });
        }

        if let Some(mu) = re_user().captures(url) {
            let username = mu[1].to_string();
            let user_info = session
                .get_json(&format!("{ROOT}/api/users/{username}"))
                .await?;
            let uname = user_info
                .get("user")
                .and_then(|u| u.get("username"))
                .and_then(|v| v.as_str())
                .unwrap_or(&username)
                .to_string();

            let mut page = 1usize;
            let mut announced: Option<u64> = None;
            let mut items = Vec::new();
            let mut batch = Vec::new();

            loop {
                let req_url =
                    format!("{ROOT}/api/users/{username}/images?page={page}&per_page=100");
                let data = session.get_json(&req_url).await?;
                let pgn = data.get("pagination");
                if announced.is_none() {
                    announced = pgn.and_then(|p| p.get("total")).and_then(|v| v.as_u64());
                }
                if let Some(imgs) = data.get("images").and_then(|v| v.as_array()) {
                    for img in imgs {
                        let Some(it) = build_item(img, &uname, &uname, url, &mut seen_names) else {
                            continue;
                        };
                        if (it.media_type == MediaType::Video && !options.include_videos)
                            || (it.media_type != MediaType::Video && !options.include_albums)
                        {
                            continue;
                        }
                        batch.push(it.clone());
                        items.push(it);
                        if batch.len() >= BATCH {
                            options.emit(std::mem::take(&mut batch));
                        }
                    }
                }
                let cur = pgn
                    .and_then(|p| p.get("current_page"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                let last = pgn
                    .and_then(|p| p.get("last_page"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                if cur >= last {
                    break;
                }
                if let Some(mp) = options.max_pages {
                    if page >= mp {
                        break;
                    }
                }
                page += 1;
            }
            options.emit(batch);
            let ann = announced
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".to_string());
            let note = format!(
                "{uname} — {} image(s) ({ann} annoncées). Qualité originale.",
                items.len()
            );
            return Ok(ExtractionResult {
                items,
                pages_scanned: page,
                note,
                total_bytes: 0,
            });
        }

        Err(AppError::UnsupportedUrl(format!(
            "URL Goonbox non prise en charge : {url}\nFormats : goonbox.cr/a/<id>, /img/<id> ou /u/<nom>"
        )))
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        let eid = item
            .meta_str("encoded_id")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| item.media_id.rsplit(':').next().unwrap_or("").to_string());
        let mut data = session
            .get_json(&format!("{ROOT}/api/images/{eid}"))
            .await?;
        if let Some(redir) = data.get("redirect").and_then(|v| v.as_str()) {
            data = session.get_json(&resolve_redirect(redir)).await?;
        }
        let fresh = data
            .get("image")
            .and_then(|i| i.get("original_url"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::UnsupportedUrl(format!("Goonbox : plus d'URL pour {eid}")))?
            .to_string();
        item.url = Some(fresh.clone());
        Ok(fresh)
    }
}
