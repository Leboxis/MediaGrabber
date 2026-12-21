use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use tempfile::tempdir;

use media_grabber_lib::chunk_engine::{part_path, plan_chunks, Chunk};
use media_grabber_lib::config::{AppConfig, DownloadConfig};
use media_grabber_lib::error::AppError;
use media_grabber_lib::hashing::{sha256_bytes, sha256_file};
use media_grabber_lib::models::{file_extension_lower, media_type_from_ext, MediaItem, MediaType};
use media_grabber_lib::presets::{
    chunk_mb_for, clamp_segments, clamp_transfers, has_preset, is_locked_source, min_chunk_mb_for,
    preset_for, should_segment, MAX_SEGMENTS, MAX_TRANSFERS,
};
use media_grabber_lib::sites::{all_extractors, find_extractor};

#[test]
fn chunk_plan_exact_multiples() {
    let plan = plan_chunks(4096, 1024).unwrap();
    assert_eq!(plan.len(), 4);
    for (index, chunk) in plan.iter().enumerate() {
        assert_eq!(chunk.idx, index);
        assert_eq!(chunk.start, index as u64 * 1024);
        assert_eq!(chunk.end, (index as u64 + 1) * 1024 - 1);
        assert_eq!(chunk.size(), 1024);
    }
    assert_eq!(
        plan[0],
        Chunk {
            idx: 0,
            start: 0,
            end: 1023
        }
    );
}

#[test]
fn chunk_plan_puts_remainder_in_last_chunk() {
    let plan = plan_chunks(10, 4).unwrap();
    assert_eq!(plan.len(), 3);
    assert_eq!(
        plan.iter().map(|chunk| chunk.size()).collect::<Vec<_>>(),
        vec![4, 4, 2]
    );
    assert_eq!(
        plan[2],
        Chunk {
            idx: 2,
            start: 8,
            end: 9
        }
    );
}

#[test]
fn chunk_plan_empty_and_small_files() {
    assert!(plan_chunks(0, 4).unwrap().is_empty());
    let plan = plan_chunks(1, 1024).unwrap();
    assert_eq!(
        plan,
        vec![Chunk {
            idx: 0,
            start: 0,
            end: 0
        }]
    );
}

#[test]
fn chunk_plan_rejects_zero_chunk_size() {
    let err = plan_chunks(100, 0).unwrap_err();
    match err {
        AppError::Download(message) => assert!(message.contains("morceau invalide")),
        other => panic!("erreur inattendue : {other:?}"),
    }
}

#[test]
fn part_path_is_deterministic() {
    let first = part_path(Path::new("x/video.mp4"), ".part");
    let second = part_path(Path::new("x/video.mp4"), ".part");
    assert_eq!(first, second);
    assert_eq!(first.as_path(), Path::new("x/video.mp4.part"));
}

#[test]
fn presets_have_expected_values() {
    assert_eq!(preset_for("xfetish"), (4, 8));
    assert_eq!(preset_for("xvideo"), (4, 8));
    assert_eq!(preset_for("xmegadrive"), (6, 16));
    assert_eq!(preset_for("cumst"), (6, 4));
    assert_eq!(preset_for("coomerfans"), (8, 8));
    assert_eq!(preset_for("bunkr"), (2, 1));
    assert_eq!(preset_for("filester"), (4, 10));
    assert_eq!(preset_for("goonbox"), (12, 1));
    assert_eq!(preset_for("pixeldrain"), (4, 8));
    assert_eq!(preset_for("redgifs"), (4, 1));
    assert_eq!(preset_for("inconnu"), (2, 8));
}

#[test]
fn presets_are_within_global_bounds() {
    for site in [
        "xfetish",
        "xvideo",
        "xmegadrive",
        "cumst",
        "coomerfans",
        "bunkr",
        "filester",
        "goonbox",
        "pixeldrain",
        "redgifs",
    ] {
        let (transfers, segments) = preset_for(site);
        assert!((1..=MAX_TRANSFERS).contains(&transfers), "{site}");
        assert!((1..=MAX_SEGMENTS).contains(&segments), "{site}");
        assert!(has_preset(site), "{site}");
    }
    assert!(!has_preset("inconnu"));
}

