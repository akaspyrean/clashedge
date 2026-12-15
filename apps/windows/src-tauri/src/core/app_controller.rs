// src-tauri/src/core/app_controller.rs
//! 应用事务控制器（AppController）
//!
//! 配置/运行态事务串行锁的唯一持有者。所有改变系统运行态的入口
//! （update_config / update_config_fields / reset_config / import_config /
//! apply_proxy_mode / apply_tun / apply_system_proxy / activate_profile /
//! rename_profile / update_profile_content / 订阅提交 / tray config_mixin /
//! stop_core）都必须经由本控制器，事务锁的获取发生在控制器方法内部，
//! 调用方**不可能**忘记持锁或绕过它。
//!
//! 事务主体（`*_locked` 函数）保留在原处：
//! - apply_* / activate_profile 主体在 `core::runtime`；
//! - 整包/字段级配置事务主体在本文件（自 `commands/config.rs` 收拢）；
//! - profile 文件 + 激活复合事务主体在 `commands::profiles`。
//!
//! 各 mutating 方法在取锁前完成所有"只读/慢速网络"预检（降级守卫、
//! 代理模式合法性、TUN 管理员权限、ensure_core_serving、订阅下载与校验），
//! 取锁后执行「持久化 → 重新生成运行时配置 → PATCH/重启 mihomo →
//! 失败回滚 → 通知」链路，与既往行为的锁持有时序完全一致。

use std::path::Path;

use std::future::Future;

use tauri::{AppHandle, Manager};
use tracing::{error, warn};

use crate::config::model::Config;
use crate::core::profile_failover::ProfileFailoverManager;
use crate::proxy::system_proxy::SystemProxyConfig;
use crate::util::error::{Error, Result};

/// 用户发起的核心进程操作（见 [`AppController::core_op`]）。
#[derive(Debug, Clone, Copy)]
pub enum CoreOp {
    Start,
    Restart,
    Reload,
}

/// 应用事务控制器：持有配置/运行态事务串行锁（tokio Mutex，可跨 `.await`）。
pub struct AppController {
    /// 事务串行锁（原 `AppState.config_tx`，语义不变）。锁的是 `()`——
    /// 纯串行作用，不承载任何数据。所有改变 Config + Mihomo + Windows 的
    /// 入口必须在做事之前经本控制器取锁并持有到事务结束，保证
    /// 「UI = Config = runtime-config = Mihomo = Windows」在并发入口下
    /// 也严格成立。
    tx: tokio::sync::Mutex<()>,
}

impl Default for AppController {
    fn default() -> Self {
        Self::new()
    }
}

impl AppController {
    pub fn new() -> Self {
        Self {
            tx: tokio::sync::Mutex::new(()),
        }
    }

    /// 应用代理模式：校验 → 持久化 → 同步运行时 → PATCH 运行中核心 → 失败回滚。
    ///
    /// 合法性校验在取事务锁之前完成（非法模式不占用事务锁，与原实现一致）。
    pub async fn apply_proxy_mode(&self, app: &AppHandle, mode: &str) -> Result<()> {
        crate::core::runtime::validate_proxy_mode(mode)?;
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::core::runtime::apply_proxy_mode_locked(app, mode).await
    }

    /// 应用 TUN 开关：持久化 → 同步运行时 → PATCH 运行中核心 → 确认实际状态。
    ///
    /// 「确认实际结果」是本流程的核心：PATCH /configs 返回 200 不代表 mihomo
    /// 真正接受并运行了目标 TUN 状态（可能静默跳过非法字段 / 内核未能建立网卡）。
    /// PATCH 后会回读运行中核心的 `tun.enable`，与目标值比对。
    ///
    /// 权限预检（开启 TUN 需要管理员权限）在取事务锁之前完成，与原实现一致。
    pub async fn apply_tun(&self, app: &AppHandle, enable: bool) -> Result<()> {
        crate::core::runtime::validate_tun_permission(enable)?;
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::core::runtime::apply_tun_locked(app, enable).await
    }

    /// 应用系统代理：持久化用户意图 → 写 Windows 注册表（真实生效）→ 失败回滚。
    ///
    /// 开启前必须确认 Core Running 且 mixed-port 实际 TCP 可连接（ensure_core_serving），
    /// 此校验在任何持久化之前、且在取事务锁**之前**执行——它可能触发一次慢速
    /// start()/restart()（含就绪轮询，最长 ~10s），若在锁内执行会长期占住全局
    /// 事务锁，导致其余开关（TUN/代理模式/mixin/托盘）全部排队等待。
    pub async fn apply_system_proxy(&self, app: &AppHandle, enable: bool) -> Result<()> {
        let ensured_port = if enable {
            crate::core::runtime::ensure_core_serving(app).await?;
            let state = app.state::<crate::AppState>();
            let config = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            config.mixed_port()
        } else {
            0
        };
        let _tx = self.tx.lock().await;
        if enable {
            let state = app.state::<crate::AppState>();
            let current_port = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .mixed_port();
            if current_port != ensured_port {
                return Err(Error::Other(
                    "System proxy target changed while waiting for the transaction lock"
                        .to_string(),
                ));
            }
            let core = state
                .core_manager
                .get()
                .ok_or_else(|| Error::InvalidState("Core not initialized".to_string()))?;
            if core.status() != crate::core::manager::CoreStatus::Running
                || !crate::core::runtime::port_alive(current_port).await
            {
                return Err(Error::Other(
                    "Mihomo is not serving the expected mixed port; refusing to enable system proxy"
                        .to_string(),
                ));
            }
        }
        // 降级模式下只允许"关闭"（不写配置的恢复路径由 *_unless_degraded 兜底），
        // 开启会持久化默认配置覆盖损坏原文件。
        if enable {
            Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        }
        crate::core::runtime::apply_system_proxy_locked(app, enable).await
    }

