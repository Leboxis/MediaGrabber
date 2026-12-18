use std::collections::{HashSet, VecDeque};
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
use crate::utils::{model_filename, sanitize_filename, slugify};

const ROOT: &str = "https://pixeldrain.com";
const DETAIL_BATCH: usize = 100;

fn root_from_url(raw: &str) -> &'static str {
    if let Ok(parsed) = Url::parse(raw.trim()) {
        if let Some(host) = parsed.host_str() {
            let h = host.to_ascii_lowercase();
            if h == "pixeldrain.net" || h.ends_with(".pixeldrain.net") {
                return "https://pixeldrain.net";
            }
        }
    }
    ROOT
}

fn re_file() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)pixeldrain\.(?:com|net)/u/([A-Za-z0-9_-]+)").unwrap())
}

fn re_list() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)pixeldrain\.(?:com|net)/l/([A-Za-z0-9_-]+)").unwrap())
}

fn re_fs() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)pixeldrain\.(?:com|net)/d/([^?#]+)").unwrap())
}

fn normalize_fs_segments(raw_path: &str) -> Vec<String> {
    raw_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect()
}

fn fs_api_url(root: &str, segments: &[String], query: &str) -> String {
    let mut url = Url::parse(root).unwrap_or_else(|_| Url::parse(ROOT).unwrap());
    if let Ok(mut path) = url.path_segments_mut() {
        path.clear();
        path.push("api");
        path.push("filesystem");
        for seg in segments {
            path.push(seg);
        }
    }
    url.set_query(Some(query));
    url.to_string()
}

fn sha256_from_thumbnail(href: &str) -> Option<String> {
    let marker = "/file/";
    let start = href.find(marker).map(|i| i + marker.len())?;
    let rest = &href[start..];
    let hash = rest.strip_suffix("/thumbnail")?;
    if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hash.to_ascii_lowercase())
    } else {
        None
    }
}

