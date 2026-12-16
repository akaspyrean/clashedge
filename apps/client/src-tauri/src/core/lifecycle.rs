use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::HeaderMap;
use tauri::Emitter;
use tokio::process::Child;
use tracing::{debug, error, info, warn};

use crate::config::model::Config;
use crate::core::health::{normalize_dns_listen, probe_str_addr, probe_tcp};
use crate::core::manager::{CoreManager, CoreStatus, READY_POLL_INTERVAL, READY_TIMEOUT};
use crate::core::pipe_http::PipeHttpClient;
use crate::core::spawn;
use crate::util::error::{Error, Result};

const MIXED_PORT_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Shared by the first start and the supervisor's auto-restart: poll the
/// controller until it answers, failing fast if the child exits meanwhile.
pub(super) async fn wait_controller_ready(
    child: &Mutex<Option<Child>>,
    api_client: &PipeHttpClient,
    version_url: &reqwest::Url,
    headers: &HeaderMap,
    timeout: Duration,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let exited = child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten());
        if let Some(st) = exited {
            return Err(Error::Other(format!(
                "mihomo exited during startup (code {:?})",
                st.code()
            )));
        }

        match api_client
            .get(version_url.clone())
            .headers(headers.clone())
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => return Ok(()),
            Ok(_) | Err(_) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(Error::Other(
                        "mihomo did not become ready in time (external controller unreachable)"
                            .to_string(),
                    ));
                }
                tokio::time::sleep(READY_POLL_INTERVAL).await;
            }
        }
    }
}

