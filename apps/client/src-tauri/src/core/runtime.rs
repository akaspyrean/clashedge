//! 1. 校验输入（proxy mode 必须是 mihomo 合法值）；
//!
//! 调用方无法绕过。`config_manager` 是 std Mutex（不得跨 `.await` 持有），

use tauri::{AppHandle, Emitter, Manager};
use tracing::{error, info, warn};

#[cfg(desktop)]
use crate::tray::builder::{ProxyGroupInfo, ProxySubgroupInfo};
use crate::util::error::{Error, Result};
use crate::util::paths::sanitize_profile_name;

const VALID_MODES: &[&str] = &["rule", "global", "direct"];

pub(crate) fn validate_proxy_mode(mode: &str) -> Result<()> {
    if !VALID_MODES.contains(&mode) {
        return Err(Error::InvalidArgument(format!(
            "invalid proxy mode '{}' (must be rule/global/direct)",
            mode
        )));
    }
    Ok(())
}

pub(crate) fn validate_tun_permission(enable: bool) -> Result<()> {
    if enable && !crate::util::elevation::is_elevated() {
        return Err(Error::Other(
            "开启 TUN 需要管理员权限：Windows 要求以管理员身份运行才能创建虚拟网卡并接管路由。\
             请以管理员身份重新运行 ClashEdge 后重试。"
                .to_string(),
        ));
    }
    Ok(())
}

pub(crate) async fn port_alive(port: u16) -> bool {
    crate::core::health::probe_tcp(("127.0.0.1", port), crate::core::health::PORT_PROBE_TIMEOUT)
        .await
        .is_ok()
}

pub(crate) fn sync_doh_endpoints(app: &AppHandle) {
    let state = app.state::<crate::AppState>();
    let endpoints = {
        let config = state.config_manager.lock().unwrap().get_config();
        config.dns.doh_endpoints.clone()
    };
    crate::util::fetch::set_doh_endpoints(endpoints);
}

