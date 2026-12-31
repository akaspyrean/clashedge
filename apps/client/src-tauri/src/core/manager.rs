//! - 启动后轮询 REST `/version` 就绪才置 Running，避免"启动假成功"；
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
const MAX_CONCURRENT_NODE_PROBES: usize = 4;

#[derive(Clone)]
struct NodeProbeLimiter(Arc<tokio::sync::Semaphore>);

impl NodeProbeLimiter {
    fn new() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(
            MAX_CONCURRENT_NODE_PROBES,
        )))
    }

    async fn acquire(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.0.clone().acquire_owned().await.map_err(|_| {
            crate::util::error::Error::Other("node health probe limiter closed".to_string())
        })
    }
}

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
    pub(super) explicit_user_stop: Arc<std::sync::atomic::AtomicBool>,
    pub(super) auto_start_pending: Arc<std::sync::atomic::AtomicBool>,
    /// 已有新的 start/stop 流程接管，本 watcher 立即退出。保证任意时刻
    pub(super) generation: Arc<std::sync::atomic::AtomicU64>,
    pub(super) crash_times: Arc<Mutex<Vec<std::time::Instant>>>,
    pub(super) started_at: Arc<Mutex<Option<std::time::Instant>>>,
    pub(super) applied_hash: Arc<Mutex<Option<String>>>,
    pub(super) lifecycle: Arc<tokio::sync::Mutex<()>>,
    proxy_selection: tokio::sync::Mutex<()>,
    node_probe_limiter: NodeProbeLimiter,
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
            explicit_user_stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            auto_start_pending: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            crash_times: Arc::new(Mutex::new(Vec::new())),
            started_at: Arc::new(Mutex::new(None)),
            applied_hash: Arc::new(Mutex::new(None)),
            lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            proxy_selection: tokio::sync::Mutex::new(()),
            node_probe_limiter: NodeProbeLimiter::new(),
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

    pub fn mark_explicit_user_stop(&self) {
        self.auto_start_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.explicit_user_stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn clear_explicit_user_stop(&self) {
        self.explicit_user_stop
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn was_explicitly_stopped_by_user(&self) -> bool {
        self.explicit_user_stop
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn request_auto_start(&self) {
        if !self.was_explicitly_stopped_by_user() {
            self.auto_start_pending
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub fn clear_auto_start_request(&self) {
        self.auto_start_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn auto_start_requested(&self) -> bool {
        self.auto_start_pending
            .load(std::sync::atomic::Ordering::SeqCst)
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
        crate::core::spawn::runtime_config_path(&self.data_dir)
    }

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
        crate::core::integrity::verify_core_binary(&mihomo_path)?;
        let output = crate::core::spawn::probe_mihomo_version(&mihomo_path).await?;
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
        let state = self.app_handle.state::<crate::AppState>();
        let link = state.link_health.get().as_str();
        let config = state.config_manager.lock().unwrap().get_config();
        let expected_proxy =
            crate::proxy::system_proxy::managed_proxy_config(config.general.mixed_port);
        let system_proxy_active = crate::proxy::system_proxy::get_system_proxy()
            .ok()
            .map(|actual| actual.enabled && actual.address == expected_proxy.address);
        let tun_active = self.get_tun_enable().await.ok();
        serde_json::json!({
            "running": running,
            "status": status.to_string(),
            "version": version,
            "link": link,
            "system_proxy_active": system_proxy_active,
            "tun_active": tun_active,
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
        let _guard = self.proxy_selection.lock().await;
        self.controller.select_proxy_group(group, proxy).await
    }

    pub async fn select_proxy_group_if_current(
        &self,
        group: String,
        expected_current: &str,
        proxy: String,
    ) -> Result<bool> {
        let _guard = self.proxy_selection.lock().await;
        let proxies = self.controller.get_proxies_raw().await?;
        if !manual_failover_snapshot_is_valid(&proxies, &group, expected_current, &proxy) {
            return Ok(false);
        }
        self.controller
            .select_proxy_group_exact(group, expected_current, proxy)
            .await?;
        Ok(true)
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

        let _permit = self.node_probe_limiter.acquire().await?;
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

    pub fn best_node_for_network(
        &self,
        network: &str,
        available: &[String],
        current: Option<&str>,
    ) -> Option<String> {
        self.node_health
            .best_node_for_network(network, available, current)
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

fn manual_failover_snapshot_is_valid(
    proxies: &serde_json::Value,
    group: &str,
    expected_current: &str,
    candidate: &str,
) -> bool {
    let Some(map) = proxies
        .get("proxies")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    let Some(group_value) = map.get(group) else {
        return false;
    };
    let current_matches =
        group_value.get("now").and_then(serde_json::Value::as_str) == Some(expected_current);
    let current_is_failed = map
        .get(expected_current)
        .and_then(|value| value.get("history"))
        .and_then(serde_json::Value::as_array)
        .and_then(|history| history.last())
        .and_then(|last| last.get("delay"))
        .and_then(serde_json::Value::as_u64)
        == Some(0);
    let candidate_is_member = group_value
        .get("all")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|all| all.iter().any(|name| name.as_str() == Some(candidate)));
    let candidate_is_healthy = map
        .get(candidate)
        .and_then(|value| value.get("history"))
        .and_then(serde_json::Value::as_array)
        .and_then(|history| history.last())
        .and_then(|last| last.get("delay"))
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|delay| delay > 0);
    current_matches && current_is_failed && candidate_is_member && candidate_is_healthy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_failover_requires_same_failed_selection_and_healthy_group_member() {
        let snapshot = serde_json::json!({
            "proxies": {
                "人工优选": { "type": "Selector", "now": "A", "all": ["A", "B"] },
                "A": { "history": [{ "delay": 0 }] },
                "B": { "history": [{ "delay": 120 }] },
                "Outside": { "history": [{ "delay": 80 }] }
            }
        });
        assert!(manual_failover_snapshot_is_valid(
            &snapshot,
            "人工优选",
            "A",
            "B"
        ));
        assert!(!manual_failover_snapshot_is_valid(
            &snapshot,
            "人工优选",
            "Other",
            "B"
        ));
        assert!(!manual_failover_snapshot_is_valid(
            &snapshot,
            "人工优选",
            "A",
            "Outside"
        ));

        let mut recovered = snapshot.clone();
        recovered["proxies"]["A"]["history"] = serde_json::json!([{ "delay": 120 }]);
        assert!(!manual_failover_snapshot_is_valid(
            &recovered,
            "人工优选",
            "A",
            "B"
        ));

        let mut current_untested = snapshot.clone();
        current_untested["proxies"]["A"]["history"] = serde_json::json!([]);
        assert!(!manual_failover_snapshot_is_valid(
            &current_untested,
            "人工优选",
            "A",
            "B"
        ));

        let mut candidate_untested = snapshot.clone();
        candidate_untested["proxies"]["B"]["history"] = serde_json::json!([]);
        assert!(!manual_failover_snapshot_is_valid(
            &candidate_untested,
            "人工优选",
            "A",
            "B"
        ));
    }

    #[tokio::test]
    async fn node_probe_limiter_caps_parallel_health_probes() {
        let limiter = NodeProbeLimiter::new();
        let mut permits = Vec::new();
        for _ in 0..MAX_CONCURRENT_NODE_PROBES {
            permits.push(limiter.acquire().await.unwrap());
        }
        assert_eq!(limiter.0.available_permits(), 0);

        drop(permits.pop());
        assert_eq!(limiter.0.available_permits(), 1);
        permits.push(limiter.acquire().await.unwrap());
        assert_eq!(limiter.0.available_permits(), 0);
    }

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
