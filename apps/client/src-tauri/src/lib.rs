// src-tauri/src/main.rs
//! ClashEdge - Tauri 2 入口
//!
//! 架构：
//! - 后端：Rust (Tauri 2 + Tokio)
//! - 前端：Vue 3 + TypeScript + Pinia + vue-i18n
//! - 打包：dir target（便携包，无安装器）
//! - Sidecar：clash-edge-core.exe（mihomo 内核）、wintun.dll
//! - 便携模式：exe 同目录 App/ 存放程序文件，Data/ 存放用户数据
//!   （原生便携检测：App/portable.dat 或 App/clash-edge-core.exe 存在即便携）

// Windows GUI 子系统：否则双击内层 exe 会弹一个黑色控制台窗口（大黑框）。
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
use tracing::{error, info, warn};

#[cfg(desktop)]
use crate::util::route_watch::{
    is_suspend_gap, network_fingerprint, network_fingerprint_fast, next_watch_delay,
};

#[cfg(desktop)]
pub type TrayHandle = tauri::tray::TrayIcon;
#[cfg(mobile)]
pub type TrayHandle = ();

/// 应用状态 - 需要公开以便 commands 访问
///
/// 注意锁类型：
/// - `core_manager` 初始化后稳定持有（OnceLock），只读 REST 操作并发执行，
///   生命周期操作（start/stop/restart/reload）走内部 lifecycle 互斥锁。
/// - `config_manager` / `tray` 是 std Mutex（同步锁，禁止跨 `.await` 持有），
///   只保护极短的临界区（读快照、set_config 落盘）。跨 `.await` 的运行时
///   操作（reload / restart / Windows 副作用）会释放该锁，因此 `config_manager`
///   **不能**串行整个配置事务——两个并发事务会交错：A 写 V2 后 await reload，
///   B 读到 V2 写 V3，A 失败回滚到 V1 覆盖 B 的 V3。
/// - `controller`（`core::app_controller::AppController`）私有持有配置/运行态
///   事务串行锁（tokio Mutex，可跨 `.await` 持有）。所有改变系统运行态的入口
///   （update_config / update_config_fields / reset_config / import_config /
///   apply_proxy_mode / apply_tun / apply_system_proxy / activate_profile /
///   rename_profile / update_profile_content / 订阅提交 / tray config_mixin /
///   stop_core）都必须经由控制器方法，锁的获取发生在控制器内部——调用方
///   既不可能忘记持锁，也不可能绕过它，保证「UI = Config = runtime-config =
///   Mihomo = Windows」在并发入口下也严格成立。锁的是 `()` —— 纯串行作用，
///   不承载任何数据。
pub struct AppState {
    pub core_manager: std::sync::OnceLock<crate::core::manager::CoreManager>,
    pub config_manager: std::sync::Mutex<ConfigManager>,
    pub controller: crate::core::app_controller::AppController,
    pub tray: std::sync::Mutex<Option<TrayHandle>>,
    pub log_stream: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    pub core_pid_cache: std::sync::atomic::AtomicU32,
    /// 本会话最近一次通过 minisign 验签的更新清单（附验签时刻）。
    /// `download_update` 只允许下载这份清单指向的包——WebView 传入的
    /// version/url/hash 不参与任何决策。带 TTL：距检查超过
    /// `VERIFIED_UPDATE_TTL` 后缓存失效，必须重新 check_update，
    /// 防止用陈旧清单下载已被撤回/替换的版本。
    pub verified_update: std::sync::Mutex<Option<crate::update::VerifiedUpdate>>,
    pub hide_gen: std::sync::atomic::AtomicU64,
    pub link_health: crate::core::link_health::LinkHealthCache,
    /// Per-node traffic attributed from mihomo connection counters (session).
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
            verified_update: std::sync::Mutex::new(None),
            hide_gen: std::sync::atomic::AtomicU64::new(0),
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
                        let mut cfg = config_mgr.get_config();
                        cfg.general.system_proxy = false;
                        config_mgr.set_config_unless_degraded(cfg)?;
                        warn!(
                            "Proxy ownership changed after abnormal exit; preserving Windows state and disabling ClashEdge proxy intent"
                        );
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
                        // 30s right after a change, backing off to a 5-minute
                        // heartbeat while the network stays stable.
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
                        // Cheap route-table read on every tick. The DNS-bearing
                        // probe runs only when the cheap identity changed, on
                        // resume, or when there is no known route - a stable
                        // idle session generates no background DNS traffic.
                        let fast = network_fingerprint_fast();
                        let changed =
                            previous.is_some() && fast.is_some() && fast != previous;
                        if resumed || changed || previous.is_none() || fast.is_none() {
                            let _ = network_fingerprint().await;
                        }
                        if resumed || changed {
                            let state = watchdog_app.state::<AppState>();
                            if let Some(core) = state.core_manager.get() {
                                if matches!(core.status(), CoreStatus::Running) {
                                    info!("Network watchdog detected resume/network change; refreshing fake-IP and auto selection");
                                    match core.recover_after_network_change().await {
                                        Ok(()) => recovery_failures = 0,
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
                                                if let Err(restart_error) = core.restart().await {
                                                    error!(
                                                        "Core restart after network recovery failure failed: {}",
                                                        restart_error
                                                    );
                                                } else {
                                                    info!("Core restarted after network recovery failure");
                                                }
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
            #[cfg(desktop)]
            if std::env::args().any(|a| a == "--clash-edge-autostart") {
                schedule_webview_destroy(app.handle());
            }

            if let Ok(dir) = crate::util::paths::get_profiles_dir(app.handle()) {
                tauri::async_runtime::spawn(async move {
                    let n = crate::util::temp::sweep_stale(&dir, std::time::Duration::from_secs(3600));
                    if n > 0 {
                        info!("Swept {} stale temp files from profiles/", n);
                    }
                });
            }

            #[cfg(desktop)]
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = app_handle.state::<AppState>();
                    let sys_proxy_intent = state
                        .config_manager
                        .lock()
                        .unwrap()
                        .get_config()
                        .general
                        .system_proxy;

                    const START_RETRIES: u32 = 5;
                    const START_RETRY_BASE_SECS: u64 = 2;
                    let mut attempt: u32 = 0;
                    let mut started = false;
                    loop {
                        let ok = match state.core_manager.get() {
                            Some(core) => core.start().await.is_ok(),
                            None => false,
                        };
                        if ok {
                            started = true;
                            break;
                        }
                        attempt += 1;
                        if attempt >= START_RETRIES {
                            error!("Failed to start core after {} attempts", attempt);
                            break;
                        }
                        let backoff = START_RETRY_BASE_SECS * (1u64 << std::cmp::min(attempt, 4));
                        let delay = std::time::Duration::from_secs(backoff.min(30));
                        info!(
                            "Core start failed (attempt {}/{}); retrying in {:?}",
                            attempt, START_RETRIES, delay
                        );
                        tokio::time::sleep(delay).await;
                    }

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
                        // 内核没起来但配置里仍想开系统代理：保持关闭，否则会指向死端口。
                        // 配置意图同步落回 false，UI 显示真实状态（OFF）。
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
        // 裸路径 `core::`/`config::`/`proxy::` 会命中 crate 根部的同名模块
        // （`mod core` 等），导致 E0433：找不到 `__cmd__*` / `__tauri_command_name_*`。
        .invoke_handler(tauri::generate_handler![
            crate::commands::core::get_status,
            crate::commands::core::start_core,
            crate::commands::core::stop_core,
            crate::commands::core::restart_core,
            crate::commands::core::reload_config,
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

    // 挂接 RunEvent 生命周期：退出时先安全释放系统代理，再停止 mihomo，
    // 否则 mihomo 变成孤儿进程继续代理、系统代理残留指向死端口，全网断开。
    app.run(|app_handle, event| match event {
        // 主窗口隐藏一段时间后会被销毁以回收 WebView 内存；最后一个窗口销毁会触发
        // ExitRequested(code=None)——这是托盘常驻应用，必须阻止退出。显式 `app.exit(n)`
        // 带有退出码，不受影响。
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
    let mixed_port = state.config_manager.lock().unwrap().mixed_port();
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
    match crate::proxy::journal::release_owned_proxy(&data_dir, mixed_port) {
        Ok(crate::proxy::journal::ReleaseOutcome::OwnershipLost) => {
            let mut cfg_mgr = state.config_manager.lock().unwrap();
            let mut cfg = cfg_mgr.get_config();
            if cfg.general.system_proxy {
                cfg.general.system_proxy = false;
                if let Err(e) = cfg_mgr.set_config_unless_degraded(cfg) {
                    error!(
                        "Exit cleanup aborted before stopping Mihomo: failed to persist ownership loss: {}",
                        e
                    );
                    return;
                }
            }
        }
        Ok(_) => {}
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

    // 复读验证与 journal 清除已由 release_owned_proxy 完成：系统代理
    //    恢复并验证成功后 journal 已被清除。Mihomo 的停止与 journal 完全解耦——
    //    Mihomo 停止失败只记录错误，绝不重新创建或保留 proxy journal。
    //    只按 PID 精确清杀自己创建的进程。优先走 core_manager 锁拿
    //    实时 PID；锁被 async 任务占用时退回 supervisor 维护的 PID 缓存。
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
}

#[cfg(desktop)]
const WEBVIEW_DESTROY_DELAY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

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
        // 默认尺寸 832×554（紧凑基准 756×504 上浮 10%）；
        // 高于前端窄窗阈值 749，侧栏文字正常展示。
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
            schedule_webview_destroy(&handle);
        }
    });
    Ok(window)
}

#[cfg(desktop)]
pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    app.state::<AppState>()
        .hide_gen
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
}

#[cfg(desktop)]
pub(crate) fn schedule_webview_destroy(app: &tauri::AppHandle) {
    let generation = app
        .state::<AppState>()
        .hide_gen
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(WEBVIEW_DESTROY_DELAY).await;
        let state = app.state::<AppState>();
        if state.hide_gen.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        if let Some(w) = app.get_webview_window("main") {
            if matches!(w.is_visible(), Ok(false)) {
                info!("Main window hidden for a while; destroying WebView to free memory");
                let _ = w.destroy();
            }
        }
    });
}

pub fn cli_main() {
    // 提权重启（UAC）的新实例：先等旧实例进程退出再初始化，
    // 否则会被单实例锁挡下（第二实例直接退出）。无该参数时为 no-op。
    crate::util::elevation::wait_for_previous_instance();
    // 提权重启携带的数据目录必须在任何路径解析之前落地：
    // 便携包靠 `CLASH_EDGE_DATA_DIR` 定位 `Data/`，缺失会让新实例退化成
    // 安装版判定（写到 %APPDATA%），表现为"配置与订阅全部丢失"。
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
    //! `AppController`（事务锁 + 降级守卫 + 回滚）。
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

    /// 允许直接调用 `set_config` 的文件：事务控制器本身、其事务主体（runtime，
    /// 只在控制器持锁时被调用）与 ConfigManager 实现。其余任何文件（commands / tray /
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
