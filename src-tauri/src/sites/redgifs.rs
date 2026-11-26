use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::models::{ExtractionResult, MediaItem, MediaType};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{model_filename, slugify};

const API: &str = "https://api.redgifs.com";
const PAGE_SIZE: usize = 80;
const MAX_PAGES: usize = 500;

fn re_user() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)redgifs\.com/(?:users?|u)/([A-Za-z0-9_-]+)").unwrap())
}

fn re_watch() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)redgifs\.com/(?:watch|ifr)/([A-Za-z0-9]+)").unwrap())
}

fn unwrap_gif(data: &Value) -> Option<&Value> {
    let obj = data.as_object()?;
    if let Some(inner) = obj.get("gif").filter(|v| v.is_object()) {
        return Some(inner);
    }
    Some(data)
}

fn keep_item(item: &MediaItem, options: &ExtractOptions) -> bool {
    if item.media_type == MediaType::Video {
        options.include_videos
    } else {
        options.include_albums
    }
}

struct CachedToken {
    token: String,
    at: Instant,
}

pub struct RedGifsExtractor {
    token_cache: Mutex<Option<CachedToken>>,
}

impl Default for RedGifsExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl RedGifsExtractor {
    pub fn new() -> Self {
        Self {
            token_cache: Mutex::new(None),
        }
    }

    async fn auth(&self, session: &HttpSession, force: bool) -> AppResult<String> {
        let mut guard = self.token_cache.lock().await;
        if !force {
            if let Some(ref cached) = *guard {
                if cached.at.elapsed() < Duration::from_secs(3000) {
                    return Ok(cached.token.clone());
                }
            }
        }
        let data = session
            .get_json(&format!("{API}/v2/auth/temporary"))
            .await?;
        let token = data
            .get("token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::UnsupportedUrl("RedGifs : jeton anonyme indisponible".to_string())
            })?
            .to_string();
        *guard = Some(CachedToken {
            token: token.clone(),
            at: Instant::now(),
        });
        Ok(token)
    }

    async fn api_get(&self, session: &HttpSession, path: &str) -> AppResult<Value> {
        let token = self.auth(session, false).await?;
        match session
            .get_api(&format!("{API}{path}"), Some(&token), &[])
            .await
        {
            Ok(v) => Ok(v),
            Err(err) if err.status_code() == Some(401) => {
                let fresh = self.auth(session, true).await?;
                session
                    .get_api(&format!("{API}{path}"), Some(&fresh), &[])
                    .await
            }
            Err(err) => Err(err),
        }
    }

    fn build_item(&self, gif: &Value, page_url: &str, user: &str) -> MediaItem {
        let gid = gif.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let urls = gif.get("urls");
        let hd = urls.and_then(|u| u.get("hd")).and_then(|v| v.as_str());
        let silent = urls.and_then(|u| u.get("silent")).and_then(|v| v.as_str());
        let poster = urls.and_then(|u| u.get("poster")).and_then(|v| v.as_str());
        let thumb = urls
            .and_then(|u| u.get("thumbnail"))
            .and_then(|v| v.as_str());

        let ctype = gif
            .get("contentType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut is_image = ctype.contains("image")
            || hd.is_some_and(|u| !u.to_ascii_lowercase().ends_with(".mp4"));

        let (best, ext) = if is_image {
            let u = hd.or(poster).or(thumb).unwrap_or("");
            let ext = ext_from_image_url(u);
            (u.to_string(), ext)
        } else if let Some(u) = hd.or(silent) {
            (u.to_string(), ".mp4")
        } else {
            is_image = true;
            let u = thumb.or(poster).unwrap_or("");
            (u.to_string(), ext_from_image_url(u))
        };

        let mut stem = best
            .rsplit('/')
            .next()
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap_or("")
            .to_string();
        for suf in ["-silent", "-mobile", "-large", "-medium", "-small"] {
            stem = stem.replace(suf, "");
        }
        if stem.ends_with(ext) {
            stem.truncate(stem.len() - ext.len());
        }
        let clean_stem = {
            let s = slugify(&stem, 80);
            if s == "sans-titre" {
                slugify(gid, 80)
            } else {
                s
            }
        };
        let desc = gif
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let title = if desc.is_empty() {
            clean_stem.clone()
        } else {
            desc.to_string()
        };

        let mut item = MediaItem::new(
            self.site_id(),
            format!("redgifs:{gid}"),
            if is_image {
                MediaType::Image
            } else {
                MediaType::Video
            },
            page_url,
        );
        item.url = Some(best);
        item.referer = "https://www.redgifs.com/".to_string();
        item.title = title.chars().take(120).collect();
        item.filename = model_filename(user, &title, gid, &format!("{clean_stem}{ext}"));
        item.subdir = format!("redgifs/{}", slugify(user, 80));
        let quality = if is_image {
            "originale"
        } else if hd.is_some() {
            "hd"
        } else {
            "silent"
        };
        let fallback = if !is_image && hd.is_some() {
            silent.unwrap_or("")
        } else {
            ""
        };
        item.metadata.insert("quality".to_string(), json!(quality));
        item.metadata
            .insert("fallback_url".to_string(), json!(fallback));
        item.metadata
            .insert("content_type".to_string(), json!(ctype));
        item
    }
}

