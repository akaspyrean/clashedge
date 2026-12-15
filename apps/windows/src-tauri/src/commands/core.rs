// src-tauri/src/commands/core.rs
//! 核心命令：核心服务启动/停止/重启/状态
//!
//! 桌面端由 `CoreManager` 管理 mihomo 子进程；Android 没有外部进程，
//! 同一命令面映射到 `VpnService` + 内嵌 Mihomo（见 `mobile_vpn`），
//! 共享 UI 因此不需要平台分支。

use crate::core::app_controller::CoreOp;
use crate::util::error::Result;
use tauri::{command, AppHandle, Manager, State};

#[command]
pub async fn get_status(
    app: AppHandle,
    state: State<'_, crate::AppState>,
) -> Result<serde_json::Value> {
    #[cfg(target_os = "android")]
    {
        let _ = &state;
        return crate::mobile_vpn::status_json(&app);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = &app;
        let core_guard = state.core_manager.get();
        if let Some(core) = core_guard.as_ref() {
            Ok(core.get_status().await)
        } else {
            Ok(serde_json::json!({"running": false}))
        }
    }
}

#[command]
pub async fn start_core(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let _ = &state;
        return crate::mobile_vpn::start(&app).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        state.controller.core_op(&app, CoreOp::Start).await
    }
}

#[command]
pub async fn stop_core(app: AppHandle) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        return crate::mobile_vpn::stop(&app).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        // 统一编排：停核心 + 关闭系统代理（config/registry/journal/事件/托盘）
        // 全部走 AppController::stop_core_and_sync_proxy，不绕过配置事务。
        let state = app.state::<crate::AppState>();
        state.controller.stop_core_and_sync_proxy(&app).await
    }
}

#[command]
pub async fn restart_core(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let _ = &state;
        return crate::mobile_vpn::restart(&app).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        state.controller.core_op(&app, CoreOp::Restart).await
    }
}

#[command]
pub async fn reload_config(app: AppHandle, state: State<'_, crate::AppState>) -> Result<()> {
    #[cfg(target_os = "android")]
    {
        let _ = &state;
        // Android 的配置只在启动 VPN 时注入内核；重载 = 重启隧道。
        return crate::mobile_vpn::restart(&app).await;
    }
    #[cfg(not(target_os = "android"))]
    {
        state.controller.core_op(&app, CoreOp::Reload).await
    }
}