/// 开启系统代理前必须调用——绝不能让 Windows 指向无人监听的代理端口（死代理）。
/// 调用方必须已持有 AppController 事务锁：本函数可能启动/重启核心。
pub(crate) async fn ensure_core_serving(app: &AppHandle, scope: CoordinationScope) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let port = { state.config_manager.lock().unwrap().mixed_port() };

    let action = {
        let guard = state.core_manager.get();
        match guard.as_ref() {
            Some(core) if core.status() == crate::core::manager::CoreStatus::Running => {
                if port_alive(port).await {
                    None
                } else {
                    warn!(
                        "Core status=running but mixed-port {} not accepting; restarting",
                        port
                    );
                    Some(LifecycleOp::Restart)
                }
            }
            Some(core) => {
                warn!(
                    "System proxy requested but core not running ({}); starting",
                    core.status()
                );
                Some(LifecycleOp::Start)
            }
            None => return Err(Error::Other("core manager unavailable".to_string())),
        }
    };

    if let Some(op) = action {
        // 配置事务内的嵌套生命周期协调：只能收紧保护，不得解除。
        core_lifecycle_coordinated(app, op, scope).await?;
    }

    // 终局校验：端口必须真实可连接，否则视为失败
    if !port_alive(port).await {
        return Err(Error::Other(format!(
            "拒绝开启系统代理：mihomo 运行中但端口 {} 无监听",
            port
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum LifecycleOp {
    Start,
    Restart,
}

/// 协调范围：独立生命周期操作（post 可按配置解除保护）与配置事务内的
/// 嵌套操作（只能收紧，解除保护只允许最终提交步骤执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoordinationScope {
    Standalone,
    NestedInCommit,
}

/// 生命周期变更前只允许收紧保护，绝不清除：清除必须延迟到最终步骤，
/// 否则配置事务失败回滚期间存在无保护窗口。
#[cfg(windows)]
pub(crate) async fn pre_lifecycle_protection(app: &AppHandle) -> Result<()> {
    crate::security::tighten_windows_kill_switch(app).await
}

#[cfg(windows)]
pub(crate) async fn post_lifecycle_reconcile(
    app: &AppHandle,
    scope: CoordinationScope,
) -> Result<()> {
    let reconciled = match scope {
        CoordinationScope::Standalone => crate::security::reconcile_windows_kill_switch(app).await,
        CoordinationScope::NestedInCommit => {
            crate::security::tighten_windows_kill_switch(app).await
        }
    };
    if let Err(error) = reconciled {
        if scope == CoordinationScope::Standalone {
            let state = app.state::<crate::AppState>();
            if let Some(core) = state.core_manager.get() {
                if core.is_running() {
                    if let Err(stop_error) = core.stop().await {
                        error!(
                            "Core stop after Windows traffic protection reconciliation failed: {}",
                            stop_error
                        );
                    }
                }
            }
        }
        return Err(error);
    }
    Ok(())
}

/// 调用方必须已持有 AppController 事务锁：启动/重启会更换 TUN 接口，
/// Windows 上先落 restrictive block、成功后按 scope reconcile；独立
/// 协调失败则停核心保持阻断。
pub(crate) async fn core_lifecycle_coordinated(
    app: &AppHandle,
    op: LifecycleOp,
    scope: CoordinationScope,
) -> Result<()> {
    #[cfg(not(windows))]
    let _ = scope;
    #[cfg(windows)]
    pre_lifecycle_protection(app).await?;
    let state = app.state::<crate::AppState>();
    {
        let core_guard = state.core_manager.get();
        let Some(core) = core_guard.as_ref() else {
            return Err(Error::InvalidState("Core not initialized".to_string()));
        };
        match op {
            LifecycleOp::Start => core.start().await?,
            LifecycleOp::Restart => core.restart().await?,
        }
    }
    #[cfg(windows)]
    post_lifecycle_reconcile(app, scope).await?;
    Ok(())
}
pub(crate) async fn mark_system_proxy_failed(app: &AppHandle, reason: &str) {
    let state = app.state::<crate::AppState>();
    {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        if cfg.general.system_proxy {
            cfg.general.system_proxy = false;
            if let Err(e) = cfg_mgr.set_config_unless_degraded(cfg) {
                error!(
                    "Failed to persist system_proxy=false after failure ({}): {}",
                    reason, e
                );
                return;
            }
        }
    }
    let _ = app.emit(
        "system-proxy-changed",
        serde_json::json!({ "enable": false, "error": reason }),
    );
}

pub(crate) async fn apply_proxy_mode_locked(app: &AppHandle, mode: &str) -> Result<()> {
    let state = app.state::<crate::AppState>();

    let old_mode = {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        let old = cfg.general.proxy_mode.clone();
        cfg.general.proxy_mode = mode.to_string();
        cfg_mgr.set_config(cfg)?;
        old
    };

    let applied = {
        let core_guard = state.core_manager.get();
        match core_guard.as_ref() {
            Some(core) => {
                if let Err(e) = core.regen_runtime_config() {
                    Err(e)
                } else {
                    core.set_proxy_mode(mode.to_string()).await
                }
            }
            None => Ok(()),
        }
    };

    // 3. 失败回滚。回滚持久化失败不得静默吞掉——否则 config.yaml 停在
    if let Err(e) = applied {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.general.proxy_mode = old_mode.clone();
        let rb = cfg_mgr.set_config(cfg);
        error!("apply_proxy_mode({}) failed, rolled back: {}", mode, e);
        return Err(match rb {
            Ok(()) => e,
            Err(rb_err) => Error::Other(format!(
                "apply_proxy_mode({}) failed ({}), and rollback also failed: {}",
                mode, e, rb_err
            )),
        });
    }

    info!("Proxy mode set to {}", mode);
    sync_doh_endpoints(app);
    if let Err(error) = refresh_tray(app).await {
        warn!("Proxy mode applied but tray refresh failed: {}", error);
    }
    let _ = app.emit("proxy-mode-changed", serde_json::json!({ "mode": mode }));
    Ok(())
}

pub(crate) async fn apply_tun_locked(app: &AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    #[cfg(windows)]
    let (kill_switch, old) = {
        let config = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config();
        (config.general.kill_switch, config.tun.enable)
    };
    #[cfg(not(windows))]
    let old = {
        let config = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config();
        config.tun.enable
    };

    #[cfg(windows)]
    if enable && kill_switch {
        crate::security::install_windows_kill_switch(app, None)?;
    }

    let persist_result = {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.tun.enable = enable;
        cfg_mgr.set_config(cfg)
    };
    if let Err(error) = persist_result {
        #[cfg(windows)]
        if enable && kill_switch && !old {
            if let Err(cleanup_error) = crate::security::remove_windows_kill_switch_if_installed() {
                error!(
                    "Failed to remove pre-armed WFP filters after TUN config persistence failed: {}",
                    cleanup_error
                );
            }
        }
        return Err(error);
    }

    let applied = {
        let core_guard = state.core_manager.get();
        match core_guard.as_ref() {
            Some(core) => {
                if let Err(e) = core.regen_runtime_config() {
                    Err(e)
                } else {
                    let live = live_tun_state(core, enable).await;
                    match live {
                        Ok(()) => Ok(()),
                        Err(patch_err) => {
                            warn!(
                                "TUN live apply/confirm failed ({}); falling back to restart",
                                patch_err
                            );
                            // restart 失败也要走下方回滚，不能 `?` 直接返回
                            match core.restart().await {
                                Ok(()) => live_tun_state(core, enable).await,
                                Err(restart_err) => Err(restart_err),
                            }
                        }
                    }
                }
            }
            None => Ok(()),
        }
    };

    #[cfg(windows)]
    let applied = if applied.is_ok() {
        crate::security::reconcile_windows_kill_switch(app).await
    } else {
        applied
    };

    if let Err(e) = applied {
        #[cfg(windows)]
        {
            // 回滚目标（old）仍要求保护时，先收紧为 restrictive block 再恢复
            // 运行时：live patch/重启可能更换 TUN 接口，旧 permit 不可依赖。
            if old && kill_switch {
                crate::security::install_windows_kill_switch(app, None)?;
            }
            let rollback_succeeded = rollback_tun(app, old).await;
            if rollback_succeeded {
                if let Err(reconcile_error) =
                    crate::security::reconcile_windows_kill_switch(app).await
                {
                    error!(
                        "Windows traffic protection reconciliation after TUN rollback failed; restrictive persistent protection is retained: {}",
                        reconcile_error
                    );
                }
            }
        }
        #[cfg(not(windows))]
        let _ = rollback_tun(app, old).await;
        error!("apply_tun({}) failed, rolled back: {}", enable, e);
        return Err(e);
    }

    info!("TUN mode {}", if enable { "enabled" } else { "disabled" });
    sync_doh_endpoints(app);
    if let Err(error) = refresh_tray(app).await {
        warn!("TUN mode applied but tray refresh failed: {}", error);
    }
    let _ = app.emit("tun-mode-changed", serde_json::json!({ "enable": enable }));

    if enable {
        spawn_tun_connectivity_probe(app.clone());
    }
    Ok(())
}

fn spawn_tun_connectivity_probe(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let state = app.state::<crate::AppState>();
        let core_guard = state.core_manager.get();
        let Some(core) = core_guard.as_ref() else {
            return;
        };
        match core.probe_tun_connectivity().await {
            Ok(true) => info!("TUN connectivity probe OK"),
            Ok(false) => {}
            Err(e) => {
                warn!("TUN connectivity probe failed: {}", e);
                let _ = app.emit(
                    "tun-connectivity-degraded",
                    serde_json::json!({ "reason": e.to_string() }),
                );
            }
        }
    });
}

async fn live_tun_state(core: &crate::core::manager::CoreManager, enable: bool) -> Result<()> {
    if core.status() != crate::core::manager::CoreStatus::Running {
        return Err(Error::Other(format!(
            "core not running while applying TUN (status: {})",
            core.status()
        )));
    }
    core.apply_tun(enable).await?;
    let actual = core.get_tun_enable().await?;
    if actual == enable {
        Ok(())
    } else {
        Err(Error::Other(format!(
            "TUN state mismatch after apply: configured {} but running {}",
            enable, actual
        )))
    }
}

async fn rollback_tun(app: &AppHandle, old_enable: bool) -> bool {
    let state = app.state::<crate::AppState>();

    let restore_ok = {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.tun.enable = old_enable;
        match cfg_mgr.set_config(cfg) {
            Ok(()) => {
                if let Some(core) = state.core_manager.get() {
                    core.regen_runtime_config()
                } else {
                    Ok(())
                }
            }
            Err(e) => {
                error!("TUN rollback failed to restore AppConfig: {}", e);
                Err(e)
            }
        }
    };
    if let Err(e) = restore_ok {
        error!(
            "TUN rollback could not restore config/runtime-config: {}",
            e
        );
        return false;
    }

    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        if let Err(e) = live_tun_state(core, old_enable).await {
            warn!(
                "TUN rollback live restore to old state {} failed ({}); restarting",
                old_enable, e
            );
            if let Err(restart_error) = core.restart().await {
                error!("TUN rollback restart failed: {}", restart_error);
                return false;
            }
            if let Err(verify_error) = live_tun_state(core, old_enable).await {
                error!(
                    "TUN rollback restart did not restore the previous state: {}",
                    verify_error
                );
                return false;
            }
        }
    }
    true
}