fn ext_from_image_url(url: &str) -> &'static str {
    let base = url.split('?').next().unwrap_or(url);
    match base
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpeg") => ".jpeg",
        Some("png") => ".png",
        Some("webp") => ".webp",
        Some("gif") => ".gif",
        _ => ".jpg",
    }
}

#[async_trait]
impl SiteExtractor for RedGifsExtractor {
    fn site_id(&self) -> &'static str {
        "redgifs"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["redgifs.com", "www.redgifs.com"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        if let Some(mw) = re_watch().captures(url) {
            let id = mw[1].to_ascii_lowercase();
            let raw = self.api_get(session, &format!("/v2/gifs/{id}")).await?;
            let mut items = Vec::new();
            if let Some(gif) = unwrap_gif(&raw) {
                if gif.get("id").is_some() || gif.get("urls").is_some() {
                    let creator = gif
                        .get("userName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("redgifs");
                    let it = self.build_item(gif, url, creator);
                    if keep_item(&it, options) {
                        items.push(it);
                    }
                }
            }
            options.emit(items.clone());
            let n = items.len();
            return Ok(ExtractionResult {
                items,
                pages_scanned: 1,
                note: format!("1 média RedGifs ({n})"),
                total_bytes: 0,
            });
        }

        let mu = re_user().captures(url).ok_or_else(|| {
            AppError::UnsupportedUrl(format!(
                "URL RedGifs non prise en charge : {url}\nFormats : redgifs.com/users/<nom> ou /watch/<id>"
            ))
        })?;
        let user = mu[1].to_string();

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut page = 1usize;
        let mut total: Option<u64> = None;
        let mut interrupted = String::new();
        let cap = options.max_pages.unwrap_or(MAX_PAGES).min(MAX_PAGES);

        while page <= cap {
            let path = format!(
                "/v2/users/{}/search?count={PAGE_SIZE}&page={page}",
                user.to_ascii_lowercase()
            );
            let data = match self.api_get(session, &path).await {
                Ok(d) => d,
                Err(err) => {
                    if page == 1 {
                        return Err(err);
                    }
                    interrupted = format!("(interrompu page {page} : {err})");
                    break;
                }
            };
            if total.is_none() {
                total = data.get("total").and_then(|v| v.as_u64());
            }
            let pages = data.get("pages").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let gifs = data
                .get("gifs")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if gifs.is_empty() {
                break;
            }

            let mut page_batch = Vec::new();
            for g in &gifs {
                let gid = g.get("id").and_then(|v| v.as_str()).unwrap_or("");
                if gid.is_empty() || !seen.insert(gid.to_string()) {
                    continue;
                }
                let it = self.build_item(g, url, &user);
                if keep_item(&it, options) {
                    items.push(it.clone());
                    page_batch.push(it);
                }
            }
            options.emit(page_batch);
            if page >= pages {
                break;
            }
            page += 1;
        }

        let tot_part = total
            .map(|t| format!(" / {t} annoncés"))
            .unwrap_or_default();
        let mut note = format!(
            "{user} — {} média(s) sur {page} page(s){tot_part}. Qualité HD choisie.",
            items.len()
        );
        if !interrupted.is_empty() {
            note.push(' ');
            note.push_str(&interrupted);
        }
        Ok(ExtractionResult {
            items,
            pages_scanned: page,
            note,
            total_bytes: 0,
        })
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        let expired = item
            .metadata
            .remove("last_refresh_error")
            .and_then(|v| v.as_str().map(|s| s == "403"))
            .unwrap_or(false);

        if !expired {
            if let Some(ref u) = item.url {
                if session.probe_range(u, &item.referer).await.is_ok() {
                    return Ok(u.clone());
                }
            }
        }

        if let Some(alt) = item
            .meta_str("fallback_url")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
        {
            if item.url.as_deref() != Some(alt.as_str()) {
                item.metadata.insert("fallback_url".to_string(), json!(""));
                item.metadata.insert("quality".to_string(), json!("silent"));
                item.url = Some(alt.clone());
                return Ok(alt);
            }
        }

        let gid = item.media_id.split(':').nth(1).unwrap_or("");
        let raw = self.api_get(session, &format!("/v2/gifs/{gid}")).await?;
        let gif = unwrap_gif(&raw)
            .ok_or_else(|| AppError::UnsupportedUrl(format!("RedGifs : fiche vide pour {gid}")))?;
        let urls = gif.get("urls");
        let fresh = urls
            .and_then(|u| u.get("hd").or_else(|| u.get("silent")))
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::UnsupportedUrl(format!("RedGifs : plus d'URL pour {gid}")))?
            .to_string();
        item.url = Some(fresh.clone());
        Ok(fresh)
    }
}
