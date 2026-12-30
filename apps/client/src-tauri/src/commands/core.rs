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
pub async fn get_security_status(
    app: AppHandle,
    state: State<'_, crate::AppState>,
) -> Result<clashedge_core::security::SecurityStatus> {
    let config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();
    let tun_active = crate::security::tun_active(&app).await;
    Ok(crate::security::status_for(&app, &config, tun_active))
}

#[command]
pub async fn start_core(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(mobile)]
    {
        return state
            .controller
            .mobile_lifecycle(&app, crate::core::app_controller::MobileLifecycleOp::Start)
            .await;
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
        let state = app.state::<crate::AppState>();
        return state
            .controller
            .mobile_lifecycle(&app, crate::core::app_controller::MobileLifecycleOp::Stop)
            .await;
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
        return state
            .controller
            .mobile_lifecycle(
                &app,
                crate::core::app_controller::MobileLifecycleOp::Restart,
            )
            .await;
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
        return state
            .controller
            .mobile_lifecycle(&app, crate::core::app_controller::MobileLifecycleOp::Reload)
            .await;
    }
    #[cfg(not(mobile))]
    {
        state.controller.core_op(&app, CoreOp::Reload).await
    }
}