pub(crate) async fn apply_system_proxy_locked(app: &AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();

    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let mixed_port = state.config_manager.lock().unwrap().mixed_port();

    // 已知默认密钥意味着控制器可被未授权接管——必须先轮换再继续。
    // 轮换复用 ensure_secure_secret 逻辑（经 set_config 落盘生效）。
    if enable {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let cfg = cfg_mgr.get_config();
        if crate::config::model::needs_secret_rotation(&cfg.proxy.secret) {
            info!("Rotating controller secret before enabling system proxy");
            cfg_mgr.set_config_unless_degraded(cfg)?;
        }
    }

    let old = {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        let old = cfg.general.system_proxy;
        cfg.general.system_proxy = enable;
        cfg_mgr.set_config_unless_degraded(cfg)?;
        old
    };

    let original_pac = if enable {
        crate::proxy::system_proxy::get_system_proxy()
            .ok()
            .and_then(|before| before.auto_config_url)
    } else {
        None
    };
    let reg_result = if enable {
        crate::proxy::journal::acquire_system_proxy(&data_dir, mixed_port)
    } else {
        crate::proxy::journal::release_owned_proxy(&data_dir, mixed_port).map(|_| ())
    };
    if let Err(e) = reg_result {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.general.system_proxy = old;
        let rb = cfg_mgr.set_config_unless_degraded(cfg).map(|_| ());
        error!("apply_system_proxy({}) failed, rolled back: {}", enable, e);
        return Err(match rb {
            Ok(()) => e,
            Err(rb_err) => Error::Other(format!(
                "apply_system_proxy({}) failed ({}), and rollback also failed: {}",
                enable, e, rb_err
            )),
        });
    }

    info!(
        "System proxy {}",
        if enable { "enabled" } else { "disabled" }
    );
    sync_doh_endpoints(app);
    if let Err(error) = refresh_tray(app).await {
        warn!("System proxy applied but tray refresh failed: {}", error);
    }
    let _ = app.emit(
        "system-proxy-changed",
        serde_json::json!({ "enable": enable }),
    );

    if let Some(pac) = original_pac {
        let _ = app.emit(
            "system-proxy-pac-paused",
            serde_json::json!({
                "autoConfigUrl": crate::util::fetch::redact_url_for_log(&pac)
            }),
        );
    }
    Ok(())
}