    /// 停止核心并同步系统代理（统一编排入口）。
    /// 所有停止核心的调用都必须经由本方法，避免绕过配置事务或
    /// 与 apply_* 编排层形成两套路径。
    ///
    /// 执行顺序（网络安全优先）：先退出系统代理接管，再停止核心。
    /// 若先停核心再关系统代理，关系统代理的 set_config 一旦失败，会留下
    /// "Windows 代理仍指向已死的 127.0.0.1:7890" 的断网状态。反过来：即使
    /// 退系统代理失败，也不停止核心，用户至少保持可上网。
    pub async fn stop_core_and_sync_proxy(&self, app: &AppHandle) -> Result<()> {
        // Keep proxy release and core stop under the same lock; no other
        // enable operation can interleave and leave a dead Windows proxy.
        let _tx = self.tx.lock().await;
        // Fail closed: do not stop the core when releasing the proxy fails.
        crate::core::runtime::apply_system_proxy_locked(app, false).await?;

        // 2) 再停止核心。
        {
            let state = app.state::<crate::AppState>();
            let core_guard = state.core_manager.get();
            if let Some(core) = core_guard.as_ref() {
                core.stop().await?;
            }
        }

        // apply_system_proxy(false) 末尾的 refresh_tray 发生在核心停止前，此刻
        // 状态仍是 running；需在核心停止后再刷新一次托盘（运行态图标/代理组）。
        crate::core::runtime::refresh_tray(app).await?;
        Ok(())
    }

    /// 用户发起的核心 启动 / 重启 / 重载：与配置事务共用事务锁，避免在某个配置事务
    /// "已持久化、尚未应用 / 尚未回滚"的中间态插入进程操作（锁序固定为 tx → lifecycle）。
    pub async fn core_op(&self, app: &AppHandle, op: CoreOp) -> Result<()> {
        let _tx = self.tx.lock().await;
        {
            let state = app.state::<crate::AppState>();
            let core_guard = state.core_manager.get();
            let Some(core) = core_guard.as_ref() else {
                return Err(Error::InvalidState("Core not initialized".to_string()));
            };
            match op {
                CoreOp::Start => core.start().await?,
                CoreOp::Restart => core.restart().await?,
                CoreOp::Reload => core.reload_config().await?,
            }
        }
        // 托盘菜单（运行态图标 / 代理组子菜单）跟随刷新。
        crate::core::runtime::refresh_tray(app).await
    }

    /// 启用/停用一个订阅，并让合并后的统一节点池立即生效。
    ///
    /// 代理列表发生变化，mihomo 的 REST 热重载对 proxy 定义不可靠：
    /// 桌面端运行中直接重启内核，移动端重启 VPN 隧道；未运行时只重写
    /// 运行时配置，下次启动生效。
    pub async fn set_profile_enabled(
        &self,
        app: &AppHandle,
        name: &str,
        enabled: bool,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        let data_dir = crate::util::paths::get_app_data_dir(app)?;
        let active = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config()
            .general
            .profile;
        crate::config::profile_state::set_enabled(&data_dir, &active, name, enabled)?;

        #[cfg(mobile)]
        crate::mobile_vpn::restart(app).await?;
        #[cfg(not(mobile))]
        if let Some(core) = state.core_manager.get() {
            if core.is_running() {
                core.restart().await?;
            } else {
                core.regen_runtime_config()?;
            }
        }

        crate::core::runtime::refresh_tray(app).await
    }

