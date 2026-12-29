use serde_json::Value as Json;
use std::time::Duration;
use tauri::Manager;
use tokio::time::timeout;
use tracing::{debug, error, info, warn};

use crate::core::link_health::LinkHealth;
use crate::util::error::Result;

const PATROL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);
const PATROL_INTERVAL_MAX: std::time::Duration = std::time::Duration::from_secs(600);
const PATROL_INTERVAL_DEGRADED: std::time::Duration = std::time::Duration::from_secs(30);
const PATROL_INTERVAL_IDLE: std::time::Duration = std::time::Duration::from_secs(3);

const MIN_TESTED_NODES: usize = 3;

const POOL_DEAD_RATIO: f64 = 0.8;

const MIN_ROUTING_GROUPS: usize = 2;

const BUILTIN_NON_NODES: &[&str] = &["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"];

const PATROL_TIMEOUT: Duration = Duration::from_secs(10);

const HUNG_CORE_FAILURES: u32 = 3;
const HUNG_CORE_RESTART_COOLDOWN: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatrolOutcome {
    Ok,
    Idle,
    ControllerUnreachable,
}

pub async fn run(app: tauri::AppHandle) {
    let mut controller_failures: u32 = 0;
    let mut healthy_streak: u32 = 0;
    let mut last_restart: Option<tokio::time::Instant> = None;
    loop {
        let delay = match timeout(PATROL_TIMEOUT, patrol_once(&app)).await {
            Ok(Ok(PatrolOutcome::Ok)) => {
                controller_failures = 0;
                healthy_streak = healthy_streak.saturating_add(1);
                next_patrol_delay(healthy_streak, false)
            }
            Ok(Ok(PatrolOutcome::Idle)) => {
                controller_failures = 0;
                healthy_streak = 0;
                PATROL_INTERVAL_IDLE
            }
            Ok(Ok(PatrolOutcome::ControllerUnreachable)) => {
                healthy_streak = 0;
                controller_failures += 1;
                warn!(
                    "Mihomo controller unreachable ({}/{} consecutive patrols)",
                    controller_failures, HUNG_CORE_FAILURES
                );
                if should_restart_hung_core(
                    controller_failures,
                    last_restart.map(|at| at.elapsed()),
                ) {
                    controller_failures = 0;
                    last_restart = Some(tokio::time::Instant::now());
                    warn!("Mihomo is alive but unresponsive; restarting the core");
                    let state = app.state::<crate::AppState>();
                    if let Err(error) = state
                        .controller
                        .core_op(&app, crate::core::app_controller::CoreOp::Restart)
                        .await
                    {
                        error!("Restart of the unresponsive core failed: {}", error);
                    }
                }
                next_patrol_delay(healthy_streak, controller_failures > 0)
            }
            Ok(Err(e)) => {
                healthy_streak = 0;
                debug!("Node pool patrol error: {}", e);
                next_patrol_delay(healthy_streak, controller_failures > 0)
            }
            Err(e) => {
                healthy_streak = 0;
                debug!("Node pool patrol timed out: {}", e);
                next_patrol_delay(healthy_streak, controller_failures > 0)
            }
        };
        tokio::time::sleep(delay).await;
    }
}

fn next_patrol_delay(healthy_streak: u32, controller_unreachable: bool) -> Duration {
    if controller_unreachable {
        return PATROL_INTERVAL_DEGRADED;
    }
    let factor = 1u32 << healthy_streak.min(3);
    (PATROL_INTERVAL * factor).min(PATROL_INTERVAL_MAX)
}

fn should_restart_hung_core(
    consecutive_failures: u32,
    since_last_restart: Option<Duration>,
) -> bool {
    consecutive_failures >= HUNG_CORE_FAILURES
        && since_last_restart
            .map(|elapsed| elapsed >= HUNG_CORE_RESTART_COOLDOWN)
            .unwrap_or(true)
}

