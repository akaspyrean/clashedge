//! Persisted rolling node availability and latency scores.
//!
//! A session probes each node against three independent public endpoints. At
//! least two successful points count as an available session; the score uses the
//! last 50 sessions per node and is stored under the app data directory.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tracing::warn;

use clashedge_core::now_ms;

use crate::util::error::{Error, Result};

const HISTORY_FILE: &str = "node-health.json";
// Version 3 keys history by the unified pool's effective node name instead
// of `profile:node`: a logical node merged from several subscriptions has one
// identity, so its probe history is shared instead of fragmented per source.
const HISTORY_VERSION: u32 = 3;
const MAX_SESSIONS_PER_NODE: usize = 50;
const MAX_TRACKED_NODES: usize = 500;
const MAX_NODE_NAME_BYTES: usize = 256;
const REQUIRED_SUCCESSFUL_POINTS: usize = 2;
/// Per-network memory only keeps recent evidence; older sessions expire.
const NETWORK_MEMORY_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const PROBE_ENDPOINTS: &[&str] = &[
    // msftconnecttest 优先：Windows NCSI 同源域名，已在 fake-ip-filter 白名单，
    // 不额外触境外连接；后两个端点提供多源冗余（两点成功才计可用）。
    "https://www.msftconnecttest.com/connecttest.txt",
    "http://www.gstatic.com/generate_204",
    "https://cp.cloudflare.com/generate_204",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeProbePoint {
    pub url: String,
    pub delay_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProbeSession {
    tested_at_ms: u64,
    /// Opaque route identity of the network the probe ran on. Only a hash is
    /// ever stored (see `network_key`), never an SSID or an address.
    #[serde(default)]
    network: Option<String>,
    points: Vec<NodeProbePoint>,
}

impl ProbeSession {
    fn successful_points(&self) -> usize {
        self.points
            .iter()
            .filter(|point| point.delay_ms.is_some_and(|delay| delay > 0))
            .count()
    }

    fn available(&self) -> bool {
        self.successful_points() >= REQUIRED_SUCCESSFUL_POINTS
    }

    fn median_latency_ms(&self) -> Option<u64> {
        median_latency(&self.points)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HistoryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    nodes: HashMap<String, VecDeque<ProbeSession>>,
}

/// Summary returned to the UI and used for node ranking.
#[derive(Debug, Clone, Serialize)]
pub struct NodeHealthSummary {
    pub node: String,
    /// Combined 0..100 score: 70% rolling availability, 30% median latency.
    pub score: f64,
    /// Successful sessions divided by retained sessions (0..1).
    pub availability: f64,
    /// Median of successful endpoint latency samples across retained sessions.
    pub median_latency_ms: Option<u64>,
    pub sessions: usize,
    pub last_available: bool,
    pub last_latency_ms: Option<u64>,
    pub last_tested_at_ms: u64,
    /// 延迟波动（标准差）：低延迟但高波动的节点不应优先于稳定节点。
    pub latency_jitter_ms: Option<u64>,
    /// 延迟波动系数（jitter / median）：用于智能切换的稳定性评估。
    pub jitter_ratio: Option<f64>,
    /// 自适应检测间隔建议（秒）：稳定 300 / 正常 120 / 异常 30 / 新节点 60。
    /// 随摘要一起返回，UI 不需要再发一次 IPC 才能拿到调度建议。
    pub recommended_probe_interval: Option<u64>,
}

/// 智能调度建议：检测频率 + 更优候选节点。
#[derive(Debug, Clone, Serialize)]
pub struct ProbeAdvice {
    /// 建议的检测间隔（秒）：稳定 300 / 正常 120 / 异常 30 / 新节点 60。
    pub recommended_interval_sec: u64,
    /// 当前节点健康度不足且存在明显更优候选时给出目标节点名。
    pub suggested_better_node: Option<String>,
}

/// Thread-safe owner for the local rolling history.
pub struct NodeHealthHistory {
    path: PathBuf,
    file: Mutex<HistoryFile>,
}

impl NodeHealthHistory {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(HISTORY_FILE);
        let mut file = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<HistoryFile>(&bytes) {
                Ok(file) => file,
                Err(error) => {
                    warn!("Ignoring invalid node health history: {}", error);
                    HistoryFile::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HistoryFile::default(),
            Err(error) => {
                warn!("Unable to read node health history: {}", error);
                HistoryFile::default()
            }
        };
        if file.version != HISTORY_VERSION {
            // Older layouts (profile-scoped or bare node keys) cannot be mapped
            // onto the unified pool safely; rebuild the short rolling history.
            file = HistoryFile::default();
        }
        for sessions in file.nodes.values_mut() {
            while sessions.len() > MAX_SESSIONS_PER_NODE {
                sessions.pop_front();
            }
        }
        if file.nodes.len() > MAX_TRACKED_NODES {
            let mut names: Vec<_> = file
                .nodes
                .iter()
                .map(|(name, sessions)| {
                    (
                        name.clone(),
                        sessions
                            .back()
                            .map(|session| session.tested_at_ms)
                            .unwrap_or(0),
                    )
                })
                .collect();
            names.sort_by_key(|(_, tested_at)| *tested_at);
            for (name, _) in names.into_iter().take(file.nodes.len() - MAX_TRACKED_NODES) {
                file.nodes.remove(&name);
            }
        }
        file.version = HISTORY_VERSION;
        Self {
            path,
            file: Mutex::new(file),
        }
    }

    pub fn record(
        &self,
        node: &str,
        network: Option<&str>,
        points: Vec<NodeProbePoint>,
    ) -> Result<NodeHealthSummary> {
        if node.trim().is_empty() || node.len() > MAX_NODE_NAME_BYTES {
            return Err(Error::Other(
                "invalid node name for health history".to_string(),
            ));
        }
        // The unified pool guarantees one unique effective name per logical
        // node, so the name is the shared identity across subscriptions.
        let history_key = node.to_string();
        let mut file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let sessions = file.nodes.entry(history_key.clone()).or_default();
        sessions.push_back(ProbeSession {
            tested_at_ms: now_ms(),
            network: network.map(str::to_string),
            points,
        });
        while sessions.len() > MAX_SESSIONS_PER_NODE {
            sessions.pop_front();
        }

        let summary = summarize(node, sessions);
        while file.nodes.len() > MAX_TRACKED_NODES {
            let oldest = file
                .nodes
                .iter()
                .filter(|(name, _)| name.as_str() != history_key.as_str())
                .min_by_key(|(_, history)| {
                    history
                        .back()
                        .map(|session| session.tested_at_ms)
                        .unwrap_or(0)
                })
                .map(|(name, _)| name.clone());
            if let Some(oldest) = oldest {
                file.nodes.remove(&oldest);
            } else {
                break;
            }
        }

        let bytes = serde_json::to_vec(&*file)
            .map_err(|error| Error::Other(format!("serialize node health history: {}", error)))?;
        crate::util::atomic::atomic_write(&self.path, &bytes)?;
        Ok(summary)
    }

    /// T13: 智能切换建议 - 判断是否应该切换到更优节点。
    /// 返回建议切换的目标节点名（如果有明显更优的候选）。
    pub fn suggest_better_node(&self, current: &str, candidates: &[String]) -> Option<String> {
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current_summary = file
            .nodes
            .get(current)
            .map(|sessions| summarize(current, sessions));

        let current_score = current_summary.as_ref().map(|s| s.score).unwrap_or(0.0);
        let current_availability = current_summary
            .as_ref()
            .map(|s| s.availability)
            .unwrap_or(0.0);

        // 当前节点健康度低于阈值时，才考虑切换
        const SWITCH_THRESHOLD: f64 = 0.7; // 可用率 < 70% 考虑切换
        if current_availability >= SWITCH_THRESHOLD {
            return None;
        }

        // 寻找明显更优的候选：可用率 ≥ 80%，且分数比当前高 20% 以上
        let mut best: Option<(String, f64)> = None;
        for candidate in candidates {
            if candidate == current {
                continue;
            }
            let Some(sessions) = file.nodes.get(candidate) else {
                continue;
            };
            let summary = summarize(candidate, sessions);
            if summary.availability < 0.8 {
                continue;
            }
            let improvement = (summary.score - current_score) / current_score.max(1.0);
            if improvement > 0.2
                && best
                    .as_ref()
                    .map(|(_, score)| summary.score > *score)
                    .unwrap_or(true)
            {
                best = Some((candidate.clone(), summary.score));
            }
        }
        best.map(|(name, _)| name)
    }

    /// T13: 自适应检测频率 - 稳定节点降低检测频率，异常节点增加检测频率。
    /// 返回建议的检测间隔（秒）。
    pub fn recommended_probe_interval(&self, node: &str) -> u64 {
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(sessions) = file.nodes.get(node) else {
            return 60; // 新节点：每 60s 检测一次（快速建立基线）
        };
        summarize(node, sessions)
            .recommended_probe_interval
            .unwrap_or(60)
    }

    /// 合并自适应检测频率与切换建议，供 UI / 调度器单次查询。
    pub fn advice(&self, node: &str, candidates: &[String]) -> ProbeAdvice {
        ProbeAdvice {
            recommended_interval_sec: self.recommended_probe_interval(node),
            suggested_better_node: self.suggest_better_node(node, candidates),
        }
    }

    /// Best currently-available node remembered for this network.
    ///
    /// Only recent sessions count; at least one must have succeeded and
    /// successes must outnumber failures. `None` keeps the default scheduling
    /// so a stale memory can never exclude a recovered node for long.
    pub fn best_node_for_network(&self, network: &str, available: &[String]) -> Option<String> {
        if network.is_empty() || available.is_empty() {
            return None;
        }
        let now = now_ms();
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut best: Option<(String, f64, u64)> = None;
        for (node, sessions) in file.nodes.iter() {
            if !available.iter().any(|name| name == node) {
                continue;
            }
            let mut ok = 0usize;
            let mut total = 0usize;
            let mut latest = 0u64;
            for session in sessions {
                if session.network.as_deref() != Some(network) {
                    continue;
                }
                if now.saturating_sub(session.tested_at_ms) > NETWORK_MEMORY_TTL_MS {
                    continue;
                }
                total += 1;
                latest = latest.max(session.tested_at_ms);
                if session.available() {
                    ok += 1;
                }
            }
            if total == 0 || ok == 0 || ok * 2 <= total {
                continue;
            }
            let ratio = ok as f64 / total as f64;
            if best
                .as_ref()
                .map(|(_, best_ratio, best_latest)| (ratio, latest) > (*best_ratio, *best_latest))
                .unwrap_or(true)
            {
                best = Some((node.clone(), ratio, latest));
            }
        }
        best.map(|(node, _, _)| node)
    }

    pub fn summaries(&self, names: Option<&[String]>) -> Vec<NodeHealthSummary> {
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut summaries: Vec<_> = file
            .nodes
            .iter()
            .filter_map(|(node, sessions)| {
                if names.is_some_and(|names| !names.iter().any(|name| name == node)) {
                    return None;
                }
                Some(summarize(node, sessions))
            })
            .collect();
        summaries.sort_by(|a, b| b.score.total_cmp(&a.score));
        summaries
    }
}

/// Opaque, stable key for a route fingerprint.
///
/// The fingerprint can contain interface addresses; only this short digest is
/// persisted, so the memory file carries no network identity in clear text.
pub fn network_key(fingerprint: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(fingerprint.as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn summarize(node: &str, sessions: &VecDeque<ProbeSession>) -> NodeHealthSummary {
    let successful_sessions = sessions
        .iter()
        .filter(|session| session.available())
        .count();
    let availability = if sessions.is_empty() {
        0.0
    } else {
        successful_sessions as f64 / sessions.len() as f64
    };
    let all_points: Vec<NodeProbePoint> = sessions
        .iter()
        .flat_map(|session| session.points.iter().cloned())
        .collect();
    let median_latency_ms = median_latency(&all_points);

    // T13: 计算延迟波动（标准差）和波动系数
    let latencies: Vec<u64> = all_points
        .iter()
        .filter_map(|point| point.delay_ms)
        .filter(|delay| *delay > 0)
        .collect();
    let (latency_jitter_ms, jitter_ratio) = if latencies.len() >= 2 {
        let mean = latencies.iter().sum::<u64>() as f64 / latencies.len() as f64;
        let variance = latencies
            .iter()
            .map(|d| (*d as f64 - mean).powi(2))
            .sum::<f64>()
            / latencies.len() as f64;
        let std_dev = variance.sqrt();
        let ratio = if mean > 0.0 { std_dev / mean } else { 0.0 };
        (Some(std_dev.round() as u64), Some(ratio))
    } else {
        (None, None)
    };

    let latency_score = median_latency_ms
        .map(|latency| 1000.0 / (1000.0 + latency as f64) * 100.0)
        .unwrap_or(0.0);

    // T13: 波动惩罚 - 高波动节点得分下降
    let jitter_penalty = jitter_ratio.map(|r| r * 30.0).unwrap_or(0.0);

    let last = sessions.back();
    NodeHealthSummary {
        node: node.to_string(),
        score: availability * 70.0 + latency_score * 0.30 - jitter_penalty,
        availability,
        median_latency_ms,
        sessions: sessions.len(),
        last_available: last.is_some_and(ProbeSession::available),
        last_latency_ms: last.and_then(ProbeSession::median_latency_ms),
        last_tested_at_ms: last.map(|session| session.tested_at_ms).unwrap_or(0),
        latency_jitter_ms,
        jitter_ratio,
        recommended_probe_interval: Some(recommended_interval(
            availability,
            jitter_ratio,
            sessions,
        )),
    }
}

/// 自适应检测间隔（秒）：
/// - 稳定（可用率 ≥ 90% 且波动 ≤ 0.2）→ 300s，减少后台探测；
/// - 异常（可用率 ≤ 50% 或最近两次都失败）→ 30s，快速确认恢复；
/// - 其余 → 120s；
/// - 无历史 → 60s，先建立基线。
fn recommended_interval(
    availability: f64,
    jitter_ratio: Option<f64>,
    sessions: &VecDeque<ProbeSession>,
) -> u64 {
    if sessions.is_empty() {
        return 60;
    }
    if availability >= 0.9 && jitter_ratio.map(|r| r <= 0.2).unwrap_or(true) {
        300
    } else if availability <= 0.5
        || sessions
            .iter()
            .rev()
            .take(2)
            .filter(|session| !session.available())
            .count()
            >= 2
    {
        30
    } else {
        120
    }
}

fn median_latency(points: &[NodeProbePoint]) -> Option<u64> {
    let mut values: Vec<u64> = points
        .iter()
        .filter_map(|point| point.delay_ms)
        .filter(|delay| *delay > 0)
        .collect();
    values.sort_unstable();
    match values.len() {
        0 => None,
        len if len % 2 == 1 => Some(values[len / 2]),
        len => {
            let lower = values[len / 2 - 1];
            let upper = values[len / 2];
            Some(lower + (upper - lower) / 2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_data_dir() -> PathBuf {
        // Windows clocks can be coarse enough that parallel tests observe the
        // same nanosecond timestamp; a process-wide counter keeps each test's
        // directory unique so one test cannot delete another's files.
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "clashedge-health-{}-{unique}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn points(delay: Option<u64>) -> Vec<NodeProbePoint> {
        PROBE_ENDPOINTS
            .iter()
            .map(|url| NodeProbePoint {
                url: (*url).to_string(),
                delay_ms: delay,
            })
            .collect()
    }

    #[test]
    fn adaptive_interval_scales_with_stability() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        for _ in 0..10 {
            history.record("good", None, points(Some(50))).unwrap();
            history.record("bad", None, points(None)).unwrap();
        }
        assert_eq!(history.recommended_probe_interval("good"), 300);
        assert_eq!(history.recommended_probe_interval("bad"), 30);
        assert_eq!(history.recommended_probe_interval("unknown"), 60);
        // UI 契约：摘要本身必须携带调度建议，否则前端只能拿到永远为 undefined 的字段。
        let good = history.summaries(Some(&["good".to_string()]));
        assert_eq!(good[0].recommended_probe_interval, Some(300));
        let bad = history.summaries(Some(&["bad".to_string()]));
        assert_eq!(bad[0].recommended_probe_interval, Some(30));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn suggest_better_node_only_when_current_is_unhealthy() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        for _ in 0..10 {
            history.record("good", None, points(Some(50))).unwrap();
            history.record("bad", None, points(None)).unwrap();
        }
        let candidates = vec!["good".to_string(), "bad".to_string()];
        assert_eq!(
            history.suggest_better_node("bad", &candidates).as_deref(),
            Some("good")
        );
        assert_eq!(history.suggest_better_node("good", &candidates), None);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn network_memory_prefers_recent_successful_nodes() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        let wifi = network_key("v4=if1:gw192.168.1.1;v4def=if1;v6=None");
        let other = network_key("v4=if2:gw10.0.0.1;v4def=if2;v6=None");
        for _ in 0..3 {
            history.record("A", Some(&wifi), points(Some(80))).unwrap();
            history.record("B", Some(&wifi), points(None)).unwrap();
            history.record("C", Some(&other), points(Some(10))).unwrap();
        }

        let available = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        assert_eq!(
            history.best_node_for_network(&wifi, &available).as_deref(),
            Some("A")
        );
        // Unknown network: no memory, default scheduling stays in charge.
        assert_eq!(history.best_node_for_network("unknown", &available), None);
        // The remembered node is not available any more.
        let without_a = vec!["B".to_string(), "C".to_string()];
        assert_eq!(history.best_node_for_network(&wifi, &without_a), None);
        // Only an opaque digest is stored.
        assert!(!wifi.contains("192.168"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn advice_combines_both_signals() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        for _ in 0..10 {
            history.record("good", None, points(Some(50))).unwrap();
            history.record("bad", None, points(None)).unwrap();
        }
        let advice = history.advice("bad", &["good".to_string()]);
        assert_eq!(advice.recommended_interval_sec, 30);
        assert_eq!(advice.suggested_better_node.as_deref(), Some("good"));
        std::fs::remove_dir_all(dir).ok();
    }
}
