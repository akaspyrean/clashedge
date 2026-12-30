#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::needless_return)]

mod commands;
mod config;
mod core;
mod design_tokens;
mod geodata;
mod i18n;
#[cfg(mobile)]
mod mobile_vpn;
mod proxy;
mod security;
#[cfg(desktop)]
mod tray;
mod update;
mod util;

use crate::config::persistence::ConfigManager;
use crate::core::manager::CoreManager;
#[cfg(desktop)]
use crate::core::manager::CoreStatus;
#[cfg(desktop)]
use crate::tray::builder::build_tray;
use crate::util::logging::init as init_logging;
use crate::util::paths::get_app_data_dir;
use tauri::Manager;
#[cfg(desktop)]
use tauri::{WebviewUrl, WebviewWindowBuilder};
use tracing::{debug, error, info, warn};

#[cfg(desktop)]
use crate::util::route_watch::{
    is_suspend_gap, network_fingerprint, network_fingerprint_fast, next_watch_delay,
};

#[cfg(desktop)]
pub type TrayHandle = tauri::tray::TrayIcon;
#[cfg(mobile)]
pub type TrayHandle = ();

/// 注意锁类型：
/// - `config_manager` / `tray` 是 std Mutex（同步锁，禁止跨 `.await` 持有），
///   **不能**串行整个配置事务——两个并发事务会交错：A 写 V2 后 await reload，
///   stop_core）都必须经由控制器方法，锁的获取发生在控制器内部——调用方
///   既不可能忘记持锁，也不可能绕过它，保证「UI = Config = runtime-config =
pub struct AppState {
    pub core_manager: std::sync::OnceLock<crate::core::manager::CoreManager>,
    pub config_manager: std::sync::Mutex<ConfigManager>,
    pub controller: crate::core::app_controller::AppController,
    pub tray: std::sync::Mutex<Option<TrayHandle>>,
    pub log_stream: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    pub core_pid_cache: std::sync::atomic::AtomicU32,
    pub tray_refresh_generation: std::sync::atomic::AtomicU64,
    /// `VERIFIED_UPDATE_TTL` 后缓存失效，必须重新 check_update，
    /// 防止用陈旧清单下载已被撤回/替换的版本。
    pub verified_update: std::sync::Mutex<Option<crate::update::VerifiedUpdate>>,
    pub link_health: crate::core::link_health::LinkHealthCache,
    pub traffic_ledger: std::sync::Mutex<clashedge_core::quota::TrafficLedger>,
}

