use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tracing::warn;

use clashedge_core::now_ms;

use crate::util::error::{Error, Result};

const HISTORY_FILE: &str = "node-health.json";
const HISTORY_VERSION: u32 = 3;
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_SESSIONS_PER_NODE: usize = 50;
const MAX_TRACKED_NODES: usize = 500;
const MAX_NODE_NAME_BYTES: usize = 256;
const REQUIRED_SUCCESSFUL_POINTS: usize = 2;
const NETWORK_MEMORY_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const PROBE_ENDPOINTS: &[&str] = &[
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

#[derive(Debug, Clone, Serialize)]
pub struct NodeHealthSummary {
    pub node: String,
    pub score: f64,
    pub availability: f64,
    pub median_latency_ms: Option<u64>,
    pub sessions: usize,
    pub last_available: bool,
    pub last_latency_ms: Option<u64>,
    pub last_tested_at_ms: u64,
    pub latency_jitter_ms: Option<u64>,
    pub jitter_ratio: Option<f64>,
    pub recommended_probe_interval: Option<u64>,
}

pub struct NodeHealthHistory {
    path: PathBuf,
    file: Mutex<HistoryFile>,
}

impl NodeHealthHistory {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(HISTORY_FILE);
        let mut file = match read_history_bytes(&path) {
            Ok(bytes) => match serde_json::from_slice::<HistoryFile>(&bytes) {
                Ok(file) => file,
                Err(error) => {
                    warn!("Ignoring invalid node health history: {}", error);
                    HistoryFile::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => HistoryFile::default(),
            Err(error) => {
                warn!("Ignoring node health history: {}", error);
                HistoryFile::default()
            }
        };
        if file.version != HISTORY_VERSION {
            // Older layouts (profile-scoped or bare node keys) cannot be mapped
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

    /// Hysteresis: a challenger must beat the current node by this ratio
    /// margin before we switch, so a noisy probe cannot flap the selection.
    pub fn best_node_for_network(
        &self,
        network: &str,
        available: &[String],
        current: Option<&str>,
    ) -> Option<String> {
        const SWITCH_MARGIN: f64 = 0.10;
        if network.is_empty() || available.is_empty() {
            return None;
        }
        let now = now_ms();
        let file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut ranked: Vec<(String, f64, u64)> = Vec::new();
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
            ranked.push((node.clone(), ok as f64 / total as f64, latest));
        }
        ranked.sort_by(|a, b| {
            (b.1, b.2)
                .partial_cmp(&(a.1, a.2))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let (best, best_ratio, _) = ranked.first()?.clone();
        if let Some(current) = current {
            if current != best {
                if let Some((_, current_ratio, _)) =
                    ranked.iter().find(|(node, _, _)| node == current)
                {
                    if best_ratio - current_ratio <= SWITCH_MARGIN {
                        return Some(current.to_string());
                    }
                }
            }
        }
        Some(best)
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

fn read_history_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_HISTORY_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_HISTORY_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "node health history exceeds the size limit",
        ));
    }
    Ok(bytes)
}

pub fn network_key(fingerprint: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(fingerprint.as_bytes());
    crate::util::hash::hex_encode(&digest[..8])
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
    fn history_roundtrips_within_size_limit() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        history.record("node-a", None, points(Some(42))).unwrap();

        let loaded = NodeHealthHistory::load(&dir);

        assert_eq!(loaded.summaries(None)[0].node, "node-a");
        assert_eq!(loaded.summaries(None)[0].sessions, 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn oversized_history_is_ignored_without_replacing_the_file() {
        let dir = temp_data_dir();
        let path = dir.join(HISTORY_FILE);
        let file = std::fs::File::create(&path).unwrap();
        file.set_len((MAX_HISTORY_BYTES + 1) as u64).unwrap();

        let history = NodeHealthHistory::load(&dir);

        assert!(history.summaries(None).is_empty());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            (MAX_HISTORY_BYTES + 1) as u64
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn adaptive_interval_scales_with_stability() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        for _ in 0..10 {
            history.record("good", None, points(Some(50))).unwrap();
            history.record("bad", None, points(None)).unwrap();
        }
        // UI 契约：摘要本身必须携带调度建议，否则前端只能拿到永远为 undefined 的字段。
        let good = history.summaries(Some(&["good".to_string()]));
        assert_eq!(good[0].recommended_probe_interval, Some(300));
        let bad = history.summaries(Some(&["bad".to_string()]));
        assert_eq!(bad[0].recommended_probe_interval, Some(30));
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
            history
                .best_node_for_network(&wifi, &available, None)
                .as_deref(),
            Some("A")
        );
        assert_eq!(
            history.best_node_for_network("unknown", &available, None),
            None
        );
        let without_a = vec!["B".to_string(), "C".to_string()];
        assert_eq!(history.best_node_for_network(&wifi, &without_a, None), None);
        assert!(!wifi.contains("192.168"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn switching_hysteresis_keeps_a_close_current_node() {
        let dir = temp_data_dir();
        let history = NodeHealthHistory::load(&dir);
        let wifi = network_key("v4=if1:gw192.168.1.1;v4def=if1;v6=None");
        for _ in 0..10 {
            history.record("A", Some(&wifi), points(Some(50))).unwrap();
        }
        for _ in 0..9 {
            history.record("B", Some(&wifi), points(Some(60))).unwrap();
        }
        history.record("B", Some(&wifi), points(None)).unwrap(); // 9/10 = 0.9
        let available = vec!["A".to_string(), "B".to_string()];
        assert_eq!(
            history
                .best_node_for_network(&wifi, &available, Some("B"))
                .as_deref(),
            Some("B")
        );
        for _ in 0..3 {
            history.record("B", Some(&wifi), points(None)).unwrap(); // 9/13 ~= 0.69
        }
        assert_eq!(
            history
                .best_node_for_network(&wifi, &available, Some("B"))
                .as_deref(),
            Some("A")
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
