use clashedge_core::security::{
    build_security_status, KillSwitchBackendStatus, SecurityRuntimeFacts, SecurityStatus,
};
use tauri::{AppHandle, Manager};

use crate::config::model::Config;

pub fn kill_switch_backend_status() -> KillSwitchBackendStatus {
    KillSwitchBackendStatus::not_installed(
        "Kill switch enforcement is not available on this platform",
    )
}

pub async fn tun_active(app: &AppHandle) -> bool {
    #[cfg(mobile)]
    {
        tauri_plugin_vpn::status(app)
            .map(|status| status.running)
            .unwrap_or(false)
    }
    #[cfg(not(mobile))]
    {
        let state = app.state::<crate::AppState>();
        let Some(core) = state.core_manager.get() else {
            return false;
        };
        if !core.is_running() {
            return false;
        }
        core.get_tun_enable().await.unwrap_or(false)
    }
}

pub fn status_for(config: &Config, tun_active: bool) -> SecurityStatus {
    build_security_status(
        config,
        SecurityRuntimeFacts {
            kill_switch: kill_switch_backend_status(),
            tun_active,
        },
    )
}