async fn patrol_once(app: &tauri::AppHandle) -> Result<PatrolOutcome> {
    let state = app.state::<crate::AppState>();
    let mut latest = {
        let Some(core) = state.core_manager.get() else {
            crate::core::link_health::set_for_app(app, LinkHealth::Unknown);
            return Ok(PatrolOutcome::Idle);
        };
        if !matches!(core.status(), crate::core::manager::CoreStatus::Running) {
            crate::core::link_health::set_for_app(app, LinkHealth::Unknown);
            return Ok(PatrolOutcome::Idle);
        }
        match core.get_proxies_raw().await {
            Ok(proxies) => proxies,
            Err(error) => {
                // 子进程还在但控制器读不到：链路必须显示为异常，不能沿用
                debug!("Unable to read /proxies from the running core: {}", error);
                crate::core::link_health::set_for_app(app, LinkHealth::Degraded);
                return Ok(PatrolOutcome::ControllerUnreachable);
            }
        }
    };
    let mut report = analyze(&latest);

    if let Some((current, candidates)) = manual_failover_candidates(&latest) {
        if let Some(core) = state.core_manager.get() {
            let network = crate::util::route_watch::network_fingerprint_fast()
                .map(|fingerprint| crate::core::node_health::network_key(&fingerprint));
            let selected = network
                .as_deref()
                .and_then(|network| {
                    core.best_node_for_network(network, &candidates, Some(&current))
                })
                .or_else(|| candidates.first().cloned());
            if let Some(node) = selected {
                match core
                    .select_proxy_group_if_current(
                        crate::config::model::product_data::GROUP_MANUAL.to_string(),
                        &current,
                        node.clone(),
                    )
                    .await
                {
                    Ok(true) => {
                        info!(
                            "Manual selection '{}' failed; switched to healthy node '{}'",
                            current, node
                        );
                        if let Ok(fresh) = core.get_proxies_raw().await {
                            latest = fresh;
                            report = analyze(&latest);
                        }
                    }
                    Ok(false) => debug!(
                        "Manual selection changed or fallback '{}' is no longer healthy; skipping failover",
                        node
                    ),
                    Err(error) => debug!("Manual selection failover failed: {}", error),
                }
            }
        }
    }

    if report.should_recover() {
        if let Some(core) = state.core_manager.get() {
            if matches!(core.status(), crate::core::manager::CoreStatus::Running) {
                match core.recover_after_network_change().await {
                    Ok(()) => match core.get_proxies_raw().await {
                        Ok(fresh) => {
                            report = analyze(&fresh);
                            latest = fresh;
                        }
                        Err(error) => {
                            debug!("Unable to re-read proxies after local retest: {}", error)
                        }
                    },
                    Err(error) => debug!("Local node retest failed: {}", error),
                }
            }
        }
    }
    if report.should_recover() {
        if let Some(core) = state.core_manager.get() {
            let network = crate::util::route_watch::network_fingerprint_fast()
                .map(|fingerprint| crate::core::node_health::network_key(&fingerprint));
            if let Some(network) = network {
                let available = healthy_node_names(&latest);
                let current = latest
                    .get("proxies")
                    .and_then(|value| value.as_object())
                    .and_then(|map| {
                        resolve_effective_now(map, crate::config::model::product_data::GROUP_AUTO)
                    });
                if let Some(node) = core.best_node_for_network(&network, &available, current) {
                    info!("Network memory suggests '{}' for this network", node);
                    if core
                        .select_proxy_group(
                            crate::config::model::product_data::GROUP_AUTO.to_string(),
                            node,
                        )
                        .await
                        .is_ok()
                    {
                        if let Ok(fresh) = core.get_proxies_raw().await {
                            report = analyze(&fresh);
                        }
                    }
                }
            }
        }
    }

    crate::core::link_health::set_for_app(app, report.link_health());

    if report.should_recover() {
        warn!(
            "Node pool degraded (tested={}, dead={}, ratio={:.2}, routing groups broken {}/{}); \
             triggering auto recovery",
            report.tested,
            report.dead,
            report.dead_ratio,
            report.routing_broken,
            report.routing_total
        );
        let outcome = crate::commands::update_status::run_auto_recovery(app).await?;
        info!("Auto recovery outcome: {}", outcome);
    }
    Ok(PatrolOutcome::Ok)
}

fn manual_failover_candidates(proxies: &Json) -> Option<(String, Vec<String>)> {
    let map = proxies.get("proxies")?.as_object()?;
    let selected = resolve_effective_now(map, crate::config::model::product_data::GROUP_MANUAL)?;
    if last_delay(map.get(selected)?) != Some(0) {
        return None;
    }
    let group = map.get(crate::config::model::product_data::GROUP_MANUAL)?;
    let all = group.get("all")?.as_array()?;
    let healthy = healthy_node_names(proxies);
    let candidates = all
        .iter()
        .filter_map(Json::as_str)
        .filter(|name| *name != selected && healthy.iter().any(|node| node == name))
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!candidates.is_empty()).then(|| (selected.to_string(), candidates))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PoolReport {
    pub tested: usize,
    pub dead: usize,
    pub dead_ratio: f64,
    pub routing_total: usize,
    pub routing_broken: usize,
}

