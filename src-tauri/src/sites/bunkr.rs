use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use async_trait::async_trait;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use rand::seq::SliceRandom;
use regex::Regex;
use serde_json::{json, Value};
use url::Url;

use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::models::{media_type_from_ext, ExtractionResult, MediaItem, MediaType};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{between, html_unescape, model_filename, sanitize_filename};

const DEFAULT_ROOT: &str = "https://bunkr.cr";
const ROOT_API: &str = "https://dl.bunkr.cr";
const ROOT_SIGN: &str = "https://glb-apisign.cdn.cr";
const DEFAULT_REFERER: &str = "https://dl.bunkr.cr/";
const BATCH: usize = 24;

const INITIAL_DOMAINS: &[&str] = &[
    "bunkr.ac",
    "bunkr.by",
    "bunkr.ci",
    "bunkr.cr",
    "bunkr.cx",
    "bunkr.fi",
    "bunkr.lv",
    "bunkr.ph",
    "bunkr.pk",
    "bunkr.ps",
    "bunkr.si",
    "bunkr.sk",
    "bunkr.sx",
    "bunkr.ws",
    "bunkr.black",
    "bunkr.red",
    "bunkr.media",
    "bunkr.site",
];

const LEGACY_DOMAINS: &[&str] = &[
    "bunkr.ax",
    "bunkr.cat",
    "bunkr.ru",
    "bunkrr.ru",
    "bunkr.su",
    "bunkrr.su",
    "bunkr.la",
    "bunkr.is",
    "bunkr.to",
];

fn re_album_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)/a/([^/?#]+)").unwrap())
}

fn re_media_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(/[fvid]/[^/?#]+)").unwrap())
}

fn re_cdn_direct() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^https?://cdn\d*\.bunkr\.ru(/.+)").unwrap())
}

fn strip_bunkr_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("bunkr:") {
        &trimmed[6..]
    } else if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("lolisafe:") {
        &trimmed[9..]
    } else {
        trimmed
    }
}

fn split_origin_path(url: &str) -> Option<(String, String)> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    let origin = format!("{}://{host}", parsed.scheme());
    let mut path = parsed.path().to_string();
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }
    Some((origin, path))
}

fn parse_js_string(raw: &str) -> Option<String> {
    let fixed = raw.trim().replace("\\'", "'");
    if let Ok(Value::String(s)) = serde_json::from_str::<Value>(&fixed) {
        return Some(s);
    }
    let unquoted = fixed.trim_matches(|c| c == '"' || c == '\'');
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_string())
    }
}

struct RawAlbumItem {
    id_url: String,
    name: String,
    slug: String,
    name_key: String,
    size: Option<u64>,
    date: String,
}

fn parse_raw_album_item(block: &str) -> Option<RawAlbumItem> {
    let id_url = between(block, " id: ", ",").trim().to_string();
    if id_url.is_empty() {
        return None;
    }
    let name = parse_js_string(between(block, "original:", ",\n"))
        .or_else(|| parse_js_string(between(block, "original:", ",")))
        .unwrap_or_default();
    let slug = parse_js_string(between(block, "slug: ", ",\n"))
        .or_else(|| parse_js_string(between(block, "slug: ", ",")))
        .unwrap_or_default();
    let name_key = between(block, "name: \"", ".").trim().to_string();
    let size_raw = between(block, "size:  ", " ,\n");
    let size_fallback = if size_raw.is_empty() {
        between(block, "size:", ",")
    } else {
        size_raw
    };
    let size = size_fallback.trim().parse::<u64>().ok();
    let date = between(block, "timestamp: \"", "\"").trim().to_string();
    Some(RawAlbumItem {
        id_url,
        name,
        slug,
        name_key,
        size,
        date,
    })
}

pub struct BunkrExtractor {
    domains: Mutex<Vec<String>>,
    cf_domains: Mutex<HashSet<String>>,
}

impl Default for BunkrExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl BunkrExtractor {
    pub fn new() -> Self {
        Self {
            domains: Mutex::new(INITIAL_DOMAINS.iter().map(|s| s.to_string()).collect()),
            cf_domains: Mutex::new(HashSet::new()),
        }
    }