pub(crate) async fn activate_profile_locked(app: &AppHandle, name: &str) -> Result<()> {
    let state = app.state::<crate::AppState>();

    //    其余名字必须存在对应文件。
    let safe = sanitize_profile_name(name)?;
    let is_builtin = safe.eq_ignore_ascii_case("DIRECT");
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let path = data_dir.join("profiles").join(format!("{}.yaml", safe));
    if !path.exists() && !is_builtin {
        return Err(Error::NotFound(format!("Profile '{}' not found", safe)));
    }

    let old = state
        .config_manager
        .lock()
        .unwrap()
        .get_config()
        .general
        .profile
        .clone();
    if !is_builtin {
        crate::config::profile_state::set_enabled(&data_dir, &old, &safe, true)?;
    }
    {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.general.profile = safe.clone();
        cfg_mgr.set_config_unless_degraded(cfg)?;
    }

    let applied = match state.core_manager.get() {
        Some(core) if core.is_running() => match core.reload_config().await {
            Ok(()) => Ok(()),
            Err(reload_error) => {
                warn!(
                    "Hot reload after profile activation failed ({}); restarting the core",
                    reload_error
                );
                crate::core::runtime::core_lifecycle_coordinated(
                    app,
                    crate::core::runtime::LifecycleOp::Restart,
                    crate::core::runtime::CoordinationScope::Standalone,
                )
                .await
            }
        },
        Some(_) => {
            crate::core::runtime::core_lifecycle_coordinated(
                app,
                crate::core::runtime::LifecycleOp::Restart,
                crate::core::runtime::CoordinationScope::Standalone,
            )
            .await
        }
        None => Ok(()),
    };

    if let Err(e) = applied {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        cfg.general.profile = old.clone();
        let rb = cfg_mgr.set_config_unless_degraded(cfg).map(|_| ());
        error!("activate_profile({}) failed, rolled back: {}", safe, e);
        return Err(match rb {
            Ok(()) => e,
            Err(rb_err) => Error::Other(format!(
                "activate_profile({}) failed ({}), and rollback also failed: {}",
                safe, e, rb_err
            )),
        });
    }

    info!("Profile activated: {}", safe);
    sync_doh_endpoints(app);
    if let Err(error) = refresh_tray(app).await {
        warn!("Profile activated but tray refresh failed: {}", error);
    }
    let _ = app.emit("profile-activated", serde_json::json!({ "profile": safe }));
    Ok(())
}

