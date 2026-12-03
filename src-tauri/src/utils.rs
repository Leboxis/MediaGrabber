use std::sync::OnceLock;

use regex::Regex;
use url::Url;

const WIN_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_forbidden(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) <= 0x1F
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)https?://[^\s<>"']+"#).unwrap())
}

fn whitespace_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn non_alnum_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^a-z0-9]+").unwrap())
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn split_ext(name: &str) -> (&str, &str) {
    if let Some(dot) = name.rfind('.') {
        if dot > 0 {
            return (&name[..dot], &name[dot..]);
        }
    }
    (name, "")
}

pub fn sanitize_filename(name: &str, max_len: usize) -> String {
    let stripped: String = name.chars().filter(|c| !is_forbidden(*c)).collect();
    let collapsed = whitespace_regex().replace_all(&stripped, " ");
    let cleaned = collapsed.trim_matches([' ', '.']);

    let (raw_stem, raw_ext) = split_ext(cleaned);
    let (mut stem, ext) = if !raw_ext.is_empty()
        && raw_ext.len() > 1
        && raw_ext.len() <= 10
        && !raw_ext.contains(' ')
    {
        let ext = raw_ext.trim_end_matches([' ', '.']);
        let limit = max_len.saturating_sub(ext.chars().count()).max(1);
        let stem = truncate_chars(raw_stem, limit)
            .trim_end_matches([' ', '.'])
            .to_string();
        (stem, ext.to_string())
    } else {
        let stem = truncate_chars(cleaned, max_len)
            .trim_end_matches([' ', '.'])
            .to_string();
        (stem, String::new())
    };

    if stem.is_empty() {
        stem = "sans_titre".to_string();
    }
    if WIN_RESERVED.contains(&stem.to_ascii_uppercase().as_str()) {
        stem = format!("_{stem}");
    }
    format!("{stem}{ext}")
}

pub fn sanitize_like_reference(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| if is_forbidden(c) { '-' } else { c })
        .collect();
    replaced
        .trim_end_matches([' ', '.'])
        .to_string()
}

pub fn sanitize_url(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let Ok(mut parsed) = Url::parse(raw) else {
        return "<url illisible>".to_string();
    };
    if parsed.host_str().is_none() {
        return "<url illisible>".to_string();
    }
    let n_params = parsed
        .query()
        .filter(|q| !q.is_empty())
        .map(|q| q.split('&').count())
        .unwrap_or(0);
    parsed.set_fragment(None);
    parsed.set_query(None);
    let base = parsed.to_string();
    if n_params > 0 {
        format!("{base}?<{n_params} params masqués>")
    } else {
        base
    }
}

pub fn sanitize_log_text(text: &str) -> String {
    if text.is_empty() || !text.contains("http") {
        return text.to_string();
    }
    url_regex()
        .replace_all(text, |caps: &regex::Captures<'_>| sanitize_url(&caps[0]))
        .into_owned()
}

pub fn model_filename(model: &str, title: &str, native_id: &str, current_filename: &str) -> String {
    let (_, ext) = split_ext(current_filename);
    let m = truncate_chars(&sanitize_like_reference(model.trim()), 50)
        .trim_end_matches([' ', '.', '-'])
        .to_string();
    let mut t = truncate_chars(&sanitize_like_reference(title.trim()), 90)
        .trim_end_matches([' ', '.', '-'])
        .to_string();

    if !ext.is_empty() && t.to_ascii_lowercase().ends_with(&ext.to_ascii_lowercase()) {
        let keep = t.len().saturating_sub(ext.len());
        if t.is_char_boundary(keep) {
            t = t[..keep]
                .trim_end_matches([' ', '.', '-'])
                .to_string();
        }
    }

    let ident = truncate_chars(&sanitize_like_reference(native_id.trim()), 40)
        .trim_end_matches([' ', '.', '-'])
        .to_string();

    let mut parts = Vec::with_capacity(3);
    if !m.is_empty() && !t.to_lowercase().starts_with(&m.to_lowercase()) {
        parts.push(m);
    }
    parts.push(if t.is_empty() {
        "sans-titre".to_string()
    } else {
        t
    });
    if !ident.is_empty() {
        parts.push(ident);
    }
    format!("{}{ext}", parts.join(" - "))
}

pub fn slugify(text: &str, max_len: usize) -> String {
    let lower = text.trim().to_lowercase();
    let slug = non_alnum_regex().replace_all(&lower, "-");
    let trimmed = slug.trim_matches('-');
    let out = truncate_chars(trimmed, max_len);
    if out.is_empty() {
        "sans-titre".to_string()
    } else {
        out
    }
}

pub fn safe_dir_name(name: &str, max_len: usize) -> String {
    let replaced: String = name
        .trim()
        .chars()
        .map(|c| if is_forbidden(c) { '-' } else { c })
        .collect();
    let mut out = truncate_chars(&replaced, max_len)
        .trim_end_matches([' ', '.'])
        .to_string();
    if out.is_empty() {
        out = "sans-nom".to_string();
    }
    let head = out.split('.').next().unwrap_or("");
    if WIN_RESERVED.contains(&head.to_ascii_uppercase().as_str()) {
        out = format!("_{out}");
    }
    out
}

pub fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if ch == '&' {
            if let Some(semi_rel) = input[i + 1..].find(';') {
                let entity = &input[i + 1..i + 1 + semi_rel];
                let decoded = match entity {
                    "amp" => Some("&".to_string()),
                    "lt" => Some("<".to_string()),
                    "gt" => Some(">".to_string()),
                    "quot" => Some("\"".to_string()),
                    "apos" | "#39" | "#x27" => Some("'".to_string()),
                    "nbsp" => Some(" ".to_string()),
                    s if s.starts_with("#x") || s.starts_with("#X") => {
                        u32::from_str_radix(&s[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    s if s.starts_with('#') => s[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string()),
                    _ => None,
                };
                if let Some(val) = decoded {
                    out.push_str(&val);
                    let end = i + 1 + semi_rel;
                    while let Some(&(idx, _)) = chars.peek() {
                        chars.next();
                        if idx == end {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

pub fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let Some(i) = text.find(start) else {
        return "";
    };
    let rest = &text[i + start.len()..];
    match rest.find(end) {
        Some(j) => &rest[..j],
        None => "",
    }
}
