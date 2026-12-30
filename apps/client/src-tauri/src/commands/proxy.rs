use tauri::{command, AppHandle, Manager};

use crate::util::error::Result;

#[command]
pub async fn set_system_proxy(app: AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_system_proxy(&app, enable).await
}

#[command]
pub async fn set_tun_mode(app: AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_tun(&app, enable).await
}

/// 显式携带当前数据目录：新实例必须沿用同一个 `Data/`（便携包靠
#[command]
pub fn relaunch_for_tun(app: AppHandle) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(&app).ok();
    crate::util::elevation::relaunch_elevated(true, data_dir.as_deref())?;
    app.exit(0);
    Ok(())
}

#[command]
pub fn relaunch_for_protection(app: AppHandle) -> Result<()> {
    #[cfg(windows)]
    {
        let data_dir = crate::util::paths::get_app_data_dir(&app).ok();
        crate::util::elevation::relaunch_elevated(false, data_dir.as_deref())?;
        app.exit(0);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err(crate::util::error::Error::InvalidState(
            "Administrator relaunch for persistent protection is only available on Windows"
                .to_string(),
        ))
    }
}

#[command]
pub async fn set_proxy_mode(app: AppHandle, mode: String) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_proxy_mode(&app, &mode).await
}

#[command]
pub async fn test_proxy_latency(
    state: tauri::State<'_, crate::AppState>,
    group: String,
    url: Option<String>,
) -> Result<Vec<serde_json::Value>> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.test_proxy_latency(group, url).await
    } else {
        Err(crate::util::error::Error::InvalidState(
            "Core not initialized".to_string(),
        ))
    }
}

#[command]
pub async fn test_node_health(
    state: tauri::State<'_, crate::AppState>,
    node: String,
) -> Result<crate::core::node_health::NodeHealthSummary> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.probe_node_health(node).await
    } else {
        Err(crate::util::error::Error::InvalidState(
            "Core not initialized".to_string(),
        ))
    }
}

#[command]
pub fn get_node_health(
    state: tauri::State<'_, crate::AppState>,
    nodes: Option<Vec<String>>,
) -> Vec<crate::core::node_health::NodeHealthSummary> {
    let core_guard = state.core_manager.get();
    core_guard
        .as_ref()
        .map(|core| core.get_node_health(nodes.as_deref()))
        .unwrap_or_default()
}

#[command]
pub async fn get_proxy_groups(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<serde_json::Value>> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.get_proxy_groups().await
    } else {
        Ok(vec![])
    }
}

#[command]
pub async fn select_proxy_group(
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
    group: String,
    proxy: String,
) -> Result<()> {
    {
        let core_guard = state.core_manager.get();
        match core_guard.as_ref() {
            Some(core) => core.select_proxy_group(group, proxy).await?,
            None => {
                return Err(crate::util::error::Error::InvalidState(
                    "Core not initialized".to_string(),
                ))
            }
        }
    }
    crate::core::runtime::refresh_tray(&app).await
}
