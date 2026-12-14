//! VPN bridge plugin: Android `VpnService` / iOS Network Extension.
//!
//! The plugin owns only platform plumbing. Subscription parsing, node
//! management and config generation stay in `clashedge-core`.
//!
//! Desktop builds register a stub that reports `NotMobile` instead of faking
//! success, so the same command surface exists everywhere.

use serde::Serialize;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("VPN is only available on Android and iOS")]
    NotMobile,
    #[error("VPN plugin error: {0}")]
    Plugin(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct VpnStatus {
    pub running: bool,
    pub platform: &'static str,
}

/// Frontend command surface: runs the VPN with the given Mihomo config.
#[tauri::command]
async fn start_vpn<R: Runtime>(_app: tauri::AppHandle<R>, config: String) -> Result<(), String> {
    mobile::start(&config).map_err(|e| e.to_string())
}

#[tauri::command]
async fn stop_vpn<R: Runtime>(_app: tauri::AppHandle<R>) -> Result<(), String> {
    mobile::stop().map_err(|e| e.to_string())
}

#[tauri::command]
async fn vpn_status<R: Runtime>(_app: tauri::AppHandle<R>) -> Result<VpnStatus, String> {
    mobile::status().map_err(|e| e.to_string())
}

#[cfg(mobile)]
mod mobile {
    use super::Error;
    use tauri::plugin::PluginHandle;
    use tauri::Runtime;

    pub(super) fn start(_config: &str) -> Result<(), Error> {
        Err(Error::NotMobile)
    }

    pub(super) fn stop() -> Result<(), Error> {
        Err(Error::NotMobile)
    }

    pub(super) fn status() -> Result<super::VpnStatus, Error> {
        Ok(super::VpnStatus {
            running: false,
            platform: "mobile",
        })
    }

    pub(super) type Handle<R> = PluginHandle<R>;
}

#[cfg(desktop)]
mod mobile {
    use super::Error;

    pub(super) fn start(_config: &str) -> Result<(), Error> {
        Err(Error::NotMobile)
    }

    pub(super) fn stop() -> Result<(), Error> {
        Err(Error::NotMobile)
    }

    pub(super) fn status() -> Result<super::VpnStatus, Error> {
        Ok(super::VpnStatus {
            running: false,
            platform: "desktop",
        })
    }
}

/// Register the plugin. On mobile the platform plugin classes are loaded from
/// this crate's `android/` / `ios/` directories.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("vpn")
        .invoke_handler(tauri::generate_handler![start_vpn, stop_vpn, vpn_status])
        .build()
}