fn ext_from_mime(mime: &str) -> String {
    match mime.trim().to_ascii_lowercase().as_str() {
        "" => String::new(),
        "image/jpeg" => "jpg".to_string(),
        "video/mp4" => "mp4".to_string(),
        other => other
            .rsplit('/')
            .next()
            .unwrap_or("")
            .split([';', '+'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string(),
    }
}

fn ensure_extension(name: &str, mime: &str) -> String {
    let name = name.trim();
    if !file_extension_lower(name).is_empty() {
        return name.to_string();
    }
    let ext = ext_from_mime(mime);
    if ext.is_empty() {
        name.to_string()
    } else {
        format!("{name}.{ext}")
    }
}

fn split_ext(raw: &str) -> (&str, String) {
    match raw.rfind('.') {
        Some(dot) if dot > 0 => (&raw[..dot], raw[dot + 1..].to_ascii_lowercase()),
        _ => (raw, String::new()),
    }
}

fn build_item(
    file: &Value,
    title: &str,
    album_id: &str,
    page_url: &str,
    root: &str,
    options: &ExtractOptions,
    seen_names: &mut HashSet<String>,
) -> Option<MediaItem> {
    let id = file.get("id")?.as_str()?.to_string();
    let mime = file.get("mime_type").and_then(|v| v.as_str()).unwrap_or("");
    let raw_name = file
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&id);
    let full_name = ensure_extension(raw_name, mime);
    let (stem, ext) = split_ext(&full_name);

    let media_type = media_type_from_ext(&ext);
    if (media_type == MediaType::Video && !options.include_videos)
        || (media_type != MediaType::Video && !options.include_albums)
    {
        return None;
    }

    let mut filename = model_filename(
        title,
        stem,
        &id,
        &sanitize_filename(&full_name, 120),
    );
    if seen_names.contains(&filename.to_lowercase()) {
        let dot_ext = file_extension_lower(&filename);
        let st = &filename[..filename.len().saturating_sub(dot_ext.len())];
        if !st.contains(&id) {
            filename = sanitize_filename(&format!("{st}-{id}{dot_ext}"), 160);
        }
    }
    seen_names.insert(filename.to_lowercase());

    let size = file.get("size").and_then(|v| v.as_u64());
    let thumb_href = file.get("thumbnail_href").or_else(|| file.get("detail_href"));
    let sha256 = thumb_href
        .and_then(|v| v.as_str())
        .and_then(sha256_from_thumbnail);

    let mut metadata = Map::new();
    metadata.insert("quality".to_string(), json!("originale"));
    metadata.insert("file_id".to_string(), json!(id));
    metadata.insert("list_id".to_string(), json!(album_id));
    metadata.insert("list_title".to_string(), json!(title));
    metadata.insert("mime".to_string(), json!(mime));
    if let Some(upload) = file.get("date_upload").and_then(|v| v.as_str()) {
        metadata.insert("uploaded".to_string(), json!(upload));
    }
    if let Some(views) = file.get("views").and_then(|v| v.as_u64()) {
        metadata.insert("views".to_string(), json!(views));
    }
    if let Some(hash) = sha256 {
        metadata.insert("sha256".to_string(), json!(hash));
    }
    if let Some(sz) = size.filter(|&s| s > 0) {
        metadata.insert("size_bytes".to_string(), json!(sz));
        metadata.insert("declared_bytes".to_string(), json!(sz));
    }

    let folder_label = if title.is_empty() { album_id } else { title };
    let mut item = MediaItem::new("pixeldrain", format!("file:{id}"), media_type, page_url);
    item.url = Some(format!("{root}/api/file/{id}?download"));
    item.referer = format!("{root}/");
    item.title = full_name.chars().take(120).collect();
    item.filename = filename;
    item.subdir = format!("pixeldrain/{}", slugify(folder_label, 80));
    item.total_bytes = size;
    item.metadata = metadata;
    Some(item)
}

/// Returns the reason when Pixeldrain reports the file as unavailable
/// (captcha, hotlink detection, IP download limit) and refuses direct downloads.
async fn blocked_reason(
    session: &HttpSession,
    root: &str,
    id: &str,
) -> AppResult<Option<String>> {
    let Ok(data) = session.get_json(&format!("{root}/api/file/{id}/info")).await else {
        return Ok(None);
    };
    let availability = data
        .get("availability")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if availability.is_empty() {
        return Ok(None);
    }
    let message = data
        .get("availability_message")
        .and_then(|v| v.as_str())
        .unwrap_or("téléchargement restreint");
    Ok(Some(format!("{availability} : {message}")))
}

fn build_list(
    data: &Value,
    list_id: &str,
    page_url: &str,
    root: &str,
    options: &ExtractOptions,
) -> ExtractionResult {
    let title = data
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let files = data
        .get("files")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let limit = options.max_pages.map(|n| n.saturating_mul(DETAIL_BATCH));

    let mut seen_names = HashSet::new();
    let items: Vec<MediaItem> = files
        .iter()
        .take(limit.unwrap_or(usize::MAX))
        .filter_map(|file| build_item(file, &title, list_id, page_url, root, options, &mut seen_names))
        .collect();

    let title_disp = if title.is_empty() {
        list_id
    } else {
        title.as_str()
    };
    let announced = data
        .get("file_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(files.len() as u64);
    let note = format!(
        "{title_disp} — {} fichier(s) ({announced} dans la liste). Qualité originale.",
        items.len()
    );
    ExtractionResult {
        items,
        pages_scanned: 1,
        note,
        total_bytes: 0,
    }
}

fn build_fs_item(
    node: &Value,
    fs_segments: &[String],
    root_label: &str,
    sub_rel: &str,
    page_url: &str,
    root: &str,
    options: &ExtractOptions,
    seen_names: &mut HashSet<String>,
) -> Option<MediaItem> {
    if node.get("type").and_then(|v| v.as_str()) != Some("file") {
        return None;
    }
    let fs_path = fs_segments.join("/");
    let id = node
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&fs_path);
    let raw_name = node
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| fs_segments.last().map(|s| s.as_str()))
        .unwrap_or(id);
    let mime = node
        .get("file_type")
        .or_else(|| node.get("mime_type"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let full_name = ensure_extension(raw_name, mime);
    let (stem, ext) = split_ext(&full_name);

    let media_type = media_type_from_ext(&ext);
    if (media_type == MediaType::Video && !options.include_videos)
        || (media_type != MediaType::Video && !options.include_albums)
    {
        return None;
    }

    let mut filename = model_filename(
        root_label,
        stem,
        id,
        &sanitize_filename(&full_name, 120),
    );
    if seen_names.contains(&filename.to_lowercase()) {
        let dot_ext = file_extension_lower(&filename);
        let st = &filename[..filename.len().saturating_sub(dot_ext.len())];
        if !st.contains(id) {
            filename = sanitize_filename(&format!("{st}-{id}{dot_ext}"), 160);
        }
    }
    seen_names.insert(filename.to_lowercase());

    let size = node
        .get("file_size")
        .or_else(|| node.get("size"))
        .and_then(|v| v.as_u64());
    let sha256 = node
        .get("sha256_sum")
        .and_then(|v| v.as_str())
        .filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|h| h.to_ascii_lowercase());

    let mut metadata = Map::new();
    metadata.insert("quality".to_string(), json!("originale"));
    metadata.insert("file_id".to_string(), json!(id));
    metadata.insert("fs_path".to_string(), json!(fs_path));
    metadata.insert("mime".to_string(), json!(mime));
    if let Some(created) = node.get("created").and_then(|v| v.as_str()) {
        metadata.insert("uploaded".to_string(), json!(created));
    }
    if let Some(hash) = sha256 {
        metadata.insert("sha256".to_string(), json!(hash));
    }
    if let Some(sz) = size.filter(|&s| s > 0) {
        metadata.insert("size_bytes".to_string(), json!(sz));
        metadata.insert("declared_bytes".to_string(), json!(sz));
    }

    let base_slug = slugify(root_label, 80);
    let subdir = if sub_rel.is_empty() {
        format!("pixeldrain/{base_slug}")
    } else {
        let sub_slug: Vec<String> = sub_rel
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| slugify(s, 60))
            .collect();
        format!("pixeldrain/{base_slug}/{}", sub_slug.join("/"))
    };

    let mut item = MediaItem::new("pixeldrain", format!("fs:{id}"), media_type, page_url);
    item.url = Some(fs_api_url(root, fs_segments, "attach"));
    item.referer = format!("{root}/");
    item.title = full_name.chars().take(120).collect();
    item.filename = filename;
    item.subdir = subdir;
    item.total_bytes = size;
    item.metadata = metadata;
    Some(item)
}

