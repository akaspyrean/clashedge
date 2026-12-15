// src-tauri/src/core/manager.rs
//! CoreManager: mihomo 进程生命周期管理 + 外部控制器 API 客户端
//!
//! 单一数据源：`CoreManager` 与 `ConfigManager` 共享同一个
//! `Arc<parking_lot::RwLock<Config>>`，所有读取/修改走同一把锁。
//!
//! 运行架构：
//! - mihomo 以 `-d <data_dir> -f <data_dir>/runtime-config.yaml` 启动；
//!   runtime-config.yaml 由 `core::config::build_runtime_config`
//!   （AppConfig + 激活 Profile）生成，应用级字段不进入运行时配置。
//! - 启动后轮询 REST `/version` 就绪才置 Running，避免"启动假成功"；
//! - 子进程崩溃由 watcher 检测并置 Error + emit；
//! - 运行中重载走 REST `PUT /configs?force=true`（YAML payload），失败回退重启。
//!
//! 本文件只保留：类型定义（CoreStatus / CoreManager 结构体）、构造、
//! 状态/元数据访问器与 REST 转发外观。按单一职责拆分的实现模块：
//! - `core::lifecycle`  —— start/stop/restart/reload 进程生命周期；
//! - `core::supervisor` —— watcher 监督任务、自动重启、崩溃熔断、PID 缓存。
//!
//! 注意：所有 `std::sync::Mutex` guard 都不得跨 `.await` 持有。

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::process::Child;
use tracing::{error, info};

use crate::config::model::Config;
use crate::core::controller::ControllerClient;
use crate::util::error::Result;

pub(super) const READY_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const READY_POLL_INTERVAL: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CoreStatus {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Error(String),
    Recovering {
        reason: String,
        attempt: u32,
    },
    Degraded {
        reason: String,
    },
}

impl fmt::Display for CoreStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            CoreStatus::Stopped => "stopped",
            CoreStatus::Starting => "starting",
            CoreStatus::Running => "running",
            CoreStatus::Stopping => "stopping",
            CoreStatus::Error(e) => return write!(f, "error: {}", e),
            CoreStatus::Recovering { reason, attempt } => {
                return write!(f, "recovering: {} (attempt {})", reason, attempt)
            }
            CoreStatus::Degraded { reason } => return write!(f, "degraded: {}", reason),
        };
        f.write_str(s)
    }
}

pub struct CoreManager {
    pub(super) child: Arc<Mutex<Option<Child>>>,
    pub(super) config: Arc<RwLock<Config>>,
    pub(super) status: Arc<Mutex<CoreStatus>>,
    /// 已获取的版本缓存（运行期间不再反复 `-v` 子进程）。
    /// Arc 供 watcher 任务共享：自愈重启成功后必须失效（新进程版本可能不同）。
    pub(super) version_cache: Arc<Mutex<Option<String>>>,
    pub(super) mihomo_path: PathBuf,
    pub(super) init_error: Option<String>,
    pub(super) data_dir: PathBuf,
    pub(super) node_health: crate::core::node_health::NodeHealthHistory,
    pub(super) controller: ControllerClient,
    pub(super) controller_override: Arc<RwLock<Option<String>>>,
    pub(super) app_handle: AppHandle,
    pub(super) user_stopped: Arc<std::sync::atomic::AtomicBool>,
    /// supervisor generation：每次 start()/stop() 递增。
    /// watcher 捕获自己启动时的 generation，处理事件前先比对——不一致说明
    /// 已有新的 start/stop 流程接管，本 watcher 立即退出。保证任意时刻
    /// 至多一个有效 watcher（否则 stop→start 快速交替时旧 watcher 会盯上
    /// 新 child，崩溃时多个 watcher 同时重启）。
    pub(super) generation: Arc<std::sync::atomic::AtomicU64>,
    pub(super) crash_times: Arc<Mutex<Vec<std::time::Instant>>>,
    pub(super) started_at: Arc<Mutex<Option<std::time::Instant>>>,
    pub(super) applied_hash: Arc<Mutex<Option<String>>>,
    pub(super) lifecycle: Arc<tokio::sync::Mutex<()>>,
}

