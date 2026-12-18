pub mod chunk_engine;
pub mod commands;
pub mod config;
pub mod error;
pub mod hashing;
pub mod http_client;
pub mod logging;
pub mod manager;
pub mod models;
pub mod presets;
pub mod sites;
pub mod state;
pub mod updater;
pub mod user_settings;
pub mod utils;

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};
use tauri_plugin_notification::NotificationExt;

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn setup_tray(app: &tauri::App, backend: Arc<commands::AppBackend>) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "Ouvrir Media Grabber", true, None::<&str>)?;
    let folder_item =
        MenuItem::with_id(app, "open_folder", "Ouvrir le dossier", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quitter", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &folder_item, &separator, &quit_item])?;

    let mut builder = TrayIconBuilder::with_id(commands::TRAY_ID)
        .tooltip("Media Grabber")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "open_folder" => {
                let _ = backend.open_destination_folder();
            }
            "quit" => {
                backend.cancel_active();
                backend.flush();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => show_main_window(tray.app_handle()),
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}

pub fn run() {
    let backend = Arc::new(commands::AppBackend::new());
    let close_backend = Arc::clone(&backend);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Arc::clone(&backend))
        .setup(move |app| {
            setup_tray(app, Arc::clone(&backend))?;
            commands::spawn_state_ticker(app.handle().clone(), Arc::clone(&backend));
            updater::spawn_auto_updater(app.handle().clone(), Arc::clone(&backend));
            Ok(())
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && close_backend.is_running() {
                    api.prevent_close();
                    let _ = window.hide();
                    let _ = window
                        .app_handle()
                        .notification()
                        .builder()
                        .title("Media Grabber")
                        .body("Transfert en cours en arrière-plan. Cliquez sur l'icône dans la barre des tâches pour rouvrir.")
                        .show();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::start_download,
            commands::stop_download,
            commands::update_config,
            commands::set_destination,
            commands::open_folder,
            updater::check_and_install_update
        ])
        .run(tauri::generate_context!())
        .expect("échec du démarrage de Media Grabber");
}
