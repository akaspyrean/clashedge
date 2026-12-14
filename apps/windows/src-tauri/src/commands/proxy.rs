// src-tauri/src/commands/proxy.rs
//! 代理命令：系统代理、TUN 模式、代理模式、延迟测试、代理组
//!
//! 三个开关类命令不再直接操作 CoreManager 或注册表，而是路由到统一编排层
//! `core::app_controller::AppController`（内部持事务串行锁，校验 → 持久化 →
//! 同步运行时 → 实时应用 → 回滚 → 通知，事务主体在 `core::runtime`）。
//! 这样前端命令与托盘事件行为一致，避免两套逻辑漂移。

use tauri::{command, AppHandle, Manager};

use crate::util::error::Result;

#[command]
pub async fn set_system_proxy(app: AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_system_proxy(&app, enable).await
}

#[command]
pub async fn set_tun_mode(app: AppHandle, enable: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_tun(&app, enable).await
}

/// 以管理员身份重启应用以开启 TUN：UAC 弹窗授权成功后旧实例退出，
/// 新实例带 `--clash-edge-enable-tun` 启动并在内核就绪后自动开启 TUN
///（等待旧实例退出由 `util::elevation::wait_for_previous_instance` 完成）。
/// 仅在 `set_tun_mode` 权限预检失败、前端二次确认后调用。
///
/// 显式携带当前数据目录：新实例必须沿用同一个 `Data/`（便携包靠
/// `CLASH_EDGE_DATA_DIR` 定位），否则提权实例会写到 `%APPDATA%`，
/// 表现为"配置与订阅全部丢失"。
#[command]
pub fn relaunch_for_tun(app: AppHandle) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(&app).ok();
    crate::util::elevation::relaunch_elevated(true, data_dir.as_deref())?;
    app.exit(0);
    Ok(())
}

#[command]
pub async fn set_proxy_mode(app: AppHandle, mode: String) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.apply_proxy_mode(&app, &mode).await
}

#[command]
pub async fn test_proxy_latency(
    state: tauri::State<'_, crate::AppState>,
    group: String,
    url: Option<String>,
) -> Result<Vec<serde_json::Value>> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.test_proxy_latency(group, url).await
    } else {
        Err(crate::util::error::Error::InvalidState(
            "Core not initialized".to_string(),
        ))
    }
}

#[command]
pub async fn test_node_health(
    state: tauri::State<'_, crate::AppState>,
    node: String,
) -> Result<crate::core::node_health::NodeHealthSummary> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.probe_node_health(node).await
    } else {
        Err(crate::util::error::Error::InvalidState(
            "Core not initialized".to_string(),
        ))
    }
}

#[command]
pub fn get_node_health(
    state: tauri::State<'_, crate::AppState>,
    nodes: Option<Vec<String>>,
) -> Vec<crate::core::node_health::NodeHealthSummary> {
    let core_guard = state.core_manager.get();
    core_guard
        .as_ref()
        .map(|core| core.get_node_health(nodes.as_deref()))
        .unwrap_or_default()
}

/// 智能调度建议：返回当前节点的自适应检测间隔与更优候选节点。
/// 判定完全基于本地滚动健康历史，不产生额外网络请求。
#[command]
pub fn get_node_probe_advice(
    state: tauri::State<'_, crate::AppState>,
    node: String,
    candidates: Vec<String>,
) -> crate::core::node_health::ProbeAdvice {
    state
        .core_manager
        .get()
        .as_ref()
        .map(|core| core.get_node_probe_advice(node, candidates))
        .unwrap_or(crate::core::node_health::ProbeAdvice {
            recommended_interval_sec: 60,
            suggested_better_node: None,
        })
}

#[command]
pub async fn get_proxy_groups(
    state: tauri::State<'_, crate::AppState>,
) -> Result<Vec<serde_json::Value>> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.get_proxy_groups().await
    } else {
        Ok(vec![])
    }
}

#[command]
pub async fn select_proxy_group(
    app: AppHandle,
    state: tauri::State<'_, crate::AppState>,
    group: String,
    proxy: String,
) -> Result<()> {
    {
        // 临界区内仅执行核心操作，块结束释放 guard 后再 refresh_tray
        //（tokio Mutex 不可重入，refresh_tray 内部会再次 lock）。
        let core_guard = state.core_manager.get();
        match core_guard.as_ref() {
            Some(core) => core.select_proxy_group(group, proxy).await?,
            None => {
                return Err(crate::util::error::Error::InvalidState(
                    "Core not initialized".to_string(),
                ))
            }
        }
    }
    // UI 切换节点后，托盘对应子菜单勾选态跟随刷新。
    crate::core::runtime::refresh_tray(&app).await
}