impl CoreManager {
    pub fn new(app_handle: AppHandle, config: Arc<RwLock<Config>>) -> Result<Self> {
        let data_dir = crate::util::paths::get_app_data_dir(&app_handle)?;

        info!(
            "mihomo path resolution: {} -> {:?}",
            crate::util::paths::portable_mode_diagnostic(),
            crate::util::paths::get_mihomo_path(&app_handle).ok()
        );
        let (mihomo_path, init_error) = match crate::util::paths::get_mihomo_path(&app_handle) {
            Ok(path) => (path, None),
            Err(e) => {
                error!(
                    "mihomo not resolvable at startup: {} (mode: {})",
                    e,
                    crate::util::paths::portable_mode_diagnostic()
                );
                (PathBuf::new(), Some(e.to_string()))
            }
        };

        info!("mihomo path: {:?}", mihomo_path);

        let controller = ControllerClient::new(config.clone())?;
        let node_health = crate::core::node_health::NodeHealthHistory::load(&data_dir);
        Ok(CoreManager {
            child: Arc::new(Mutex::new(None)),
            config: config.clone(),
            status: Arc::new(Mutex::new(CoreStatus::Stopped)),
            version_cache: Arc::new(Mutex::new(None)),
            mihomo_path,
            init_error,
            data_dir,
            node_health,
            controller_override: controller.override_handle(),
            controller,
            app_handle,
            user_stopped: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            crash_times: Arc::new(Mutex::new(Vec::new())),
            started_at: Arc::new(Mutex::new(None)),
            applied_hash: Arc::new(Mutex::new(None)),
            lifecycle: Arc::new(tokio::sync::Mutex::new(())),
        })
    }

    pub fn status(&self) -> CoreStatus {
        self.status.lock().unwrap().clone()
    }

    pub fn is_running(&self) -> bool {
        #[cfg(mobile)]
        {
            return matches!(self.status(), CoreStatus::Running);
        }
        #[cfg(not(mobile))]
        {
            self.child.lock().unwrap().is_some()
        }
    }

    #[cfg(mobile)]
    pub fn set_runtime_status(&self, status: CoreStatus) {
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = status;
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child.lock().unwrap().as_ref().and_then(|c| c.id())
    }

    pub fn mihomo_binary_path(&self) -> PathBuf {
        self.mihomo_path.clone()
    }

    pub fn config(&self) -> Config {
        let mut cfg = self.config.read().clone();
        if let Some(addr) = self.controller_override.read().clone() {
            cfg.proxy.external_controller = addr;
        }
        cfg
    }

    pub fn controller_addr(&self) -> String {
        self.controller.effective_addr()
    }

    pub fn runtime_config_path(&self) -> PathBuf {
        self.data_dir.join("runtime-config.yaml")
    }