impl AppState {
    fn new() -> Self {
        Self {
            core_manager: std::sync::OnceLock::new(),
            config_manager: std::sync::Mutex::new(ConfigManager::new()),
            controller: crate::core::app_controller::AppController::new(),
            tray: std::sync::Mutex::new(None),
            log_stream: std::sync::Mutex::new(None),
            core_pid_cache: std::sync::atomic::AtomicU32::new(0),
            tray_refresh_generation: std::sync::atomic::AtomicU64::new(0),
            verified_update: std::sync::Mutex::new(None),
            link_health: crate::core::link_health::LinkHealthCache::default(),
            traffic_ledger: std::sync::Mutex::new(Default::default()),
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    let builder =
        tauri::Builder::default().plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let autostart = args.iter().any(|a| a == "--clash-edge-autostart");
            if autostart {
                return;
            }
            show_main_window(app);
        }));
    #[cfg(mobile)]
    let builder = tauri::Builder::default();

    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_vpn::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(init_logging())
        .manage(AppState::new())
        .setup(|app| {
            let startup_start = std::time::Instant::now();
            info!("ClashEdge starting...");

            let app_handle = app.handle().clone();
            let data_dir = get_app_data_dir(&app_handle)?;
            info!("Data directory: {:?}", data_dir);

            tauri::async_runtime::spawn(async {
                if let Err(e) = crate::util::autostart::repair_autostart() {
                    warn!("Failed to repair autostart path: {}", e);
                }
            });

            {
                let state = app.state::<AppState>();
                let mut config_mgr = state.config_manager.lock().unwrap();
                config_mgr.init(&data_dir)?;

                let port = config_mgr.get_config().general.mixed_port;
                match crate::proxy::journal::recover_on_startup(&data_dir, port) {
                    Ok(crate::proxy::journal::ReleaseOutcome::Restored { message, .. }) => {
                        warn!("Proxy journal recovery: {}", message);
                    }
                    Ok(crate::proxy::journal::ReleaseOutcome::OwnershipLost) => {
                        match crate::core::app_controller::AppController::backup_recovery_pending_at(
                            &data_dir,
                        ) {
                            Ok(false) => {
                                let mut cfg = config_mgr.get_config();
                                cfg.general.system_proxy = false;
                                config_mgr.set_config_unless_degraded(cfg)?;
                                warn!(
                                    "Proxy ownership changed after abnormal exit; preserving Windows state and disabling ClashEdge proxy intent"
                                );
                            }
                            Ok(true) | Err(_) => {
                                warn!("Skipped proxy intent persistence while backup recovery is pending or unreadable");
                            }
                        }
                    }
                    Ok(crate::proxy::journal::ReleaseOutcome::NoOwnership) => {}
                    Err(e) => {
                        warn!("Proxy journal recovery deferred; journal kept: {}", e);
                    }
                }
            }

            {
                let state = app.state::<AppState>();
                let config_handle = { state.config_manager.lock().unwrap().config_handle() };
                let core_mgr = CoreManager::new(app.handle().clone(), config_handle)?;
                state.core_manager.set(core_mgr).ok();
            }

            #[cfg(windows)]
            {
                let state = app.state::<AppState>();
                let config = state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_config();
                if config.general.kill_switch && config.tun.enable {
                    match crate::security::install_windows_kill_switch(&app_handle, None) {
                        Ok(()) => info!(
                            "Persistent Windows traffic protection armed before core startup"
                        ),
                        Err(error) => {
                            error!(
                                "Windows traffic protection could not be armed before core startup: {}",
                                error
                            );
                        }
                    }
                }
            }

            #[cfg(desktop)]
            {
                let watchdog_app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let mut stable_ticks: u32 = 0;
                    let mut last_wall_check = std::time::SystemTime::now();
                    let mut previous = network_fingerprint().await;
                    let mut recovery_failures: u32 = 0;
                    let mut last_restart: Option<std::time::Instant> = None;
                    loop {
                        let requested = next_watch_delay(stable_ticks);
                        tokio::time::sleep(requested).await;
                        let serving = {
                            let state = watchdog_app.state::<AppState>();
                            state
                                .core_manager
                                .get()
                                .map(|core| matches!(core.status(), CoreStatus::Running))
                                .unwrap_or(false)
                        };
                        if !serving {
                            previous = None;
                            stable_ticks = 0;
                            last_wall_check = std::time::SystemTime::now();
                            continue;
                        }
                        let now = std::time::SystemTime::now();
                        let resumed = is_suspend_gap(
                            now.duration_since(last_wall_check).unwrap_or_default(),
                            requested,
                        );
                        last_wall_check = now;
                        let fast = network_fingerprint_fast();
                        let changed =
                            previous.is_some() && fast.is_some() && fast != previous;
                        if resumed || changed || previous.is_none() || fast.is_none() {
                            let _ = network_fingerprint().await;
                        }
                        if resumed || changed {
                            let state = watchdog_app.state::<AppState>();
                            let core_running = state
                                .core_manager
                                .get()
                                .map(|core| matches!(core.status(), CoreStatus::Running))
                                .unwrap_or(false);
                            if core_running {
                                info!("Network watchdog detected resume/network change; refreshing fake-IP and auto selection");
                                match state
                                    .controller
                                    .recover_after_network_change(&watchdog_app)
                                    .await
                                {
                                    Ok(()) => {
                                        recovery_failures = 0;
                                    }
                                    Err(error) => {
                                        recovery_failures += 1;
                                        warn!(
                                            "Network recovery probe failed ({} consecutive): {}",
                                            recovery_failures, error
                                        );
                                        let cooldown_elapsed = last_restart
                                            .map(|at| {
                                                at.elapsed()
                                                    >= std::time::Duration::from_secs(300)
                                            })
                                            .unwrap_or(true);
                                        if recovery_failures >= 2 && cooldown_elapsed {
                                            recovery_failures = 0;
                                            last_restart = Some(std::time::Instant::now());
                                            warn!(
                                                "Network recovery failed twice; restarting the core once"
                                            );
                                            if let Err(restart_error) = state
                                                .controller
                                                .core_op(
                                                    &watchdog_app,
                                                    crate::core::app_controller::CoreOp::Restart,
                                                )
                                                .await
                                            {
                                                error!(
                                                    "Core restart after network recovery failure failed: {}",
                                                    restart_error
                                                );
                                            } else {
                                                info!(
                                                    "Core restarted after network recovery failure"
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if fast.is_some() {
                            previous = fast;
                        }
                        if resumed || changed {
                            stable_ticks = 0;
                        } else {
                            stable_ticks = stable_ticks.saturating_add(1);
                        }
                    }
                });
            }

            #[cfg(desktop)]
            build_tray(app.handle())?;

            #[cfg(desktop)]
            create_main_window(app.handle())?;

            if let Ok(dir) = crate::util::paths::get_profiles_dir(app.handle()) {
                tauri::async_runtime::spawn(async move {
                    let n = crate::util::temp::sweep_stale(&dir, std::time::Duration::from_secs(3600));
                    if n > 0 {
                        info!("Swept {} stale temp files from profiles/", n);
                    }
                });
            }
            if let Ok(data_dir) = crate::util::paths::get_app_data_dir(app.handle()) {
                tauri::async_runtime::spawn(async move {
                    let staging = data_dir.join("subscription-staging");
                    let n = crate::util::temp::sweep_stale(
                        &staging,
                        std::time::Duration::from_secs(3600),
                    );
                    if n > 0 {
                        info!("Swept {} stale subscription staging files", n);
                    }
                });
            }

            #[cfg(desktop)]
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = app_handle.state::<AppState>();

                    const START_RETRIES: u32 = 5;
                    const START_RETRY_BASE_SECS: u64 = 2;
                    let mut attempt: u32 = 0;
                    let mut started = false;
                    loop {
                        let ok = state
                            .controller
                            .core_op(&app_handle, crate::core::app_controller::CoreOp::Start)
                            .await
                            .is_ok();
                        if ok {
                            started = true;
                            break;
                        }
                        attempt += 1;
                        if attempt >= START_RETRIES {
                            error!("Failed to start core after {} attempts", attempt);
                            break;
                        }
                        let backoff =
                            START_RETRY_BASE_SECS * (1u64 << std::cmp::min(attempt, 4));
                        let delay = std::time::Duration::from_secs(backoff.min(30));
                        info!(
                            "Core start failed (attempt {}/{}); retrying in {:?}",
                            attempt, START_RETRIES, delay
                        );
                        tokio::time::sleep(delay).await;
                    }

                    let sys_proxy_intent = state
                        .config_manager
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .get_config()
                        .general
                        .system_proxy;
                    if started && sys_proxy_intent {
                        if let Err(e) =
                            state.controller.apply_system_proxy(&app_handle, true).await
                        {
                            error!("Failed to restore system proxy: {}", e);
                            state
                                .controller
                                .disable_system_proxy_intent(&app_handle, &e.to_string())
                                .await;
                        }
                    } else if sys_proxy_intent && !started {
                        warn!("System proxy stays OFF: core failed to start (config intent=true)");
                        state
                            .controller
                            .disable_system_proxy_intent(&app_handle, "core failed to start")
                            .await;
                    }

                    if started
                        && std::env::args().any(|a| a == "--clash-edge-enable-tun")
                    {
                        info!("Enabling TUN after elevation relaunch");
                        if let Err(e) = state.controller.apply_tun(&app_handle, true).await {
                            error!("Failed to auto-enable TUN after elevation relaunch: {}", e);
                        }
                    }
                });
            }

            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let enabled = |app: &tauri::AppHandle| {
                        app.state::<crate::AppState>()
                            .config_manager
                            .lock()
                            .unwrap()
                            .get_config()
                            .general
                            .auto_update_subscription
                    };
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    if enabled(&app_handle) {
                        crate::commands::profiles::auto_refresh_stale_subscriptions(&app_handle).await;
                        info!("Startup subscription auto-refresh finished");
                    } else {
                        info!("Startup subscription auto-refresh disabled by setting");
                    }
                    const FULL_REFRESH_INTERVAL: std::time::Duration =
                        std::time::Duration::from_secs(6 * 60 * 60);
                    const RETRY_CHECK_INTERVAL: std::time::Duration =
                        std::time::Duration::from_secs(5 * 60);
                    let mut last_full_refresh = tokio::time::Instant::now();
                    loop {
                        tokio::time::sleep(RETRY_CHECK_INTERVAL).await;
                        if !enabled(&app_handle) {
                            info!("Subscription auto-update skipped: disabled by setting");
                            continue;
                        }
                        if last_full_refresh.elapsed() >= FULL_REFRESH_INTERVAL {
                            let n = crate::commands::profiles::refresh_all_subscriptions(&app_handle).await;
                            info!("Periodic subscription auto-update: {} profile(s) refreshed", n);
                            last_full_refresh = tokio::time::Instant::now();
                        } else {
                            crate::commands::profiles::retry_failed_subscriptions(&app_handle).await;
                        }
                    }
                });
            }

            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(90)).await;
                    loop {
                        let enabled = app_handle
                            .state::<crate::AppState>()
                            .config_manager
                            .lock()
                            .unwrap()
                            .get_config()
                            .general
                            .geo_auto_update;
                        if enabled {
                            crate::geodata::updater::auto_update_if_due(&app_handle).await;
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(24 * 60 * 60)).await;
                    }
                });
            }

            #[cfg(desktop)]
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    crate::core::patrol::run(app_handle).await;
                });
            }

            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let enabled = app_handle
                        .state::<crate::AppState>()
                        .config_manager
                        .lock()
                        .unwrap()
                        .get_config()
                        .general
                        .auto_check_update;
                    if !enabled {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                    match crate::commands::update::check_and_cache(&app_handle).await {
                        Ok(crate::update::UpdateStatus::Available { manifest, .. }) => {
                            info!("Update available: v{}", manifest.version);
                            let _ = tauri::Emitter::emit(
                                &app_handle,
                                "update-available",
                                serde_json::json!({ "version": manifest.version }),
                            );
                        }
                        Ok(_) => info!("Application is up to date"),
                        Err(e) => info!("Startup update check skipped: {}", e),
                    }
                });
            }

            let startup_duration = startup_start.elapsed();
            info!("ClashEdge started successfully (setup: {:?})", startup_duration);
            Ok(())
        })
        // 注意：必须使用 `crate::commands::...` 完整路径。
        .invoke_handler(tauri::generate_handler![
            crate::commands::core::get_status,
            crate::commands::core::start_core,
            crate::commands::core::stop_core,
            crate::commands::core::restart_core,
            crate::commands::core::reload_config,
            crate::commands::core::get_security_status,
            crate::commands::config::get_config,
            crate::commands::config::get_config_degraded,
            crate::commands::config::confirm_overwrite_corrupt_config,
            crate::commands::config::update_config,
            crate::commands::config::update_config_fields,
            crate::commands::config::reset_config,
            crate::commands::config::export_config,
            crate::commands::config::import_config,
            crate::commands::config::pick_import_file,
            crate::commands::backup::export_backup,
            crate::commands::backup::pick_backup_file,
            crate::commands::backup::import_backup,
            crate::commands::connections::get_connections,
            crate::commands::connections::close_all_connections,
            crate::commands::proxy::set_system_proxy,
            crate::commands::proxy::set_tun_mode,
            crate::commands::proxy::relaunch_for_tun,
            crate::commands::proxy::relaunch_for_protection,
            crate::commands::proxy::set_proxy_mode,
            crate::commands::proxy::test_proxy_latency,
            crate::commands::proxy::test_node_health,
            crate::commands::proxy::get_node_health,
            crate::commands::proxy::get_proxy_groups,
            crate::commands::proxy::select_proxy_group,
            crate::commands::rules::get_rules,
            crate::commands::logs::start_log_stream,
            crate::commands::logs::stop_log_stream,
            crate::commands::geodata::update_geodata,
            crate::commands::geodata::get_geodata_status,
            crate::commands::geodata::get_geodata_urls,
            crate::commands::geodata::set_geodata_urls,
            crate::commands::profiles::list_profiles,
            crate::commands::profiles::set_profile_enabled,
            crate::commands::profiles::create_profile,
            crate::commands::profiles::delete_profile,
            crate::commands::profiles::rename_profile,
            crate::commands::profiles::activate_profile,
            crate::commands::profiles::get_profile_content,
            crate::commands::profiles::update_profile_content,
            crate::commands::profiles::import_profile,
            crate::commands::profiles::import_profile_from_url,
            crate::commands::profiles::update_profile_subscription,
            crate::commands::profiles::set_profile_user_agent,
            crate::commands::util::open_data_dir,
            crate::commands::util::open_logs_dir,
            crate::commands::util::get_app_version,
            crate::commands::util::is_autostart,
            crate::commands::util::get_autostart,
            crate::commands::util::set_autostart,
            crate::commands::util::get_supported_locales,
            crate::commands::util::set_window_background,
            crate::commands::util::set_locale,
            crate::commands::util::get_i18n_messages,
            crate::commands::update::check_update,
            crate::commands::update::update_chain_ready,
            crate::commands::update::download_update,
            crate::commands::update::get_staged_update,
            crate::commands::update::discard_staged_update,
            crate::commands::update::restart_and_apply_update,
            crate::commands::update_status::get_auto_update_status,
            crate::commands::update_status::trigger_auto_recovery,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| match event {
        // ExitRequested(code=None)——这是托盘常驻应用，必须阻止退出。显式 `app.exit(n)`
        tauri::RunEvent::ExitRequested { code, api, .. } => {
            if code.is_none() {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::Exit => cleanup_on_exit(app_handle),
        _ => {}
    });
}

fn cleanup_on_exit(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let data_dir = match crate::util::paths::get_app_data_dir(app_handle) {
        Ok(dir) => dir,
        Err(e) => {
            error!(
                "Exit cleanup aborted before stopping Mihomo: cannot resolve proxy journal directory: {}",
                e
            );
            return;
        }
    };
    match state.controller.release_proxy_on_exit(&state, &data_dir) {
        Ok(
            crate::core::app_controller::ExitProxyRelease::Released
            | crate::core::app_controller::ExitProxyRelease::OwnershipLostPersisted,
        ) => {}
        Ok(crate::core::app_controller::ExitProxyRelease::OwnershipLostSkipped) => {
            warn!("Skipped proxy intent persistence while backup recovery is pending");
        }
        Ok(crate::core::app_controller::ExitProxyRelease::ControllerBusy) => {
            error!(
                "Exit cleanup skipped proxy journal handling: controller busy; journal kept for next-start recovery"
            );
        }
        Err(e) => {
            error!(
                "Exit cleanup aborted before stopping Mihomo; proxy restore failed or ownership is ambiguous, journal kept: {}",
                e
            );
            return;
        }
    }

    let tun_enabled = state.config_manager.lock().unwrap().get_config().tun.enable;
    if tun_enabled {
        if let Some(core) = state.core_manager.get() {
            if core.is_running() {
                let _ = tauri::async_runtime::block_on(async {
                    tokio::time::timeout(std::time::Duration::from_secs(2), core.apply_tun(false))
                        .await
                });
                info!("Best-effort TUN disable sent before exit kill");
            }
        }
    }

    //    Mihomo 停止失败只记录错误，绝不重新创建或保留 proxy journal。
    //    两者都没有（本会话从未成功启动过核心）就什么都不杀——绝不按
    //    进程名 taskkill，避免误杀用户另行运行的 mihomo。
    //    按 PID 杀之前必须做所有权校验（映像路径匹配），防止 PID 被
    //    系统复用后误杀无关进程。
    let pid = {
        match state.core_manager.get() {
            Some(core) => core.child_pid(),
            None => None,
        }
    }
    .or_else(|| {
        let cached = state
            .core_pid_cache
            .load(std::sync::atomic::Ordering::SeqCst);
        if cached == 0 {
            None
        } else {
            Some(cached)
        }
    });
    #[cfg(windows)]
    let mut core_stopped = pid.is_none();
    if let Some(pid) = pid {
        let expected_path = state
            .core_manager
            .get()
            .map(|c| c.mihomo_binary_path())
            .or_else(|| crate::util::paths::get_mihomo_path(app_handle).ok());
        match expected_path {
            None => error!(
                "Refusing to kill PID {} on exit: expected mihomo path unknown (ownership cannot be confirmed)",
                pid
            ),
            Some(expected) => match crate::util::process::terminate_owned(pid, &expected, 3000) {
                Ok(true) => {
                    info!("Killed mihomo (PID {}) on exit (ownership verified)", pid);
                    crate::core::spawn::clear_session(&data_dir);
                    #[cfg(windows)]
                    {
                        core_stopped = true;
                    }
                }
                Ok(false) => warn!(
                    "mihomo PID {} was not terminated on exit (already gone, access denied or still running)",
                    pid
                ),
                Err(e) => error!(
                    "Refusing / failed to stop Mihomo PID {} during exit: {} (system proxy was restored, journal already cleared)",
                    pid, e
                ),
            },
        }
    } else {
        info!(
            "No mihomo child recorded this session; skipping kill \
             (will not touch unrelated mihomo processes)"
        );
    }

    #[cfg(windows)]
    if core_stopped {
        if let Err(e) = crate::security::remove_windows_kill_switch_if_installed() {
            error!(
                "Failed to remove ClashEdge WFP filters during clean exit: {}",
                e
            );
        }
    } else {
        warn!("Mihomo may still be running; persistent WFP protection was retained");
    }
}

#[cfg(all(desktop, windows))]
fn system_prefers_light_theme() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|v| v != 0)
        .unwrap_or(true)
}