impl PoolReport {
    pub fn should_recover(&self) -> bool {
        (self.tested >= MIN_TESTED_NODES && self.dead_ratio >= POOL_DEAD_RATIO)
            || (self.routing_total >= MIN_ROUTING_GROUPS
                && self.routing_broken == self.routing_total)
    }

    pub(crate) fn link_health(&self) -> LinkHealth {
        if self.should_recover() {
            LinkHealth::Degraded
        } else if self.tested >= MIN_TESTED_NODES || self.routing_total > 0 {
            LinkHealth::Healthy
        } else {
            LinkHealth::Unknown
        }
    }
}

fn is_group_value(v: &Json) -> bool {
    v.get("type").and_then(|t| t.as_str()).is_some_and(|t| {
        ["Selector", "URLTest", "Fallback", "LoadBalance", "Relay"]
            .iter()
            .any(|g| g.eq_ignore_ascii_case(t))
    })
}

fn last_delay(v: &Json) -> Option<u64> {
    v.get("history")
        .and_then(|h| h.as_array())
        .and_then(|arr| arr.last())
        .and_then(|e| e.get("delay"))
        .and_then(|d| d.as_u64())
}

fn healthy_node_names(proxies: &Json) -> Vec<String> {
    let Some(map) = proxies.get("proxies").and_then(|value| value.as_object()) else {
        return Vec::new();
    };
    map.iter()
        .filter(|(name, value)| {
            !is_group_value(value) && !BUILTIN_NON_NODES.contains(&name.as_str())
        })
        .filter(|(_, value)| last_delay(value).is_some_and(|delay| delay > 0))
        .map(|(name, _)| name.clone())
        .collect()
}

fn resolve_effective_now<'a>(
    map: &'a serde_json::Map<String, Json>,
    group: &str,
) -> Option<&'a str> {
    let mut cur: &str = group;
    for _ in 0..clashedge_core::config::constants::MAX_GROUP_HOPS {
        let v = map.get(cur)?;
        let now = v.get("now")?.as_str()?;
        match map.get(now) {
            Some(nv) if is_group_value(nv) => cur = now,
            _ => return Some(now),
        }
    }
    None
}

