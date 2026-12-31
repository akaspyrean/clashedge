use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use parking_lot::RwLock;
use tauri::{AppHandle, Emitter, Manager};
use tokio::process::Child;
use tracing::{debug, error, info, warn};

use crate::config::model::Config;
use crate::core::controller::api_url;
use crate::core::health::parse_bind_error;
use crate::core::manager::{CoreManager, CoreStatus, READY_TIMEOUT};
use crate::core::pipe_http::PipeHttpClient;
use crate::core::spawn;
use crate::util::error::{Error, Result};

const AUTO_RESTART_BACKOFF: Duration = Duration::from_secs(2);

const CRASH_WINDOW: Duration = Duration::from_secs(600);
const MAX_CRASHES_IN_WINDOW: usize = 3;
const STABLE_RUN_DURATION: Duration = Duration::from_secs(300);
const CIRCUIT_COOLDOWN: Duration = Duration::from_secs(600);

impl CoreManager {
    pub(super) fn record_pid_cache(&self) {
        if let Some(pid) = self.child_pid() {
            self.set_pid_cache(pid);
        }
    }

    /// 把 PID 写入全局缓存（子进程确认退出后必须立即清空，防止 PID
    /// 被系统复用后误杀无关进程；stop 失败时保留以支持退出清理追踪）。
    pub(super) fn set_pid_cache(&self, pid: u32) {
        let state = self.app_handle.state::<crate::AppState>();
        state
            .core_pid_cache
            .store(pid, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn clear_pid_cache(&self) {
        let state = self.app_handle.state::<crate::AppState>();
        state
            .core_pid_cache
            .store(0, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn detect_bind_conflict(&self, offset: u64) -> Result<()> {
        detect_bind_conflict_in(&self.data_dir, offset)
    }

    /// - 单 watcher 保证：每个 start() 只 spawn 一个携带 generation 的 watcher，
    pub(super) fn spawn_watcher(&self, generation: u64) {
        let status_arc = self.status.clone();
        let child_handle = self.child.clone();
        let app_handle = self.app_handle.clone();
        let user_stopped = self.user_stopped.clone();
        let gen_counter = self.generation.clone();
        let crash_times = self.crash_times.clone();
        let started_at = self.started_at.clone();
        let mihomo_path: PathBuf = self.mihomo_path.clone();
        let data_dir = self.data_dir.clone();
        let config = self.config.clone();
        let controller_override = self.controller_override.clone();
        let lifecycle = self.lifecycle.clone();
        let api_client = self.controller.api_client().clone();
        let version_cache = self.version_cache.clone();
        let applied_hash = self.applied_hash.clone();

        let gen_valid = |g: &Arc<std::sync::atomic::AtomicU64>, expected: u64| -> bool {
            g.load(std::sync::atomic::Ordering::SeqCst) == expected
        };

        tokio::spawn(async move {
            let mut ticks: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                ticks += 1;
                if ticks.is_multiple_of(120) {
                    spawn::trim_running_logs(&data_dir, 20 * 1024 * 1024);
                }

                if !gen_valid(&gen_counter, generation) {
                    debug!("supervisor watcher {} superseded; exiting", generation);
                    break;
                }

                let (gone, took_child) = {
                    let mut guard = child_handle
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    match guard.as_mut() {
                        Some(c) => match c.try_wait() {
                            Ok(Some(_)) => {
                                guard.take();
                                let state = app_handle.state::<crate::AppState>();
                                state
                                    .core_pid_cache
                                    .store(0, std::sync::atomic::Ordering::SeqCst);
                                (true, true)
                            }
                            Ok(None) => (false, false),
                            Err(e) => {
                                warn!("try_wait failed: {}; treating child as not exited", e);
                                (false, false)
                            }
                        },
                        None => (true, true),
                    }
                };

                if !gone {
                    continue;
                }

                let _ = took_child;

                {
                    let st = status_arc
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if *st == CoreStatus::Stopped || *st == CoreStatus::Stopping {
                        break;
                    }
                }

                if !gen_valid(&gen_counter, generation) {
                    break;
                }

                let state = app_handle.state::<crate::AppState>();
                // 崩溃收尾（发布状态 + 安全释放已拥有的代理）与自动重启分离：
                // controller gate 被拒绝（如备份恢复待处理）时仍必须完成收尾，
                // 但绝不能写配置或自动重启。
                let crash_gate = match state
                    .controller
                    .acquire_background_lifecycle_gate(&app_handle)
                    .await
                {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        warn!("Crash finalization degraded by controller state: {error}");
                        None
                    }
                };
                let crash_lifecycle_guard = if crash_gate.is_some() {
                    Some(lifecycle.lock().await)
                } else {
                    None
                };
                if !gen_valid(&gen_counter, generation) {
                    break;
                }
                *status_arc
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    CoreStatus::Error("mihomo exited unexpectedly".to_string());
                error!("mihomo exited unexpectedly");
                let _ = app_handle.emit(
                    "core-status-changed",
                    serde_json::json!({
                        "status": "error: mihomo exited unexpectedly"
                    }),
                );
                crate::core::runtime::schedule_tray_refresh(&app_handle);

                let (sys_proxy_intent, crash_port) = {
                    let state = app_handle.state::<crate::AppState>();
                    let cfg_mgr = state
                        .config_manager
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let config = cfg_mgr.get_config();
                    (config.general.system_proxy, config.general.mixed_port)
                };
                let proxy_restore_target = if sys_proxy_intent {
                    match crate::proxy::journal::release_owned_proxy(&data_dir, crash_port) {
                        Ok(crate::proxy::journal::ReleaseOutcome::Restored {
                            restored, ..
                        }) => Some(restored),
                        Ok(crate::proxy::journal::ReleaseOutcome::OwnershipLost)
                        | Ok(crate::proxy::journal::ReleaseOutcome::NoOwnership) => {
                            warn!(
                                "System proxy is no longer owned after core crash; preserving Windows state"
                            );
                            if let Some(_gate) = crash_gate.as_ref() {
                                state
                                    .controller
                                    .disable_system_proxy_intent_locked(
                                        &app_handle,
                                        "system proxy ownership changed",
                                    )
                                    .await;
                            }
                            None
                        }
                        Err(e) => {
                            error!(
                                "Cannot safely release system proxy after core crash; journal kept: {}",
                                e
                            );
                            None
                        }
                    }
                } else {
                    None
                };
                if crash_gate.is_none() {
                    // gate 拒绝说明恢复待处理或已降级：不写配置、不自动重启。
                    break;
                }
                drop(crash_lifecycle_guard);
                drop(crash_gate);

                if user_stopped.load(std::sync::atomic::Ordering::SeqCst) {
                    info!("User stopped core; not auto-restarting");
                    break;
                }

                let now = std::time::Instant::now();
                let crashes_in_window = {
                    let mut times = crash_times
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let stable = started_at
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .map(|s| now.duration_since(s) >= STABLE_RUN_DURATION)
                        .unwrap_or(false);
                    if stable {
                        times.clear();
                        info!(
                            "Core ran stable for >= {:?}; crash window reset",
                            STABLE_RUN_DURATION
                        );
                    }
                    times.retain(|t| now.duration_since(*t) <= CRASH_WINDOW);
                    times.push(now);
                    times.len()
                };
                if crashes_in_window >= MAX_CRASHES_IN_WINDOW {
                    error!(
                        "mihomo crashed {} times within {:?}; circuit breaker open, \
                         probing again in {:?}",
                        crashes_in_window, CRASH_WINDOW, CIRCUIT_COOLDOWN
                    );
                    if let Err(error) = crate::util::notify::send_once(
                        &app_handle,
                        "core-circuit-open".to_string(),
                        "Proxy core stopped",
                        "The proxy core kept crashing and automatic restart was paused.",
                    ) {
                        warn!("Could not show core recovery notification: {}", error);
                    }
                    tokio::time::sleep(CIRCUIT_COOLDOWN).await;
                    if !gen_valid(&gen_counter, generation) {
                        break;
                    }
                    if user_stopped.load(std::sync::atomic::Ordering::SeqCst) {
                        info!("User stopped core during circuit cooldown; not retrying");
                        break;
                    }
                    crash_times
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clear();
                    info!("Circuit breaker half-open; attempting one recovery restart");
                } else {
                    let backoff = AUTO_RESTART_BACKOFF * (1u32 << (crashes_in_window - 1).min(4));
                    warn!(
                        "Auto-restarting mihomo (crash {}/{} within {:?}) after {:?}",
                        crashes_in_window, MAX_CRASHES_IN_WINDOW, CRASH_WINDOW, backoff
                    );
                    tokio::time::sleep(backoff).await;
                }

                if !gen_valid(&gen_counter, generation) {
                    break;
                }

                let state = app_handle.state::<crate::AppState>();
                let _controller_guard = match state
                    .controller
                    .acquire_background_lifecycle_gate(&app_handle)
                    .await
                {
                    Ok(guard) => guard,
                    Err(error) => {
                        warn!("Automatic core restart blocked by controller state: {error}");
                        break;
                    }
                };
                let _lifecycle_guard = lifecycle.lock().await;
                if !gen_valid(&gen_counter, generation) {
                    break;
                }
                let latest_config = state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_config();
                let sys_proxy_intent = latest_config.general.system_proxy;
                let proxy_port_unchanged = latest_config.general.mixed_port == crash_port;
                #[cfg(windows)]
                if let Err(error) = crate::security::tighten_windows_kill_switch(&app_handle).await
                {
                    error!(
                        "Auto-restart blocked: failed to tighten Windows protection: {}",
                        error
                    );
                    *status_arc
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        CoreStatus::Error(error.to_string());
                    let _ = app_handle.emit(
                        "core-status-changed",
                        serde_json::json!({ "status": format!("error: {}", error) }),
                    );
                    crate::core::runtime::schedule_tray_refresh(&app_handle);
                    break;
                }
                *status_arc
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Starting;
                let _ = app_handle.emit(
                    "core-status-changed",
                    serde_json::json!({ "status": "starting" }),
                );
                crate::core::link_health::set_for_app(
                    &app_handle,
                    crate::core::link_health::LinkHealth::Unknown,
                );
                crate::core::runtime::schedule_tray_refresh(&app_handle);
                if !mihomo_path.exists() {
                    error!("mihomo binary gone; cannot auto-restart");
                    let reason = "mihomo binary missing; cannot restart".to_string();
                    *status_arc
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        CoreStatus::Error(reason.clone());
                    let _ = app_handle.emit(
                        "core-status-changed",
                        serde_json::json!({ "status": format!("error: {}", reason) }),
                    );
                    crate::core::runtime::schedule_tray_refresh(&app_handle);
                    break;
                }
                let mut cfg = config.read().clone();
                if let Some(addr) = controller_override.read().clone() {
                    cfg.proxy.external_controller = addr;
                }
                let (runtime_config, hash, mrs_full) =
                    match spawn::write_runtime_config(&data_dir, &cfg) {
                        Ok(v) => v,
                        Err(e) => {
                            error!("Failed to write runtime config for restart: {}", e);
                            *status_arc
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                CoreStatus::Error(e.to_string());
                            let _ = app_handle.emit(
                                "core-status-changed",
                                serde_json::json!({ "status": format!("error: {}", e) }),
                            );
                            crate::core::runtime::schedule_tray_refresh(&app_handle);
                            break;
                        }
                    };
                // 下一次崩溃不能被误判为「稳定运行后的偶发崩溃」而清空熔断窗口。
                *started_at
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(std::time::Instant::now());
                match spawn::spawn_mihomo(&mihomo_path, &data_dir, &runtime_config, mrs_full) {
                    Ok(spawned) => {
                        let stdout_offset = spawned.stdout_offset;
                        let child = spawned.child;
                        if let Some(pid) = child.id() {
                            app_handle
                                .state::<crate::AppState>()
                                .core_pid_cache
                                .store(pid, std::sync::atomic::Ordering::SeqCst);
                        }
                        *child_handle
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(child);
                        let core_manager_for_check = AutoRestartChecker {
                            child: child_handle.clone(),
                            api_client: api_client.clone(),
                            config: config.clone(),
                            controller_override: controller_override.clone(),
                        };
                        let ready = core_manager_for_check
                            .wait_ready_and_check_port()
                            .await
                            .and_then(|()| detect_bind_conflict_in(&data_dir, stdout_offset));
                        if !gen_valid(&gen_counter, generation) {
                            let mut child = child_handle
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .take();
                            if let Some(child) = child.as_mut() {
                                let _ = child.kill().await;
                            }
                            app_handle
                                .state::<crate::AppState>()
                                .core_pid_cache
                                .store(0, std::sync::atomic::Ordering::SeqCst);
                            spawn::clear_session(&data_dir);
                            break;
                        }
                        match ready {
                            Ok(()) => {
                                #[cfg(windows)]
                                if let Err(error) =
                                    crate::security::reconcile_windows_kill_switch(&app_handle)
                                        .await
                                {
                                    error!(
                                        "Auto-restarted core failed Windows protection reconciliation: {}",
                                        error
                                    );
                                    let zombie = child_handle
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                                        .take();
                                    if let Some(mut c) = zombie {
                                        let _ = c.kill().await;
                                    }
                                    app_handle
                                        .state::<crate::AppState>()
                                        .core_pid_cache
                                        .store(0, std::sync::atomic::Ordering::SeqCst);
                                    spawn::clear_session(&data_dir);
                                    *status_arc
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                        CoreStatus::Error(error.to_string());
                                    let _ = app_handle.emit(
                                        "core-status-changed",
                                        serde_json::json!({"status": format!("error: {}", error)}),
                                    );
                                    crate::core::runtime::schedule_tray_refresh(&app_handle);
                                    break;
                                }
                                *status_arc
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    CoreStatus::Running;
                                *applied_hash
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some(hash.clone());
                                *started_at
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some(std::time::Instant::now());
                                let _ = app_handle.emit(
                                    "core-status-changed",
                                    serde_json::json!({ "status": "running" }),
                                );
                                crate::core::link_health::set_for_app(
                                    &app_handle,
                                    crate::core::link_health::LinkHealth::Unknown,
                                );
                                crate::core::runtime::schedule_tray_refresh(&app_handle);
                                // 自愈成功后必须按用户意图与真实端口恢复，否则出现
                                if sys_proxy_intent && proxy_port_unchanged {
                                    if let Some(expected) = proxy_restore_target.as_ref() {
                                        let port = latest_config.general.mixed_port;
                                        match crate::proxy::journal::acquire_system_proxy_if_unchanged(
                                        &data_dir,
                                        port,
                                        Some(expected),
                                    ) {
                                        Ok(()) => info!(
                                            "System proxy safely reacquired after auto-restart (127.0.0.1:{})",
                                            port
                                        ),
                                        Err(e) => {
                                            error!(
                                                "Failed to restore system proxy after \
                                                 auto-restart: {}",
                                                e
                                            );
                                            Self::give_up_system_proxy_after_restore_failure_locked(
                                                &app_handle,
                                                &e,
                                            ).await;
                                        }
                                    }
                                    } else {
                                        Self::give_up_system_proxy_after_restore_failure_locked(
                                            &app_handle,
                                            &Error::Other(
                                                "system proxy ownership could not be confirmed after core restart"
                                                    .to_string(),
                                            ),
                                        )
                                        .await;
                                    }
                                } else if sys_proxy_intent {
                                    let port = latest_config.general.mixed_port;
                                    let managed =
                                        crate::proxy::system_proxy::managed_proxy_config(port);
                                    if crate::proxy::system_proxy::get_system_proxy()
                                        .map(|current| current != managed)
                                        .unwrap_or(true)
                                    {
                                        Self::give_up_system_proxy_after_restore_failure_locked(
                                            &app_handle,
                                            &Error::Other(
                                                "system proxy ownership could not be confirmed after core restart"
                                                    .to_string(),
                                            ),
                                        ).await;
                                    }
                                }
                                info!("mihomo auto-restarted successfully");
                                *version_cache
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                                continue;
                            }
                            Err(e) => {
                                error!("mihomo auto-restart failed readiness check: {}", e);
                                *status_arc
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    CoreStatus::Error(e.to_string());
                                let _ = app_handle.emit(
                                    "core-status-changed",
                                    serde_json::json!({ "status": format!("error: {}", e) }),
                                );
                                crate::core::runtime::schedule_tray_refresh(&app_handle);
                                let zombie = child_handle
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                                    .take();
                                if let Some(mut c) = zombie {
                                    let _ = c.kill().await;
                                    // 僵尸进程被取走并清理后，PID 缓存必须清空，
                                    // 否则旧 PID 残留、应用退出时可能误杀被复用的进程。
                                    let state = app_handle.state::<crate::AppState>();
                                    state
                                        .core_pid_cache
                                        .store(0, std::sync::atomic::Ordering::SeqCst);
                                    spawn::clear_session(&data_dir);
                                }
                                continue;
                            }
                        }
                    }
                    Err(e) => {
                        error!("Failed to spawn mihomo on auto-restart: {}", e);
                        *status_arc
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                            CoreStatus::Error(e.to_string());
                        let _ = app_handle.emit(
                            "core-status-changed",
                            serde_json::json!({ "status": format!("error: {}", e) }),
                        );
                        crate::core::runtime::schedule_tray_refresh(&app_handle);
                        break;
                    }
                }
            }
        });
    }

    /// 此时绝不能让 UI 继续把系统代理当作 ON——
    /// 并推送事件，绝不再直接写注册表形成第四套恢复逻辑。
    async fn give_up_system_proxy_after_restore_failure_locked(
        app_handle: &AppHandle,
        err: &Error,
    ) {
        let state = app_handle.state::<crate::AppState>();
        state
            .controller
            .disable_system_proxy_intent_locked(app_handle, &err.to_string())
            .await;
    }
}

pub(super) fn detect_bind_conflict_in(data_dir: &std::path::Path, offset: u64) -> Result<()> {
    let content = spawn::read_log_since(data_dir, offset);
    match parse_bind_error(&content) {
        Some(msg) => Err(Error::Other(msg)),
        None => Ok(()),
    }
}

struct AutoRestartChecker {
    child: Arc<Mutex<Option<Child>>>,
    api_client: PipeHttpClient,
    config: Arc<RwLock<Config>>,
    controller_override: Arc<RwLock<Option<String>>>,
}

impl AutoRestartChecker {
    async fn wait_ready_and_check_port(&self) -> Result<()> {
        let addr = crate::core::controller::effective_controller_addr(
            &self.config,
            &self.controller_override,
        );
        let base = if addr.starts_with("http://") || addr.starts_with("https://") {
            addr
        } else {
            format!("http://{}", addr)
        };
        let headers =
            crate::core::controller::authorization_headers(&self.config.read().proxy.secret)?;
        let version_url = api_url(&base, &["version"], None)?;
        crate::core::lifecycle::wait_controller_ready(
            &self.child,
            &self.api_client,
            &version_url,
            &headers,
            READY_TIMEOUT,
        )
        .await?;
        let mixed_port = self.config.read().general.mixed_port;
        let configs_url = api_url(&base, &["configs"], None)?;
        crate::core::lifecycle::wait_mixed_port_ready(
            &self.api_client,
            &configs_url,
            &headers,
            mixed_port,
        )
        .await?;
        #[cfg(windows)]
        if self.config.read().tun.enable {
            let api_client = self.api_client.clone();
            let tun_headers = headers.clone();
            let tun_configs_url = configs_url.clone();
            let activated = crate::core::lifecycle::wait_until(
                READY_TIMEOUT,
                crate::core::manager::READY_POLL_INTERVAL,
                move || {
                    let api_client = api_client.clone();
                    let headers = tun_headers.clone();
                    let url = tun_configs_url.clone();
                    async move {
                        match api_client.get(url).headers(headers).send().await {
                            Ok(resp) if resp.status().is_success() => resp
                                .json::<serde_json::Value>()
                                .await
                                .map(|v| crate::core::controller::parse_tun_enable(&v))
                                .unwrap_or(false),
                            _ => false,
                        }
                    }
                },
            )
            .await;
            if !activated {
                return Err(Error::Other(
                    "mihomo did not activate TUN in time".to_string(),
                ));
            }
        }
        Ok(())
    }
}