#[cfg(all(desktop, not(windows)))]
fn system_prefers_light_theme() -> bool {
    true
}

#[cfg(desktop)]
pub(crate) fn create_main_window(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let (r, g, b, a) = if system_prefers_light_theme() {
        design_tokens::WINDOW_BG_LIGHT
    } else {
        design_tokens::WINDOW_BG_DARK
    };
    let page_bg = tauri::window::Color(r, g, b, a);
    let native_theme = if system_prefers_light_theme() {
        tauri::Theme::Light
    } else {
        tauri::Theme::Dark
    };
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("ClashEdge")
        .theme(Some(native_theme))
        .inner_size(832.0, 554.0)
        .min_inner_size(560.0, 400.0)
        .background_color(page_bg)
        .decorations(false)
        .resizable(true)
        .maximizable(true)
        .minimizable(true)
        .closable(false)
        .center()
        .visible(false)
        .on_navigation(|url| {
            let allowed = match (url.scheme(), url.host_str()) {
                ("tauri", Some("localhost")) => true,
                ("http" | "https", Some("tauri.localhost")) => true,
                #[cfg(debug_assertions)]
                ("http", Some("localhost")) => url.port() == Some(1420),
                _ => false,
            };
            if !allowed {
                warn!(
                    "Navigation blocked (outside allowed origins): {}",
                    url.as_str()
                );
            }
            allowed
        })
        .build()?;

    #[cfg(target_os = "windows")]
    {
        let bytes = include_bytes!("../icons/128x128@2x.png");
        match image::load_from_memory(bytes) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let icon = tauri::image::Image::new_owned(rgba.into_raw(), w, h);
                let _ = window.set_icon(icon);
            }
            Err(e) => warn!("Failed to decode window icon: {}", e),
        }
        let _ = window.set_decorations(false);
    }

    let handle = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = handle.get_webview_window("main").map(|w| w.hide());
        }
    });
    Ok(window)
}

