use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use media_grabber_lib::config::AppConfig;
use media_grabber_lib::error::AppError;
use media_grabber_lib::logging::LogManager;
use media_grabber_lib::manager::{DownloadManager, EventCb, Summary};
use media_grabber_lib::models::MediaItem;
use media_grabber_lib::sites::ExtractOptions;
use media_grabber_lib::state::StateDB;
use media_grabber_lib::utils::sanitize_url;

const TICKER_S: u64 = 5;

#[derive(Debug, Parser)]
#[command(
    name = "media-grabber-cli",
    version,
    about = "Téléchargeur de médias multi-sites : morceaux Range parallèles, reprise, dédoublonnage, meilleure qualité automatique.",
    arg_required_else_help = true
)]
struct Args {
    /// URL(s) : page vidéo, page modèle (galerie), ou album
    #[arg(value_name = "URLS", required = true)]
    urls: Vec<String>,

    /// Fichier de configuration TOML
    #[arg(long, default_value = "config.toml", value_name = "FICHIER")]
    config: String,

    /// Dossier de destination (défaut : storage.base_dir)
    #[arg(long, value_name = "DOSSIER")]
    dest: Option<String>,

    /// Analyser et lister sans télécharger
    #[arg(long)]
    dry_run: bool,

    /// Limiter le nombre de médias téléchargés
    #[arg(long, value_name = "N")]
    limit: Option<usize>,

    /// Limiter les pages de galerie scannées (sécurité)
    #[arg(long, value_name = "N")]
    max_pages: Option<usize>,

    /// Ignorer les albums
    #[arg(long)]
    no_albums: bool,

    /// Ignorer les vidéos
    #[arg(long)]
    no_videos: bool,

    /// Téléchargements simultanés (défaut : config)
    #[arg(long, alias = "max-downloads", value_name = "N")]
    downloads: Option<usize>,

    /// Taille d'un morceau en Mo (défaut : config)
    #[arg(long, alias = "chunk-size-mb", value_name = "MO")]
    chunk_mb: Option<f64>,

    /// Morceaux simultanés par fichier (défaut : config)
    #[arg(long, value_name = "N")]
    chunks_per_file: Option<usize>,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args = Args::parse();
    match run(args).await {
        Ok(code) => std::process::ExitCode::from(code),
        Err(err) => {
            eprintln!("\nErreur : {err}");
            std::process::ExitCode::from(1)
        }
    }
}

async fn run(args: Args) -> Result<u8, AppError> {
    let mut cfg = AppConfig::load(Some(Path::new(&args.config)));
    if let Some(value) = args.downloads.filter(|value| *value > 0) {
        cfg.download.override_downloads(value);
    }
    if let Some(value) = args
        .chunk_mb
        .filter(|value| *value > 0.0 && value.is_finite())
    {
        cfg.download.override_chunk_size_mb(value);
    }
    if let Some(value) = args.chunks_per_file.filter(|value| *value > 0) {
        cfg.download.override_chunks_per_file(value);
    }

    let base_dir = match args.dest.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => absolute_path(raw),
        _ => absolute_path(&cfg.storage.base_dir),
    };

    let options = ExtractOptions {
        include_videos: !args.no_videos,
        include_albums: !args.no_albums,
        max_pages: args.max_pages,
        on_items: None,
    };

    if args.dry_run {
        let state = Arc::new(StateDB::open_in_memory()?);
        let logs = LogManager::noop();
        let manager = DownloadManager::new(
            cfg,
            base_dir.clone(),
            base_dir.clone(),
            state,
            logs,
            Some(make_printer()),
        )?;
        let items = manager.collect(&args.urls, &options).await?;
        print_dry_run(&items, args.limit);
        return Ok(0);
    }

    std::fs::create_dir_all(&base_dir)?;
    let logs = LogManager::new(&cfg.log, &base_dir);
    let log_dir = cfg.log.dir.clone();
    let state_path = base_dir.join(".grabber").join("state.db");
    let state = Arc::new(StateDB::open(&state_path)?);
    let manager = Arc::new(DownloadManager::new(
        cfg,
        base_dir.clone(),
        base_dir.clone(),
        state,
        Arc::clone(&logs),
        Some(make_printer()),
    )?);

    logs.log_global(
        "INFO",
        None,
        &format!("media-grabber démarré | dest={}", base_dir.display()),
    );

    let cancel = CancellationToken::new();
    let cancel_on_signal = cancel.clone();
    let download = manager.download_streaming(args.urls.clone(), options, args.limit, cancel);
    tokio::pin!(download);

    let mut ticker = tokio::time::interval(Duration::from_secs(TICKER_S));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;

    let mut interrupted = false;
    let result = loop {
        tokio::select! {
            res = &mut download => break res,
            _ = ticker.tick() => {
                let snap = manager.state_snapshot();
                if snap.active > 0 {
                    println!(
                        "   … {} en cours | {} | {:.2} Mo/s | {} terminé(s)",
                        snap.active,
                        fmt_bytes(snap.bytes),
                        snap.speed_bps / 1024.0 / 1024.0,
                        snap.done
                    );
                }
            }
            signal = tokio::signal::ctrl_c(), if !interrupted => {
                if signal.is_ok() {
                    interrupted = true;
                    println!("\nInterruption utilisateur.");
                    cancel_on_signal.cancel();
                }
            }
        }
    };

    match result {
        Ok(summary) => {
            print_summary(&summary, &base_dir, &log_dir);
            Ok(if summary.failed == 0 { 0 } else { 2 })
        }
        Err(AppError::Cancelled) => {
            println!("\nTransfert arrêté — relance la commande pour reprendre.");
            Ok(130)
        }
        Err(err) => Err(err),
    }
}

