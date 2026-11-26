use std::fs;

use tempfile::tempdir;

use media_grabber_lib::config::LogConfig;
use media_grabber_lib::logging::LogManager;
use media_grabber_lib::state::StateDB;
use media_grabber_lib::user_settings::{self, UserSettings};

#[test]
fn destination_is_validated_persisted_and_reloaded() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let target = root.join("Mes vidéos");
    let raw = target.to_string_lossy().into_owned();

    let (saved, warning) = user_settings::set_dest_in(&raw, std::slice::from_ref(&root)).unwrap();
    assert_eq!(saved, target);
    assert!(warning.is_none());
    assert!(target.is_dir());
    assert_eq!(
        user_settings::get_dest_from(std::slice::from_ref(&root)),
        Some(target.clone())
    );

    let text = fs::read_to_string(root.join("settings.json")).unwrap();
    let parsed: UserSettings = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed.dest.as_deref(), Some(raw.as_str()));
}

#[test]
fn relative_destination_is_refused() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let err =
        user_settings::set_dest_in("chemin/relatif", std::slice::from_ref(&root)).unwrap_err();
    assert!(
        err.to_string().contains("absolu"),
        "message inattendu : {err}"
    );
}

#[test]
fn destination_persistence_falls_back_to_next_candidate() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let blocked = root.join("pas_un_dossier");
    fs::write(&blocked, b"x").unwrap();
    let accessible = root.join("accessible");
    let target = root.join("Dest");
    let dirs = [blocked.clone(), accessible.clone()];

    let (saved, warning) = user_settings::set_dest_in(&target.to_string_lossy(), &dirs).unwrap();
    assert_eq!(saved, target);
    assert!(warning.is_none());
    assert!(blocked.is_file());
    assert!(accessible.join("settings.json").is_file());
    assert_eq!(
        user_settings::get_dest_from(&dirs),
        Some(target),
        "la destination doit être relue depuis le répertoire de repli"
    );
}

#[test]
fn settings_dir_skips_unwritable_candidate() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let blocked = root.join("pas_un_dossier");
    fs::write(&blocked, b"x").unwrap();
    let accessible = root.join("accessible");

    let chosen = user_settings::settings_dir_from(&[blocked, accessible.clone()]);
    assert_eq!(chosen, accessible);
    assert!(chosen.is_dir());
}

#[test]
fn settings_without_destination_returns_none() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    fs::write(root.join("settings.json"), "{}").unwrap();
    assert_eq!(
        user_settings::get_dest_from(std::slice::from_ref(&root)),
        None
    );
}

#[test]
fn state_media_crud_and_is_done() {
    let tmp = tempdir().unwrap();
    let db = StateDB::open(&tmp.path().join(".grabber").join("state.db")).unwrap();

    db.set_media(
        "xfetish",
        "75656",
        "partial",
        "https://x-fetish.tube/video/75656/x",
        "Model/Vidéos/a.mp4",
        Some(1024),
        Some(256),
    )
    .unwrap();

    let row = db.get_media("xfetish", "75656").unwrap().unwrap();
    assert_eq!(row.status, "partial");
    assert_eq!(row.page_url, "https://x-fetish.tube/video/75656/x");
    assert_eq!(row.rel_path, "Model/Vidéos/a.mp4");
    assert_eq!(row.total_bytes, Some(1024));
    assert_eq!(row.chunk_size, Some(256));
    assert!(row.completed_at.is_none());
    assert!(row.error.is_none());
    assert!(!db.is_done("xfetish", "75656").unwrap());

    db.mark_done("xfetish", "75656", "Model/Vidéos/a.mp4", Some(1024))
        .unwrap();
    assert!(db.is_done("xfetish", "75656").unwrap());
    let row = db.get_media("xfetish", "75656").unwrap().unwrap();
    assert_eq!(row.status, "done");
    assert_eq!(row.rel_path, "Model/Vidéos/a.mp4");
    assert_eq!(row.total_bytes, Some(1024));
    assert!(row.completed_at.is_some());
    assert!(row.error.is_none());
}

#[test]
fn state_mark_done_inserts_missing_row() {
    let tmp = tempdir().unwrap();
    let db = StateDB::open(&tmp.path().join("state.db")).unwrap();
    db.mark_done("test", "new", "Images/new.jpg", None).unwrap();
    assert!(db.is_done("test", "new").unwrap());
}