pub(crate) fn analyze(proxies: &Json) -> PoolReport {
    let empty = PoolReport {
        tested: 0,
        dead: 0,
        dead_ratio: 0.0,
        routing_total: 0,
        routing_broken: 0,
    };
    let Some(map) = proxies.get("proxies").and_then(|v| v.as_object()) else {
        return empty;
    };

    let mut tested = 0usize;
    let mut dead = 0usize;
    let mut dead_names: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    for (name, v) in map {
        if is_group_value(v) || BUILTIN_NON_NODES.contains(&name.as_str()) {
            continue;
        }
        match last_delay(v) {
            Some(0) => {
                tested += 1;
                dead += 1;
                dead_names.insert(name.as_str(), true);
            }
            Some(_) => {
                tested += 1;
                dead_names.insert(name.as_str(), false);
            }
            None => {}
        }
    }

    let routing_names = [
        crate::config::model::product_data::GROUP_LADDER,
        crate::config::model::product_data::GROUP_AI,
        crate::config::model::product_data::GROUP_MEDIA,
        crate::config::model::product_data::GROUP_AUTO,
    ];
    let mut routing_total = 0usize;
    let mut routing_broken = 0usize;
    for g in routing_names {
        if !map.contains_key(g) {
            continue;
        }
        let Some(leaf) = resolve_effective_now(map, g) else {
            continue;
        };
        let Some(&is_dead) = dead_names.get(leaf) else {
            continue;
        };
        routing_total += 1;
        if is_dead {
            routing_broken += 1;
        }
    }

    let dead_ratio = if tested >= MIN_TESTED_NODES {
        dead as f64 / tested as f64
    } else {
        0.0
    };
    PoolReport {
        tested,
        dead,
        dead_ratio,
        routing_total,
        routing_broken,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(node_delays: &[(&str, u64)]) -> Json {
        let mut proxies = serde_json::Map::new();
        proxies.insert(
            "DIRECT".to_string(),
            serde_json::json!({ "type": "Direct", "now": "", "all": [], "history": [] }),
        );
        proxies.insert(
            "REJECT".to_string(),
            serde_json::json!({ "type": "Reject", "history": [] }),
        );
        for (name, delay) in node_delays {
            proxies.insert(
                name.to_string(),
                serde_json::json!({
                    "type": "Shadowsocks",
                    "alive": *delay > 0,
                    "history": [{ "time": "2026-11-12T00:00:00Z", "delay": delay }],
                }),
            );
        }
        let first = node_delays.first().map(|(n, _)| *n).unwrap_or("DIRECT");
        let second = node_delays.get(1).map(|(n, _)| *n).unwrap_or(first);
        let auto_now = node_delays
            .iter()
            .find(|(_, d)| *d > 0)
            .map(|(n, _)| *n)
            .unwrap_or(first);
        proxies.insert(
            "自动优选".to_string(),
            serde_json::json!({
                "type": "URLTest", "now": auto_now,
                "all": node_delays.iter().map(|(n, _)| n).collect::<Vec<_>>(),
            }),
        );
        proxies.insert(
            "人工优选".to_string(),
            serde_json::json!({
                "type": "Selector",
                "now": second,
                "all": node_delays.iter().map(|(name, _)| name).collect::<Vec<_>>(),
            }),
        );
        proxies.insert(
            "扶梯出行".to_string(),
            serde_json::json!({ "type": "Selector", "now": "自动优选", "all": [] }),
        );
        proxies.insert(
            "人工智能".to_string(),
            serde_json::json!({ "type": "Selector", "now": "自动优选", "all": [] }),
        );
        serde_json::json!({ "proxies": proxies })
    }

    #[test]
    fn failed_manual_selection_returns_only_known_healthy_alternatives() {
        let mut proxies = fixture(&[("A", 0), ("B", 120), ("C", 180)]);
        proxies["proxies"]["人工优选"]["now"] = Json::String("A".to_string());

        assert_eq!(
            manual_failover_candidates(&proxies),
            Some(("A".to_string(), vec!["B".to_string(), "C".to_string()]))
        );
    }

    #[test]
    fn healthy_or_untested_manual_selection_is_preserved() {
        let mut healthy = fixture(&[("A", 0), ("B", 120), ("C", 180)]);
        healthy["proxies"]["人工优选"]["now"] = Json::String("B".to_string());
        assert_eq!(manual_failover_candidates(&healthy), None);

        let mut untested = fixture(&[("A", 0), ("B", 120), ("C", 180)]);
        untested["proxies"]["A"]["history"] = Json::Array(Vec::new());
        untested["proxies"]["人工优选"]["now"] = Json::String("A".to_string());
        assert_eq!(manual_failover_candidates(&untested), None);
    }

    #[test]
    fn failed_manual_selection_without_healthy_alternative_is_not_changed() {
        let mut proxies = fixture(&[("A", 0), ("B", 0)]);
        proxies["proxies"]["人工优选"]["now"] = Json::String("A".to_string());

        assert_eq!(manual_failover_candidates(&proxies), None);
    }

    #[test]
    fn healthy_pool_never_recovers() {
        let r = analyze(&fixture(&[("A", 120), ("B", 180), ("C", 90)]));
        assert_eq!(r.tested, 3);
        assert_eq!(r.dead, 0);
        assert!(!r.should_recover());
    }

    #[test]
    fn untested_pool_is_not_dead() {
        let mut proxies = fixture(&[]);
        let obj = proxies.get_mut("proxies").unwrap().as_object_mut().unwrap();
        obj.insert(
            "NodeA".to_string(),
            serde_json::json!({ "type": "Shadowsocks", "history": [] }),
        );
        let r = analyze(&proxies);
        assert_eq!(r.tested, 0);
        assert_eq!(r.dead_ratio, 0.0);
        assert!(!r.should_recover());
    }

    #[test]
    fn pool_death_ratio_triggers_recovery() {
        // 5 测 4 死（80%）：典型订阅过期形态，比例路径必须触发。
        let r = analyze(&fixture(&[
            ("A", 0),
            ("B", 0),
            ("C", 0),
            ("D", 0),
            ("E", 150),
        ]));
        assert_eq!(r.tested, 5);
        assert_eq!(r.dead, 4);
        assert!(r.dead_ratio >= 0.8);
        assert!(r.should_recover());
    }

    #[test]
    fn ratio_below_threshold_does_not_trigger() {
        let r = analyze(&fixture(&[
            ("A", 0),
            ("B", 0),
            ("C", 0),
            ("D", 0),
            ("E", 0),
            ("F", 0),
            ("G", 0),
            ("H", 100),
            ("I", 120),
            ("J", 90),
        ]));
        assert_eq!(r.tested, 10);
        assert_eq!(r.dead, 7);
        assert!(!r.should_recover());
    }

    #[test]
    fn all_routing_groups_broken_triggers_recovery() {
        // 节点全部解析到它：比例路径不满足（tested=1 < 3），路由组路径必须触发。
        let proxies = fixture(&[("Only", 0)]);
        let r = analyze(&proxies);
        assert_eq!(r.tested, 1);
        assert_eq!(r.dead, 1);
        assert!(r.routing_total >= MIN_ROUTING_GROUPS);
        assert_eq!(r.routing_broken, r.routing_total);
        assert!(r.should_recover());
    }

    #[test]
    fn partially_broken_routing_does_not_trigger() {
        let proxies = fixture(&[("A", 120), ("B", 0), ("C", 0)]);
        let r = analyze(&proxies);
        assert_eq!(r.routing_broken, 0);
        assert!(!r.should_recover());
    }

    #[test]
    fn group_chain_resolution_uses_common_hop_limit() {
        assert_eq!(clashedge_core::config::constants::MAX_GROUP_HOPS, 4);
        let mut map = serde_json::Map::new();
        map.insert(
            "A".to_string(),
            serde_json::json!({ "type": "Selector", "now": "B" }),
        );
        map.insert(
            "B".to_string(),
            serde_json::json!({ "type": "Selector", "now": "C" }),
        );
        map.insert(
            "C".to_string(),
            serde_json::json!({ "type": "Selector", "now": "D" }),
        );
        map.insert(
            "D".to_string(),
            serde_json::json!({ "type": "Selector", "now": "Leaf" }),
        );
        assert_eq!(resolve_effective_now(&map, "A"), Some("Leaf"));
    }

    #[test]
    fn patrol_backs_off_while_healthy_and_speeds_up_when_degraded() {
        assert_eq!(next_patrol_delay(0, false), Duration::from_secs(120));
        assert_eq!(next_patrol_delay(1, false), Duration::from_secs(240));
        assert_eq!(next_patrol_delay(2, false), Duration::from_secs(480));
        assert_eq!(next_patrol_delay(3, false), Duration::from_secs(600));
        assert_eq!(next_patrol_delay(99, false), Duration::from_secs(600));
        assert_eq!(next_patrol_delay(99, true), Duration::from_secs(30));
    }

    #[test]
    fn hung_core_restart_needs_threshold_and_cooldown() {
        assert!(!should_restart_hung_core(2, None));
        assert!(should_restart_hung_core(3, None));
        assert!(!should_restart_hung_core(3, Some(Duration::from_secs(599))));
        assert!(should_restart_hung_core(
            3,
            Some(HUNG_CORE_RESTART_COOLDOWN)
        ));
    }

    #[test]
    fn link_health_maps_evidence_to_ui_state() {
        assert_eq!(
            analyze(&fixture(&[("A", 120), ("B", 180), ("C", 90)])).link_health(),
            LinkHealth::Healthy
        );
        assert_eq!(
            analyze(&fixture(&[
                ("A", 0),
                ("B", 0),
                ("C", 0),
                ("D", 0),
                ("E", 150)
            ]))
            .link_health(),
            LinkHealth::Degraded
        );
        assert_eq!(
            analyze(&serde_json::json!({ "proxies": {} })).link_health(),
            LinkHealth::Unknown
        );
    }

    #[test]
    fn malformed_input_is_safe() {
        assert!(!analyze(&serde_json::json!({})).should_recover());
        assert!(!analyze(&serde_json::json!({ "proxies": [] })).should_recover());
        assert!(!analyze(&serde_json::Value::Null).should_recover());
    }
}