#[test]
fn preset_helpers_match_site_behaviour() {
    assert_eq!(chunk_mb_for("xfetish", 3.0), 1.0);
    assert_eq!(chunk_mb_for("xvideo", 3.0), 1.0);
    assert_eq!(chunk_mb_for("xmegadrive", 3.0), 8.0);
    assert_eq!(chunk_mb_for("cumst", 3.0), 4.0);
    assert_eq!(chunk_mb_for("coomerfans", 3.0), 4.0);
    assert_eq!(chunk_mb_for("bunkr", 3.0), 4.0);
    assert_eq!(chunk_mb_for("filester", 3.0), 10.0);
    assert_eq!(chunk_mb_for("goonbox", 7.5), 7.5);
    assert_eq!(chunk_mb_for("pixeldrain", 3.0), 4.0);
    assert_eq!(chunk_mb_for("inconnu", 7.5), 7.5);

    assert_eq!(min_chunk_mb_for("xfetish", 16.0), 2.0);
    assert_eq!(min_chunk_mb_for("xvideo", 16.0), 2.0);
    assert_eq!(min_chunk_mb_for("bunkr", 16.0), 16.0);
    assert_eq!(min_chunk_mb_for("inconnu", 3.0), 4.0);

    assert!(is_locked_source("xfetish"));
    assert!(is_locked_source("xvideo"));
    assert!(!is_locked_source("bunkr"));

    assert!(should_segment("xfetish", "image"));
    assert!(should_segment("cumst", "video"));
    assert!(!should_segment("cumst", "image"));
    assert!(should_segment("bunkr", "image"));
    assert!(should_segment("filester", "video"));
    assert!(should_segment("pixeldrain", "video"));
    assert!(!should_segment("redgifs", "video"));
    assert!(!should_segment("inconnu", "video"));
}

#[test]
fn preset_clamps_are_bounded() {
    assert_eq!(clamp_transfers(0), 1);
    assert_eq!(clamp_transfers(1), 1);
    assert_eq!(clamp_transfers(5), 5);
    assert_eq!(clamp_transfers(999), MAX_TRANSFERS);

    assert_eq!(clamp_segments(0), 1);
    assert_eq!(clamp_segments(1), 1);
    assert_eq!(clamp_segments(17), 17);
    assert_eq!(clamp_segments(999), MAX_SEGMENTS);
}

#[test]
fn find_extractor_recognizes_every_supported_site() {
    let cases: &[(&str, &str)] = &[
        ("https://x-fetish.tube/video/75656/x/", "xfetish"),
        ("https://www.x-fetish.tube/video/1/x/", "xfetish"),
        ("https://x-video.tube/video/1/x/", "xvideo"),
        ("https://xmegadrive.com/video/1/x/", "xmegadrive"),
        ("https://cum.st/creators/foo/1/post/2", "cumst"),
        ("https://coomerfans.com/u/onlyfans/291280/ivorysoles", "coomerfans"),
        ("https://www.coomerfans.com/p/86568600/291280/onlyfans", "coomerfans"),
        ("https://redgifs.com/watch/abc", "redgifs"),
        ("https://www.redgifs.com/watch/abc", "redgifs"),
        ("https://bunkr.cr/a/ID", "bunkr"),
        ("https://bunkr.cx/f/ID", "bunkr"),
        ("bunkr:https://bunkr.cx/f/ID", "bunkr"),
        ("lolisafe:https://xbunkr.com/a/ID", "bunkr"),
        ("https://xbunkr.com/a/ID", "bunkr"),
        ("https://filester.si/d/abc", "filester"),
        ("https://filester.me/d/abc", "filester"),
        ("https://filester.sh/d/abc", "filester"),
        ("https://goonbox.cr/x", "goonbox"),
        ("https://www.goonbox.cr/x", "goonbox"),
        ("https://pixeldrain.com/u/1234abcd", "pixeldrain"),
        ("https://pixeldrain.com/l/L8bhwx", "pixeldrain"),
        ("https://pixeldrain.com/u/1234abcd#reviews", "pixeldrain"),
    ];

    for &(url, expected) in cases {
        let extractor =
            find_extractor(url).unwrap_or_else(|| panic!("aucun extracteur pour {url}"));
        assert_eq!(extractor.site_id(), expected, "{url}");
    }
}

