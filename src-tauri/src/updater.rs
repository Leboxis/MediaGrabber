use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::UpdaterExt;

use crate::commands::AppBackend;

pub const UPDATE_EVENT: &str = "grabber://update";

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatus {
    pub status: String,
    pub version: Option<String>,
    pub error: Option<String>,
}

fn emit_update(app: &AppHandle, status: &str, version: Option<String>, error: Option<String>) {
    let _ = app.emit(
        UPDATE_EVENT,
        UpdateStatus {
            status: status.to_string(),
            version,
            error,
        },
    );
}

async fn run_update(
    app: &AppHandle,
    backend: &AppBackend,
    automatic: bool,
) -> Result<UpdateStatus, String> {
    if !automatic && backend.is_running() {
        return Err("Impossible de mettre à jour pendant un transfert en cours".to_string());
    }

    let updater = app
        .updater()
        .map_err(|e| format!("updater indisponible : {e}"))?;
    let Some(update) = updater
        .check()
        .await
        .map_err(|e| format!("vérification de mise à jour impossible : {e}"))?
    else {
        let res = UpdateStatus {
            status: "up_to_date".to_string(),
            version: None,
            error: None,
        };
        if !automatic {
            let _ = app.emit(UPDATE_EVENT, res.clone());
        }
        return Ok(res);
    };

    let version = update.version.clone();
    emit_update(app, "downloading", Some(version.clone()), None);

    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|e| format!("téléchargement de la mise à jour impossible : {e}"))?;

    if backend.is_running() {
        let deferred = UpdateStatus {
            status: "deferred".to_string(),
            version: Some(version),
            error: None,
        };
        let _ = app.emit(UPDATE_EVENT, deferred.clone());
        return Ok(deferred);
    }

    emit_update(app, "installing", Some(version.clone()), None);
    backend.flush();
    update
        .install(bytes)
        .map_err(|e| format!("installation de la mise à jour impossible : {e}"))?;

    app.restart();
}

pub fn spawn_auto_updater(app: AppHandle, backend: Arc<AppBackend>) {
    if cfg!(debug_assertions) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        if let Err(err) = run_update(&app, &backend, true).await {
            emit_update(&app, "error", None, Some(err));
        }
    });
}

#[tauri::command]
pub async fn check_and_install_update(
    app: AppHandle,
    backend: State<'_, Arc<AppBackend>>,
) -> Result<UpdateStatus, String> {
    run_update(&app, backend.inner(), false).await
}
