// src-tauri/src/mobile_vpn.rs
//! Mobile VPN runtime bridge (Android `VpnService`, iOS Network Extension).
//!
//! Mobile platforms have no external mihomo process: the tunnel service owns
//! the TUN fd (Android) or packet flow (iOS) and the embedded Mihomo core runs
//! inside it. This module maps the existing core command surface onto that
//! service so the shared UI keeps one start/stop/status contract everywhere.
//!
//! Everything here is mobile-only; desktop builds keep the process-based
//! [`crate::core::manager::CoreManager`] path untouched.

#![cfg(mobile)]

use std::time::Duration;

use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use crate::core::link_health::LinkHealth;
use crate::core::manager::CoreStatus;
use crate::util::error::{Error, Result};

/// How long the TUN + Mihomo core may take to come up before the command fails.
const START_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_POLL: Duration = Duration::from_millis(300);

fn vpn_status(app: &AppHandle) -> Result<tauri_plugin_vpn::VpnStatus> {
    tauri_plugin_vpn::status(app).map_err(|error| Error::Other(error.to_string()))
}

/// Start the VPN if it is not already serving.
pub async fn start(app: &AppHandle) -> Result<()> {
    if vpn_status(app)?.running {
        return Ok(());
    }
    // The service may have died since the last poll; do not let a stale
    // Running projection drive the maintenance paths below.
    project_core_status(app, false);

    let state = app.state::<crate::AppState>();
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let mut config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();

    // The VpnService already owns a TUN device: mihomo must consume the
    // injected fd instead of creating a second interface.
    config.tun.enable = true;

    crate::core::spawn::ensure_rule_files(&data_dir);
    crate::core::spawn::ensure_geodata(&data_dir);
    ensure_shared_assets(app, &data_dir).await;

    // Same merged node pool and runtime generator as the desktop core.
    let (yaml, _) = crate::core::spawn::runtime_config_yaml(&data_dir, &config)?;

    // Android per-app routing is a VpnService concern, not a mihomo one.
    // `allow` and `disallow` are mutually exclusive in the Android builder, so
    // only one list is ever sent (normalized by the shared core).
    let (allowed_apps, disallowed_apps) = match config.per_app.route() {
        clashedge_core::contracts::configuration::AppRoute::Allow(packages) => {
            (packages, Vec::new())
        }
        clashedge_core::contracts::configuration::AppRoute::Disallow(packages) => {
            (Vec::new(), packages)
        }
        clashedge_core::contracts::configuration::AppRoute::All => (Vec::new(), Vec::new()),
    };

    tauri_plugin_vpn::start_with_apps(
        app,
        yaml,
        data_dir.to_string_lossy().into_owned(),
        allowed_apps,
        disallowed_apps,
    )
    .map_err(|error| Error::Other(error.to_string()))?;

    let deadline = tokio::time::Instant::now() + START_TIMEOUT;
    loop {
        let status = vpn_status(app)?;
        if status.running {
            info!("Android VPN started; mihomo core is serving");
            project_core_status(app, true);
            spawn_link_probe(app.clone());
            return Ok(());
        }
        if let Some(error) = status.error {
            return Err(Error::Other(format!("VPN core failed to start: {}", error)));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Other(
                "VPN did not become ready in time; check the VPN permission and logs".to_string(),
            ));
        }
        tokio::time::sleep(STATUS_POLL).await;
    }
}