#[test]
fn find_extractor_rejects_unsupported_urls() {
    for url in [
        "",
        "pas une url",
        "https://example.com/f/ID",
        "ftp://example.com/x",
    ] {
        assert!(find_extractor(url).is_none(), "{url}");
    }
}

#[test]
fn all_extractors_registry_is_complete() {
    let ids: BTreeSet<&str> = all_extractors()
        .iter()
        .map(|extractor| extractor.site_id())
        .collect();
    let expected: BTreeSet<&str> = [
        "bunkr",
        "coomerfans",
        "cumst",
        "filester",
        "goonbox",
        "pixeldrain",
        "redgifs",
        "xfetish",
        "xmegadrive",
        "xvideo",
    ]
    .into_iter()
    .collect();
    assert_eq!(ids, expected);
}

#[test]
fn media_item_builds_category_and_relative_paths() {
    let mut item = MediaItem::new(
        "xfetish",
        "75656",
        MediaType::Video,
        "https://x-fetish.tube/video/75656/x",
    );
    item.filename = "clip.mp4".to_string();
    item.subdir = "Model/Album".to_string();

    assert_eq!(item.task_key(), "xfetish:75656");
    assert_eq!(item.category_dir(), "Vidéos");
    assert_eq!(
        item.dest_dir(),
        Path::new("Model").join("Album").join("Vidéos")
    );
    let expected = Path::new("Model")
        .join("Album")
        .join("Vidéos")
        .join("clip.mp4");
    assert_eq!(item.rel_path(), expected.to_string_lossy().into_owned());

    item.rel_path_override = "Custom/Path/file.mp4".to_string();
    assert_eq!(item.rel_path(), "Custom/Path/file.mp4");
}

#[test]
fn bunkr_items_use_flat_bunkr_dir() {
    let mut img = MediaItem::new("bunkr", "album:1:a", MediaType::Image, "https://bunkr.cr/a/1");
    img.filename = "a.jpg".to_string();
    img.subdir = "bunkr".to_string();
    assert_eq!(img.dest_dir(), Path::new("bunkr"));
    assert_eq!(img.rel_path(), Path::new("bunkr").join("a.jpg").to_string_lossy());

    let mut vid = MediaItem::new("bunkr", "album:1:b", MediaType::Video, "https://bunkr.cr/a/1");
    vid.filename = "b.mp4".to_string();
    vid.subdir = "bunkr".to_string();
    assert_eq!(vid.dest_dir(), Path::new("bunkr"));
    assert_eq!(vid.rel_path(), Path::new("bunkr").join("b.mp4").to_string_lossy());
}

#[test]
fn media_item_category_falls_back_to_media_type() {
    let mut image = MediaItem::new("s", "i", MediaType::Image, "p");
    image.filename = "pic.JPG".to_string();
    assert_eq!(image.category_dir(), "Images");

    let mut video = MediaItem::new("s", "v", MediaType::Video, "p");
    video.filename = "clip.bin".to_string();
    assert_eq!(video.category_dir(), "Vidéos");
    assert_eq!(video.dest_dir(), Path::new("Vidéos"));

    let mut other = MediaItem::new("s", "o", MediaType::Other, "p");
    other.filename = "file".to_string();
    assert_eq!(other.category_dir(), "Images");

    let mut no_extension = MediaItem::new("s", "e", MediaType::Image, "p");
    no_extension.filename = "README".to_string();
    assert_eq!(no_extension.category_dir(), "Images");
}

#[test]
fn media_type_and_extension_helpers() {
    assert_eq!(media_type_from_ext("mp4"), MediaType::Video);
    assert_eq!(media_type_from_ext(".MP4"), MediaType::Video);
    assert_eq!(media_type_from_ext("JPG"), MediaType::Image);
    assert_eq!(media_type_from_ext(".webm"), MediaType::Video);
    assert_eq!(media_type_from_ext("txt"), MediaType::Other);

    assert_eq!(file_extension_lower("A.MP4"), ".mp4");
    assert_eq!(file_extension_lower("noext"), "");
    assert_eq!(file_extension_lower("archive.tar.gz"), ".gz");
}