    /// 激活 Profile：校验名称合法且文件存在 → 持久化激活名 → 重新生成运行时配置 →
    /// 热重载运行中的核心 → 失败回滚。空内容的 Profile 不阻塞：build_runtime_config
    /// 会回退到内置模板。
    pub async fn activate_profile(&self, app: &AppHandle, name: &str) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let failover = state.profile_failover.get();
        let manual_intent_persisted = if let Some(failover) = failover {
            failover.begin_manual_profile_activation(name)?
        } else {
            false
        };
        if let Err(activation_error) =
            crate::core::runtime::activate_profile_locked(app, name).await
        {
            if manual_intent_persisted {
                if let Some(failover) = failover {
                    if let Err(error) = failover.cancel_manual_profile_activation(name) {
                        warn!("Profile activation failed and pending manual intent could not be cleared: {}", error);
                    }
                }
            }
            return Err(activation_error);
        }
        if let Some(failover) = failover {
            if let Err(error) = failover.note_manual_profile_activation(name) {
                warn!(
                    "Profile activated but manual failover override could not be persisted: {}",
                    error
                );
            }
        }
        Ok(())
    }

    /// Reconcile persisted manual activation intent and observed profile state
    /// while serialized against user profile changes.
    pub async fn reconcile_profile_failover(&self, app: &AppHandle) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        let Some(failover) = state.profile_failover.get() else {
            return Ok(());
        };
        let current_profile = state
            .config_manager
            .lock()
            .unwrap()
            .get_config()
            .general
            .profile;
        failover.reconcile_pending_manual_activation(&current_profile)?;
        if let Some(active) = failover.active() {
            if !profile_file_exists(app, &active.primary_profile) {
                failover.clear_active()?;
                warn!(
                    "Cleared failover state because primary profile '{}' no longer exists",
                    active.primary_profile
                );
            } else if !profile_file_exists(app, &active.backup_profile) {
                let restore_error = if current_profile == active.backup_profile {
                    crate::core::runtime::activate_profile_locked(app, &active.primary_profile)
                        .await
                        .err()
                } else {
                    None
                };
                if let Some(error) = restore_error {
                    warn!(
                        "Backup profile '{}' is missing; primary restore failed: {}",
                        active.backup_profile, error
                    );
                    return Err(error);
                }
                failover.clear_active()?;
                failover.set_backup_profile(None)?;
                warn!("Backup profile '{}' is missing; restored primary '{}' and cleared failover state", active.backup_profile, active.primary_profile);
            } else {
                let interrupted_probe =
                    current_profile == active.primary_profile && failover.probe_in_progress();
                if current_profile != active.backup_profile && !interrupted_probe {
                    failover.dismiss_active_for_manual_change(&current_profile)?;
                }
            }
        }
        if failover.active().is_none() {
            if let Some(backup) = failover.backup_profile() {
                if !profile_file_exists(app, &backup) {
                    failover.set_backup_profile(None)?;
                    warn!(
                        "Cleared configured backup profile '{}' because it no longer exists",
                        backup
                    );
                }
            }
        }
        Ok(())
    }

    /// Switch to the explicitly configured backup only if the expected primary
    /// is still active, under the same lock used by interactive profile changes.
    pub async fn activate_backup_for_failover(
        &self,
        app: &AppHandle,
        primary: &str,
        backup: &str,
    ) -> Result<bool> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let current = state
            .config_manager
            .lock()
            .unwrap()
            .get_config()
            .general
            .profile;
        if current != primary {
            return Ok(false);
        }
        let failover = state.profile_failover.get().ok_or_else(|| {
            Error::InvalidState("profile failover is not initialized".to_string())
        })?;
        failover.begin(primary, backup)?;
        if let Err(error) = crate::core::runtime::activate_profile_locked(app, backup).await {
            if let Err(clear_error) = failover.clear_active() {
                error!(
                    "Unable to clear failover state after activation failure: {}",
                    clear_error
                );
            }
            return Err(error);
        }
        Ok(true)
    }

    /// Temporarily activate a recovered primary profile, probe its selected
    /// routes from multiple endpoints, then either keep it or restore backup.
    /// Holding the app transaction lock prevents user actions from being
    /// overwritten while the recovery probe is in progress.
    pub async fn probe_primary_for_failback(
        &self,
        app: &AppHandle,
        primary: &str,
        backup: &str,
    ) -> Result<bool> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let failover = state.profile_failover.get().ok_or_else(|| {
            Error::InvalidState("profile failover is not initialized".to_string())
        })?;
        let active = failover
            .active()
            .ok_or_else(|| Error::InvalidState("profile failover is not active".to_string()))?;
        if active.primary_profile.as_str() != primary || active.backup_profile.as_str() != backup {
            return Err(Error::InvalidState(
                "profile failover state changed during recovery".to_string(),
            ));
        }
        failover.set_probe_in_progress(true)?;
        with_probe_guard(failover, async {
            activate_primary_or_restore_backup(
                crate::core::runtime::activate_profile_locked(app, primary),
                crate::core::runtime::activate_profile_locked(app, backup),
                primary,
                backup,
            )
            .await?;

            let healthy = async {
                let state = app.state::<crate::AppState>();
                let core = state
                    .core_manager
                    .get()
                    .ok_or_else(|| Error::InvalidState("Core not initialized".to_string()))?;
                let groups = core.get_proxy_groups().await?;
                let mut node_available = false;
                for node in failback_probe_candidates(&groups) {
                    if core.probe_node_health(node).await?.last_available {
                        node_available = true;
                        break;
                    }
                }
                if !node_available {
                    return Ok::<bool, Error>(false);
                }
                let current_pool = core.get_proxies_raw().await?;
                Ok(!crate::core::patrol::analyze(&current_pool).should_recover())
            }
            .await
            .unwrap_or(false);

            if healthy {
                Ok(true)
            } else {
                crate::core::runtime::activate_profile_locked(app, backup).await?;
                Ok(false)
            }
        })
        .await
    }

    /// 用户在降级横幅里显式确认"覆盖损坏的配置文件"：持锁写盘并退出降级模式。
    /// 原文件已在启动时备份为 `config.yaml.corrupt-*.bak`。
    pub async fn confirm_overwrite_corrupt_config(&self, app: &AppHandle) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        state
            .config_manager
            .lock()
            .unwrap()
            .confirm_overwrite_degraded()?;
        crate::core::runtime::refresh_tray(app).await
    }

    /// 把"系统代理意图"落回关闭（崩溃自愈 / 启动恢复失败后，使配置与 Windows 实际状态一致）。
    /// 不持事务锁：仅调用 `set_config_unless_degraded`（已内置降级保护），
    /// 避免与 CoreSupervisor 持有 lifecycle 锁时的死锁（Supervisor: lifecycle → tx；正常路径: tx → lifecycle）。
    pub async fn disable_system_proxy_intent(&self, app: &AppHandle, reason: &str) {
        crate::core::runtime::mark_system_proxy_failed(app, reason).await;
    }

    /// 整包配置事务：校验已完成，这里执行
    /// 「持久化 → 应用运行时（含健康检查）→ Windows 副作用 → commit；
    ///   任一步失败 → Config / runtime-config / Mihomo / Windows 全部回滚」。
    pub async fn update_config(&self, app: &AppHandle, new_config: Config) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        self.commit_config_locked(app, &state, new_config).await
    }

    /// 字段级配置事务：先持有事务锁，再读取最新配置合并 patch 并校验，
    /// 然后走与整包事务完全相同的持久化/运行时/回滚流程。
    ///
    /// 并发正确性：读取+合并必须发生在持锁之后——若在加锁前读取并合并当前配置，
    /// 另一个事务可能在"读取后、加锁前"完成提交，随后被本事务的旧快照整包覆盖。
    /// 在持锁后重新读取最新配置再合并，保证不同字段的并发更新互不覆盖。
    pub async fn update_config_fields(
        &self,
        app: &AppHandle,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        // 先拿全局配置事务锁，保证"读取最新配置"与"提交"之间没有其他事务插入。
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        let new_config = {
            let config_guard = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut current = serde_json::to_value(config_guard.get_config())?;
            let cur_obj = current
                .as_object_mut()
                .ok_or_else(|| Error::Other("当前配置不是 JSON 对象".to_string()))?;
            for (k, v) in patch {
                cur_obj.insert(k.clone(), v.clone());
            }
            config_guard.prepare_update(current)?
        };
        self.commit_config_locked(app, &state, new_config).await
    }

    /// 降级模式守卫（无确认参数的轻量设置入口使用）：配置损坏、应用以默认值降级运行时，
    /// 任何会 `set_config` 的入口都会静默覆盖损坏的原文件。普通设置必须先走
    /// 设置页的「我确认覆盖损坏的配置文件」流程（update_config_fields）。
    fn ensure_not_degraded(state: &tauri::State<'_, crate::AppState>) -> Result<()> {
        if state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_degraded()
        {
            return Err(Error::Other(
                "检测到 config.yaml 损坏，应用正以默认配置降级运行。为保护你的数据，\
                 原文件（已备份为 config.yaml.corrupt-*.bak）不会被静默覆盖。\
                 请先在窗口顶部的横幅中确认覆盖损坏的配置文件后再修改此项。"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// 切换界面语言：持事务锁 + 降级守卫 + 持久化 + 刷新托盘文案。
    /// 语言只影响应用级文案，不进入 runtime-config，因此无需重载核心。
    pub async fn set_locale(&self, app: &AppHandle, locale: String) -> Result<()> {
        if !crate::i18n::loader::supported_locales()
            .iter()
            .any(|l| *l == locale)
        {
            return Err(Error::InvalidArgument(format!(
                "unsupported locale '{}'",
                locale
            )));
        }
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        {
            let mut cfg = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut c = cfg.get_config();
            c.locale = locale;
            cfg.set_config(c)?;
        }
        crate::core::runtime::refresh_tray(app).await
    }

    /// 更新自定义 GeoIP / GeoSite 下载地址（空串 = 清除自定义源）。
    /// 仅接受 http(s) URL；持事务锁 + 降级守卫。
    pub async fn set_geodata_urls(
        &self,
        app: &AppHandle,
        geoip_url: Option<String>,
        geosite_url: Option<String>,
    ) -> Result<()> {
        for (label, v) in [("geoip_url", &geoip_url), ("geosite_url", &geosite_url)] {
            if let Some(u) = v.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                let parsed = reqwest::Url::parse(u).map_err(|e| {
                    Error::InvalidArgument(format!("{}: invalid URL: {}", label, e))
                })?;
                if !matches!(parsed.scheme(), "http" | "https") {
                    return Err(Error::InvalidArgument(format!(
                        "{}: URL scheme must be http or https",
                        label
                    )));
                }
            }
        }
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let mut cfg = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut c = cfg.get_config();
        if let Some(u) = geoip_url {
            c.advanced.geoip_url = u.trim().to_string();
        }
        if let Some(u) = geosite_url {
            c.advanced.geosite_url = u.trim().to_string();
        }
        cfg.set_config(c)?;
        Ok(())
    }

    /// 删除 Profile 复合事务（前置存在性校验已由命令完成）。
    pub async fn delete_profile(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::delete_profile_locked(app, name, file_path).await?;
        let state = app.state::<crate::AppState>();
        if let Some(failover) = state.profile_failover.get() {
            if let Err(error) = failover.delete_profile(name) {
                warn!(
                    "Profile was deleted but failover settings could not be persisted: {}",
                    error
                );
            }
        }
        Ok(())
    }

    /// 重命名 Profile 复合事务（前置校验已由命令完成）：rename 文件 →
    /// 激活新名（持久化 config.profile + 重生成运行时 + 重启核心）→ 失败回滚。
    pub async fn rename_profile(
        &self,
        app: &AppHandle,
        old_name: &str,
        new_name: &str,
        old_path: &Path,
        new_path: &Path,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::rename_profile_locked(
            app, old_name, new_name, old_path, new_path,
        )
        .await?;
        let state = app.state::<crate::AppState>();
        if let Some(failover) = state.profile_failover.get() {
            if let Err(error) = failover.rename_profile(old_name, new_name) {
                warn!(
                    "Profile was renamed but failover settings could not be persisted: {}",
                    error
                );
            }
        }
        Ok(())
    }

    /// 保存 Profile 内容复合事务（前置校验已由命令完成）：写入临时文件 →
    /// 事务式替换正式文件 → 激活中的 Profile 立即生效（失败回滚 .bak 旧内容）。
    pub async fn update_profile_content(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
        content: &str,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::update_profile_content_locked(app, name, file_path, content)
            .await
    }

    /// 订阅更新提交复合事务（下载/校验/归一化已由调用方在锁外完成）：
    /// 覆写临时文件 → 事务式替换正式文件 → 激活中的 Profile 热重载生效。
    pub async fn commit_subscription_update(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
        temp_path: &Path,
        final_text: &str,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::commit_subscription_update_locked(
            app, name, file_path, temp_path, final_text,
        )
        .await
    }

    /// Update subscription header metadata without reloading the active Mihomo profile.
    pub async fn update_profile_metadata(&self, file_path: &Path, content: &str) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::update_profile_metadata_locked(file_path, content)
    }

    /// 设置订阅自定义 User-Agent 的轻量事务（审计 B7）：仅替换 profile 头注释元数据，
    /// 不进入 mihomo 运行时配置，无需热重载。持事务锁串行化，避免与并发的
    /// 订阅刷新/重命名互相覆盖文件。
    pub async fn set_profile_user_agent(
        &self,
        _app: &AppHandle,
        _name: &str,
        file_path: &Path,
        user_agent: Option<String>,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::set_profile_user_agent_locked(file_path, user_agent).await
    }

    /// 整包配置事务主体（调用方必须已持有事务锁）。字段级入口
    /// （`update_config_fields`）在锁内重读最新配置后复用本方法。
    async fn commit_config_locked(
        &self,
        app: &AppHandle,
        state: &tauri::State<'_, crate::AppState>,
        mut new_config: Config,
    ) -> Result<()> {
        // 1. 快照旧配置（回滚基准）
        let old = {
            state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_config()
        };

        // mixed-port 变化或关闭系统代理前，必须先释放旧 ownership 并确认用户基线，
        // 再停止/重启旧端口的 Mihomo。否则 runtime 先切到新端口的数秒内，Windows
        // 仍指向已经无人监听的旧端口，会制造短暂断网。
        let proxy_transition = prepare_proxy_transition(app, &old, &new_config)?;
        if matches!(proxy_transition, ProxyTransition::OwnershipUnavailable) {
            // 用户/其他软件已经接管：保留 Windows 状态，并取消新配置的自动接管意图。
            new_config.general.system_proxy = false;
        }

        // 2. 持久化新配置（disk-first：落盘成功才提交内存）。
        //    若落盘失败，内存/磁盘仍为旧值；但 prepare_proxy_transition 已释放
        //    旧端口 ownership，必须立即尝试恢复，否则出现「配置=旧意图=ON、
        //    注册表=用户基线=OFF、journal=已清」的分裂状态。
        {
            let mut guard = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Err(persist_err) = guard.set_config(new_config) {
                let reacquire = match &proxy_transition {
                    ProxyTransition::Released(expected_baseline) => {
                        let data_dir = crate::util::paths::get_app_data_dir(app)?;
                        crate::proxy::journal::acquire_system_proxy_if_unchanged(
                            &data_dir,
                            old.general.mixed_port,
                            Some(expected_baseline),
                        )
                    }
                    ProxyTransition::None | ProxyTransition::OwnershipUnavailable => Ok(()),
                };
                return match reacquire {
                    Ok(()) => Err(persist_err),
                    Err(r_err) => Err(Error::Other(format!(
                        "配置持久化失败（{}），且系统代理恢复也失败（{}）；journal 已保留或重建",
                        persist_err, r_err
                    ))),
                };
            }
        }

        // 3. 应用到运行时：重写 runtime-config.yaml + 热重载/重启运行中的核心。
        //    reload 成功与否由真实运行状态健康检查决定，不以 HTTP 200 为准。
        //    核心未运行时 reload_running_core 只重写文件，不会失败于此路径之外。
        if let Err(e) = reload_running_core(state).await {
            error!("Config change failed to apply ({}); rolling back", e);

            // 4a. 回滚持久化 + 运行时（内存 + 磁盘恢复旧值，再拉回旧运行态）
            if let Err(rb) =
                rollback_config_runtime_and_proxy(app, state, old, &proxy_transition).await
            {
                return Err(Error::Other(format!(
                    "配置应用失败（{}），且配置回滚也失败：{}",
                    e, rb
                )));
            }
            return Err(Error::Other(format!("配置已保存但应用失败，已回滚：{}", e)));
        }

        // 5. Windows 副作用同步——注册表必须与新配置意图一致。
        //    失败则完整回滚四层状态，禁止出现「Config=new / runtime=new / Windows=old」。
        if let Err(e) = sync_windows_side_effects(app, state, &proxy_transition).await {
            error!(
                "Config change applied but Windows side-effect failed ({}); rolling back fully",
                e
            );

            // 新端口 ownership 只有在能安全释放/确认后，才允许回滚 runtime；
            // 若当前仍指向新端口但字段已被并发修改，必须保留新核心避免死代理。
            let attempted = {
                state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_config()
            };
            let data_dir = crate::util::paths::get_app_data_dir(app)?;
            let unwind = if attempted.general.system_proxy {
                match crate::proxy::journal::release_owned_proxy(
                    &data_dir,
                    attempted.general.mixed_port,
                ) {
                    Ok(crate::proxy::journal::ReleaseOutcome::Restored { restored, .. }) => {
                        ProxyTransition::Released(restored)
                    }
                    Ok(crate::proxy::journal::ReleaseOutcome::OwnershipLost)
                    | Ok(crate::proxy::journal::ReleaseOutcome::NoOwnership) => {
                        ProxyTransition::OwnershipUnavailable
                    }
                    Err(release_error) => {
                        return Err(Error::Other(format!(
                            "系统代理同步失败（{}），且无法安全释放新端口 ownership（{}）；为避免死代理，保留当前 runtime/Mihomo 与 journal",
                            e, release_error
                        )));
                    }
                }
            } else {
                proxy_transition.clone()
            };

            let rb_err = match rollback_config_runtime_and_proxy(app, state, old, &unwind).await {
                Ok(()) => None,
                Err(rb) => {
                    error!(
                        "Config rollback during Windows side-effect failure also failed: {}",
                        rb
                    );
                    Some(rb)
                }
            };
            return Err(match rb_err {
                Some(rb) => Error::Other(format!(
                    "系统代理同步失败（{}），已回滚；但配置回滚也失败：{}",
                    e, rb
                )),
                None => Error::Other(format!("系统代理同步失败，已完整回滚：{}", e)),
            });
        }

        let _ = Ok::<(), crate::util::error::Error>(());

        // 同步 DoH 端点到 fetch 模块（供 SSRF 校验使用）。
        crate::core::runtime::sync_doh_endpoints(app);
        Ok(())
    }
}

/// 回滚持久化（内存 + 磁盘恢复旧值）并尽力把 Mihomo 运行时拉回旧配置。
/// 持久化回滚失败 → Err；运行时恢复失败 → 记录后返回该错误（不掩盖原始错误）。
async fn rollback_config_and_runtime(
    state: &tauri::State<'_, crate::AppState>,
    old: Config,
) -> Result<()> {
    {
        let mut guard = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.set_config(old)?;
    }
    if let Err(rb) = reload_running_core(state).await {
        tracing::warn!("Rollback runtime restore failed: {}", rb);
        return Err(rb);
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum ProxyTransition {
    /// 本次配置变更不需要提前释放旧代理。
    None,
    /// 已确认释放旧 ownership，Windows 当前应精确等于该用户基线。
    Released(SystemProxyConfig),
    /// ownership 已由用户/其他软件拿走，或缺少可用凭据；不得重新接管。
    OwnershipUnavailable,
}

fn prepare_proxy_transition(
    app: &AppHandle,
    old: &Config,
    new: &Config,
) -> Result<ProxyTransition> {
    let must_release = old.general.system_proxy
        && (!new.general.system_proxy || old.general.mixed_port != new.general.mixed_port);
    if !must_release {
        return Ok(ProxyTransition::None);
    }
    let data_dir = crate::util::paths::get_app_data_dir(app)?;
    match crate::proxy::journal::release_owned_proxy(&data_dir, old.general.mixed_port)? {
        crate::proxy::journal::ReleaseOutcome::Restored { restored, .. } => {
            Ok(ProxyTransition::Released(restored))
        }
        crate::proxy::journal::ReleaseOutcome::OwnershipLost
        | crate::proxy::journal::ReleaseOutcome::NoOwnership => {
            Ok(ProxyTransition::OwnershipUnavailable)
        }
    }
}

/// 配置/runtime 回滚后，仅凭本事务刚确认的用户基线重新接管旧端口。
/// ownership 已丢失时把旧配置意图落回 false，绝不覆盖外部代理。
async fn rollback_config_runtime_and_proxy(
    app: &AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    mut old: Config,
    transition: &ProxyTransition,
) -> Result<()> {
    if matches!(transition, ProxyTransition::OwnershipUnavailable) {
        old.general.system_proxy = false;
    }
    let old_port = old.general.mixed_port;
    let old_proxy_intent = old.general.system_proxy;

    // 收集所有回滚步骤的错误，避免某一步失败就提前返回导致
    // 其余步骤（特别是系统代理 reacquire）永远不被执行。
    let mut errors: Vec<String> = Vec::new();

    if let Err(e) = rollback_config_and_runtime(state, old).await {
        errors.push(format!("配置/运行时回滚失败：{}", e));
    }

    if old_proxy_intent {
        if let ProxyTransition::Released(expected_baseline) = transition {
            match crate::core::runtime::ensure_core_serving(app).await {
                Ok(()) => {
                    let data_dir = crate::util::paths::get_app_data_dir(app)?;
                    if let Err(e) = crate::proxy::journal::acquire_system_proxy_if_unchanged(
                        &data_dir,
                        old_port,
                        Some(expected_baseline),
                    ) {
                        crate::core::runtime::mark_system_proxy_failed(app, &e.to_string()).await;
                        errors.push(format!("系统代理 ownership 无法安全恢复：{}", e));
                    }
                }
                Err(e) => {
                    crate::core::runtime::mark_system_proxy_failed(app, &e.to_string()).await;
                    errors.push(format!("旧端口核心恢复失败：{}", e));
                }
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(Error::Other(errors.join("；")))
    }
}

/// 让 Windows 注册表与新配置的 system-proxy 意图一致。
///
/// - 新配置开启系统代理：先确保 Core Running 且 mixed-port 真实可连
///   （不开死代理），再把注册表指向 `127.0.0.1:<新 mixed-port>` 并维护 journal；
/// - 新配置关闭系统代理（import/reset 可能改变它）：把注册表还原为 journal /
///   快照记录的用户原始代理状态（无则关闭），并清除 journal。
async fn sync_windows_side_effects(
    app: &AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    transition: &ProxyTransition,
) -> Result<()> {
    use tracing::info;

    let cfg = {
        state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config()
    };
    let data_dir = crate::util::paths::get_app_data_dir(app)?;

    if cfg.general.system_proxy {
        // 开启（或 mixed-port 变更后重新指向）：先保证核心真实服务新端口，
        // 再通过统一 ownership helper 安全释放旧端口并接管新端口。
        crate::core::runtime::ensure_core_serving(app).await?;
        match transition {
            ProxyTransition::Released(expected_baseline) => {
                crate::proxy::journal::acquire_system_proxy_if_unchanged(
                    &data_dir,
                    cfg.general.mixed_port,
                    Some(expected_baseline),
                )?;
            }
            ProxyTransition::OwnershipUnavailable => {
                return Err(Error::Other(
                    "Windows proxy ownership changed; refusing to overwrite the new owner"
                        .to_string(),
                ));
            }
            ProxyTransition::None => {
                crate::proxy::journal::acquire_system_proxy(&data_dir, cfg.general.mixed_port)?;
            }
        }
        info!(
            "Windows system proxy synced to 127.0.0.1:{}",
            cfg.general.mixed_port
        );
        Ok(())
    } else {
        // old=true 的关闭路径已在 runtime 切换前释放；old=false 时本来就未接管。
        // 此处不再额外写注册表，避免把没有 ownership 的外部代理当作关闭目标。
        info!("Windows system proxy synced OFF per config intent");
        Ok(())
    }
}

/// 重建运行时配置并对运行中的核心生效（热重载，失败回退整进程重启）。
///
/// 错误必须向上传播：吞掉 reload 失败会留下「新配置已写盘但 Mihomo 仍用
/// 旧值」的假成功。核心未运行时不报错：
/// 文件已重写，下次启动自然加载新配置。
async fn reload_running_core(state: &tauri::State<'_, crate::AppState>) -> Result<()> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.reload_config().await?;
    }
    Ok(())
}

struct ProbeGuard<'a> {
    failover: &'a ProfileFailoverManager,
}

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.failover.set_probe_in_progress(false) {
            warn!("Failed to clear profile failover probe flag: {}", error);
        }
    }
}

async fn with_probe_guard<T, F>(failover: &ProfileFailoverManager, operation: F) -> Result<T>
where
    F: Future<Output = Result<T>>,
{
    let _guard = ProbeGuard { failover };
    operation.await
}

async fn activate_primary_or_restore_backup<P, B>(
    primary_activation: P,
    backup_activation: B,
    _primary: &str,
    backup: &str,
) -> Result<()>
where
    P: Future<Output = Result<()>>,
    B: Future<Output = Result<()>>,
{
    if let Err(primary_error) = primary_activation.await {
        if let Err(restore_error) = backup_activation.await {
            return Err(Error::Other(format!(
                "primary recovery activation failed ({}); restoring backup '{}' also failed ({})",
                primary_error, backup, restore_error
            )));
        }
        return Err(primary_error);
    }
    Ok(())
}

fn profile_file_exists(app: &AppHandle, name: &str) -> bool {
    let Ok(safe_name) = crate::util::paths::sanitize_profile_name(name) else {
        return false;
    };
    let Ok(profiles_dir) = crate::util::paths::get_profiles_dir(app) else {
        return false;
    };
    profiles_dir.join(format!("{}.yaml", safe_name)).is_file()
}

fn failback_probe_candidates(groups: &[serde_json::Value]) -> Vec<String> {
    use crate::config::model::product_data::{GROUP_AUTO, GROUP_MANUAL};

    const MAX_CANDIDATES: usize = 3;
    let by_name: std::collections::HashMap<&str, &serde_json::Value> = groups
        .iter()
        .filter_map(|group| Some((group.get("name")?.as_str()?, group)))
        .collect();
    let mut candidates = Vec::new();

    fn append_candidate(
        name: &str,
        by_name: &std::collections::HashMap<&str, &serde_json::Value>,
        candidates: &mut Vec<String>,
    ) {
        use crate::config::model::product_data::{GROUP_AUTO, GROUP_MANUAL};

        const NON_NODES: &[&str] = &[
            "DIRECT",
            "REJECT",
            "REJECT-DROP",
            "PASS",
            "COMPATIBLE",
            GROUP_AUTO,
            GROUP_MANUAL,
        ];
        const MAX_CANDIDATES: usize = 3;
        let mut current = name;
        for _ in 0..crate::core::config::MAX_GROUP_HOPS {
            let Some(group) = by_name.get(current) else {
                break;
            };
            let Some(next) = group.get("now").and_then(serde_json::Value::as_str) else {
                break;
            };
            current = next;
        }
        if !by_name.contains_key(current)
            && !NON_NODES
                .iter()
                .any(|built_in| built_in.eq_ignore_ascii_case(current))
            && !candidates.iter().any(|candidate| candidate == current)
            && candidates.len() < MAX_CANDIDATES
        {
            candidates.push(current.to_string());
        }
    }

    for preferred in [GROUP_AUTO, GROUP_MANUAL] {
        if let Some(group) = by_name.get(preferred) {
            if let Some(now) = group.get("now").and_then(serde_json::Value::as_str) {
                append_candidate(now, &by_name, &mut candidates);
            }
            if preferred == GROUP_MANUAL {
                if let Some(nodes) = group.get("all").and_then(serde_json::Value::as_array) {
                    for node in nodes.iter().filter_map(serde_json::Value::as_str) {
                        append_candidate(node, &by_name, &mut candidates);
                        if candidates.len() >= MAX_CANDIDATES {
                            break;
                        }
                    }
                }
            }
        }
        if candidates.len() >= MAX_CANDIDATES {
            return candidates;
        }
    }

    for group in groups {
        if let Some(now) = group.get("now").and_then(serde_json::Value::as_str) {
            append_candidate(now, &by_name, &mut candidates);
        }
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn probe_double_failure_clears_probe_in_progress() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-probe-guard-{}-{}",
            std::process::id(),
            "double-failure"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let failover = ProfileFailoverManager::load(&dir);
        failover
            .set_backup_profile(Some("backup".to_string()))
            .unwrap();
        failover.begin("primary", "backup").unwrap();
        failover.set_probe_in_progress(true).unwrap();

        let result = with_probe_guard(&failover, async {
            activate_primary_or_restore_backup(
                async { Err(Error::Other("primary activation failed".to_string())) },
                async { Err(Error::Other("backup activation failed".to_string())) },
                "primary",
                "backup",
            )
            .await
        })
        .await;

        assert!(result.is_err());
        assert!(!failover.probe_in_progress());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
