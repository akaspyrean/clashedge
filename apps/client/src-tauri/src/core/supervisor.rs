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
use crate::core::manager::{CoreManager, CoreStatus, READY_POLL_INTERVAL, READY_TIMEOUT};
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

    /// 子进程监督循环（CoreSupervisor）：
    ///
    /// - 单 watcher 保证：每个 start() 只 spawn 一个携带 generation 的 watcher，
    ///   任何 start()/stop() 都会递增 generation 使旧 watcher 在下一次轮询时退出；
    /// - 崩溃处理链：状态置 Error → 关闭指向死端口的系统代理（防断网）→
    ///   circuit breaker 判定 → 退避后自动重启 → /version + mixed-port 健康检查
    ///   → 全部通过才恢复系统代理（若用户意图为开）；
    /// - 崩溃熔断：STABLE_RUN_DURATION 内的崩溃记入 CRASH_WINDOW 时间窗，
    ///   窗口内达到 MAX_CRASHES_IN_WINDOW 次即放弃重启；稳定运行超过阈值后的
    ///   崩溃清空窗口（长期正常服务后的偶发崩溃不受历史连坐）。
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

                let sys_proxy_intent = {
                    let state = app_handle.state::<crate::AppState>();
                    let cfg_mgr = state
                        .config_manager
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    cfg_mgr.get_config().general.system_proxy
                };
                let proxy_restore_target = if sys_proxy_intent {
                    let port = config.read().general.mixed_port;
                    match crate::proxy::journal::release_owned_proxy(&data_dir, port) {
                        Ok(crate::proxy::journal::ReleaseOutcome::Restored {
                            restored, ..
                        }) => Some(restored),
                        Ok(crate::proxy::journal::ReleaseOutcome::OwnershipLost)
                        | Ok(crate::proxy::journal::ReleaseOutcome::NoOwnership) => {
                            warn!(
                                "System proxy is no longer owned after core crash; preserving Windows state"
                            );
                            Self::give_up_system_proxy_after_restore_failure(
                                &app_handle,
                                &Error::Other("system proxy ownership changed".to_string()),
                            )
                            .await;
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
                    // 半开重试：冷却后清空崩溃窗口，只做一次探针式恢复。
                    // 探测失败会重新累计并在阈值后再次熔断，形成有界的
                    // 「熔断 → 冷却 → 探测」循环，而不是永久放弃或无限快重试。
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

                let lifecycle_guard = lifecycle.lock().await;
                if !gen_valid(&gen_counter, generation) {
                    break;
                }
                *status_arc
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Starting;
                let _ = app_handle.emit(
                    "core-status-changed",
                    serde_json::json!({ "status": "starting" }),
                );
                if !mihomo_path.exists() {
                    error!("mihomo binary gone; cannot auto-restart");
                    *status_arc
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        CoreStatus::Error("mihomo binary missing; cannot restart".to_string());
                    break;
                }
                let mut cfg = config.read().clone();
                if let Some(addr) = controller_override.read().clone() {
                    cfg.proxy.external_controller = addr;
                }
                let (runtime_config, hash) = match spawn::write_runtime_config(&data_dir, &cfg) {
                    Ok(v) => v,
                    Err(e) => {
                        error!("Failed to write runtime config for restart: {}", e);
                        break;
                    }
                };
                // 本次恢复尝试从现在起算稳定运行时间：若就绪探测失败，
                // 下一次崩溃不能被误判为「稳定运行后的偶发崩溃」而清空熔断窗口。
                *started_at
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(std::time::Instant::now());
                match spawn::spawn_mihomo(&mihomo_path, &data_dir, &runtime_config) {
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
                        drop(lifecycle_guard);
                        match ready {
                            Ok(()) => {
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
                                // 恢复 Windows 系统代理。崩溃时已临时关闭；
                                // 自愈成功后必须按用户意图与真实端口恢复，否则出现
                                // 「UI=开、配置=开、注册表=关」的三态分裂。
                                if let Some(expected) = proxy_restore_target.as_ref() {
                                    let port = config.read().general.mixed_port;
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
                                            Self::give_up_system_proxy_after_restore_failure(
                                                &app_handle,
                                                &e,
                                            ).await;
                                        }
                                    }
                                } else if sys_proxy_intent {
                                    // release 失败时可能是注册表读取/验证的瞬时错误。
                                    // 核心恢复后复读：仍是完整 managed 状态则保持 ON；
                                    // 否则仅把配置意图落回 false，不覆盖未知 Windows 状态。
                                    let port = config.read().general.mixed_port;
                                    let managed =
                                        crate::proxy::system_proxy::managed_proxy_config(port);
                                    if crate::proxy::system_proxy::get_system_proxy()
                                        .map(|current| current != managed)
                                        .unwrap_or(true)
                                    {
                                        Self::give_up_system_proxy_after_restore_failure(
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
                        break;
                    }
                }
            }
        });
    }

    /// 自愈重启后系统代理恢复失败的收尾。
    ///
    /// 前提：崩溃恢复确认 ownership 已释放或重新接管失败，但配置意图仍为 true。
    /// 此时绝不能让 UI 继续把系统代理当作 ON——
    /// ownership helper 已负责安全恢复/保留 journal；这里仅把配置意图改回 false
    /// 并推送事件，绝不再直接写注册表形成第四套恢复逻辑。
    async fn give_up_system_proxy_after_restore_failure(app_handle: &AppHandle, err: &Error) {
        let state = app_handle.state::<crate::AppState>();
        state
            .controller
            .disable_system_proxy_intent(app_handle, &err.to_string())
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
        let url = api_url(&base, &["version"], None)?;
        let headers = reqwest::header::HeaderMap::new();
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        loop {
            let exited = self
                .child
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten());
            if let Some(st) = exited {
                return Err(Error::Other(format!(
                    "mihomo exited during auto-restart startup (code {:?})",
                    st.code()
                )));
            }
            match self
                .api_client
                .get(url.clone())
                .headers(headers.clone())
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => break,
                Ok(_) | Err(_) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(Error::Other(
                            "mihomo did not become ready after auto-restart".to_string(),
                        ));
                    }
                    tokio::time::sleep(READY_POLL_INTERVAL).await;
                }
            }
        }
        let mixed_port = self.config.read().general.mixed_port;
        let proxy_addr = format!("127.0.0.1:{}", mixed_port);
        match crate::core::health::probe_tcp(
            proxy_addr.as_str(),
            crate::core::health::PORT_PROBE_TIMEOUT,
        )
        .await
        {
            Ok(()) => Ok(()),
            Err(e) => Err(Error::Other(format!(
                "mihomo ready but mixed-port {} not listening: {}",
                mixed_port, e
            ))),
        }
    }
}
