use tauri::{command, AppHandle, Manager};

use crate::util::error::Result;

#[command]
pub async fn start_log_stream(app: AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();

    if let Some(handle) = state.log_stream.lock().unwrap().take() {
        handle.abort();
    }

    let (controller, secret) = {
        let cfg = state.config_manager.lock().unwrap().get_config();
        let addr = state
            .core_manager
            .get()
            .map(|c| c.controller_addr())
            .unwrap_or_else(|| cfg.proxy.external_controller.clone());
        (addr, cfg.proxy.secret.clone())
    };

    let handle = crate::core::logs::spawn_log_stream(app.clone(), &controller, &secret);
    *state.log_stream.lock().unwrap() = Some(handle);
    Ok(())
}

#[command]
pub async fn stop_log_stream(app: AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    if let Some(handle) = state.log_stream.lock().unwrap().take() {
        handle.abort();
    }
    Ok(())
}