    /// 获取版本信息：运行中优先 REST `/version`（缓存），否则 `mihomo -v` 兜底
    pub async fn version(&self) -> Result<String> {
        if self.is_running() {
            if let Some(v) = self.version_cache.lock().unwrap().clone() {
                return Ok(v);
            }
            let url = self.controller.api_url(&["version"], None)?;
            if let Ok(resp) = self
                .controller
                .api_client()
                .get(url)
                .headers(self.controller.api_headers()?)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let Some(v) = json.get("version").and_then(|v| v.as_str()) {
                            let full = format!("mihomo {}", v);
                            *self.version_cache.lock().unwrap() = Some(full.clone());
                            return Ok(full);
                        }
                    }
                }
            }
        }

        let mihomo_path = self.mihomo_path.clone();
        crate::core::integrity::verify_core_binary(&mihomo_path, &self.data_dir)?;
        let mut cmd = tokio::process::Command::new(&mihomo_path);
        cmd.arg("-v");
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let output = cmd.output().await?;
        let stderr_str = String::from_utf8_lossy(&output.stderr);
        let stdout_str = String::from_utf8_lossy(&output.stdout);
        let first = if !stderr_str.is_empty() {
            stderr_str.lines().next()
        } else {
            stdout_str.lines().next()
        };
        Ok(first.unwrap_or("unknown").to_string())
    }

    pub async fn get_status(&self) -> serde_json::Value {
        let status = self.status();
        let running = matches!(status, CoreStatus::Running);
        let version = if running {
            self.version().await.ok()
        } else {
            None
        };
        let link = self
            .app_handle
            .state::<crate::AppState>()
            .link_health
            .get()
            .as_str();
        serde_json::json!({
            "running": running,
            "status": status.to_string(),
            "version": version,
            "link": link,
        })
    }

    pub async fn set_proxy_mode(&self, mode: String) -> Result<()> {
        self.controller.set_proxy_mode(mode).await
    }

    pub async fn apply_tun(&self, enable: bool) -> Result<()> {
        self.controller.apply_tun(enable).await
    }

    pub async fn get_tun_enable(&self) -> Result<bool> {
        self.controller.get_tun_enable().await
    }

    pub async fn recover_after_network_change(&self) -> Result<()> {
        self.controller.recover_after_network_change().await
    }

    pub async fn probe_tun_connectivity(&self) -> Result<bool> {
        self.controller.probe_tun_connectivity().await
    }

    pub async fn get_proxy_groups(&self) -> Result<Vec<serde_json::Value>> {
        let mut groups = self.controller.get_proxy_groups().await?;
        self.enrich_regions_from_geoip(&mut groups).await;
        Ok(groups)
    }

    async fn enrich_regions_from_geoip(&self, groups: &mut [serde_json::Value]) {
        let db = self.data_dir.join("Country.mmdb");
        if !db.is_file() {
            return;
        }
        let servers = crate::util::node_servers::load(&self.data_dir.join("runtime-config.yaml"));
        if servers.is_empty() {
            return;
        }

        let fake_ip_range = {
            let cfg = self.config.read();
            crate::util::fetch::fake_ip_range_from_config(&cfg)
        };

        let mut pending: Vec<(String, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for group in groups.iter() {
            let Some(all) = group.get("all").and_then(|v| v.as_array()) else {
                continue;
            };
            let regions = group.get("regions").and_then(|v| v.as_object());
            for node in all {
                let Some(name) = node.as_str() else {
                    continue;
                };
                if regions.map(|m| m.contains_key(name)).unwrap_or(false) {
                    continue;
                }
                if !seen.insert(name.to_string()) {
                    continue;
                }
                if let Some(server) = servers.get(name) {
                    pending.push((name.to_string(), server.clone()));
                }
            }
        }
        if pending.is_empty() {
            return;
        }

        let semaphore = Arc::new(tokio::sync::Semaphore::new(
            crate::util::geoip::MAX_CONCURRENT_LOOKUPS,
        ));
        let mut tasks = tokio::task::JoinSet::new();
        for (name, server) in pending {
            let db = db.clone();
            let semaphore = semaphore.clone();
            tasks.spawn(async move {
                let _permit = semaphore.acquire_owned().await.ok()?;
                let code = crate::util::geoip::country_code_for_server(
                    &db,
                    &server,
                    fake_ip_range.as_ref(),
                )
                .await?;
                let display = crate::util::region::display_for_code(&code)
                    .map(str::to_string)
                    .unwrap_or_else(|| code.to_ascii_uppercase());
                Some((name, display))
            });
        }

        let mut resolved = std::collections::HashMap::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            match tokio::time::timeout_at(deadline, tasks.join_next()).await {
                Ok(Some(Ok(Some((name, display))))) => {
                    resolved.insert(name, display);
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {
                    tasks.abort_all();
                    break;
                }
            }
        }
        if resolved.is_empty() {
            return;
        }
        merge_resolved_regions(groups, &resolved);
    }
}

fn merge_resolved_regions(
    groups: &mut [serde_json::Value],
    resolved: &std::collections::HashMap<String, String>,
) {
    if resolved.is_empty() {
        return;
    }
    for group in groups.iter_mut() {
        let Some(all) = group.get("all").and_then(|v| v.as_array()) else {
            continue;
        };
        let mut regions = group
            .get("regions")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let mut changed = false;
        for node in all {
            let Some(name) = node.as_str() else {
                continue;
            };
            if let Some(display) = resolved.get(name) {
                regions.insert(name.to_string(), serde_json::Value::String(display.clone()));
                changed = true;
            }
        }
        if changed {
            if let Some(obj) = group.as_object_mut() {
                obj.insert("regions".to_string(), serde_json::Value::Object(regions));
            }
        }
    }
}