#[cfg(desktop)]
pub(crate) async fn refresh_tray(app: &AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let generation = state
        .tray_refresh_generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        .wrapping_add(1);

    let groups = {
        let core_guard = state.core_manager.get();
        match core_guard {
            Some(core) if matches!(core.status(), crate::core::manager::CoreStatus::Running) => {
                core.get_proxy_groups().await.unwrap_or_default()
            }
            None => Vec::new(),
            Some(_) => Vec::new(),
        }
    };
    if state
        .tray_refresh_generation
        .load(std::sync::atomic::Ordering::SeqCst)
        != generation
    {
        return Ok(());
    }
    let config = { state.config_manager.lock().unwrap().get_config() };
    let i18n = crate::i18n::loader::I18n::new(&config.locale);
    let mut core_status = state
        .core_manager
        .get()
        .as_ref()
        .map(|core| core.status())
        .unwrap_or_default();
    if matches!(core_status, crate::core::manager::CoreStatus::Running)
        && state.link_health.get() == crate::core::link_health::LinkHealth::Degraded
    {
        core_status = crate::core::manager::CoreStatus::Degraded {
            reason: "link health degraded".to_string(),
        };
    }
    let expected_proxy =
        crate::proxy::system_proxy::managed_proxy_config(config.general.mixed_port);
    let system_proxy_active = crate::proxy::system_proxy::get_system_proxy()
        .ok()
        .map(|actual| actual.enabled && actual.address == expected_proxy.address);
    let tun_active = match state.core_manager.get() {
        Some(core) => core.get_tun_enable().await.ok(),
        None => None,
    };
    let proxies = core_groups_to_tray(&groups);

    let tray_guard = state.tray.lock().unwrap();
    if state
        .tray_refresh_generation
        .load(std::sync::atomic::Ordering::SeqCst)
        != generation
    {
        return Ok(());
    }
    if let Some(tray) = tray_guard.as_ref() {
        let handle = tray.app_handle().clone();
        crate::tray::builder::update_tray_menu(
            &handle,
            tray,
            &core_status,
            crate::tray::builder::TakeoverStatus {
                system_proxy_active,
                tun_active,
            },
            &proxies,
            &config,
            &i18n,
        )?;
    }
    Ok(())
}

pub(crate) fn schedule_tray_refresh(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = refresh_tray(&app).await {
            warn!("Tray refresh after core status change failed: {}", e);
        }
    });
}

#[cfg(mobile)]
pub(crate) async fn refresh_tray(_app: &AppHandle) -> Result<()> {
    Ok(())
}
#[cfg(desktop)]
fn core_groups_to_tray(groups: &[serde_json::Value]) -> Vec<ProxyGroupInfo> {
    groups
        .iter()
        .filter_map(|g| {
            let name = g.get("name").and_then(|v| v.as_str())?.to_string();
            let now = g
                .get("now")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let all = g
                .get("all")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let subgroups: Vec<ProxySubgroupInfo> = all
                .iter()
                .filter_map(|p| {
                    p.as_str().map(|s| ProxySubgroupInfo {
                        name: s.to_string(),
                        is_selected: s == now,
                    })
                })
                .collect();
            Some(ProxyGroupInfo {
                name,
                is_selected: false,
                subgroups,
            })
        })
        .collect()
}
