#![cfg(mobile)]

use std::sync::OnceLock;
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tracing::{info, warn};

use crate::core::link_health::LinkHealth;
use crate::core::manager::CoreStatus;
use crate::util::error::{Error, Result};

const START_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_POLL: Duration = Duration::from_millis(300);

static VPN_OP: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static START_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy)]
pub struct StartToken(u64);

pub fn begin_start_request() -> StartToken {
    StartToken(START_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1)
}

pub fn cancel_pending_start() {
    START_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// profile/config transaction can otherwise race the plugin and restart (or
fn lifecycle_lock() -> &'static tokio::sync::Mutex<()> {
    VPN_OP.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn vpn_status(app: &AppHandle) -> Result<tauri_plugin_vpn::VpnStatus> {
    tauri_plugin_vpn::status(app).map_err(|error| Error::Other(error.to_string()))
}

pub async fn prepare_start(app: &AppHandle) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    crate::core::spawn::ensure_rule_files(&data_dir);
    crate::core::spawn::ensure_geodata(&data_dir);
    ensure_shared_assets(app, &data_dir).await;
    Ok(())
}

pub async fn start_prepared(app: &AppHandle, token: StartToken) -> Result<()> {
    let _guard = lifecycle_lock().lock().await;
    ensure_request_current(token)?;
    start_locked(app).await
}

pub fn ensure_request_current(token: StartToken) -> Result<()> {
    if START_GENERATION.load(std::sync::atomic::Ordering::SeqCst) != token.0 {
        return Err(Error::InvalidState(
            "VPN start request was superseded".to_string(),
        ));
    }
    Ok(())
}

async fn start_locked(app: &AppHandle) -> Result<()> {
    if vpn_status(app)?.running {
        return Ok(());
    }
    project_core_status(app, false);

    let state = app.state::<crate::AppState>();
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let mut config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();

    config.tun.enable = true;

    let yaml = crate::core::spawn::runtime_config_plan(&data_dir, &config)?.yaml;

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
        config.general.kill_switch,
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
            crate::geodata::updater::update_geodata_for_start(app),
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

pub async fn stop(app: &AppHandle) -> Result<()> {
    let _guard = lifecycle_lock().lock().await;
    stop_locked(app).await
}

async fn stop_locked(app: &AppHandle) -> Result<()> {
    tauri_plugin_vpn::stop(app).map_err(|error| Error::Other(error.to_string()))?;
    let deadline = tokio::time::Instant::now() + STOP_TIMEOUT;
    loop {
        // Kill-switch black-hole state keeps the service alive with a stopped
        // core; completion is signalled only when the tunnel is released.
        if !vpn_status(app)?.tunnel_active {
            project_core_status(app, false);
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::Other("VPN service did not stop in time".to_string()));
        }
        tokio::time::sleep(STATUS_POLL).await;
    }
}

/// Restart only when the VPN currently holds a tunnel (config changes must
/// apply to a live tunnel — including a kill-switch black hole — but a fully
/// stopped product must stay stopped).
pub async fn restart_prepared(app: &AppHandle, token: StartToken) -> Result<()> {
    let _guard = lifecycle_lock().lock().await;
    ensure_request_current(token)?;
    if !vpn_status(app)?.tunnel_active {
        return Ok(());
    }
    stop_locked(app).await?;
    // 停机等待期间可能有并发 Stop 使本次请求失效；重启前必须复查，
    // 否则被取消的 Restart 仍会把 VPN 重新拉起。
    ensure_request_current(token)?;
    start_locked(app).await
}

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
        "vpn_core_running": status.core_running,
        "vpn_tunnel_active": status.tunnel_active,
        "vpn_kill_switch": status.kill_switch,
        "vpn_error": status.error,
    }))
}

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
            Ok(true) => crate::core::link_health::set_for_app(&app, LinkHealth::Healthy),
            Ok(false) => crate::core::link_health::set_for_app(&app, LinkHealth::Unknown),
            Err(error) => {
                warn!("Android proxy-chain probe failed: {}", error);
                crate::core::link_health::set_for_app(&app, LinkHealth::Degraded);
            }
        }
    });
}