async fn live_mixed_port(
    api_client: &PipeHttpClient,
    configs_url: &reqwest::Url,
    headers: &HeaderMap,
) -> Result<Option<u16>> {
    let resp = api_client
        .get(configs_url.clone())
        .headers(headers.clone())
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(Error::Other(format!(
            "GET /configs returned {}",
            resp.status()
        )));
    }
    let live: serde_json::Value = resp.json().await.map_err(|e| Error::Other(e.to_string()))?;
    Ok(live
        .get("mixed-port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok()))
}

/// Shared by the first start and the supervisor's auto-restart: the live
/// mixed-port must be the configured one and actually accept TCP.
pub(super) async fn wait_mixed_port_ready(
    api_client: &PipeHttpClient,
    configs_url: &reqwest::Url,
    headers: &HeaderMap,
    expected: u16,
) -> Result<()> {
    let mut last: Option<Error> = None;
    for _ in 0..8 {
        match live_mixed_port(api_client, configs_url, headers).await {
            Ok(Some(p)) if p == expected => {
                match probe_tcp(("127.0.0.1", expected), MIXED_PORT_PROBE_TIMEOUT).await {
                    Ok(()) => return Ok(()),
                    Err(e) => last = Some(e),
                }
            }
            Ok(other) => {
                last = Some(Error::Other(format!(
                    "live mixed-port is {:?}, expected {}",
                    other, expected
                )))
            }
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
    Err(Error::Other(format!(
        "端口 {} 未能监听：{}",
        expected,
        last.map(|e| e.to_string()).unwrap_or_default()
    )))
}

impl CoreManager {
    fn write_runtime_config(&self, config: &Config) -> Result<String> {
        spawn::write_runtime_config(&self.data_dir, config).map(|(_, hash, _)| hash)
    }

    /// 进入可解释的 Error 状态并推送 `core-status-changed`。
    /// 所有启动/停止失败路径都必须以本方法收尾，保证 UI 绝不呈现
    /// 假运行 / 假停止 / 永久 Starting。
    fn transition_to_error_and_emit(&self, err: Error) -> Error {
        let text = err.to_string();
        error!("Core entered error state: {}", text);
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Error(text.clone());
        let _ = self.app_handle.emit(
            "core-status-changed",
            serde_json::json!({ "status": format!("error: {}", text) }),
        );
        err
    }

    /// 轮询 try_wait 直到子进程确认退出或超时。try_wait 可重复调用
    /// （wait() 在超时取消后不能可靠二次调用），用于 stop_locked /
    /// 自动重启失败清理后确认进程确实消失（停止假成功防护）。
    async fn confirm_child_exit(&self, child: &mut Child, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) => {}
                Err(_) => return false,
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn start(&self) -> Result<()> {
        let _lifecycle_guard = self.lifecycle.lock().await;
        self.start_locked().await
    }

    /// start 实现体（调用方必须已持有 lifecycle 锁）。
    async fn start_locked(&self) -> Result<()> {
        if self.is_running() {
            return Ok(());
        }

        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;

        self.user_stopped
            .store(false, std::sync::atomic::Ordering::SeqCst);

        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Starting;

        let mihomo_path = self.mihomo_path.clone();
        let data_dir = self.data_dir.clone();

        // 初始化阶段已判定内核缺失：直接给出可操作提示（便携模式提示检查
        // App/clash-edge-core.exe；安装版提示 sidecar 打包），而不是裸路径。
        // 所有启动失败路径都必须进入可解释的 Error 并推送 core-status-changed
        // （不得永久停在 Starting / 假运行 / 假停止）。
        if let Some(hint) = self.init_error.clone() {
            let err = Error::NotFound(hint);
            return Err(self.transition_to_error_and_emit(err));
        }

        if !mihomo_path.exists() {
            let hint = crate::util::paths::mihomo_missing_hint(&self.app_handle);
            let err = Error::NotFound(hint);
            return Err(self.transition_to_error_and_emit(err));
        }

        {
            let (d, m) = (data_dir.clone(), mihomo_path.clone());
            match tokio::task::spawn_blocking(move || spawn::reclaim_orphan(&d, &m)).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(self.transition_to_error_and_emit(e)),
                Err(e) => {
                    return Err(self.transition_to_error_and_emit(Error::Other(format!(
                        "orphan reclaim task failed: {}",
                        e
                    ))))
                }
            }
        }

        {
            let (m, cfg) = (mihomo_path.clone(), self.config.read().clone());
            match tokio::task::spawn_blocking(move || spawn::preflight(&m, &cfg)).await {
                Ok(Ok(pre)) => {
                    *self.controller_override.write() = pre.controller_override;
                }
                Ok(Err(e)) => return Err(self.transition_to_error_and_emit(e)),
                Err(e) => {
                    return Err(self.transition_to_error_and_emit(Error::Other(format!(
                        "port preflight task failed: {}",
                        e
                    ))))
                }
            }
        }

        // 3. 用当前配置（含激活 Profile）生成运行时配置。
        //    写盘失败（磁盘只读/空间不足等）绝不能停留在 Starting。
        spawn::ensure_rule_files(&data_dir);
        spawn::ensure_geodata(&data_dir);
        let config = self.config();
        let (runtime_config, hash, mrs_full) = match spawn::write_runtime_config(&data_dir, &config)
        {
            Ok(v) => v,
            Err(e) => return Err(self.transition_to_error_and_emit(e)),
        };

        let spawned = match spawn::spawn_mihomo(&mihomo_path, &data_dir, &runtime_config, mrs_full)
        {
            Ok(s) => s,
            Err(e) => return Err(self.transition_to_error_and_emit(e)),
        };
        let stdout_offset = spawned.stdout_offset;
        *self
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(spawned.child);
        self.record_pid_cache();

        match self.wait_ready().await {
            Ok(()) => {
                if let Err(e) = self.wait_mixed_port().await {
                    let _ = self.stop_locked().await;
                    return Err(self.transition_to_error_and_emit(e));
                }
                if let Err(bind_err) = self.detect_bind_conflict(stdout_offset) {
                    let _ = self.stop_locked().await;
                    return Err(self.transition_to_error_and_emit(bind_err));
                }
                *self
                    .status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Running;
                let version_task = self.version();
                let (version_result, _) = tokio::join!(version_task, async {});
                if let Ok(v) = version_result {
                    *self
                        .version_cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(v);
                }
                *self
                    .started_at
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(std::time::Instant::now());
                *self
                    .applied_hash
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hash);
                self.spawn_watcher(generation);
                info!(
                    "mihomo started ({} -d {} -f {})",
                    crate::util::paths::redact_path_for_log(&mihomo_path),
                    crate::util::paths::redact_path_for_log(&data_dir),
                    crate::util::paths::redact_path_for_log(&runtime_config)
                );
                let _ = self.app_handle.emit(
                    "core-status-changed",
                    serde_json::json!({ "status": "running" }),
                );
                Ok(())
            }
            Err(e) => {
                let _ = self.stop_locked().await;
                Err(self.transition_to_error_and_emit(e))
            }
        }
    }

    async fn wait_ready(&self) -> Result<()> {
        let url = self.controller.api_url(&["version"], None)?;
        let headers = self.controller.api_headers()?;
        wait_controller_ready(
            &self.child,
            self.controller.api_client(),
            &url,
            &headers,
            READY_TIMEOUT,
        )
        .await
    }

    async fn wait_mixed_port(&self) -> Result<()> {
        let expected = self.config.read().general.mixed_port;
        let url = self.controller.api_url(&["configs"], None)?;
        let headers = self.controller.api_headers()?;
        wait_mixed_port_ready(self.controller.api_client(), &url, &headers, expected).await
    }

    pub async fn stop(&self) -> Result<()> {
        let _lifecycle_guard = self.lifecycle.lock().await;
        self.stop_locked().await
    }

    /// stop 实现体（调用方必须已持有 lifecycle 锁，见 start_locked 注释）。
    ///
    /// 停止假成功防护：必须确认进程确实退出才能返回 Ok。`child.kill()` 的
    /// 错误逐一检查；仍未退出时按"持句柄 + 映像路径校验"的 `terminate_owned`
    /// 兜底（不再依赖 taskkill）。杀不掉时**不**置 Stopped，
    /// 而是保留可追踪的 PID 在 `core_pid_cache`（供退出清理继续追踪）并进入
    /// Error + 推送 core-status-changed。绝不按进程名杀进程。
    async fn stop_locked(&self) -> Result<()> {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.user_stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let child = self
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(mut child) = child else {
            // 无子进程：除非已处于 Error，否则回到 Stopped 并清空缓存。
            let is_error = matches!(
                *self
                    .status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                CoreStatus::Error(_)
            );
            if !is_error {
                *self
                    .status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Stopped;
            }
            self.clear_pid_cache();
            spawn::clear_session(&self.data_dir);
            return Ok(());
        };

        let pid = child.id();
        info!("Stopping mihomo (PID {})", pid.unwrap_or(0));
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Stopping;

        let kill_result = child.kill().await;
        if let Err(e) = &kill_result {
            debug!("kill() reported error (may already be gone): {}", e);
        }

        let mut stopped = self
            .confirm_child_exit(&mut child, Duration::from_secs(3))
            .await;
        let mut failure_reason: Option<String> = None;

        if !stopped {
            match pid {
                Some(pid) => {
                    warn!(
                        "mihomo did not exit after kill; handle-based terminate fallback (PID {})",
                        pid
                    );
                    let path = self.mihomo_path.clone();
                    let res = tokio::task::spawn_blocking(move || {
                        crate::util::process::terminate_owned(pid, &path, 2000)
                    })
                    .await;
                    match res {
                        Ok(Ok(_)) => {
                            stopped = self
                                .confirm_child_exit(&mut child, Duration::from_secs(2))
                                .await;
                            if !stopped {
                                failure_reason = Some(format!(
                                    "terminate PID {} requested but process is still alive",
                                    pid
                                ));
                            }
                        }
                        Ok(Err(e)) => {
                            failure_reason = Some(format!("terminate PID {} failed: {}", pid, e));
                        }
                        Err(e) => {
                            failure_reason =
                                Some(format!("terminate task for PID {} failed: {}", pid, e));
                        }
                    }
                }
                None => {
                    failure_reason =
                        Some("child has no PID and did not exit after kill".to_string());
                }
            }
        }

        if stopped {
            self.clear_pid_cache();
            spawn::clear_session(&self.data_dir);
            *self
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = CoreStatus::Stopped;
            info!("mihomo stopped");
            Ok(())
        } else {
            if let Some(pid) = pid {
                self.set_pid_cache(pid);
            }
            *self
                .child
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(child);
            let msg = format!(
                "failed to stop mihomo (PID {}): {}",
                pid.map(|p| p.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                failure_reason.unwrap_or_else(|| "unknown reason".to_string())
            );
            error!("{msg}");
            let err = Error::Other(msg);
            Err(self.transition_to_error_and_emit(err))
        }
    }

    pub async fn restart(&self) -> Result<()> {
        let _lifecycle_guard = self.lifecycle.lock().await;
        // tokio Mutex 不可重入：self.stop().await? / self.start().await 会再次
        // lock 同一把锁 → 永久死锁。必须走 *_locked 内部实现体，串行语义不变。
        self.restart_locked().await
    }

    /// restart 实现体（调用方必须已持有 lifecycle 锁，见 start_locked 注释）。
    async fn restart_locked(&self) -> Result<()> {
        self.stop_locked().await?;
        self.start_locked().await
    }

    /// 热重载后的真实运行状态校验。PUT /configs 返回 200 不代表新配置
    /// 真正生效（mihomo 可能静默跳过非法字段/监听失败），必须核对：
    /// 1. `/version` 可达（控制器活着）；
    /// 2. GET /configs 的 mixed-port 与期望一致（关键字段已应用）；
    /// 3. configured mixed-port 实际 TCP 可连接；
    /// 4. dns.enable=true 时对应 listen 端口可连接。
    ///
    /// 任何一项失败都返回 Err，由调用方回滚或回退重启。
    pub async fn verify_runtime_applied(&self) -> Result<()> {
        let url = self.controller.api_url(&["version"], None)?;
        let resp = self
            .controller
            .api_client()
            .get(url)
            .headers(self.controller.api_headers()?)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Other(format!(
                "post-reload check: controller /version returned {}",
                resp.status()
            )));
        }

        let expected_port = self.config.read().general.mixed_port;
        let configs_url = self.controller.api_url(&["configs"], None)?;
        let headers = self.controller.api_headers()?;
        match live_mixed_port(self.controller.api_client(), &configs_url, &headers).await {
            Ok(Some(p)) if p == expected_port => {}
            Ok(other) => {
                return Err(Error::Other(format!(
                    "post-reload check: live mixed-port is {:?}, expected {}",
                    other, expected_port
                )));
            }
            Err(e) => {
                return Err(Error::Other(format!(
                    "post-reload check: GET /configs failed: {}",
                    e
                )));
            }
        }

        probe_tcp(("127.0.0.1", expected_port), MIXED_PORT_PROBE_TIMEOUT).await?;

        let dns = self.config.read().dns.clone();
        if dns.enable && !dns.listen.is_empty() {
            probe_str_addr(&normalize_dns_listen(&dns.listen)).await?;
        }
        Ok(())
    }

    pub fn regen_runtime_config(&self) -> Result<()> {
        let config = self.config();
        self.write_runtime_config(&config).map(|_| ())
    }

    /// 重载配置：重新生成 runtime-config.yaml；若与当前已应用的运行时配置
    /// 内容完全一致（例如只改了语言等应用级字段）则跳过热重载；
    /// 运行中用 REST 热重载，热重载后必须通过健康检查；
    /// REST 失败、校验失败或未运行时回退整进程重启。
    pub async fn reload_config(&self) -> Result<()> {
        self.reload_impl(false).await
    }

    /// 强制重载（用户显式点击"重载配置"、geodata 文件被替换后等必须重新读盘的场景）。
    pub async fn reload_config_force(&self) -> Result<()> {
        self.reload_impl(true).await
    }

    async fn reload_impl(&self, force: bool) -> Result<()> {
        let _lifecycle_guard = self.lifecycle.lock().await;
        let config = self.config();
        let hash = self.write_runtime_config(&config)?;

        if self.is_running() {
            if !force
                && self
                    .applied_hash
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_deref()
                    == Some(hash.as_str())
            {
                debug!("Runtime config unchanged (hash {}); skip hot reload", hash);
                return Ok(());
            }
            let yaml = std::fs::read_to_string(self.runtime_config_path())?;
            let payload = serde_json::json!({ "path": "", "payload": yaml });
            let url = self
                .controller
                .api_url(&["configs"], Some(&[("force", "true")]))?;
            let resp = self
                .controller
                .api_client()
                .put(url)
                .headers(self.controller.api_headers()?)
                .json(&payload)
                .send()
                .await;
            match resp {
                Ok(resp) if resp.status().is_success() => {
                    match self.verify_runtime_applied().await {
                        Ok(()) => {
                            info!("Runtime config hot-reloaded via PUT /configs (health OK)");
                            if let Err(e) = self.controller.close_all_connections().await {
                                warn!("Failed to drain stale connections after hot reload: {}", e);
                            }
                            *self
                                .applied_hash
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hash);
                            if let Ok(v) = self.version().await {
                                *self
                                    .version_cache
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(v);
                            }
                            return Ok(());
                        }
                        Err(e) => {
                            warn!(
                                "Hot-reload health check failed ({}); falling back to restart",
                                e
                            );
                        }
                    }
                }
                Ok(resp) => {
                    warn!(
                        "REST reload returned {}, falling back to restart",
                        resp.status()
                    );
                }
                Err(e) => {
                    warn!("REST reload failed ({}), falling back to restart", e);
                }
            }
        }

        info!("Config rewritten, restarting core");
        self.restart_locked().await
    }
}
