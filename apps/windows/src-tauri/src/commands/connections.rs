// src-tauri/src/commands/connections.rs
//! 连接命令：获取活动连接、关闭全部连接
//!
//! `get_connections` 同时把 mihomo 的逐连接累计计数喂给
//! `clashedge_core::quota::TrafficLedger`，在原始响应上追加
//! `nodeTrafficDelta`（本次快照增量）与 `nodeTrafficTotal`（会话累计）：
//! 前端现有的连接页面不受影响，而订阅流量分配可以复用同一份真实计数。

use crate::util::error::Result;
use clashedge_core::quota::ConnectionSample;
use tauri::{command, Manager};

/// Extract the accounting fields from mihomo's `/connections` payload.
///
/// `chains[0]` is the leaf proxy that actually carried the connection; a
/// connection without an id, a chain or numeric counters is skipped instead of
/// being counted as zero.
fn connection_samples(value: &serde_json::Value) -> Vec<ConnectionSample> {
    value
        .get("connections")
        .and_then(|connections| connections.as_array())
        .into_iter()
        .flatten()
        .filter_map(|connection| {
            Some(ConnectionSample {
                id: connection.get("id")?.as_str()?.to_string(),
                node: connection
                    .get("chains")?
                    .as_array()?
                    .first()?
                    .as_str()?
                    .to_string(),
                upload: connection
                    .get("upload")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
                download: connection
                    .get("download")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0),
            })
        })
        .collect()
}

#[command]
pub async fn get_connections(app: tauri::AppHandle) -> Result<serde_json::Value> {
    let state = app.state::<crate::AppState>();
    let core = state.core_manager.get();
    let Some(core) = core.as_ref() else {
        return Err(crate::util::Error::InvalidState(
            "Core not initialized".to_string(),
        ));
    };
    let mut value = core.get_connections().await?;
    let (delta, total) = {
        let mut ledger = state
            .traffic_ledger
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let delta = ledger.ingest(connection_samples(&value));
        (delta, ledger.totals())
    };
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "nodeTrafficDelta".to_string(),
            serde_json::to_value(delta).unwrap_or(serde_json::Value::Null),
        );
        object.insert(
            "nodeTrafficTotal".to_string(),
            serde_json::to_value(total).unwrap_or(serde_json::Value::Null),
        );
    }
    Ok(value)
}

#[command]
pub async fn close_all_connections(app: tauri::AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let core = state.core_manager.get();
    if let Some(core) = core.as_ref() {
        core.close_all_connections().await
    } else {
        Err(crate::util::Error::InvalidState(
            "Core not initialized".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clashedge_core::quota::TrafficLedger;

    #[test]
    fn samples_use_the_leaf_chain_and_skip_incomplete_connections() {
        let payload = serde_json::json!({
            "downloadTotal": 30,
            "uploadTotal": 5,
            "connections": [
                {
                    "id": "c1",
                    "upload": 1,
                    "download": 2,
                    "chains": ["Node A", "自动优选", "扶梯出行"]
                },
                {
                    // No chain: cannot attribute it to a node.
                    "id": "c2",
                    "upload": 3,
                    "download": 4,
                    "chains": []
                },
                {
                    // No id: mihomo needs a stable identity to diff counters.
                    "upload": 3,
                    "download": 4,
                    "chains": ["Node B"]
                },
                {
                    "id": "c3",
                    "chains": ["Node B"]
                }
            ]
        });
        let samples = connection_samples(&payload);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].node, "Node A");
        assert_eq!((samples[0].upload, samples[0].download), (1, 2));
        assert_eq!(samples[1].node, "Node B");
        // Missing counters default to zero rather than dropping the sample.
        assert_eq!((samples[1].upload, samples[1].download), (0, 0));
    }

    #[test]
    fn ledger_accumulates_two_snapshots_of_the_same_payload() {
        let first = serde_json::json!({
            "connections": [{"id": "c1", "upload": 1, "download": 2, "chains": ["Node A"]}]
        });
        let second = serde_json::json!({
            "connections": [{"id": "c1", "upload": 4, "download": 6, "chains": ["Node A"]}]
        });
        let mut ledger = TrafficLedger::default();
        assert_eq!(
            ledger.ingest(connection_samples(&first)),
            vec![("Node A".to_string(), 3)]
        );
        assert_eq!(
            ledger.ingest(connection_samples(&second)),
            vec![("Node A".to_string(), 7)]
        );
        assert_eq!(ledger.totals(), vec![("Node A".to_string(), 10)]);
    }
}
