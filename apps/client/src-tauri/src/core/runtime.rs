//! 统一编排层：apply_proxy_mode / apply_tun / apply_system_proxy
//!
//! 前端命令（commands/proxy.rs）与托盘事件（tray/events.rs）都调用这里，
//! 消除两套重复的"改配置 + 动核心"逻辑，确保
//! 「界面状态 = 应用状态 = Mihomo 实际状态 = Windows 实际状态」。
//!
//! 每个入口统一遵循：
//! 1. 校验输入（proxy mode 必须是 mihomo 合法值）；
//! 2. 持久化到共享配置 Arc（内存 + 原子落盘，单一数据源）；
//! 3. 重新生成 runtime-config.yaml（下次启动/重载即生效）；
//! 4. 实时应用（运行中：REST PATCH / configs；失败回退重启或回滚）；
//! 5. 失败则回滚配置；
//! 6. 推送事件给前端，并刷新托盘菜单（勾选状态来自真实状态）。
//!
//! 锁纪律：事务串行锁由 `core::app_controller::AppController` 私有持有，
//! 每个 mutating 入口（本文件的 `*_locked` 函数）由控制器在取锁后调用，
//! 调用方无法绕过。`config_manager` 是 std Mutex（不得跨 `.await` 持有），
//! `core_manager` 是 tokio Mutex（可跨 `.await` 持有）。代码中任何一段
//! 都不同时在两个锁上等待。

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

/// 确认 mihomo 正在运行且 mixed-port 真实可连接。
///
/// 开启系统代理前必须调用——绝不能让 Windows 指向无人监听的代理端口（死代理）。
/// 核心未运行或端口不可连时，按方案优先级先尝试自动启动一次核心；
/// 启动失败或启动后端口仍不可连，返回明确错误（调用方拒绝开启系统代理）。
pub(crate) async fn ensure_core_serving(app: &AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let port = { state.config_manager.lock().unwrap().mixed_port() };

    // 已运行且端口可连 → 直接通过；否则自动启动/重启一次。
    // start()/restart() 内部含就绪探测与 bind 冲突检测，失败会返回 Err。
    let ensured = {
        let guard = state.core_manager.get();
        match guard.as_ref() {
            Some(core) if core.status() == crate::core::manager::CoreStatus::Running => {
                if port_alive(port).await {
                    Ok(())
                } else {
                    warn!(
                        "Core status=running but mixed-port {} not accepting; restarting",
                        port
                    );
                    core.restart().await
                }
            }
            Some(core) => {
                warn!(
                    "System proxy requested but core not running ({}); starting",
                    core.status()
                );
                core.start().await
            }
            None => Err(Error::Other("core manager unavailable".to_string())),
        }
    };
    if let Err(e) = ensured {
        return Err(Error::Other(format!(
            "拒绝开启系统代理：内核未运行且自动启动失败（{}）",
            e
        )));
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
    //    新值而运行时是旧值，违反五态一致。返回合并错误让调用方与用户感知。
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
    refresh_tray(app).await?;
    let _ = app.emit("proxy-mode-changed", serde_json::json!({ "mode": mode }));
    Ok(())
}

pub(crate) async fn apply_tun_locked(app: &AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();

    let old = {
        let mut cfg_mgr = state.config_manager.lock().unwrap();
        let mut cfg = cfg_mgr.get_config();
        let old = cfg.tun.enable;
        cfg.tun.enable = enable;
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

    if let Err(e) = applied {
        rollback_tun(app, old).await;
        error!("apply_tun({}) failed, rolled back: {}", enable, e);
        return Err(e);
    }

    info!("TUN mode {}", if enable { "enabled" } else { "disabled" });
    sync_doh_endpoints(app);
    refresh_tray(app).await?;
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

async fn rollback_tun(app: &AppHandle, old_enable: bool) {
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
        return;
    }

    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        if let Err(e) = live_tun_state(core, old_enable).await {
            warn!(
                "TUN rollback live restore to old state {} failed ({}); restarting",
                old_enable, e
            );
            let _ = core.restart().await;
        }
    }
}

pub(crate) async fn apply_system_proxy_locked(app: &AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();

    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    let mixed_port = state.config_manager.lock().unwrap().mixed_port();

    // 系统代理开启前密钥兜底：若当前配置仍是占位/空/旧遗留密钥，立即轮换。
    // 系统代理开启后，本机所有流量（含局域网可到达路径）都可能触达本地控制器，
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
    refresh_tray(app).await?;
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

    // 0. 校验名称（sanitize 防路径穿越）。
    //    "DIRECT" 是内置预设（无对应文件，build_runtime_config 用内置骨架），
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

    let applied = {
        let core_guard = state.core_manager.get();
        match core_guard.as_ref() {
            // A subscription/profile refresh only changes proxies, groups and
            // rules: hot-reload keeps existing connections alive. Restarting
            // is the fallback when the reload itself fails.
            Some(core) if core.is_running() => match core.reload_config().await {
                Ok(()) => Ok(()),
                Err(reload_error) => {
                    warn!(
                        "Hot reload after profile activation failed ({}); restarting the core",
                        reload_error
                    );
                    core.restart().await
                }
            },
            Some(core) => core.restart().await,
            None => Ok(()),
        }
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
    refresh_tray(app).await?;
    let _ = app.emit("profile-activated", serde_json::json!({ "profile": safe }));
    Ok(())
}

#[cfg(desktop)]
pub(crate) async fn refresh_tray(app: &AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();

    let config = { state.config_manager.lock().unwrap().get_config() };
    let i18n = crate::i18n::loader::I18n::new(&config.locale);

    let (core_status, proxies) = {
        let core_guard = state.core_manager.get();
        let status = core_guard.as_ref().map(|c| c.status()).unwrap_or_default();
        let groups_task = async {
            match core_guard.as_ref() {
                Some(c) => c.get_proxy_groups().await.unwrap_or_default(),
                None => Vec::new(),
            }
        };
        let (groups, _) = tokio::join!(groups_task, async {});
        (status, core_groups_to_tray(&groups))
    };

    let tray_guard = state.tray.lock().unwrap();
    if let Some(tray) = tray_guard.as_ref() {
        let handle = tray.app_handle().clone();
        crate::tray::builder::update_tray_menu(
            &handle,
            tray,
            &core_status,
            &proxies,
            &config,
            &i18n,
        )?;
    }
    Ok(())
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