impl CoreManager {
    pub async fn select_proxy_group(&self, group: String, proxy: String) -> Result<()> {
        self.controller.select_proxy_group(group, proxy).await
    }

    pub async fn test_proxy_latency(
        &self,
        group: String,
        url: Option<String>,
    ) -> Result<Vec<serde_json::Value>> {
        self.controller.test_proxy_latency(group, url).await
    }

    pub async fn probe_node_health(
        &self,
        node: String,
    ) -> Result<crate::core::node_health::NodeHealthSummary> {
        use crate::core::node_health::{NodeProbePoint, PROBE_ENDPOINTS};

        let (first, second, third) = tokio::join!(
            self.controller
                .test_proxy_latency(node.clone(), Some(PROBE_ENDPOINTS[0].to_string()),),
            self.controller
                .test_proxy_latency(node.clone(), Some(PROBE_ENDPOINTS[1].to_string()),),
            self.controller
                .test_proxy_latency(node.clone(), Some(PROBE_ENDPOINTS[2].to_string()),),
        );
        let probe_delay = |result: Result<Vec<serde_json::Value>>| {
            result
                .ok()
                .and_then(|values| values.first().cloned())
                .and_then(|value| value.get("delay").and_then(serde_json::Value::as_u64))
                .filter(|delay| *delay > 0)
        };
        let points = vec![
            NodeProbePoint {
                url: PROBE_ENDPOINTS[0].to_string(),
                delay_ms: probe_delay(first),
            },
            NodeProbePoint {
                url: PROBE_ENDPOINTS[1].to_string(),
                delay_ms: probe_delay(second),
            },
            NodeProbePoint {
                url: PROBE_ENDPOINTS[2].to_string(),
                delay_ms: probe_delay(third),
            },
        ];
        let network = crate::util::route_watch::network_fingerprint_fast()
            .map(|fingerprint| crate::core::node_health::network_key(&fingerprint));
        self.node_health.record(&node, network.as_deref(), points)
    }

    pub fn get_node_health(
        &self,
        names: Option<&[String]>,
    ) -> Vec<crate::core::node_health::NodeHealthSummary> {
        self.node_health.summaries(names)
    }

    pub fn best_node_for_network(&self, network: &str, available: &[String]) -> Option<String> {
        self.node_health.best_node_for_network(network, available)
    }

    pub fn get_node_probe_advice(
        &self,
        node: String,
        candidates: Vec<String>,
    ) -> crate::core::node_health::ProbeAdvice {
        self.node_health.advice(&node, &candidates)
    }

    pub async fn get_connections(&self) -> Result<serde_json::Value> {
        self.controller.get_connections().await
    }

    pub async fn get_rules(&self) -> Result<Vec<serde_json::Value>> {
        self.controller.get_rules().await
    }

    pub async fn close_all_connections(&self) -> Result<()> {
        self.controller.close_all_connections().await
    }

    pub async fn get_proxies_raw(&self) -> Result<serde_json::Value> {
        self.controller.get_proxies_raw().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_core_status_display() {
        assert_eq!(CoreStatus::Stopped.to_string(), "stopped");
        assert_eq!(CoreStatus::Running.to_string(), "running");
        assert_eq!(CoreStatus::Starting.to_string(), "starting");
    }

    #[test]
    fn merges_geoip_regions_and_keeps_name_based_ones() {
        let mut groups = vec![
            serde_json::json!({
                "name": "人工优选",
                "all": ["JMS-1", "HK-01", "DIRECT"],
                "regions": { "HK-01": "香港" }
            }),
            serde_json::json!({ "name": "自动优选", "all": ["JMS-1"] }),
        ];
        let resolved = std::collections::HashMap::from([("JMS-1".to_string(), "美国".to_string())]);

        merge_resolved_regions(&mut groups, &resolved);

        assert_eq!(groups[0]["regions"]["HK-01"], "香港");
        assert_eq!(groups[0]["regions"]["JMS-1"], "美国");
        assert!(groups[0]["regions"].get("DIRECT").is_none());
        assert_eq!(groups[1]["regions"]["JMS-1"], "美国");
    }
}
