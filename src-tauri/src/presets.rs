pub const MAX_TRANSFERS: usize = 12;
pub const MAX_SEGMENTS: usize = 32;
pub const SEGMENT_THRESHOLD_MB: f64 = 4.0;

pub fn has_preset(site_id: &str) -> bool {
    matches!(
        site_id,
        "xfetish"
            | "xvideo"
            | "xmegadrive"
            | "cumst"
            | "coomerfans"
            | "bunkr"
            | "filester"
            | "goonbox"
            | "pixeldrain"
            | "turbo"
            | "redgifs"
            | "reddit"
            | "twitter"
            | "tiktok"
    )
}

pub fn preset_for(site_id: &str) -> (usize, usize) {
    match site_id {
        "xfetish" | "xvideo" => (4, 8),
        "xmegadrive" => (6, 16),
        "cumst" => (6, 4),
        "coomerfans" => (8, 8),
        "bunkr" => (2, 1),
        "filester" => (4, 10),
        "goonbox" => (12, 1),
        "pixeldrain" => (4, 8),
        "turbo" => (4, 4),
        "redgifs" | "reddit" | "twitter" | "tiktok" => (4, 1),
        _ => (2, 8),
    }
}

pub fn chunk_mb_for(site_id: &str, default: f64) -> f64 {
    match site_id {
        "xfetish" | "xvideo" => 1.0,
        "xmegadrive" => 8.0,
        "cumst" | "bunkr" | "turbo" | "pixeldrain" | "coomerfans" => 4.0,
        "filester" => 10.0,
        _ => default,
    }
}

pub fn min_chunk_mb_for(site_id: &str, default: f64) -> f64 {
    match site_id {
        "xfetish" | "xvideo" => 2.0,
        _ => default.max(SEGMENT_THRESHOLD_MB),
    }
}

pub fn is_locked_source(site_id: &str) -> bool {
    matches!(site_id, "xfetish" | "xvideo")
}

pub fn should_segment(site_id: &str, media_type_value: &str) -> bool {
    if site_id == "cumst" {
        return media_type_value == "video";
    }
    matches!(
        site_id,
        "xfetish"
            | "xvideo"
            | "xmegadrive"
            | "cumst"
            | "coomerfans"
            | "bunkr"
            | "filester"
            | "pixeldrain"
            | "turbo"
    )
}

pub fn clamp_transfers(value: usize) -> usize {
    value.clamp(1, MAX_TRANSFERS)
}

pub fn clamp_segments(value: usize) -> usize {
    value.clamp(1, MAX_SEGMENTS)
}
