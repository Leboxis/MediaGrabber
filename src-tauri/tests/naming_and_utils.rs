use media_grabber_lib::sites::cumst;
use media_grabber_lib::utils::{
    html_unescape, model_filename, safe_dir_name, sanitize_filename, sanitize_like_reference,
    sanitize_log_text, sanitize_url, slugify,
};

const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

fn assert_no_forbidden(value: &str) {
    assert!(
        !value.chars().any(|c| FORBIDDEN.contains(&c)),
        "caractère interdit restant dans {value:?}"
    );
}

#[test]
fn model_filename_xfetish() {
    assert_eq!(
        model_filename(
            "Extreme Feet Pov",
            "Extreme Feet Pov - Edging",
            "75656",
            "75656_extreme-feet-pov-edging.mp4"
        ),
        "Extreme Feet Pov - Edging - 75656.mp4"
    );
}

#[test]
fn model_filename_redgifs() {
    assert_eq!(
        model_filename(
            "FunnyDancingCat",
            "Funny dancing cat",
            "2HLnKbcdwqQ",
            "funnydancingcat.mp4"
        ),
        "FunnyDancingCat - Funny dancing cat - 2HLnKbcdwqQ.mp4"
    );
}

#[test]
fn model_filename_goonbox() {
    assert_eq!(
        model_filename("My Album", "IMG_1234", "abc123def456", "IMG_1234.jpg"),
        "My Album - IMG_1234 - abc123def456.jpg"
    );
}

#[test]
fn model_filename_filester() {
    assert_eq!(
        model_filename("Summer Folder", "summer_walk", "xyz789", "summer_walk.mp4"),
        "Summer Folder - summer_walk - xyz789.mp4"
    );
}

#[test]
fn model_filename_bunkr_keeps_extension_case() {
    assert_eq!(
        model_filename("Holiday", "DSC_0042", "AbC123", "DSC_0042.JPG"),
        "Holiday - DSC_0042 - AbC123.JPG"
    );
}

#[test]
fn model_filename_does_not_repeat_model() {
    assert_eq!(
        model_filename(
            "Extreme Feet Pov",
            "extreme feet pov : teasing",
            "12",
            "x.mp4"
        ),
        "extreme feet pov - teasing - 12.mp4"
    );
}

#[test]
fn model_filename_strips_extension_from_title() {
    assert_eq!(
        model_filename("Model", "clip.mp4", "id", "clip.mp4"),
        "Model - clip - id.mp4"
    );
}

#[test]
fn model_filename_replaces_forbidden_windows_chars() {
    let name = model_filename("A/B:C", "?!wow", "a:b", "x.mp4");
    assert_eq!(name, "A-B-C - -!wow - a-b.mp4");
    assert_no_forbidden(&name);
    assert!(name.ends_with(".mp4"));
}

#[test]
fn model_filename_truncates_each_part() {
    let name = model_filename(&"M".repeat(80), &"T".repeat(200), &"i".repeat(60), "x.jpg");
    assert!(name.chars().count() <= 190);
    assert!(name.ends_with(&format!("- {}.jpg", "i".repeat(40))));
}

#[test]
fn model_filename_empty_title_and_id() {
    assert_eq!(
        model_filename("Model", "", "", "video.webm"),
        "Model - sans-titre.webm"
    );
}

#[test]
fn sanitize_filename_removes_forbidden_chars() {
    assert_eq!(
        sanitize_filename("a<b>c:d\"e/f\\g|h?i*j", 100),
        "abcdefghij"
    );
    assert_eq!(sanitize_filename("a\u{1}b", 100), "ab");
    assert_eq!(sanitize_filename("a/b:c", 100), "abc");
}

#[test]
fn sanitize_filename_reserved_and_empty() {
    assert_eq!(sanitize_filename("CON.txt", 100), "_CON.txt");
    assert_eq!(sanitize_filename("com1", 100), "_com1");
    assert_eq!(sanitize_filename("", 100), "sans_titre");
}

#[test]
fn sanitize_filename_trims_and_limits() {
    assert_eq!(sanitize_filename("  name...  ", 100), "name");
    let limited = sanitize_filename(&"a".repeat(100), 10);
    assert_eq!(limited, "a".repeat(10));
    assert_eq!(sanitize_filename("name.jpg", 6), "na.jpg");
    assert_eq!(sanitize_filename("name.jpg", 1), "n.jpg");
}

#[test]
fn sanitize_like_reference_replaces_with_dashes() {
    assert_eq!(sanitize_like_reference("stockings?!  ..."), "stockings-!");
    assert_eq!(sanitize_like_reference("A/B:C"), "A-B-C");
    assert_eq!(sanitize_like_reference("trailing..."), "trailing");
}