/// Best-effort population of the signed rule set and geodata *before* the
/// tunnel takes over routing. Without this first run would hand mihomo a
/// placeholder rule set and force it to download geodata through a tunnel that
/// is not serving yet.
async fn ensure_shared_assets(app: &AppHandle, data_dir: &std::path::Path) {
    if rules_need_update(data_dir) {
        match tokio::time::timeout(
            Duration::from_secs(60),
            crate::geodata::rules::update_rules(app),
        )
        .await
        {
            Ok(Ok(outcome)) => info!("Android rule set ready: {}", outcome.version),
            Ok(Err(error)) => warn!("Android rule update skipped: {}", error),
            Err(_) => warn!("Android rule update timed out; starting with current files"),
        }
        crate::core::spawn::ensure_rule_files(data_dir);
    }

    if geodata_missing(data_dir) {
        match tokio::time::timeout(
            Duration::from_secs(120),
            crate::geodata::updater::update_geodata(app),
        )
        .await
        {
            Ok(Ok(_)) => info!("Android geodata ready"),
            Ok(Err(error)) => warn!("Android geodata update skipped: {}", error),
            Err(_) => warn!("Android geodata update timed out; mihomo may fetch the rest"),
        }
    }
}

fn rules_need_update(data_dir: &std::path::Path) -> bool {
    crate::config::model::BUILTIN_RULE_SETS.iter().any(|name| {
        let path = data_dir.join("rules").join(format!("{}.yaml", name));
        match std::fs::read_to_string(&path) {
            Ok(content) => content.contains("clashedge-placeholder.invalid"),
            Err(_) => true,
        }
    })
}

fn geodata_missing(data_dir: &std::path::Path) -> bool {
    ["GeoIP.dat", "GeoSite.dat", "Country.mmdb"]
        .iter()
        .any(|name| !data_dir.join(name).is_file())
}

/// Stop the VPN and wait until the service has released the TUN.
pub async fn stop(app: &AppHandle) -> Result<()> {
    tauri_plugin_vpn::stop(app).map_err(|error| Error::Other(error.to_string()))?;
    let deadline = tokio::time::Instant::now() + STOP_TIMEOUT;
    loop {
        if !vpn_status(app)?.running {
            project_core_status(app, false);
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Other("VPN service did not stop in time".to_string()));
        }
        tokio::time::sleep(STATUS_POLL).await;
    }
}

/// Restart only when the VPN is currently serving (config changes must apply
/// to a live tunnel, but a stopped product must stay stopped).
pub async fn restart(app: &AppHandle) -> Result<()> {
    if !vpn_status(app)?.running {
        return Ok(());
    }
    stop(app).await?;
    start(app).await
}

/// Keep `CoreManager`'s status projection in step with the VPN service so
/// controller paths (reload, profile activation) do not see a stopped core.
fn project_core_status(app: &AppHandle, running: bool) {
    let state = app.state::<crate::AppState>();
    let Some(core) = state.core_manager.get() else {
        return;
    };
    let current = core.status();
    if running {
        if current != CoreStatus::Running {
            core.set_runtime_status(CoreStatus::Running);
        }
    } else if matches!(current, CoreStatus::Running | CoreStatus::Starting) {
        core.set_runtime_status(CoreStatus::Stopped);
    }
}

/// `get_status` payload for Android, matching the desktop JSON shape plus the
/// VPN channel flags the shared UI uses to hide desktop-only switches.
pub fn status_json(app: &AppHandle) -> Result<serde_json::Value> {
    let status = vpn_status(app)?;
    project_core_status(app, status.running);
    let link = app.state::<crate::AppState>().link_health.get();
    Ok(serde_json::json!({
        "running": status.running,
        "status": if status.running { "running" } else { "stopped" },
        "version": null,
        "link": link.as_str(),
        "vpn_supported": true,
        "vpn_running": status.running,
        "vpn_error": status.error,
    }))
}

/// One real chain probe after startup, in the background: fills the link
/// health cache that the patrol cannot compute on Android (it needs a child
/// process). Adds a single request, never blocks the start command.
fn spawn_link_probe(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let state = app.state::<crate::AppState>();
        let Some(core) = state.core_manager.get() else {
            return;
        };
        match core.probe_tun_connectivity().await {
            Ok(true) => state.link_health.set(LinkHealth::Healthy),
            Ok(false) => state.link_health.set(LinkHealth::Unknown),
            Err(error) => {
                warn!("Android proxy-chain probe failed: {}", error);
                state.link_health.set(LinkHealth::Degraded);
            }
        }
    });
}