#[test]
fn state_mark_failed_records_error() {
    let tmp = tempdir().unwrap();
    let db = StateDB::open(&tmp.path().join("state.db")).unwrap();
    db.set_media("s", "m", "pending", "p", "r", None, None)
        .unwrap();
    db.mark_failed("s", "m", "connexion coupée").unwrap();

    let row = db.get_media("s", "m").unwrap().unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.error.as_deref(), Some("connexion coupée"));
}

#[test]
fn state_chunk_batching_is_visible_on_same_connection() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("state.db");
    let db = StateDB::open(&db_path).unwrap();

    for index in 0..200usize {
        db.mark_chunk("s", "m", index, index as u64 * 10, index as u64 * 10 + 9)
            .unwrap();
    }

    let rows = db.done_chunks("s", "m").unwrap();
    assert_eq!(rows.len(), 200);
    assert_eq!(rows[0], (0, 0, 9));
    assert_eq!(rows[199], (199, 1990, 1999));

    db.flush().unwrap();
    drop(db);

    let db = StateDB::open(&db_path).unwrap();
    assert_eq!(db.done_chunks("s", "m").unwrap().len(), 200);
}

#[test]
fn state_mark_done_flushes_pending_chunks() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("state.db");
    let db = StateDB::open(&db_path).unwrap();

    db.set_media("s", "m", "partial", "p", "r", Some(10), Some(10))
        .unwrap();
    db.mark_chunk("s", "m", 0, 0, 9).unwrap();
    db.mark_done("s", "m", "r", Some(10)).unwrap();

    let db2 = StateDB::open(&db_path).unwrap();
    assert!(db2.is_done("s", "m").unwrap());
    assert_eq!(db2.done_chunks("s", "m").unwrap(), vec![(0, 0, 9)]);
}

#[test]
fn state_clear_chunks_removes_everything() {
    let tmp = tempdir().unwrap();
    let db = StateDB::open(&tmp.path().join("state.db")).unwrap();
    db.mark_chunk("s", "m", 0, 0, 9).unwrap();
    db.mark_chunk("s", "m", 1, 10, 19).unwrap();
    db.flush().unwrap();
    assert_eq!(db.done_chunks("s", "m").unwrap().len(), 2);

    db.clear_chunks("s", "m").unwrap();
    assert!(db.done_chunks("s", "m").unwrap().is_empty());
}

#[test]
fn state_hashes_are_persisted_for_dedupe() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("state.db");
    let hash = "a".repeat(64);
    let other = "b".repeat(64);

    {
        let db = StateDB::open(&db_path).unwrap();
        db.add_hash(&hash, "dir/a.jpg", 123).unwrap();
        assert_eq!(db.has_hash(&hash).unwrap().as_deref(), Some("dir/a.jpg"));
        assert_eq!(db.has_hash(&other).unwrap(), None);
    }

    let db = StateDB::open(&db_path).unwrap();
    assert_eq!(db.has_hash(&hash).unwrap().as_deref(), Some("dir/a.jpg"));
}

#[test]
fn state_in_memory_database_works() {
    let db = StateDB::open_in_memory().unwrap();
    db.set_media("s", "m", "pending", "p", "r", None, None)
        .unwrap();
    db.mark_done("s", "m", "r", None).unwrap();
    assert!(db.is_done("s", "m").unwrap());
}

#[test]
fn log_manager_masks_signed_urls() {
    let tmp = tempdir().unwrap();
    let logs = LogManager::new(&LogConfig::default(), tmp.path());
    logs.log_global(
        "INFO",
        None,
        "GET https://cdn.example/x.mp4?token=SECRETVALUE",
    );

    let log_dir = tmp.path().join("logs");
    let file = fs::read_dir(&log_dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("grabber_"))
        })
        .expect("fichier de log global");

    let content = fs::read_to_string(file).unwrap();
    assert!(!content.contains("SECRETVALUE"));
    assert!(content.contains("x.mp4?<1 params masqués>"));
}

#[test]
fn log_manager_task_file_masks_signed_urls() {
    let tmp = tempdir().unwrap();
    let logs = LogManager::new(&LogConfig::default(), tmp.path());
    let task = logs.task_logger("site:1");
    task.info("GET https://cdn.example/y.jpg?sig=SECRET2");

    let task_file = tmp.path().join("logs").join("tasks").join("site_1.log");
    assert!(task_file.is_file());
    let content = fs::read_to_string(task_file).unwrap();
    assert!(!content.contains("SECRET2"));
    assert!(content.contains("y.jpg?<1 params masqués>"));
}