#[cfg(desktop)]
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    let started = std::time::Instant::now();
    let window = match app.get_webview_window("main") {
        Some(w) => Some(w),
        None => match create_main_window(app) {
            Ok(w) => Some(w),
            Err(e) => {
                error!("Failed to recreate main window: {}", e);
                None
            }
        },
    };
    if let Some(w) = window {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    let elapsed = started.elapsed();
    if elapsed >= std::time::Duration::from_secs(2) {
        warn!("Main window restore took {:?}", elapsed);
    } else {
        debug!("Main window restored in {:?}", elapsed);
    }
}

pub fn cli_main() {
    crate::util::elevation::wait_for_previous_instance();
    // 提权重启携带的数据目录必须在任何路径解析之前落地：
    crate::util::elevation::apply_relaunch_data_dir();
    if let Some(code) = crate::update::cli_verify_staged() {
        std::process::exit(code);
    }
    if let Some(code) = crate::update::cli_verify_signature() {
        std::process::exit(code);
    }
    run();
}

#[cfg(test)]
mod architecture_guards {
    //! 架构约束守卫（docs/architecture.md）：command / tray 层不得直接
    //! `config_manager.lock().set_config(..)`——所有改状态的入口必须经
    use std::path::Path;

    fn production_part(text: &str) -> &str {
        text.split("#[cfg(test)]").next().unwrap_or(text)
    }

    fn scan(dir: &Path, offenders: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, offenders);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let prod = production_part(&text);
                for (i, line) in prod.lines().enumerate() {
                    let t = line.trim_start();
                    if t.starts_with("//") {
                        continue;
                    }
                    if line.contains(".set_config(") {
                        offenders.push(format!("{}:{}: {}", path.display(), i + 1, t));
                    }
                }
            }
        }
    }

    /// supervisor / main ……）都必须经 `AppController` 或 `set_config_unless_degraded`。
    const ALLOWED: &[&str] = &["app_controller.rs", "runtime.rs", "persistence.rs"];

    #[test]
    fn nothing_outside_the_controller_writes_config_directly() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        scan(&root, &mut offenders);
        offenders.retain(|o| !ALLOWED.iter().any(|a| o.contains(a)));
        assert!(
            offenders.is_empty(),
            "only AppController (and the runtime bodies it calls) may persist config:\n{}",
            offenders.join("\n")
        );
    }
}
