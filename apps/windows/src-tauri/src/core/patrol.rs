// src-tauri/src/core/patrol.rs
//! 节点池后台巡检（P0-3）。
//!
//! `trigger_auto_recovery` 的后端能力（订阅 + 地理数据刷新、10 分钟限流、
//! 开关约束）此前只有前端手动测速一个入口——掉线后系统只能干等用户操作。
//! 本模块补上"无人值守"的触发器：每 [`PATROL_INTERVAL`] 读取一次 mihomo
//! `/proxies` 的真实状态，节点池整体失活（已测节点死亡率 ≥
//! [`POOL_DEAD_RATIO`]，或全部路由组的当前生效节点都已死亡）时，调用与
//! 手动触发完全相同的恢复执行体（`commands::update_status::run_auto_recovery`）。
//!
//! 设计约束：
//! - **巡检本身零探测流量**：只消费 mihomo 已有的测速历史（`history`
//!   最后一条 `delay == 0` 即失败；未测过不算死亡），不给上游加压；
//! - 判定逻辑集中在纯函数 [`analyze`]（输入 JSON、输出 [`PoolReport`]），
//!   便于用 fixture 单测覆盖各临界场景；
//! - 恢复执行体自带 10 分钟限流与用户开关约束，巡检高频轮询
//!   不会放大上游压力；
//! - 内核未运行 / 控制器暂不可达视为常态（静默跳过），巡检永不告警刷屏。

use serde_json::Value as Json;
use std::time::Duration;
use tauri::Manager;
use tokio::time::timeout;
use tracing::{debug, error, info, warn};

use crate::core::link_health::LinkHealth;
use crate::util::error::Result;

/// 巡检间隔：120s 一轮。失活判定依赖 mihomo 的测速历史（自动组每 120s
/// 一轮 + max-failed-times=2 被动触发），120s 轮询在保持及时性的同时
/// 将后台 CPU 开销减半。失活判定依赖 mihomo 的测速历史（自动组每 120s
/// 一轮 + max-failed-times=2 被动触发），120s 仍能在合理时间内发现问题。
const PATROL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// 参与失活率统计的最少已测节点数（不足时不按比例判定，避免小池误报）。
const MIN_TESTED_NODES: usize = 3;

/// 已测节点死亡率达到该比例视为"节点池整体失活"。
const POOL_DEAD_RATIO: f64 = 0.8;

/// 判定"当前选路全部失效"至少需要的可评估路由组数。
const MIN_ROUTING_GROUPS: usize = 2;

/// 不参与节点池统计的内置名。
const BUILTIN_NON_NODES: &[&str] = &["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"];

/// 巡检主循环（应用启动时 spawn 一次，随进程退出）。
///
/// 每轮巡检均包裹在 [`timeout`] 中，防止底层调用长时间
/// 不返回导致巡检线程卡死。
const PATROL_TIMEOUT: Duration = Duration::from_secs(10);

/// 连续多少轮读不到控制器后判定内核「失去响应」。
const HUNG_CORE_FAILURES: u32 = 3;
/// 失去响应重启的冷却时间：避免网络抖动时反复杀掉正常内核。
const HUNG_CORE_RESTART_COOLDOWN: Duration = Duration::from_secs(600);

/// 单轮巡检的可观测结果。控制器不可达与普通错误分开，供主循环决定是否重启。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PatrolOutcome {
    Ok,
    /// 子进程仍在，但外部控制器连续不可达（挂起 / 死锁 / 端口被掐）。
    ControllerUnreachable,
}

pub async fn run(app: tauri::AppHandle) {
    let mut controller_failures: u32 = 0;
    let mut last_restart: Option<tokio::time::Instant> = None;
    loop {
        match timeout(PATROL_TIMEOUT, patrol_once(&app)).await {
            Ok(Ok(PatrolOutcome::Ok)) => controller_failures = 0,
            Ok(Ok(PatrolOutcome::ControllerUnreachable)) => {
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
                    let state = app.state::<crate::AppState>();
                    if let Some(core) = state.core_manager.get() {
                        warn!("Mihomo is alive but unresponsive; restarting the core");
                        if let Err(error) = core.restart().await {
                            error!("Restart of the unresponsive core failed: {}", error);
                        }
                    }
                }
            }
            Ok(Err(e)) => debug!("Node pool patrol error: {}", e),
            Err(e) => debug!("Node pool patrol timed out: {}", e),
        }
        tokio::time::sleep(PATROL_INTERVAL).await;
    }
}

