use crate::core::app_controller::CoreOp;
use crate::util::error::Result;
use tauri::{command, AppHandle, Manager, State};

#[command]
pub async fn get_status(
    app: AppHandle,
    state: State<'_, crate::AppState>,
) -> Result<serde_json::Value> {
    #[cfg(mobile)]
    {
        let _ = &state;
        return crate::mobile_vpn::status_json(&app);
    }
    #[cfg(not(mobile))]
    {
        let _ = &app;
        let core_guard = state.core_manager.get();
        if let Some(core) = core_guard.as_ref() {
            Ok(core.get_status().await)
        } else {
            let config = state.config_manager.lock().unwrap().get_config();
            let expected_proxy =
                crate::proxy::system_proxy::managed_proxy_config(config.general.mixed_port);
            let system_proxy_active = crate::proxy::system_proxy::get_system_proxy()
                .ok()
                .map(|actual| actual.enabled && actual.address == expected_proxy.address);
            Ok(serde_json::json!({
                "running": false,
                "status": "stopped",
                "system_proxy_active": system_proxy_active,
                "tun_active": null,
            }))
        }
    }
}

#[command]
pub async fn start_core(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(mobile)]
    {
        let _ = &state;
        return crate::mobile_vpn::start(&app).await;
    }
    #[cfg(not(mobile))]
    {
        state.controller.core_op(&app, CoreOp::Start).await
    }
}

#[command]
pub async fn stop_core(app: AppHandle) -> Result<()> {
    #[cfg(mobile)]
    {
        return crate::mobile_vpn::stop(&app).await;
    }
    #[cfg(not(mobile))]
    {
        let state = app.state::<crate::AppState>();
        state.controller.stop_core_and_sync_proxy(&app).await
    }
}

#[command]
pub async fn restart_core(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(mobile)]
    {
        let _ = &state;
        return crate::mobile_vpn::restart(&app).await;
    }
    #[cfg(not(mobile))]
    {
        state.controller.core_op(&app, CoreOp::Restart).await
    }
}

#[command]
pub async fn reload_config(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(mobile)]
    {
        let _ = &state;
        return crate::mobile_vpn::restart(&app).await;
    }
    #[cfg(not(mobile))]
    {
        state.controller.core_op(&app, CoreOp::Reload).await
    }
}
