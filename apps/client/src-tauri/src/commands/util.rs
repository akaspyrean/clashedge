use crate::util::error::Result;
use tauri::{command, Emitter, Manager};

#[command]
pub async fn open_data_dir(app: tauri::AppHandle) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    crate::util::paths::open_in_explorer(&data_dir)
}

#[command]
pub async fn open_logs_dir(app: tauri::AppHandle) -> Result<()> {
    let logs_dir = crate::util::paths::get_logs_dir(&app)?;
    crate::util::paths::open_in_explorer(&logs_dir)
}

#[command]
pub fn get_app_version() -> String {
    crate::update::current_version().to_string()
}

#[command]
pub fn is_autostart() -> bool {
    std::env::args().any(|a| a == "--clash-edge-autostart")
}

#[command]
pub fn get_autostart() -> Result<bool> {
    crate::util::autostart::get_autostart()
}

#[command]
pub async fn set_autostart(app: tauri::AppHandle, enable: bool) -> Result<()> {
    crate::util::autostart::set_autostart(enable)?;
    crate::core::runtime::refresh_tray(&app).await?;
    let _ = app.emit("autostart-changed", serde_json::json!({ "enable": enable }));
    Ok(())
}

#[command]
pub fn get_supported_locales() -> Vec<String> {
    crate::i18n::loader::supported_locales()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[command]
pub fn set_window_background(app: tauri::AppHandle, dark: bool) -> Result<()> {
    #[cfg(desktop)]
    {
        if let Some(window) = app.get_webview_window("main") {
            let (r, g, b, a) = if dark {
                crate::design_tokens::WINDOW_BG_DARK
            } else {
                crate::design_tokens::WINDOW_BG_LIGHT
            };
            window.set_background_color(Some(tauri::window::Color(r, g, b, a)))?;
            window.set_theme(Some(if dark {
                tauri::Theme::Dark
            } else {
                tauri::Theme::Light
            }))?;
        }
    }
    #[cfg(not(desktop))]
    let _ = (app, dark);
    Ok(())
}

#[command]
pub async fn set_locale(app: tauri::AppHandle, locale: String) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.set_locale(&app, locale).await
}

#[command]
pub fn get_i18n_messages(locale: String) -> Result<serde_json::Value> {
    let table = crate::i18n::loader::messages_for_locale(&locale);
    Ok(serde_json::to_value(table)?)
}