/// 连续失败达到阈值且冷却已过才重启；纯函数便于断言边界。
fn should_restart_hung_core(
    consecutive_failures: u32,
    since_last_restart: Option<Duration>,
) -> bool {
    consecutive_failures >= HUNG_CORE_FAILURES
        && since_last_restart
            .map(|elapsed| elapsed >= HUNG_CORE_RESTART_COOLDOWN)
            .unwrap_or(true)
}

/// 单轮巡检：内核在跑 → 取 /proxies → 失活判定 → 必要时触发自动恢复。
async fn patrol_once(app: &tauri::AppHandle) -> Result<PatrolOutcome> {
    let state = app.state::<crate::AppState>();
    let Some(failover) = state.profile_failover.get() else {
        return Ok(PatrolOutcome::Ok);
    };
    // Reconcile persisted profile state even when Mihomo failed to start.
    state.controller.reconcile_profile_failover(app).await?;
    // Capture the profile before reading its proxy report. If a user changes
    // profiles while the report is collected, backup activation must be skipped.
    let report_profile = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config()
        .general
        .profile;
    let mut latest = {
        let Some(core) = state.core_manager.get() else {
            state.link_health.set(LinkHealth::Unknown);
            return Ok(PatrolOutcome::Ok); // 内核尚未初始化（应用启动早期）
        };
        if !core.is_running() {
            state.link_health.set(LinkHealth::Unknown);
            return Ok(PatrolOutcome::Ok); // 内核未运行：巡检静默跳过
        }
        match core.get_proxies_raw().await {
            Ok(proxies) => proxies,
            Err(error) => {
                // 子进程还在但控制器读不到：链路必须显示为异常，不能沿用
                // 上一次的 Healthy；主循环据此累计并最终重启挂起的内核。
                debug!("Unable to read /proxies from the running core: {}", error);
                state.link_health.set(LinkHealth::Degraded);
                return Ok(PatrolOutcome::ControllerUnreachable);
            }
        }
    };
    let mut report = analyze(&latest);

    // 最小影响优先：先让 mihomo 自己重新测速并清理 fake-IP，再考虑切换 Profile
    // 或刷新订阅。典型场景是单个生效节点被掐死而 url-test 尚未完成切换——
    // 一次组内重测通常即可恢复，刷新订阅既慢又可能改动用户的 Profile。
    if report.should_recover() {
        if let Some(core) = state.core_manager.get() {
            if core.is_running() {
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
    // 网络记忆：换到已知网络且选路仍不可用时，优先尝试该网络历史上可用的
    // 节点。只选当前确实存活、且在该网络成功多于失败的节点；切换后重新核验，
    // 成功就不再做更重的订阅刷新。
    if report.should_recover() {
        if let Some(core) = state.core_manager.get() {
            let network = crate::util::route_watch::network_fingerprint_fast()
                .map(|fingerprint| crate::core::node_health::network_key(&fingerprint));
            if let Some(network) = network {
                let available = healthy_node_names(&latest);
                if let Some(node) = core.best_node_for_network(&network, &available) {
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

    // 只缓存"有证据"的结论：刚导入/未测速的节点池保持 Unknown。
    state.link_health.set(report.link_health());

    if let Some(active) = failover.active() {
        let current_profile = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config()
            .general
            .profile;
        let interrupted_probe =
            current_profile == active.primary_profile && failover.probe_in_progress();
        if current_profile != active.backup_profile && !interrupted_probe {
            // 用户手动切换了 Profile；持久化抑制标记，避免下一轮重新切回备份。
            state.controller.reconcile_profile_failover(app).await?;
        } else if profile_file_exists(app, &active.primary_profile) {
            match state
                .controller
                .probe_primary_for_failback(app, &active.primary_profile, &active.backup_profile)
                .await
            {
                Ok(true) => {
                    failover.clear_active()?;
                    // Profile 正在切换，旧链路结论立即失效。
                    state.link_health.set(LinkHealth::Unknown);
                    info!(
                        "Primary profile '{}' recovered; automatic failback completed",
                        active.primary_profile
                    );
                }
                Ok(false) => {
                    info!(
                        "Primary profile '{}' is still unhealthy; backup '{}' restored",
                        active.primary_profile, active.backup_profile
                    );
                }
                Err(error) => warn!(
                    "Primary recovery probe failed; backup restore was attempted: {}",
                    error
                ),
            }
        }
    } else {
        let primary = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config()
            .general
            .profile;
        let manually_overridden = failover.is_manually_overridden(&primary)?;
        // Only use a report captured for the still-active profile, and only an
        // explicitly selected, still-existing backup can be activated.
        if report_profile == primary && report.should_recover() && !manually_overridden {
            if let Some(backup) = failover.backup_profile() {
                if !primary.trim().is_empty()
                    && primary != backup
                    && profile_file_exists(app, &primary)
                    && profile_file_exists(app, &backup)
                {
                    match state
                        .controller
                        .activate_backup_for_failover(app, &primary, &backup)
                        .await
                    {
                        Ok(true) => {
                            // Profile 正在切换，旧链路结论立即失效。
                            state.link_health.set(LinkHealth::Unknown);
                            info!(
                                "Node pool degraded; switched from '{}' to configured backup '{}'",
                                primary, backup
                            )
                        }
                        Ok(false) => debug!(
                            "Primary profile changed during patrol; backup activation skipped"
                        ),
                        Err(error) => {
                            warn!("Unable to activate configured backup profile: {}", error)
                        }
                    }
                }
            }
        }
    }

    // 复用第一次获取的 report，避免重复调用 get_proxies_raw()。
    // 若恢复期间核心已停止，report 仍为有效分析结果。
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

fn profile_file_exists(app: &tauri::AppHandle, name: &str) -> bool {
    let Ok(safe_name) = crate::util::paths::sanitize_profile_name(name) else {
        return false;
    };
    let Ok(profiles_dir) = crate::util::paths::get_profiles_dir(app) else {
        return false;
    };
    profiles_dir.join(format!("{}.yaml", safe_name)).is_file()
}

/// 一次巡检的节点池体检结果（全部为可观测计数，便于断言）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PoolReport {
    /// 已测速节点数（history 非空；组 / DIRECT / REJECT 不计入）。
    pub tested: usize,
    /// 其中最近一次测速失败（delay == 0）的节点数。
    pub dead: usize,
    /// dead / tested（tested 不足 [`MIN_TESTED_NODES`] 时为 0.0）。
    pub dead_ratio: f64,
    /// 可评估的路由组数（now 链可解析到已测叶子节点）。
    pub routing_total: usize,
    /// 其中当前生效节点已死的组数。
    pub routing_broken: usize,
}

impl PoolReport {
    /// 是否应触发自动恢复：
    /// - **节点池整体失活**：已测 ≥ [`MIN_TESTED_NODES`] 且死亡率 ≥
    ///   [`POOL_DEAD_RATIO`]（典型：订阅过期 / 机场故障——刷新订阅是唯一出路）；
    /// - **当前选路全部失效**：≥ [`MIN_ROUTING_GROUPS`] 个可评估路由组的
    ///   生效节点全部死亡（典型：生效节点被单独掐死，且各组尚未走到
    ///   下一个探测周期 / url-test 切换尚未完成）。
    pub fn should_recover(&self) -> bool {
        (self.tested >= MIN_TESTED_NODES && self.dead_ratio >= POOL_DEAD_RATIO)
            || (self.routing_total >= MIN_ROUTING_GROUPS
                && self.routing_broken == self.routing_total)
    }

    /// 体检结果 → UI 可见的代理链路健康。
    ///
    /// - 失活判定成立 → [`LinkHealth::Degraded`]；
    /// - 有足够证据（≥ [`MIN_TESTED_NODES`] 个已测节点或至少一个可评估路由组）
    ///   且未失活 → [`LinkHealth::Healthy`]；
    /// - 其余（刚导入 / 尚未测速）→ [`LinkHealth::Unknown`]，绝不冒充健康。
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

/// 值是否为代理组（Selector / URLTest / Fallback / LoadBalance / Relay，
/// 与 mihomo 返回的大小写无关）。
fn is_group_value(v: &Json) -> bool {
    v.get("type").and_then(|t| t.as_str()).is_some_and(|t| {
        ["Selector", "URLTest", "Fallback", "LoadBalance", "Relay"]
            .iter()
            .any(|g| g.eq_ignore_ascii_case(t))
    })
}

/// 节点死亡判定：最近一次测速 delay == 0（mihomo 以 0 记录超时 / 失败）。
/// history 为空 = 从未测过，返回 None（不参与判定，新导入订阅的正常状态）。
fn last_delay(v: &Json) -> Option<u64> {
    v.get("history")
        .and_then(|h| h.as_array())
        .and_then(|arr| arr.last())
        .and_then(|e| e.get("delay"))
        .and_then(|d| d.as_u64())
}

/// 当前有成功测速记录的节点名（网络记忆的候选集）。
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

/// 路由组生效节点解析：`now` 可能指向子组（扶梯出行 → 自动优选 → 节点），
/// 沿链最多追 [`crate::core::config::MAX_GROUP_HOPS`] 层到叶子节点；返回叶子的名字（不要求已测过）。
fn resolve_effective_now<'a>(
    map: &'a serde_json::Map<String, Json>,
    group: &str,
) -> Option<&'a str> {
    let mut cur: &str = group;
    for _ in 0..crate::core::config::MAX_GROUP_HOPS {
        let v = map.get(cur)?;
        let now = v.get("now")?.as_str()?;
        match map.get(now) {
            Some(nv) if is_group_value(nv) => cur = now,
            _ => return Some(now),
        }
    }
    None
}

/// 从 mihomo `GET /proxies` 原始 JSON 提取体检结果（纯函数，便于 fixture 测试）。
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
    // 节点名 → 是否已死（仅已测节点入表；路由组解析用它判定生效节点生死）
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

    // 三个路由策略组 + 自动优选。GLOBAL 是模式容器不参与（rule 模式下
    // 不承载流量；人工优选是叶子选择组，其成员与路由组 now 链重叠）。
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
            continue; // 生效节点未测过：不可评估，不计入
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

    /// 构造 /proxies 形状的 fixture：history 最后一条 delay 决定节点生死。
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
        // 模拟 url-test 真实行为：now 指向第一个存活节点；
        // 全部死亡时指向首节点（死节点霸占的盲区窗口）。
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
            serde_json::json!({ "type": "Selector", "now": second, "all": [] }),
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
    fn healthy_pool_never_recovers() {
        // 3 个已测节点全部存活：比例与路由组两条路径都不触发。
        let r = analyze(&fixture(&[("A", 120), ("B", 180), ("C", 90)]));
        assert_eq!(r.tested, 3);
        assert_eq!(r.dead, 0);
        assert!(!r.should_recover());
    }

    #[test]
    fn untested_pool_is_not_dead() {
        // history 为空（刚导入未测速）：不算死亡，绝不触发。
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
        // （自动优选已指向唯一的存活节点，路由组路径不触发——验证比例路径独立生效。）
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
        // 10 测 7 死（70%）：低于阈值；且自动优选指向存活节点，不触发。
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

    /// 路由组路径：全部生效节点死亡时触发（比例路径不满足的场景）。
    #[test]
    fn all_routing_groups_broken_triggers_recovery() {
        // 只有 1 个已测节点且已死；自动优选 / 扶梯出行 / 人工智能 的生效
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
        // 自动优选 → 存活节点 A；扶梯出行/人工智能 → 自动优选 → A：
        // 路由组全部健康（人工优选手动选中的 B 已死，但它不在路由判定集）；
        // 比例 2/3 也低于阈值。两条路径都不触发。
        let proxies = fixture(&[("A", 120), ("B", 0), ("C", 0)]);
        let r = analyze(&proxies);
        assert_eq!(r.routing_broken, 0);
        assert!(!r.should_recover());
    }

    #[test]
    fn group_chain_resolution_uses_common_hop_limit() {
        assert_eq!(crate::core::config::MAX_GROUP_HOPS, 4);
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
        // 3 个已测节点全部存活 → 有证据且健康。
        assert_eq!(
            analyze(&fixture(&[("A", 120), ("B", 180), ("C", 90)])).link_health(),
            LinkHealth::Healthy
        );
        // 5 测 4 死 → 失活。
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
        // 刚导入、history 为空 → 不得冒充健康。
        assert_eq!(
            analyze(&serde_json::json!({ "proxies": {} })).link_health(),
            LinkHealth::Unknown
        );
    }

    #[test]
    fn malformed_input_is_safe() {
        // 空对象 / 缺 proxies 键：全零报告，不触发。
        assert!(!analyze(&serde_json::json!({})).should_recover());
        assert!(!analyze(&serde_json::json!({ "proxies": [] })).should_recover());
        assert!(!analyze(&serde_json::Value::Null).should_recover());
    }
}