    fn resolve_root(&self, raw_url: &str) -> String {
        let clean = strip_bunkr_prefix(raw_url);
        let parsed = Url::parse(clean).or_else(|_| Url::parse(&format!("https://{clean}")));
        if let Ok(u) = parsed {
            if let Some(host) = u.host_str() {
                let h = host.to_ascii_lowercase();
                let stripped = h.strip_prefix("app.").unwrap_or(&h);
                if LEGACY_DOMAINS.contains(&stripped) {
                    return DEFAULT_ROOT.to_string();
                }
                return format!("https://{stripped}");
            }
        }
        DEFAULT_ROOT.to_string()
    }

    fn pick_fallback_domain(&self, failed_origin: &str) -> AppResult<String> {
        {
            let mut cf = self
                .cf_domains
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            cf.insert(failed_origin.to_string());
        }
        let failed_host = failed_origin.rsplit('/').next().unwrap_or("");
        let mut doms = self.domains.lock().unwrap_or_else(|e| e.into_inner());
        doms.retain(|d| d != failed_host);
        if doms.is_empty() {
            // Reset pool once exhausted so transient 403s do not permanently brick Bunkr until restart.
            *doms = INITIAL_DOMAINS
                .iter()
                .filter(|&&d| d != failed_host)
                .map(|s| s.to_string())
                .collect();
            self.cf_domains
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            return Err(AppError::UnsupportedUrl(
                "Tous les domaines Bunkr exigent un challenge Cloudflare".to_string(),
            ));
        }
        let mut rng = rand::thread_rng();
        let chosen = doms
            .choose(&mut rng)
            .cloned()
            .unwrap_or_else(|| "bunkr.cr".to_string());
        Ok(format!("https://{chosen}"))
    }

    async fn cf_get_text(
        &self,
        session: &HttpSession,
        mut root: String,
        path: &str,
    ) -> AppResult<(String, String)> {
        let mut current_url = format!("{root}{path}");
        for _ in 0..24 {
            let (status, location, text) = session.get_raw_no_redirect(&current_url).await?;
            if status < 300 {
                return Ok((root, text));
            }
            if (300..400).contains(&status) {
                if let Some(loc) = location {
                    if loc.starts_with('/') {
                        current_url = format!("{root}{loc}");
                        continue;
                    }
                    if let Some((new_root, new_path)) = split_origin_path(&loc) {
                        let is_cf = self
                            .cf_domains
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .contains(&new_root);
                        if !is_cf {
                            root = new_root;
                            current_url = loc;
                            continue;
                        }
                        let next_root = self.pick_fallback_domain(&new_root)?;
                        root = next_root.clone();
                        current_url = format!("{next_root}{new_path}");
                        continue;
                    }
                }
            }
            if status == 403 {
                if let Some((failed_root, cur_path)) = split_origin_path(&current_url) {
                    let next_root = self.pick_fallback_domain(&failed_root)?;
                    root = next_root.clone();
                    current_url = format!("{next_root}{cur_path}");
                    continue;
                }
            }
            return Err(AppError::page_fetch(
                format!("HTTP {status} pour {current_url}"),
                Some(status),
            ));
        }
        Err(AppError::page_fetch(
            format!("trop de redirections Bunkr pour {path}"),
            None,
        ))
    }