#[test]
fn sha256_file_matches_known_digests() {
    let tmp = tempdir().unwrap();
    let hello = tmp.path().join("hello.bin");
    fs::write(&hello, b"hello").unwrap();
    assert_eq!(
        sha256_file(&hello).unwrap(),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    let empty = tmp.path().join("empty.bin");
    fs::write(&empty, b"").unwrap();
    assert_eq!(
        sha256_file(&empty).unwrap(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );

    let missing = tmp.path().join("missing.bin");
    let err = sha256_file(&missing).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn sha256_bytes_matches_known_digests() {
    assert_eq!(
        sha256_bytes(b"hello"),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );
    assert_eq!(
        sha256_bytes(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn config_defaults_are_stable() {
    let cfg = AppConfig::load(None);
    assert_eq!(cfg.download.max_concurrent_downloads, 4);
    assert_eq!(cfg.download.max_chunks_per_file, 8);
    assert_eq!(cfg.download.chunk_size_mb, 8.0);
    assert_eq!(cfg.download.chunk_size_bytes(), 8 * 1024 * 1024);
    assert_eq!(cfg.storage.base_dir, "downloads");
    assert!(cfg.storage.dedupe);
    assert_eq!(cfg.log.dir, "logs");
}

#[test]
fn config_toml_overrides_defaults() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    fs::write(
        &path,
        "[download]\nmax_concurrent_downloads = 7\nchunk_size_mb = 2.5\n",
    )
    .unwrap();

    let cfg = AppConfig::load(Some(path.as_path()));
    assert_eq!(cfg.download.max_concurrent_downloads, 7);
    assert_eq!(cfg.download.chunk_size_mb, 2.5);
    assert_eq!(cfg.download.max_chunks_per_file, 8);
}

#[test]
fn config_unknown_section_is_ignored() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    fs::write(&path, "[nawak]\nfoo = 1\n").unwrap();

    let cfg = AppConfig::load(Some(path.as_path()));
    assert_eq!(cfg.download.max_concurrent_downloads, 4);
}

#[test]
fn config_missing_file_uses_defaults() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("absent.toml");
    let cfg = AppConfig::load(Some(path.as_path()));
    assert_eq!(cfg.download.max_concurrent_downloads, 4);
}

#[test]
fn download_override_tracking_preserves_base() {
    let mut download = DownloadConfig::default();
    assert_eq!(download.snapshot_base(), (4, 8, 8.0));

    download.override_downloads(9);
    download.override_chunks_per_file(20);
    download.override_chunk_size_mb(2.0);

    assert_eq!(download.max_concurrent_downloads, 9);
    assert_eq!(download.max_chunks_per_file, 20);
    assert_eq!(download.chunk_size_mb, 2.0);
    assert_eq!(download.chunk_size_bytes(), 2 * 1024 * 1024);
    assert!(download.overrides.contains("max_concurrent_downloads"));
    assert!(download.overrides.contains("max_chunks_per_file"));
    assert!(download.overrides.contains("chunk_size_mb"));
    assert_eq!(download.snapshot_base(), (4, 8, 8.0));
}

#[test]
fn xfetish_album_load_more_urls_handles_paginated_and_single_ajax() {
    use media_grabber_lib::sites::xfetish::album_load_more_urls;

    let base = "https://x-fetish.tube/albums/6998/sample/";
    let paged = r#"<a class="btn js-ajax-images2" data-from="1" data-total="17">Show More 1635 Photos</a>"#;
    let urls = album_load_more_urls(base, paged, None);
    assert_eq!(urls.len(), 17);
    assert_eq!(
        urls[0],
        "https://x-fetish.tube/albums/6998/sample/?mode=async&function=get_block&block_id=album_view_album_view&load=more&from=1"
    );
    assert_eq!(
        urls[16],
        "https://x-fetish.tube/albums/6998/sample/?mode=async&function=get_block&block_id=album_view_album_view&load=more&from=17"
    );
    assert_eq!(album_load_more_urls(base, paged, Some(3)).len(), 2);
    assert!(album_load_more_urls(base, paged, Some(1)).is_empty());

    let single = r#"<a class="btn js-ajax-images">Show More 40 Photos</a>"#;
    assert_eq!(
        album_load_more_urls(base, single, None),
        vec!["https://x-fetish.tube/albums/6998/sample/?mode=async&function=get_block&block_id=album_view_album_view&load=more"]
    );
    assert!(album_load_more_urls(base, "<div>no more</div>", None).is_empty());
}