#[test]
fn sanitize_url_masks_query_parameters() {
    let out = sanitize_url("https://cdn.example/x.mp4?nbsub=AAA&token=BBB");
    assert_eq!(out, "https://cdn.example/x.mp4?<2 params masqués>");
    assert!(!out.contains("AAA"));
    assert!(!out.contains("BBB"));
}

#[test]
fn sanitize_url_drops_fragments_and_keeps_clean_urls() {
    assert_eq!(
        sanitize_url("https://cdn.example/x.mp4"),
        "https://cdn.example/x.mp4"
    );
    assert_eq!(
        sanitize_url("https://cdn.example/x.mp4#fragment"),
        "https://cdn.example/x.mp4"
    );
    assert_eq!(
        sanitize_url("https://cdn.example/x.mp4?"),
        "https://cdn.example/x.mp4"
    );
}

#[test]
fn sanitize_url_garbage_and_empty() {
    assert_eq!(sanitize_url(""), "");
    assert_eq!(sanitize_url("pas une url"), "<url illisible>");
}

#[test]
fn sanitize_log_text_masks_every_url() {
    let out = sanitize_log_text(
        "GET https://cdn/a.mp4?sig=SECRET123 puis https://b.test/p.jpg?x=DKFJSDLKF",
    );
    assert!(!out.contains("SECRET123"));
    assert!(!out.contains("DKFJSDLKF"));
    assert_eq!(
        out,
        "GET https://cdn/a.mp4?<1 params masqués> puis https://b.test/p.jpg?<1 params masqués>"
    );
}

#[test]
fn sanitize_log_text_short_circuits_without_http() {
    assert_eq!(sanitize_log_text("aucune url ici"), "aucune url ici");
    assert_eq!(sanitize_log_text(""), "");
}

#[test]
fn slugify_builds_ascii_slugs() {
    assert_eq!(slugify("Hello, World!", 80), "hello-world");
    assert_eq!(slugify("---", 80), "sans-titre");
    assert_eq!(slugify("", 80), "sans-titre");
    assert_eq!(slugify(&"a".repeat(100), 10), "a".repeat(10));
    assert_eq!(slugify("  Hello  ", 80), "hello");
}

#[test]
fn safe_dir_name_preserves_slugs_and_protects_reserved_names() {
    assert_eq!(safe_dir_name("con", 80), "_con");
    assert_eq!(safe_dir_name("CON.txt", 80), "_CON.txt");
    assert_eq!(safe_dir_name("COM1", 80), "_COM1");
    assert_eq!(safe_dir_name("model-x", 80), "model-x");
    assert_eq!(safe_dir_name("a/b:c", 80), "a-b-c");
    assert_eq!(safe_dir_name("  name...  ", 80), "name");
    assert_eq!(safe_dir_name("", 80), "sans-nom");
    assert_eq!(safe_dir_name(&"a".repeat(100), 10), "a".repeat(10));
}

#[test]
fn html_unescape_decodes_common_entities() {
    assert_eq!(html_unescape("Tom &amp; Jerry"), "Tom & Jerry");
    assert_eq!(html_unescape("&lt;tag&gt;"), "<tag>");
    assert_eq!(html_unescape("&quot;x&quot;"), "\"x\"");
    assert_eq!(html_unescape("&#39; &apos;"), "' '");
    assert_eq!(html_unescape("&#x27;"), "'");
    assert_eq!(html_unescape("&#233;"), "é");
    assert_eq!(html_unescape("a&nbsp;b"), "a b");
    assert_eq!(html_unescape("no entities"), "no entities");
    assert_eq!(html_unescape("&unknown;"), "&unknown;");
    assert_eq!(html_unescape("a & b"), "a & b");
}

#[test]
fn cumst_ref_id_is_stable_and_hex() {
    let id = cumst::ref_id("abc123");
    assert_eq!(id, "832aca435c6620d0ce07e288");
    assert_eq!(id.chars().count(), 24);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(cumst::ref_id("abc123"), id);
    assert_eq!(cumst::ref_id("deadbeef"), "1c65dc40a4954ba48d6c48a7");
}

#[test]
fn cumst_ref_filename_uses_reference_convention() {
    assert_eq!(
        cumst::ref_filename("Summer\nSecond line", "abc123", ".jpg"),
        "Summer - 832aca435c6620d0ce07e288.jpg"
    );
    assert_eq!(
        cumst::ref_filename("", "abc123", ".jpg"),
        "sans-titre - 832aca435c6620d0ce07e288.jpg"
    );
    assert_eq!(
        cumst::ref_filename("A/B:C", "deadbeef", ".mp4"),
        "A-B-C - 1c65dc40a4954ba48d6c48a7.mp4"
    );
}