fn target_fs_node(data: &Value) -> Option<&Value> {
    let path = data.get("path")?.as_array()?;
    let idx = data
        .get("base_index")
        .and_then(|v| v.as_u64())
        .map(|i| i as usize)
        .filter(|&i| i < path.len())
        .unwrap_or_else(|| path.len().saturating_sub(1));
    path.get(idx)
}

async fn extract_filesystem(
    raw_fs_path: &str,
    page_url: &str,
    root: &str,
    session: &HttpSession,
    options: &ExtractOptions,
) -> AppResult<ExtractionResult> {
    let initial_segments = normalize_fs_segments(raw_fs_path);
    if initial_segments.is_empty() {
        return Err(AppError::UnsupportedUrl(format!(
            "URL Pixeldrain /d/ invalide : {page_url}"
        )));
    }
    let fallback_label = initial_segments[0].clone();
    let mut root_label: Option<String> = None;
    let mut queue: VecDeque<(Vec<String>, String)> = VecDeque::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut all_items: Vec<MediaItem> = Vec::new();
    let mut pages_scanned: usize = 0;

    let initial_key = initial_segments.join("/");
    visited.insert(initial_key);
    queue.push_back((initial_segments, String::new()));

    while let Some((cur_segments, sub_rel)) = queue.pop_front() {
        if let Some(max) = options.max_pages {
            if pages_scanned >= max {
                break;
            }
        }
        let stat_url = fs_api_url(root, &cur_segments, "stat");
        let data = session.get_json(&stat_url).await?;
        pages_scanned += 1;

        let target = target_fs_node(&data);
        let label = root_label.get_or_insert_with(|| {
            target
                .and_then(|n| n.get("name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| fallback_label.clone())
        });

        if let Some(node) = target {
            if node.get("type").and_then(|v| v.as_str()) == Some("file") {
                let item = build_fs_item(
                    node,
                    &cur_segments,
                    "",
                    "",
                    page_url,
                    root,
                    options,
                    &mut seen_names,
                )
                .ok_or_else(|| {
                    AppError::UnsupportedUrl(format!(
                        "Pixeldrain : type de fichier exclu par les filtres ({})",
                        cur_segments.join("/")
                    ))
                })?;
                let note = format!("Pixeldrain — {}", item.filename);
                let items = vec![item];
                options.emit(items.clone());
                return Ok(ExtractionResult {
                    items,
                    pages_scanned,
                    note,
                    total_bytes: 0,
                });
            }
        }

        let mut batch = Vec::new();
        if let Some(children) = data.get("children").and_then(|v| v.as_array()) {
            for child in children {
                let Some(name) = child
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let mut child_segments = cur_segments.clone();
                child_segments.push(name.to_string());
                match child.get("type").and_then(|v| v.as_str()) {
                    Some("dir") => {
                        let key = child_segments.join("/");
                        if visited.insert(key) {
                            let next_sub = if sub_rel.is_empty() {
                                name.to_string()
                            } else {
                                format!("{sub_rel}/{name}")
                            };
                            queue.push_back((child_segments, next_sub));
                        }
                    }
                    Some("file") => {
                        if let Some(item) = build_fs_item(
                            child,
                            &child_segments,
                            label,
                            &sub_rel,
                            page_url,
                            root,
                            options,
                            &mut seen_names,
                        ) {
                            batch.push(item);
                        }
                    }
                    _ => {}
                }
            }
        }
        if !batch.is_empty() {
            options.emit(batch.clone());
            all_items.extend(batch);
        }
    }

    let label_disp = root_label.as_deref().unwrap_or(&fallback_label);
    let note = format!(
        "{label_disp} — {} fichier(s) ({pages_scanned} dossier(s)). Qualité originale.",
        all_items.len()
    );
    Ok(ExtractionResult {
        items: all_items,
        pages_scanned,
        note,
        total_bytes: 0,
    })
}

pub struct PixeldrainExtractor;

#[async_trait]
impl SiteExtractor for PixeldrainExtractor {
    fn site_id(&self) -> &'static str {
        "pixeldrain"
    }

    fn hosts(&self) -> &'static [&'static str] {
        &["pixeldrain.com", "pixeldrain.net"]
    }

    async fn extract(
        &self,
        url: &str,
        session: &HttpSession,
        options: &ExtractOptions,
    ) -> AppResult<ExtractionResult> {
        let root = root_from_url(url);
        if let Some(mf) = re_file().captures(url) {
            let id = mf[1].to_string();
            let data = session
                .get_json(&format!("{root}/api/file/{id}/info"))
                .await?;
            let mut seen_names = HashSet::new();
            let item = build_item(&data, "", &id, url, root, options, &mut seen_names).ok_or_else(|| {
                AppError::UnsupportedUrl(format!(
                    "Pixeldrain : type de fichier exclu par les filtres ({id})"
                ))
            })?;
            if let Some(reason) = blocked_reason(session, root, &id).await? {
                return Err(AppError::UnsupportedUrl(format!(
                    "Pixeldrain : le fichier {id} nécessite un captcha sur le site ({reason}). \
                     Terminez le captcha sur {root}/u/{id} puis relancez."
                )));
            }
            let note = format!("Pixeldrain — {} ({id})", item.filename);
            let items = vec![item];
            options.emit(items.clone());
            return Ok(ExtractionResult {
                items,
                pages_scanned: 1,
                note,
                total_bytes: 0,
            });
        }

        if let Some(md) = re_fs().captures(url) {
            return extract_filesystem(&md[1], url, root, session, options).await;
        }

        let ml = re_list().captures(url).ok_or_else(|| {
            AppError::UnsupportedUrl(format!(
                "URL Pixeldrain non prise en charge : {url}\nFormats attendus : {root}/u/<id>, {root}/l/<id> ou {root}/d/<id>"
            ))
        })?;
        let list_id = ml[1].to_string();

        let data = session
            .get_json(&format!("{root}/api/list/{list_id}"))
            .await?;
        let result = build_list(&data, &list_id, url, root, options);
        options.emit(result.items.clone());
        Ok(result)
    }

    async fn refresh_item(&self, item: &mut MediaItem, _session: &HttpSession) -> AppResult<String> {
        let root = root_from_url(&item.page_url);
        let fresh = if let Some(fs_path) = item.meta_str("fs_path").filter(|s| !s.is_empty()) {
            fs_api_url(root, &normalize_fs_segments(fs_path), "attach")
        } else {
            let id = item
                .meta_str("file_id")
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| item.media_id.rsplit(':').next().unwrap_or("").to_string());
            format!("{root}/api/file/{id}?download")
        };
        item.url = Some(fresh.clone());
        Ok(fresh)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::sites::ExtractOptions;

    const ROOT_URL: &str = "https://pixeldrain.com";

    fn list_payload() -> Value {
        json!({
            "success": true,
            "id": "L8bhwx",
            "title": "Rust in Peace",
            "file_count": 4,
            "files": [
                {"id": "AAA111", "name": "clip.mp4", "size": 2048, "mime_type": "video/mp4",
                 "thumbnail_href": "/file/AAA111/thumbnail", "date_upload": "2020-02-04T18:34:13Z"},
                {"id": "BBB222", "name": "photo", "size": 512, "mime_type": "image/jpeg",
                 "thumbnail_href": "/file/00000000000000000000000000000000000000000000000000000000000000bb/thumbnail"},
                {"id": "CCC333", "name": "readme.txt", "size": 10, "mime_type": "text/plain"},
                {"id": "AAA111", "name": "clip.mp4", "size": 2048, "mime_type": "video/mp4"}
            ]
        })
    }

    #[test]
    fn single_file_builds_direct_url_and_metadata() {
        let file = json!({
            "success": true, "id": "AAA111", "name": "My clip.mp4", "size": 2048,
            "mime_type": "video/mp4", "views": 7,
            "thumbnail_href": "/file/AAA111/thumbnail"
        });
        let item = build_item(
            &file,
            "",
            "AAA111",
            "https://pixeldrain.com/u/AAA111",
            ROOT_URL,
            &ExtractOptions::default(),
            &mut HashSet::new(),
        )
        .unwrap();

        assert_eq!(item.site, "pixeldrain");
        assert_eq!(item.media_id, "file:AAA111");
        assert_eq!(item.media_type, MediaType::Video);
        assert_eq!(
            item.url.as_deref(),
            Some("https://pixeldrain.com/api/file/AAA111?download")
        );
        assert_eq!(item.filename, "My clip - AAA111.mp4");
        assert_eq!(item.subdir, "pixeldrain/aaa111");
        assert_eq!(item.total_bytes, Some(2048));
        assert_eq!(item.meta_str("mime"), Some("video/mp4"));
        assert_eq!(item.meta_str("file_id"), Some("AAA111"));
        assert_eq!(item.meta_u64("views"), Some(7));
    }

    #[test]
    fn missing_extension_is_inferred_from_mime() {
        let file = json!({"id": "P1", "name": "photo", "size": 10, "mime_type": "image/jpeg"});
        let item = build_item(
            &file,
            "",
            "P1",
            "u",
            ROOT_URL,
            &ExtractOptions::default(),
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(item.media_type, MediaType::Image);
        assert!(item.filename.ends_with("- P1.jpg"), "{}", item.filename);
    }

    #[test]
    fn filters_exclude_media_types() {
        let video = json!({"id": "V", "name": "a.mp4", "size": 1, "mime_type": "video/mp4"});
        let opts = ExtractOptions {
            include_videos: false,
            ..ExtractOptions::default()
        };
        assert!(build_item(
            &video,
            "",
            "V",
            "p",
            ROOT_URL,
            &opts,
            &mut HashSet::new()
        )
        .is_none());

        let image = json!({"id": "I", "name": "a.jpg", "size": 1, "mime_type": "image/jpeg"});
        let no_images = ExtractOptions {
            include_albums: false,
            ..ExtractOptions::default()
        };
        assert!(build_item(
            &image,
            "",
            "I",
            "p",
            ROOT_URL,
            &no_images,
            &mut HashSet::new()
        )
        .is_none());
    }

    #[test]
    fn list_extracts_items_with_sha256_and_dedupes() {
        let data = list_payload();
        let result = build_list(
            &data,
            "L8bhwx",
            "https://pixeldrain.com/l/L8bhwx",
            ROOT_URL,
            &ExtractOptions::default(),
        );

        assert_eq!(result.items.len(), 4);
        assert!(result.note.contains("Rust in Peace"), "{}", result.note);
        assert!(result.note.contains("4 dans la liste"), "{}", result.note);
        for item in &result.items {
            assert!(
                item.filename.starts_with("Rust in Peace - "),
                "{}",
                item.filename
            );
            assert!(item.subdir.starts_with("pixeldrain/rust-in-peace"));
        }
        assert_eq!(
            result.items[1].filename,
            "Rust in Peace - photo - BBB222.jpg"
        );
        assert_eq!(result.items[0].meta_str("sha256"), None);
        assert_eq!(
            result.items[1].meta_str("sha256"),
            Some("00000000000000000000000000000000000000000000000000000000000000bb")
        );
        assert_eq!(result.items[3].filename, result.items[0].filename);

        let mut seen = HashSet::new();
        let opts = ExtractOptions::default();
        let first = json!({"id": "D1", "name": "same.mp4", "size": 1, "mime_type": "video/mp4"});
        let second = json!({"id": "D2", "name": "same.mp4", "size": 1, "mime_type": "video/mp4"});
        let a = build_item(&first, "T", "L", "p", ROOT_URL, &opts, &mut seen).unwrap();
        let b = build_item(&second, "T", "L", "p", ROOT_URL, &opts, &mut seen).unwrap();
        assert_ne!(a.filename, b.filename);
        assert!(b.filename.contains("D2"), "{}", b.filename);
    }

    #[test]
    fn list_respects_max_pages_and_filters() {
        let data = list_payload();
        let opts = ExtractOptions {
            include_videos: false,
            ..ExtractOptions::default()
        };
        let result = build_list(&data, "L8bhwx", "u", ROOT_URL, &opts);
        assert_eq!(result.items.len(), 2);
        assert!(result
            .items
            .iter()
            .all(|i| i.media_type != MediaType::Video));

        let capped = build_list(
            &data,
            "L8bhwx",
            "u",
            ROOT_URL,
            &ExtractOptions {
                max_pages: Some(0),
                ..ExtractOptions::default()
            },
        );
        assert!(capped.items.is_empty());
    }

    #[test]
    fn generated_links_use_given_root() {
        let file = json!({"id": "Z", "name": "z.mp4", "size": 1, "mime_type": "video/mp4"});
        let item = build_item(
            &file,
            "",
            "Z",
            "p",
            "http://127.0.0.1:9",
            &ExtractOptions::default(),
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(
            item.url.as_deref(),
            Some("http://127.0.0.1:9/api/file/Z?download")
        );
        assert_eq!(item.referer, "http://127.0.0.1:9/");
    }

    #[test]
    fn sha256_is_only_read_from_thumbnail_href() {
        assert_eq!(
            sha256_from_thumbnail(&format!("/file/{}/thumbnail", "ab".repeat(32))),
            Some("ab".repeat(32))
        );
        assert_eq!(sha256_from_thumbnail("/file/abc/thumbnail"), None);
        assert_eq!(sha256_from_thumbnail(""), None);
    }

    #[test]
    fn supports_pixeldrain_net_and_filesystem_nodes() {
        let ex = PixeldrainExtractor;
        assert!(ex.can_handle("https://pixeldrain.net/u/ABC123"));
        assert!(ex.can_handle("https://pixeldrain.net/d/DIR123/sub%20dir"));
        assert_eq!(root_from_url("https://pixeldrain.net/d/DIR123"), "https://pixeldrain.net");
        assert_eq!(root_from_url("https://pixeldrain.com/d/DIR123"), "https://pixeldrain.com");
        assert_eq!(
            re_fs().captures("https://pixeldrain.net/d/DIR123/sub%20dir?x=1").map(|c| c[1].to_string()),
            Some("DIR123/sub%20dir".to_string())
        );

        let node = json!({
            "type": "file",
            "id": "FS1",
            "name": "my clip.mp4",
            "file_size": 4096,
            "file_type": "video/mp4",
            "sha256_sum": "ab".repeat(32)
        });
        let segs = normalize_fs_segments("DIR123/sub%20dir/my clip.mp4");
        let item = build_fs_item(
            &node,
            &segs,
            "Album",
            "sub dir",
            "https://pixeldrain.net/d/DIR123",
            "https://pixeldrain.net",
            &ExtractOptions::default(),
            &mut HashSet::new(),
        )
        .unwrap();
        assert_eq!(
            item.url.as_deref(),
            Some("https://pixeldrain.net/api/filesystem/DIR123/sub%20dir/my%20clip.mp4?attach")
        );
        assert_eq!(item.subdir, "pixeldrain/album/sub-dir");
        assert_eq!(item.meta_str("fs_path"), Some("DIR123/sub dir/my clip.mp4"));
        assert_eq!(item.meta_str("sha256"), Some("ab".repeat(32).as_str()));
    }
}
