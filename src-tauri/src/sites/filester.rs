use std::collections::HashSet;
use std::sync::OnceLock;

use async_trait::async_trait;
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::{json, Map, Value};
use url::Url;

use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::models::{
    file_extension_lower, media_type_from_ext, ExtractionResult, MediaItem, MediaType,
};
use crate::sites::{ExtractOptions, SiteExtractor};
use crate::utils::{between, html_unescape, model_filename, sanitize_filename};

const HOSTS: &[&str] = &["filester.me", "filester.si", "filester.sh", "filester.gg"];

fn re_file() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)filester\.(?:me|si|sh|gg)/d/([^/?#]+)").unwrap())
}

fn re_folder() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)filester\.(?:me|si|sh|gg)/f/([^/?#]+)").unwrap())
}

fn re_size() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*([\d.,]+)\s*([A-Za-z]+)").unwrap())
}

fn re_file_item_block() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?s)class="file-item"(.*?)</button>"#).unwrap())
}

fn re_href_d() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"href=['"]/d/([^'"]+)"#).unwrap())
}

fn re_data_name() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"data-name="([^"]*)""#).unwrap())
}

fn re_data_size() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"data-size="([^"]*)""#).unwrap())
}

fn re_data_date() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"data-date="([^"]*)""#).unwrap())
}

fn re_thumb_uuid() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"src="/t/([^"]+)""#).unwrap())
}

fn root_from(url: &str) -> String {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_else(|| "filester.me".to_string());
    format!("https://{host}")
}

fn meta_name(page: &str) -> String {
    let raw = between(page, r#"property="og:title" content=""#, "\"");
    let unescaped = html_unescape(raw);
    percent_decode_str(&unescaped)
        .decode_utf8_lossy()
        .trim()
        .to_string()
}

fn field_value(page: &str, label: &str) -> String {
    let pat = format!(
        r"(?is)>{}</span>\s*<span[^>]*>(.*?)</span>",
        regex::escape(label)
    );
    Regex::new(&pat)
        .ok()
        .and_then(|re| re.captures(page))
        .map(|c| html_unescape(&c[1]).trim().to_string())
        .unwrap_or_default()
}

fn parse_size(value: &str) -> Option<u64> {
    let cap = re_size().captures(value)?;
    let num_raw = &cap[1];
    let unit = cap[2].to_ascii_uppercase();
    let factor: f64 = match unit.as_str() {
        "B" => 1.0,
        "KB" | "KIB" => 1024.0,
        "MB" | "MIB" => 1024.0 * 1024.0,
        "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "PB" | "PIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let num_clean = if num_raw.contains('.') {
        num_raw.replace(',', "")
    } else {
        num_raw.replace(',', ".")
    };
    let n: f64 = num_clean.parse().ok()?;
    Some((n * factor) as u64)
}

fn capture_attr(block: &str, re: &Regex) -> String {
    re.captures(block)
        .map(|c| html_unescape(&c[1]).trim().to_string())
        .unwrap_or_default()
}

pub struct FilesterExtractor;

impl FilesterExtractor {
    async fn download_url(
        &self,
        session: &HttpSession,
        root: &str,
        slug: &str,
    ) -> AppResult<String> {
        let data = session
            .post_json(
                &format!("{root}/v2/api/public/download"),
                &json!({ "file_slug": slug }),
                &[],
            )
            .await
            .map_err(|e| {
                AppError::UnsupportedUrl(format!("Filester : API indisponible pour {slug} ({e})"))
            })?;

        let ok = data
            .get("success")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !ok {
            let msg = data
                .get("message")
                .or_else(|| data.get("error"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            return Err(AppError::UnsupportedUrl(format!(
                "Filester : réponse API invalide pour {slug} ({msg})"
            )));
        }

        let server = data
            .get("server")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim_end_matches('/');
        let file = data.get("file").and_then(|v| v.as_str()).unwrap_or("");
        let token = data.get("token").and_then(|v| v.as_str()).unwrap_or("");
        if server.is_empty() || file.is_empty() || token.is_empty() {
            return Err(AppError::UnsupportedUrl(format!(
                "Filester : URL directe incomplète pour {slug}"
            )));
        }
        Ok(format!("{server}/v2/{file}?token={token}&download=true"))
    }

    fn make_item(
        &self,
        slug: &str,
        root: &str,
        name: &str,
        direct: Option<String>,
        page_url: &str,
        fields: Map<String, Value>,
    ) -> MediaItem {
        let folder_name = fields
            .get("folder_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(slug);
        let fallback_name = if name.is_empty() { slug } else { name };
        let filename = model_filename(
            folder_name,
            name,
            slug,
            &sanitize_filename(fallback_name, 120),
        );
        let ext = file_extension_lower(&filename);
        let media_type = media_type_from_ext(&ext);

        let mut metadata = Map::new();
        metadata.insert("quality".to_string(), json!("originale"));
        metadata.insert("file_slug".to_string(), json!(slug));
        metadata.insert("root".to_string(), json!(root));
        for (k, v) in fields {
            if !v.is_null() && v.as_str() != Some("") {
                metadata.insert(k, v);
            }
        }

        let total_bytes = metadata
            .get("declared_bytes")
            .or_else(|| metadata.get("size_bytes"))
            .and_then(|v| v.as_u64());

        let mut item = MediaItem::new(self.site_id(), format!("file:{slug}"), media_type, page_url);
        item.url = direct;
        item.referer = format!("{root}/");
        item.title = fallback_name.chars().take(120).collect();
        item.filename = filename;
        item.subdir = "filester".to_string();
        item.total_bytes = total_bytes;
        item.metadata = metadata;
        item
    }

    async fn extract_folder(
        &self,
        slug: &str,
        session: &HttpSession,
        options: &ExtractOptions,
        root: &str,
    ) -> AppResult<ExtractionResult> {
        let mut items = Vec::new();
        let mut folder_name = slug.to_string();
        let mut pages = 0usize;
        let hard_cap = options.max_pages.unwrap_or(500);
        let mut seen_slugs = HashSet::new();
        let mut seen_names = HashSet::new();

        while pages < hard_cap {
            pages += 1;
            let src = if pages == 1 {
                format!("{root}/f/{slug}")
            } else {
                format!("{root}/f/{slug}?page={pages}")
            };
            let page = session.get_page(&src).await?;
            let head: String = page.chars().take(800).collect();
            if head.contains("<title>Password Required</title>") {
                return Err(AppError::UnsupportedUrl(format!(
                    "Filester : le dossier {slug} est protégé par un mot de passe (non pris en charge)."
                )));
            }
            if pages == 1 {
                let title = meta_name(&page);
                if !title.is_empty() {
                    folder_name = title;
                }
            }

            let blocks: Vec<&str> = re_file_item_block()
                .captures_iter(&page)
                .filter_map(|c| c.get(1).map(|m| m.as_str()))
                .collect();
            let mut new_in_page = 0usize;

            for block in &blocks {
                let file_slug = capture_attr(block, re_href_d());
                let name = capture_attr(block, re_data_name());
                if file_slug.is_empty() || name.is_empty() || !seen_slugs.insert(file_slug.clone())
                {
                    continue;
                }
                new_in_page += 1;
                let size_raw = capture_attr(block, re_data_size());
                let size = size_raw.parse::<u64>().ok();

                let mut fields = Map::new();
                fields.insert(
                    "uuid".to_string(),
                    json!(capture_attr(block, re_thumb_uuid())),
                );
                fields.insert(
                    "uploaded".to_string(),
                    json!(capture_attr(block, re_data_date())),
                );
                fields.insert("size".to_string(), json!(size_raw));
                if let Some(sz) = size {
                    fields.insert("size_bytes".to_string(), json!(sz));
                    fields.insert("declared_bytes".to_string(), json!(sz));
                }
                fields.insert("folder_slug".to_string(), json!(slug));
                fields.insert("folder_name".to_string(), json!(folder_name));

                let mut item = self.make_item(
                    &file_slug,
                    root,
                    &name,
                    None,
                    &format!("{root}/d/{file_slug}"),
                    fields,
                );
                if (item.media_type == MediaType::Video && !options.include_videos)
                    || (item.media_type != MediaType::Video && !options.include_albums)
                {
                    continue;
                }
                if seen_names.contains(&item.filename.to_lowercase()) {
                    let ext = file_extension_lower(&item.filename);
                    let stem = &item.filename[..item.filename.len().saturating_sub(ext.len())];
                    if !stem.contains(&file_slug) {
                        item.filename = sanitize_filename(&format!("{stem}-{file_slug}{ext}"), 160);
                    }
                }
                seen_names.insert(item.filename.to_lowercase());
                options.emit(vec![item.clone()]);
                items.push(item);
            }

            if blocks.is_empty() || new_in_page == 0 {
                break;
            }
            if !page.contains(">→</a>") {
                break;
            }
        }

        let note = format!(
            "Dossier {folder_name} ({slug}) — {} fichier(s) sur {pages} page(s). Qualité originale.",
            items.len()
        );
        Ok(ExtractionResult {
            items,
            pages_scanned: pages,
            note,
            total_bytes: 0,
        })
    }
}

#[async_trait]
impl SiteExtractor for FilesterExtractor {
    fn site_id(&self) -> &'static str {
        "filester"
    }

    fn hosts(&self) -> &'static [&'static str] {
        HOSTS
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let root = root_from(url);
        if let Some(mf) = re_folder().captures(url) {
            return self.extract_folder(&mf[1], session, options, &root).await;
        }

        let mf = re_file().captures(url).ok_or_else(|| {
            AppError::UnsupportedUrl(format!(
                "URL Filester non prise en charge : {url}\nFormats attendus : https://filester.si/d/<id> ou https://filester.si/f/<id>"
            ))
        })?;
        let slug = mf[1].to_string();

        let page = session.get_page(&format!("{root}/d/{slug}")).await?;
        let head: String = page.chars().take(800).collect();
        if head.contains("<title>Password Required</title>") {
            return Err(AppError::UnsupportedUrl(format!(
                "Filester : le fichier {slug} est protégé par un mot de passe (non pris en charge)."
            )));
        }

        let direct = self.download_url(session, &root, &slug).await?;
        let size_str = field_value(&page, "Size");
        let mut fields = Map::new();
        fields.insert("uuid".to_string(), json!(field_value(&page, "UUID")));
        fields.insert("mime".to_string(), json!(field_value(&page, "Type")));
        fields.insert(
            "uploaded".to_string(),
            json!(field_value(&page, "Uploaded")),
        );
        fields.insert("sha256".to_string(), json!(field_value(&page, "SHA-256")));
        fields.insert("size".to_string(), json!(size_str));
        if let Some(sb) = parse_size(&size_str) {
            fields.insert("size_bytes".to_string(), json!(sb));
        }

        let name = meta_name(&page);
        let item = self.make_item(
            &slug,
            &root,
            if name.is_empty() { &slug } else { &name },
            Some(direct),
            url,
            fields,
        );

        let keep = (item.media_type != MediaType::Video || options.include_videos)
            && (item.media_type == MediaType::Video || options.include_albums);
        let sz_note = item
            .meta_str("size")
            .filter(|s| !s.is_empty())
            .unwrap_or("taille inconnue");
        let note = format!("Filester — {slug} : {} ({sz_note})", item.filename);
        let items = if keep { vec![item] } else { Vec::new() };
        options.emit(items.clone());
        Ok(ExtractionResult {
            items,
            pages_scanned: 1,
            note,
            total_bytes: 0,
        })
    }

    async fn refresh_item(&self, item: &mut MediaItem, session: &HttpSession) -> AppResult<String> {
        let slug = item
            .meta_str("file_slug")
            .map(|s| s.to_string())
            .unwrap_or_else(|| item.media_id.rsplit(':').next().unwrap_or("").to_string());
        let root = item
            .meta_str("root")
            .map(|s| s.to_string())
            .unwrap_or_else(|| root_from(&item.page_url));
        let fresh = self.download_url(session, &root, &slug).await?;
        item.url = Some(fresh.clone());
        Ok(fresh)
    }
}