fn make_printer() -> EventCb {
    Arc::new(|kind: &str, item: Option<&MediaItem>, data: Value| {
        let int = |key: &str| data.get(key).and_then(Value::as_u64).unwrap_or(0);
        let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or("");
        match kind {
            "extract_start" => {
                println!("[SCAN] {}", sanitize_url(text("url")));
            }
            "extract_done" => {
                println!(
                    "[SCAN] -> {} média(s) trouvé(s) : {}",
                    int("found"),
                    text("note")
                );
            }
            "item_start" => {
                if let Some(it) = item {
                    println!("[{}/{}] ▶ {}", int("index"), int("total"), it.rel_path());
                }
            }
            "item_done" => {
                if let Some(it) = item {
                    let duration = data
                        .get("duration_s")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let bytes = int("bytes");
                    let speed = if duration > 0.0 {
                        bytes as f64 / duration / 1024.0 / 1024.0
                    } else {
                        0.0
                    };
                    println!(
                        "[{}/{}] ✔ {} — {} en {:.1}s ({:.2} Mo/s)",
                        int("index"),
                        int("total"),
                        it.rel_path(),
                        fmt_bytes(bytes),
                        duration,
                        speed
                    );
                }
            }
            "item_skip" => {
                println!("     ↷ déjà téléchargé : {}", text("rel_path"));
            }
            "item_fail" => {
                if let Some(it) = item {
                    println!(
                        "[{}/{}] ✘ {} — {}",
                        int("index"),
                        int("total"),
                        it.rel_path(),
                        text("error")
                    );
                }
            }
            _ => {}
        }
    })
}

fn print_dry_run(items: &[MediaItem], limit: Option<usize>) {
    let shown = match limit {
        Some(value) => &items[..items.len().min(value)],
        None => items,
    };
    println!("\n=== {} média(s) trouvé(s) — dry-run ===", items.len());
    for it in shown {
        let label = match it.media_type.as_str() {
            "video" => "VIDÉO".to_string(),
            "image" => "IMAGE".to_string(),
            other => other.to_uppercase(),
        };
        println!("  [{:<6}] {:<30} -> {}", label, it.media_id, it.rel_path());
        println!("           page : {}", sanitize_url(&it.page_url));
    }
    if let Some(value) = limit {
        if value < items.len() {
            println!("  (limités à {value} au téléchargement)");
        }
    }
}

fn print_summary(summary: &Summary, base_dir: &Path, log_dir: &str) {
    println!("\n================ RÉSUMÉ ================");
    println!("  média(s) trouvés    : {}", summary.found);
    println!(
        "  téléchargés        : {} ({})",
        summary.downloaded,
        fmt_bytes(summary.bytes_downloaded)
    );
    println!("  déjà présents      : {}", summary.skipped);
    println!("  échecs             : {}", summary.failed);
    println!("  durée              : {:.1}s", summary.duration_s);
    for (key, err) in summary.failures.iter().take(10) {
        let short: String = err.chars().take(160).collect();
        println!("    ✘ {key} : {short}");
    }
    println!(
        "\n  Logs détaillés : {} (global + un fichier par média dans tasks/)",
        base_dir.join(log_dir).display()
    );
    println!("========================================");
}

fn fmt_bytes(n: u64) -> String {
    let mut value = n as f64;
    for unit in ["o", "Ko", "Mo", "Go", "To"] {
        if value < 1024.0 || unit == "To" {
            return format!("{value:.1} {unit}").replace('.', ",");
        }
        value /= 1024.0;
    }
    format!("{value:.1} To")
}

fn absolute_path(raw: &str) -> PathBuf {
    let path = PathBuf::from(raw.trim());
    if path.is_absolute() {
        return path;
    }
    std::path::absolute(&path).unwrap_or(path)
}