    async fn sign_file(&self, session: &HttpSession, data_id: &str) -> AppResult<String> {
        let api_url = format!("{ROOT_API}/api/_001_v2");
        let file = session
            .post_json(
                &api_url,
                &json!({ "id": data_id }),
                &[("Referer", DEFAULT_REFERER), ("Origin", ROOT_API)],
            )
            .await?;

        let path = file
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::UnsupportedUrl(format!("Bunkr : réponse API sans path pour {data_id}"))
            })?;
        let mediafiles = file
            .get("mediafiles")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::UnsupportedUrl(format!(
                    "Bunkr : réponse API sans mediafiles pour {data_id}"
                ))
            })?;

        let encoded_path = utf8_percent_encode(path, NON_ALPHANUMERIC).to_string();
        let sign_url = format!("{ROOT_SIGN}/sign?path={encoded_path}");
        let mut sign = session
            .get_json_with_headers(
                &sign_url,
                &[("Referer", DEFAULT_REFERER), ("Origin", ROOT_API)],
            )
            .await?;

        if let (Some(obj), Some(orig)) = (
            sign.as_object_mut(),
            file.get("original").and_then(|v| v.as_str()),
        ) {
            obj.insert("n".to_string(), json!(orig));
        }

        let mut query_parts = Vec::new();
        if let Some(obj) = sign.as_object() {
            for (k, v) in obj {
                let val_str = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                let ek = utf8_percent_encode(k, NON_ALPHANUMERIC).to_string();
                let ev = utf8_percent_encode(&val_str, NON_ALPHANUMERIC).to_string();
                query_parts.push(format!("{ek}={ev}"));
            }
        }
        let query = query_parts.join("&");
        Ok(format!("{mediafiles}{path}?{query}"))
    }

    fn item_from_album_meta(
        &self,
        meta: &RawAlbumItem,
        album_id: &str,
        album_name: &str,
        page_url: &str,
    ) -> MediaItem {
        let original = &meta.name;
        let (stem, ext_name) = match original.rfind('.') {
            Some(dot) if dot > 0 => (&original[..dot], original[dot + 1..].to_ascii_lowercase()),
            _ => (original.as_str(), String::new()),
        };

        let fid = match meta.name_key.rfind('-') {
            Some(pos) => {
                let tail = &meta.name_key[pos + 1..];
                if tail.len() == 12 {
                    ""
                } else {
                    tail
                }
            }
            None => "",
        };

        let mut raw_filename = if !fid.is_empty() {
            format!("{stem}-{fid}")
        } else {
            stem.to_string()
        };
        if !ext_name.is_empty() {
            raw_filename.push('.');
            raw_filename.push_str(&ext_name);
        }

        let file_part = if !fid.is_empty() {
            fid
        } else if !meta.id_url.is_empty() {
            meta.id_url.as_str()
        } else if !meta.slug.is_empty() {
            meta.slug.as_str()
        } else {
            stem
        };

        let media_type = media_type_from_ext(&ext_name);
        let safe_raw = sanitize_filename(
            if raw_filename.is_empty() {
                "sans_nom"
            } else {
                &raw_filename
            },
            120,
        );
        let title_short: String = if stem.is_empty() {
            safe_raw.chars().take(120).collect()
        } else {
            stem.chars().take(120).collect()
        };
        let album_label = if album_name.is_empty() {
            album_id
        } else {
            album_name
        };
        let final_name = sanitize_filename(
            &model_filename(album_label, &title_short, file_part, &safe_raw),
            160,
        );

        let mut item = MediaItem::new(
            self.site_id(),
            format!("album:{album_id}:{file_part}"),
            media_type,
            page_url,
        );
        item.url = None;
        item.referer = DEFAULT_REFERER.to_string();
        item.title = title_short;
        item.filename = final_name;
        item.subdir = "bunkr".to_string();
        item.total_bytes = meta.size;
        item.metadata
            .insert("quality".to_string(), json!("originale"));
        item.metadata
            .insert("album_id".to_string(), json!(album_id));
        item.metadata
            .insert("album_name".to_string(), json!(album_name));
        item.metadata
            .insert("id_url".to_string(), json!(meta.id_url));
        item.metadata.insert("slug".to_string(), json!(meta.slug));
        item.metadata
            .insert("uuid".to_string(), json!(meta.name_key));
        if let Some(sz) = meta.size {
            item.metadata.insert("size".to_string(), json!(sz));
        }
        item.metadata.insert("date".to_string(), json!(meta.date));
        item
    }

    async fn extract_lolisafe_album(
        &self,
        root: &str,
        album_id: &str,
        page_url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let data = session
            .get_json(&format!("{root}/api/album/get/{album_id}"))
            .await?;
        let album_name = html_unescape(
            data.get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(album_id),
        );
        let files = data
            .get("files")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut items = Vec::new();
        let mut batch = Vec::new();
        for f in &files {
            let Some(file_url) = f.get("file").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = f
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| file_url.rsplit('/').next().unwrap_or("sans_nom"));
            let path_part = file_url.split('?').next().unwrap_or(file_url);
            let url_file = path_part.rsplit('/').next().unwrap_or("");
            let ext = url_file
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            let media_type = media_type_from_ext(&ext);
            if (media_type == MediaType::Video && !options.include_videos)
                || (media_type != MediaType::Video && !options.include_albums)
            {
                continue;
            }
            let fid = f
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| path_part.rsplit('/').next().unwrap_or(name));
            let safe = sanitize_filename(name, 120);
            let final_name = model_filename(&album_name, name, fid, &safe);
            let mut item = MediaItem::new(
                self.site_id(),
                format!("album:{album_id}:{fid}"),
                media_type,
                page_url,
            );
            item.url = Some(file_url.to_string());
            item.referer = format!("{root}/");
            item.title = name.chars().take(120).collect();
            item.filename = final_name;
            item.subdir = "bunkr".to_string();
            item.metadata
                .insert("quality".to_string(), json!("originale"));
            item.metadata
                .insert("album_id".to_string(), json!(album_id));
            item.metadata
                .insert("album_name".to_string(), json!(album_name));
            batch.push(item.clone());
            items.push(item);
            if batch.len() >= BATCH {
                options.emit(std::mem::take(&mut batch));
            }
        }
        options.emit(batch);
        let note = format!(
            "{album_name} — {} fichier(s). Qualité originale.",
            items.len()
        );
        Ok(ExtractionResult {
            items,
            pages_scanned: 1,
            note,
            total_bytes: 0,
        })
    }

    async fn extract_album(
        &self,
        root: String,
        album_id: &str,
        page_url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let path = format!("/a/{album_id}?advanced=1");
        let (active_root, page) = match self.cf_get_text(session, root.clone(), &path).await {
            Ok(res) => res,
            Err(err) => {
                if let Ok(ls) = self
                    .extract_lolisafe_album(&root, album_id, page_url, session, options)
                    .await
                {
                    return Ok(ls);
                }
                return Err(err);
            }
        };

        let raw_block = between(&page, "window.albumFiles = [", "</script>");
        if raw_block.is_empty() {
            return self
                .extract_lolisafe_album(&active_root, album_id, page_url, session, options)
                .await;
        }

        let title = html_unescape(&html_unescape(between(
            &page,
            r#"property="og:title" content=""#,
            "\"",
        )));
        let raw_items: Vec<&str> = raw_block.split("\n},\n").collect();
        let announced = raw_items.len();

        let mut items = Vec::new();
        let mut batch = Vec::new();
        let mut total_bytes = 0u64;

        for raw in raw_items {
            let Some(meta) = parse_raw_album_item(raw) else {
                continue;
            };
            let item = self.item_from_album_meta(&meta, album_id, &title, page_url);
            if (item.media_type == MediaType::Video && !options.include_videos)
                || (item.media_type != MediaType::Video && !options.include_albums)
            {
                continue;
            }
            total_bytes += item.total_bytes.unwrap_or(0);
            batch.push(item.clone());
            items.push(item);
            if batch.len() >= BATCH {
                options.emit(std::mem::take(&mut batch));
            }
        }
        options.emit(batch);

        let name = if title.is_empty() {
            album_id
        } else {
            title.as_str()
        };
        let note = format!(
            "{name} — {} fichier(s) ({announced} annoncés). Qualité originale.",
            items.len()
        );
        Ok(ExtractionResult {
            items,
            pages_scanned: 1,
            note,
            total_bytes,
        })
    }

    async fn extract_single_file(
        &self,
        root: String,
        media_path: &str,
        page_url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let (active_root, page) = self.cf_get_text(session, root, media_path).await?;
        let data_id = between(&page, r#"data-file-id=""#, "\"").trim().to_string();
        if data_id.is_empty() {
            return Err(AppError::UnsupportedUrl(format!(
                "Bunkr : data-file-id introuvable dans {page_url}"
            )));
        }

        let signed_url = self.sign_file(session, &data_id).await?;
        let h1_chunk = between(&page, "<h1", "<");
        let raw_h1 = h1_chunk.rsplit('>').next().unwrap_or("").trim();
        let name_unescaped = html_unescape(raw_h1);
        let name = percent_decode_str(&name_unescaped)
            .decode_utf8_lossy()
            .into_owned();
        let slug = media_path.rsplit('/').next().unwrap_or(&data_id);

        let album_id = between(&page, r#" href="../a/"#, "\"").trim().to_string();
        let album_name = if !album_id.is_empty() {
            if let Ok((_, apage)) = self
                .cf_get_text(session, active_root, &format!("/a/{album_id}"))
                .await
            {
                html_unescape(&html_unescape(between(
                    &apage,
                    r#"property="og:title" content=""#,
                    "\"",
                )))
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let path_no_q = signed_url.split('?').next().unwrap_or(&signed_url);
        let url_file = path_no_q.rsplit('/').next().unwrap_or("");
        let ext = url_file
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let media_type = media_type_from_ext(&ext);
        let keep = (media_type != MediaType::Video || options.include_videos)
            && (media_type == MediaType::Video || options.include_albums);

        let stem = if !name.is_empty() {
            name.as_str()
        } else {
            slug
        };
        let raw_fn = if !ext.is_empty() && !stem.to_ascii_lowercase().ends_with(&format!(".{ext}"))
        {
            format!("{stem}.{ext}")
        } else {
            stem.to_string()
        };
        let safe_raw = sanitize_filename(&raw_fn, 120);
        let album_label = if !album_name.is_empty() {
            album_name.as_str()
        } else if !album_id.is_empty() {
            album_id.as_str()
        } else {
            "bunkr"
        };
        let final_name = model_filename(album_label, stem, &data_id, &safe_raw);

        let mut item = MediaItem::new(
            self.site_id(),
            format!(
                "album:{}:{data_id}",
                if album_id.is_empty() { "?" } else { &album_id }
            ),
            media_type,
            page_url,
        );
        item.url = Some(signed_url);
        item.referer = DEFAULT_REFERER.to_string();
        item.title = stem.chars().take(120).collect();
        item.filename = final_name;
        item.subdir = "bunkr".to_string();
        item.metadata
            .insert("quality".to_string(), json!("originale"));
        item.metadata.insert("id_url".to_string(), json!(data_id));
        item.metadata.insert("slug".to_string(), json!(slug));
        item.metadata
            .insert("album_id".to_string(), json!(album_id));
        item.metadata
            .insert("album_name".to_string(), json!(album_name));

        let items = if keep { vec![item] } else { Vec::new() };
        options.emit(items.clone());
        let note = format!(
            "{album_label} — {} fichier(s). Qualité originale.",
            items.len()
        );
        Ok(ExtractionResult {
            items,
            pages_scanned: 1,
            note,
            total_bytes: 0,
        })
    }
}

#[async_trait]
impl SiteExtractor for BunkrExtractor {
    fn site_id(&self) -> &'static str {
        "bunkr"
    }

    fn can_handle(&self, url: &str) -> bool {
        let t = url.trim();
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("bunkr:") || lower.starts_with("lolisafe:") {
            return true;
        }
        Url::parse(t)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
            .is_some_and(|h| {
                let host = h.strip_prefix("www.").unwrap_or(&h);
                let host = host.strip_prefix("app.").unwrap_or(host);
                host == "xbunkr.com"
                    || host.ends_with(".xbunkr.com")
                    || INITIAL_DOMAINS
                        .iter()
                        .chain(LEGACY_DOMAINS.iter())
                        .any(|&d| host == d || host.ends_with(&format!(".{d}")))
            })
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let clean = strip_bunkr_prefix(url);
        if let Some(cdn) = re_cdn_direct().captures(clean) {
            let media_path = format!("/f{}", &cdn[1]);
            return self
                .extract_single_file(
                    DEFAULT_ROOT.to_string(),
                    &media_path,
                    clean,
                    session,
                    options,
                )
                .await;
        }

        let root = self.resolve_root(url);
        if let Some(ma) = re_album_path().captures(clean) {
            return self
                .extract_album(root, &ma[1], clean, session, options)
                .await;
        }
        if let Some(mf) = re_media_path().captures(clean) {
            return self
                .extract_single_file(root, &mf[1], clean, session, options)
                .await;
        }

        Err(AppError::UnsupportedUrl(format!(
            "URL Bunkr non prise en charge : {url}\nFormats : bunkr.<tld>/a/<id> (album), /f/<id> (fichier), ou préfixe bunkr:<url>"
        )))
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

        if let Some(data_id) = item
            .meta_str("id_url")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
        {
            let fresh = self.sign_file(session, &data_id).await?;
            item.url = Some(fresh.clone());
            return Ok(fresh);
        }

        Err(AppError::UnsupportedUrl(format!(
            "Bunkr : impossible de re-signer {}",
            item.media_id
        )))
    }
}
