//! stop_core）都必须经由本控制器，事务锁的获取发生在控制器方法内部，

use std::collections::BTreeSet;
use std::path::Path;

use tauri::{AppHandle, Manager};
use tracing::error;

use crate::config::model::Config;
use crate::proxy::system_proxy::SystemProxyConfig;
use crate::util::error::{Error, Result};

#[derive(Debug, Clone, Copy)]
pub enum CoreOp {
    Start,
    Restart,
    Reload,
}

#[cfg(mobile)]
pub enum MobileLifecycleOp {
    Start,
    Stop,
    Restart,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitProxyRelease {
    Released,
    OwnershipLostPersisted,
    OwnershipLostSkipped,
    ControllerBusy,
}

pub struct AppController {
    /// 入口必须在做事之前经本控制器取锁并持有到事务结束，保证
    tx: std::sync::Arc<tokio::sync::Mutex<()>>,
}

pub struct BackupRestoreRequest<'a> {
    pub profiles_dir: &'a Path,
    pub staging: &'a Path,
    pub data_dir: &'a Path,
    pub enabled: &'a BTreeSet<String>,
    pub new_config: Option<Config>,
    pub complete_snapshot: bool,
    pub deadline: tokio::time::Instant,
}

impl Default for AppController {
    fn default() -> Self {
        Self::new()
    }
}

impl AppController {
    const BACKUP_RECOVERY_MARKER: &'static str = "backup-restore.pending";

    pub fn new() -> Self {
        Self {
            tx: std::sync::Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub async fn apply_proxy_mode(&self, app: &AppHandle, mode: &str) -> Result<()> {
        crate::core::runtime::validate_proxy_mode(mode)?;
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::core::runtime::apply_proxy_mode_locked(app, mode).await
    }

    pub async fn apply_tun(&self, app: &AppHandle, enable: bool) -> Result<()> {
        crate::core::runtime::validate_tun_permission(enable)?;
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::core::runtime::apply_tun_locked(app, enable).await
    }

    /// 开启前必须确认 Core Running 且 mixed-port 实际 TCP 可连接（ensure_core_serving）。
    /// 该确认可能触发核心启动/重启，必须在事务锁内完成，不得与配置事务并发。
    pub async fn apply_system_proxy(&self, app: &AppHandle, enable: bool) -> Result<()> {
        let _tx = self.tx.lock().await;
        if enable {
            Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
            crate::core::runtime::ensure_core_serving(
                app,
                crate::core::runtime::CoordinationScope::Standalone,
            )
            .await?;
        } else {
            let state = app.state::<crate::AppState>();
            match Self::backup_recovery_pending(&state) {
                Ok(true) | Err(_) => return Self::release_system_proxy_without_config(app, &state),
                Ok(false) => {}
            }
        }
        crate::core::runtime::apply_system_proxy_locked(app, enable).await
    }

    /// 所有停止核心的调用都必须经由本方法，避免绕过配置事务或
    pub async fn stop_core_and_sync_proxy(&self, app: &AppHandle) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        match Self::backup_recovery_pending(&state) {
            Ok(true) | Err(_) => Self::release_system_proxy_without_config(app, &state)?,
            Ok(false) => crate::core::runtime::apply_system_proxy_locked(app, false).await?,
        }

        {
            let state = app.state::<crate::AppState>();
            let core_guard = state.core_manager.get();
            if let Some(core) = core_guard.as_ref() {
                core.mark_explicit_user_stop();
                core.stop().await?;
            }
        }

        #[cfg(windows)]
        crate::security::reconcile_windows_kill_switch(app).await?;

        crate::core::runtime::refresh_tray(app).await?;
        Ok(())
    }

    pub async fn acquire_background_lifecycle_gate(
        &self,
        app: &AppHandle,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let guard = self.tx.clone().lock_owned().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        Ok(guard)
    }

    pub async fn acquire_backup_export_gate(
        &self,
        state: &tauri::State<'_, crate::AppState>,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let guard = self.tx.clone().lock_owned().await;
        if Self::backup_recovery_pending(state)? {
            return Err(Error::InvalidState(
                "无法在备份恢复待处理时导出可恢复备份".to_string(),
            ));
        }
        Ok(guard)
    }

    /// 退出时把端口采样、ownership 判定和意图持久化放进同一个 controller
    /// 临界区：锁忙时绝不能基于过时的观察写配置或改 journal。
    pub fn release_proxy_on_exit(
        &self,
        state: &tauri::State<'_, crate::AppState>,
        data_dir: &Path,
    ) -> Result<ExitProxyRelease> {
        let Ok(_guard) = self.tx.try_lock() else {
            return Ok(ExitProxyRelease::ControllerBusy);
        };
        let port = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mixed_port();
        match crate::proxy::journal::release_owned_proxy(data_dir, port)? {
            crate::proxy::journal::ReleaseOutcome::OwnershipLost => {
                if Self::backup_recovery_pending_at(data_dir)? {
                    return Ok(ExitProxyRelease::OwnershipLostSkipped);
                }
                let mut config_manager = state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut config = config_manager.get_config();
                if config.general.system_proxy {
                    config.general.system_proxy = false;
                    config_manager.set_config_unless_degraded(config)?;
                }
                Ok(ExitProxyRelease::OwnershipLostPersisted)
            }
            _ => Ok(ExitProxyRelease::Released),
        }
    }

    fn release_system_proxy_without_config(
        app: &AppHandle,
        state: &tauri::State<'_, crate::AppState>,
    ) -> Result<()> {
        let data_dir = crate::util::paths::get_app_data_dir(app)?;
        let port = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mixed_port();
        crate::proxy::journal::release_owned_proxy(&data_dir, port).map(|_| ())
    }

    pub async fn core_op(&self, app: &AppHandle, op: CoreOp) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        if matches!(op, CoreOp::Start | CoreOp::Restart) {
            let state = app.state::<crate::AppState>();
            if state
                .core_manager
                .get()
                .is_some_and(|core| core.was_explicitly_stopped_by_user())
            {
                return Err(Error::InvalidState(
                    "Core was stopped by user; refusing automatic start".to_string(),
                ));
            }
        }
        match op {
            CoreOp::Start => {
                crate::core::runtime::core_lifecycle_coordinated(
                    app,
                    crate::core::runtime::LifecycleOp::Start,
                    crate::core::runtime::CoordinationScope::Standalone,
                )
                .await?;
            }
            CoreOp::Restart => {
                crate::core::runtime::core_lifecycle_coordinated(
                    app,
                    crate::core::runtime::LifecycleOp::Restart,
                    crate::core::runtime::CoordinationScope::Standalone,
                )
                .await?;
            }
            CoreOp::Reload => {
                #[cfg(windows)]
                crate::core::runtime::pre_lifecycle_protection(app).await?;
                {
                    let state = app.state::<crate::AppState>();
                    let core_guard = state.core_manager.get();
                    let Some(core) = core_guard.as_ref() else {
                        return Err(Error::InvalidState("Core not initialized".to_string()));
                    };
                    core.reload_config().await?;
                }
                #[cfg(windows)]
                crate::core::runtime::post_lifecycle_reconcile(
                    app,
                    crate::core::runtime::CoordinationScope::Standalone,
                )
                .await?;
            }
        }
        crate::core::runtime::refresh_tray(app).await
    }

    #[cfg(desktop)]
    async fn user_lifecycle_op(
        &self,
        app: &AppHandle,
        op: crate::core::runtime::LifecycleOp,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        if let Some(core) = state.core_manager.get() {
            core.clear_explicit_user_stop();
            core.clear_auto_start_request();
        }
        crate::core::runtime::core_lifecycle_coordinated(
            app,
            op,
            crate::core::runtime::CoordinationScope::Standalone,
        )
        .await?;
        crate::core::runtime::refresh_tray(app).await
    }

    #[cfg(desktop)]
    pub async fn start_core_by_user(&self, app: &AppHandle) -> Result<()> {
        self.user_lifecycle_op(app, crate::core::runtime::LifecycleOp::Start)
            .await
    }

    #[cfg(desktop)]
    pub async fn restart_core_by_user(&self, app: &AppHandle) -> Result<()> {
        self.user_lifecycle_op(app, crate::core::runtime::LifecycleOp::Restart)
            .await
    }

    #[cfg(mobile)]
    pub async fn mobile_lifecycle(&self, app: &AppHandle, op: MobileLifecycleOp) -> Result<()> {
        let start_token = if matches!(op, MobileLifecycleOp::Stop) {
            crate::mobile_vpn::cancel_pending_start();
            None
        } else {
            Some(crate::mobile_vpn::begin_start_request())
        };
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        if !matches!(op, MobileLifecycleOp::Stop) {
            Self::ensure_not_degraded(&state)?;
            crate::mobile_vpn::prepare_start(app).await?;
            if let Some(token) = start_token {
                crate::mobile_vpn::ensure_request_current(token)?;
            }
            Self::ensure_not_degraded(&state)?;
        }
        match op {
            MobileLifecycleOp::Start => match start_token {
                Some(token) => crate::mobile_vpn::start_prepared(app, token).await,
                None => Err(Error::InvalidState("Missing VPN start token".to_string())),
            },
            MobileLifecycleOp::Restart | MobileLifecycleOp::Reload => match start_token {
                Some(token) => crate::mobile_vpn::restart_prepared(app, token).await,
                None => Err(Error::InvalidState("Missing VPN start token".to_string())),
            },
            MobileLifecycleOp::Stop => crate::mobile_vpn::stop(app).await,
        }
    }

    pub async fn force_reload_core(&self, app: &AppHandle) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        #[cfg(windows)]
        crate::core::runtime::pre_lifecycle_protection(app).await?;
        let state = app.state::<crate::AppState>();
        if let Some(core) = state.core_manager.get() {
            if core.is_running() {
                core.reload_config_force().await?;
            }
        }
        #[cfg(windows)]
        crate::core::runtime::post_lifecycle_reconcile(
            app,
            crate::core::runtime::CoordinationScope::Standalone,
        )
        .await?;
        Ok(())
    }

    pub async fn recover_after_network_change(&self, app: &AppHandle) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let core = state
            .core_manager
            .get()
            .ok_or_else(|| Error::InvalidState("Core not initialized".to_string()))?;
        if !core.is_running() {
            return Err(Error::InvalidState("Core is not running".to_string()));
        }
        #[cfg(windows)]
        {
            let config = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_config();
            if config.general.kill_switch && config.tun.enable {
                crate::security::install_windows_kill_switch(app, None)?;
            }
        }
        #[cfg(not(mobile))]
        {
            let tun_expected = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_config()
                .tun
                .enable;
            if tun_expected {
                match core.get_tun_enable().await {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::info!("TUN inactive during network recovery; re-applying TUN");
                        core.apply_tun(true).await?;
                        if !core.get_tun_enable().await? {
                            return Err(Error::Other(
                                "TUN remained inactive after re-apply".to_string(),
                            ));
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        #[cfg(windows)]
        crate::security::reconcile_windows_kill_switch(app).await?;
        core.recover_after_network_change().await?;
        Ok(())
    }

    #[cfg(desktop)]
    pub async fn recover_core_lifecycle(&self, app: &AppHandle, restart: bool) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        let core = state
            .core_manager
            .get()
            .ok_or_else(|| Error::InvalidState("Core not initialized".to_string()))?;
        if core.was_explicitly_stopped_by_user() {
            return Err(Error::InvalidState(
                "Core was stopped by user; refusing automatic recovery".to_string(),
            ));
        }
        let op = if restart {
            crate::core::runtime::LifecycleOp::Restart
        } else {
            crate::core::runtime::LifecycleOp::Start
        };
        crate::core::runtime::core_lifecycle_coordinated(
            app,
            op,
            crate::core::runtime::CoordinationScope::Standalone,
        )
        .await?;
        core.clear_auto_start_request();
        if let Err(error) = crate::core::runtime::refresh_tray(app).await {
            tracing::warn!("Tray refresh after core recovery failed: {}", error);
        }
        Ok(())
    }

    pub async fn set_profile_enabled(
        &self,
        app: &AppHandle,
        name: &str,
        enabled: bool,
    ) -> Result<()> {
        #[cfg(mobile)]
        let start_token = crate::mobile_vpn::begin_start_request();
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        #[cfg(mobile)]
        {
            crate::mobile_vpn::prepare_start(app).await?;
            crate::mobile_vpn::ensure_request_current(start_token)?;
            Self::ensure_not_degraded(&state)?;
        }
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
        crate::mobile_vpn::restart_prepared(app, start_token).await?;
        #[cfg(not(mobile))]
        {
            let core_running = state
                .core_manager
                .get()
                .map(|core| core.is_running())
                .unwrap_or(false);
            if core_running {
                crate::core::runtime::core_lifecycle_coordinated(
                    app,
                    crate::core::runtime::LifecycleOp::Restart,
                    crate::core::runtime::CoordinationScope::Standalone,
                )
                .await?;
            } else if let Some(core) = state.core_manager.get() {
                core.regen_runtime_config()?;
            }
        }

        crate::core::runtime::refresh_tray(app).await
    }

    pub async fn activate_profile(&self, app: &AppHandle, name: &str) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        crate::core::runtime::activate_profile_locked(app, name).await
    }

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

    pub async fn disable_system_proxy_intent(&self, app: &AppHandle, reason: &str) {
        let _tx = self.tx.lock().await;
        self.disable_system_proxy_intent_locked(app, reason).await;
    }

    pub(crate) async fn disable_system_proxy_intent_locked(&self, app: &AppHandle, reason: &str) {
        let state = app.state::<crate::AppState>();
        if Self::backup_recovery_pending(&state).unwrap_or(true) {
            tracing::warn!(
                "System proxy intent was not persisted while backup recovery is pending"
            );
            return;
        }
        crate::core::runtime::mark_system_proxy_failed(app, reason).await;
    }

    pub async fn update_config(&self, app: &AppHandle, new_config: Config) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        self.commit_config_locked(app, &state, new_config, false)
            .await
    }

    pub async fn update_config_preserving_secret(
        &self,
        app: &AppHandle,
        new_config: Config,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
        self.commit_config_locked(app, &state, new_config, true)
            .await
    }

    pub async fn restore_backup(
        &self,
        app: &AppHandle,
        request: BackupRestoreRequest<'_>,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        if let Err(error) = Self::ensure_config_not_degraded(&state) {
            let _ = std::fs::remove_dir_all(request.staging);
            return Err(error);
        }
        if tokio::time::Instant::now() >= request.deadline {
            let _ = std::fs::remove_dir_all(request.staging);
            return Err(Error::InvalidArgument("备份恢复超时".to_string()));
        }
        let old_enabled = {
            let guard = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let current = guard.get_config();
            crate::config::profile_state::enabled_profiles(
                request.data_dir,
                &current.general.profile,
            )
        };
        if let Some(config) = request.new_config.as_ref() {
            if let Err(error) = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .validate_update_proxies(config)
            {
                let _ = std::fs::remove_dir_all(request.staging);
                return Err(error);
            }
        }
        let recovery_marker = request.data_dir.join(Self::BACKUP_RECOVERY_MARKER);
        let marker_was_pending = recovery_marker.try_exists()?;
        if marker_was_pending && (!request.complete_snapshot || request.new_config.is_none()) {
            let _ = std::fs::remove_dir_all(request.staging);
            return Err(Error::InvalidState(
                "待恢复状态只能通过包含配置、profiles 和启用状态的完整备份解除".to_string(),
            ));
        }
        if let Err(error) = Self::write_backup_recovery_marker(request.data_dir) {
            let _ = std::fs::remove_dir_all(request.staging);
            return Err(error);
        }
        let previous = match crate::commands::backup::swap_profiles(
            request.profiles_dir,
            request.staging,
            Some(request.deadline),
        ) {
            Ok(previous) => previous,
            Err(error) => {
                if !request.staging.join("previous").exists() {
                    let _ = std::fs::remove_dir_all(request.staging);
                    if !marker_was_pending {
                        Self::clear_backup_recovery_marker(request.data_dir)?;
                    }
                }
                return Err(error);
            }
        };
        if let Err(error) =
            crate::config::profile_state::replace_enabled_durable(request.data_dir, request.enabled)
        {
            let rollback = crate::commands::backup::rollback_profiles(
                request.profiles_dir,
                &previous,
                &old_enabled,
                request.data_dir,
            );
            return match rollback {
                Ok(()) => {
                    if !marker_was_pending {
                        Self::clear_backup_recovery_marker(request.data_dir)?;
                    }
                    Err(error)
                }
                Err(rollback_error) => Err(Error::Other(format!(
                    "备份启用状态更新失败（{error}），profile 回滚失败：{rollback_error}"
                ))),
            };
        }
        if let Some(config) = request.new_config {
            let mut restore_old_profiles = || {
                crate::commands::backup::rollback_profiles(
                    request.profiles_dir,
                    &previous,
                    &old_enabled,
                    request.data_dir,
                )
            };
            if let Err(failure) = self
                .commit_config_transaction(
                    app,
                    &state,
                    config,
                    true,
                    true,
                    Some(&mut restore_old_profiles),
                )
                .await
            {
                return match failure.disposition {
                    ConfigCommitDisposition::NotCommitted => {
                        let rollback = restore_old_profiles();
                        match rollback {
                            Ok(()) => {
                                if !marker_was_pending {
                                    Self::clear_backup_recovery_marker(request.data_dir)?;
                                }
                                Err(failure.error)
                            }
                            Err(rollback_error) => Err(Error::Other(format!(
                                "备份配置未提交（{}），profiles/enabled 回滚失败：{}",
                                failure.error, rollback_error
                            ))),
                        }
                    }
                    ConfigCommitDisposition::RolledBack => {
                        if !marker_was_pending {
                            Self::clear_backup_recovery_marker(request.data_dir)?;
                        }
                        Err(failure.error)
                    }
                    ConfigCommitDisposition::Committed => {
                        Self::clear_backup_recovery_marker(request.data_dir)?;
                        Err(Error::Other(format!(
                            "备份配置已提交但系统副作用收尾失败（{}）；新 profiles/enabled 保持生效，旧 profiles 保留于 {}",
                            failure.error, previous.display()
                        )))
                    }
                    ConfigCommitDisposition::Uncertain => Err(Error::Other(format!(
                        "备份恢复状态不确定（{}）；事务相关文件可能位于 {}，请勿删除",
                        failure.error,
                        request.staging.display()
                    ))),
                };
            }
        }
        Self::clear_backup_recovery_marker(request.data_dir)?;
        if let Err(error) = std::fs::remove_dir_all(request.staging) {
            tracing::warn!(
                "Backup committed but transaction directory cleanup failed at {}: {error}",
                request.staging.display()
            );
        }
        if let Err(error) = crate::core::runtime::refresh_tray(app).await {
            tracing::warn!("Backup restored but tray refresh failed: {error}");
        }
        Ok(())
    }

    /// 并发正确性：读取+合并必须发生在持锁之后——若在加锁前读取并合并当前配置，
    /// 在持锁后重新读取最新配置再合并，保证不同字段的并发更新互不覆盖。
    pub async fn update_config_fields(
        &self,
        app: &AppHandle,
        patch: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        let state = app.state::<crate::AppState>();
        Self::ensure_not_degraded(&state)?;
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
        self.commit_config_locked(app, &state, new_config, true)
            .await
    }

    /// 任何会 `set_config` 的入口都会静默覆盖损坏的原文件。普通设置必须先走
    fn ensure_not_degraded(state: &tauri::State<'_, crate::AppState>) -> Result<()> {
        Self::ensure_config_not_degraded(state)?;
        if Self::backup_recovery_pending(state)? {
            return Err(Error::InvalidState(
                "上次备份恢复未完成；为避免加载混合配置，普通启动/重载已阻止。请重新导入完整备份以完成恢复。"
                    .to_string(),
            ));
        }
        Ok(())
    }

    fn backup_recovery_pending(state: &tauri::State<'_, crate::AppState>) -> Result<bool> {
        let data_dir = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .data_dir()
            .to_path_buf();
        Self::backup_recovery_pending_at(&data_dir)
    }

    pub(crate) fn backup_recovery_pending_at(data_dir: &Path) -> Result<bool> {
        let marker = data_dir.join(Self::BACKUP_RECOVERY_MARKER);
        marker.try_exists().map_err(|error| {
            Error::Other(format!(
                "无法确认备份恢复状态（{}）：{error}",
                marker.display()
            ))
        })
    }

    fn ensure_config_not_degraded(state: &tauri::State<'_, crate::AppState>) -> Result<()> {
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

    fn write_backup_recovery_marker(data_dir: &Path) -> Result<()> {
        crate::util::atomic::atomic_write_durable(
            &data_dir.join(Self::BACKUP_RECOVERY_MARKER),
            b"Backup restore is in progress or requires recovery.\n",
        )
    }

    fn clear_backup_recovery_marker(data_dir: &Path) -> Result<()> {
        crate::util::atomic::remove_file_durable(&data_dir.join(Self::BACKUP_RECOVERY_MARKER))
    }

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

    pub async fn delete_profile(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::delete_profile_locked(app, name, file_path).await?;
        Ok(())
    }

    pub async fn rename_profile(
        &self,
        app: &AppHandle,
        old_name: &str,
        new_name: &str,
        old_path: &Path,
        new_path: &Path,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::rename_profile_locked(
            app, old_name, new_name, old_path, new_path,
        )
        .await?;
        Ok(())
    }

    pub async fn update_profile_content(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
        content: &str,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::update_profile_content_locked(app, name, file_path, content)
            .await
    }

    pub async fn commit_subscription_update(
        &self,
        app: &AppHandle,
        name: &str,
        file_path: &Path,
        temp_path: &Path,
        final_text: &str,
        expected_content: &str,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::commit_subscription_update_locked(
            app,
            name,
            file_path,
            temp_path,
            final_text,
            expected_content,
        )
        .await
    }

    pub async fn update_profile_metadata(
        &self,
        app: &AppHandle,
        file_path: &Path,
        expected_content: &str,
        content: &str,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::update_profile_metadata_locked(
            file_path,
            expected_content,
            content,
        )
    }

    pub async fn set_profile_user_agent(
        &self,
        app: &AppHandle,
        _name: &str,
        file_path: &Path,
        user_agent: Option<String>,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::set_profile_user_agent_locked(file_path, user_agent).await
    }

    pub async fn create_profile(
        &self,
        app: &AppHandle,
        file_path: &Path,
        content: &[u8],
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::create_profile_locked(file_path, content)
    }

    pub async fn commit_new_profile(
        &self,
        app: &AppHandle,
        temp_path: &Path,
        file_path: &Path,
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        Self::ensure_not_degraded(&app.state::<crate::AppState>())?;
        crate::commands::profiles::commit_new_profile_locked(temp_path, file_path)
    }

    /// 整包配置事务主体（调用方必须已持有事务锁）。字段级入口
    /// （`update_config_fields`）在锁内重读最新配置后复用本方法。
    async fn commit_config_locked(
        &self,
        app: &AppHandle,
        state: &tauri::State<'_, crate::AppState>,
        new_config: Config,
        preserve_secret: bool,
    ) -> Result<()> {
        self.commit_config_transaction(app, state, new_config, preserve_secret, false, None)
            .await
            .map_err(|failure| failure.error)
    }

    async fn commit_config_transaction(
        &self,
        app: &AppHandle,
        state: &tauri::State<'_, crate::AppState>,
        mut new_config: Config,
        preserve_secret: bool,
        durable: bool,
        mut restore_profiles_before_reload: Option<&mut (dyn FnMut() -> Result<()> + Send)>,
    ) -> std::result::Result<(), ConfigCommitFailure> {
        let old = {
            state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get_config()
        };
        if preserve_secret {
            crate::config::persistence::ConfigManager::preserve_secret_from(&old, &mut new_config);
        }
        state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .validate_update_proxies(&new_config)?;
        #[cfg(windows)]
        let security_target = (new_config.general.kill_switch, new_config.tun.enable);
        #[cfg(windows)]
        let security_prearmed = security_target.0 && security_target.1;
        #[cfg(windows)]
        if security_prearmed {
            crate::security::install_windows_kill_switch(app, None)?;
        }

        // mixed-port 变化或关闭系统代理前，必须先释放旧 ownership 并确认用户基线，
        let proxy_transition = match prepare_proxy_transition(app, &old, &new_config) {
            Ok(transition) => transition,
            Err(error) => {
                #[cfg(windows)]
                if security_prearmed {
                    if let Err(cleanup_error) =
                        crate::security::reconcile_windows_kill_switch(app).await
                    {
                        error!(
                            "Failed to restore previous WFP protection after config preparation failed: {}",
                            cleanup_error
                        );
                    }
                }
                return Err(error.into());
            }
        };
        if matches!(proxy_transition, ProxyTransition::OwnershipUnavailable) {
            new_config.general.system_proxy = false;
        }

        let persist_result = {
            let mut guard = state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if durable {
                guard.set_config_durable(new_config)
            } else {
                guard.set_config(new_config)
            }
        };
        if let Err(persist_err) = persist_result {
            // 持久化已执行但无法确认是否生效时，绝不能按"未提交"回滚
            // profiles/enabled 并清除 marker——启动会加载混合快照。
            let rename_uncertain = matches!(
                &persist_err,
                Error::RenameDurability {
                    performed: true,
                    ..
                }
            );
            let reacquire = match &proxy_transition {
                ProxyTransition::Released(expected_baseline) => {
                    crate::util::paths::get_app_data_dir(app).and_then(|data_dir| {
                        crate::proxy::journal::acquire_system_proxy_if_unchanged(
                            &data_dir,
                            old.general.mixed_port,
                            Some(expected_baseline),
                        )
                    })
                }
                ProxyTransition::None | ProxyTransition::OwnershipUnavailable => Ok(()),
            };
            #[cfg(windows)]
            if security_prearmed {
                if let Err(cleanup_error) =
                    crate::security::reconcile_windows_kill_switch(app).await
                {
                    error!(
                        "Failed to restore previous WFP protection after config persistence failed: {}",
                        cleanup_error
                    );
                }
            }
            let error = match reacquire {
                Ok(()) => persist_err,
                Err(r_err) => Error::Other(format!(
                    "配置持久化失败（{}），且系统代理恢复也失败（{}）；journal 已保留或重建",
                    persist_err, r_err
                )),
            };
            return Err(ConfigCommitFailure::new(
                if rename_uncertain {
                    ConfigCommitDisposition::Uncertain
                } else {
                    ConfigCommitDisposition::NotCommitted
                },
                error,
            ));
        }

        let apply_result = async {
            reload_running_core(state).await?;
            // 新配置关闭保护时不得在此移除 WFP：解除保护必须推迟到全部提交
            // 步骤成功之后，否则后续失败回滚期间存在无保护窗口。
            #[cfg(windows)]
            if security_target.0 && security_target.1 {
                crate::security::reconcile_windows_kill_switch(app).await?;
            }
            Ok::<(), Error>(())
        }
        .await;
        if let Err(e) = apply_result {
            error!("Config change failed to apply ({}); rolling back", e);

            if let Some(restore_profiles) = restore_profiles_before_reload.as_mut() {
                if let Err(restore_error) = restore_profiles() {
                    return Err(ConfigCommitFailure::new(
                        ConfigCommitDisposition::Uncertain,
                        Error::Other(format!(
                            "配置应用失败（{e}），旧 profiles/enabled 恢复失败：{restore_error}"
                        )),
                    ));
                }
            }
            return match rollback_config_runtime_and_proxy(
                app,
                state,
                old,
                &proxy_transition,
                durable,
            )
            .await
            {
                Ok(()) => Err(ConfigCommitFailure::new(
                    ConfigCommitDisposition::RolledBack,
                    Error::Other(format!("配置已保存但应用失败，已回滚：{e}")),
                )),
                Err(rollback_error) => Err(ConfigCommitFailure::new(
                    ConfigCommitDisposition::Uncertain,
                    Error::Other(format!(
                        "配置应用失败（{e}），且配置回滚也失败：{rollback_error}"
                    )),
                )),
            };
        }

        // 5. Windows 副作用同步——注册表必须与新配置意图一致。
        //    失败则完整回滚四层状态，禁止出现「Config=new / runtime=new / Windows=old」。
        if let Err(e) = sync_windows_side_effects(app, state, &proxy_transition).await {
            error!(
                "Config change applied but Windows side-effect failed ({}); rolling back fully",
                e
            );

            // 若当前仍指向新端口但字段已被并发修改，必须保留新核心避免死代理。
            let attempted = {
                state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get_config()
            };
            let data_dir = match crate::util::paths::get_app_data_dir(app) {
                Ok(path) => path,
                Err(error) => {
                    return Err(ConfigCommitFailure::new(
                        ConfigCommitDisposition::Committed,
                        Error::Other(format!("系统代理同步失败（{e}），配置仍已提交：{error}")),
                    ));
                }
            };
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
                        return Err(ConfigCommitFailure::new(
                            ConfigCommitDisposition::Committed,
                            Error::Other(format!(
                                "系统代理同步失败（{}），且无法安全释放新端口 ownership（{}）；为避免死代理，保留当前 runtime/Mihomo 与 journal",
                                e, release_error
                            )),
                        ));
                    }
                }
            } else {
                proxy_transition.clone()
            };

            if let Some(restore_profiles) = restore_profiles_before_reload.as_mut() {
                if let Err(restore_error) = restore_profiles() {
                    return Err(ConfigCommitFailure::new(
                        ConfigCommitDisposition::Uncertain,
                        Error::Other(format!(
                            "系统代理同步失败（{e}），旧 profiles/enabled 恢复失败：{restore_error}"
                        )),
                    ));
                }
            }
            return match rollback_config_runtime_and_proxy(app, state, old, &unwind, durable).await
            {
                Ok(()) => Err(ConfigCommitFailure::new(
                    ConfigCommitDisposition::RolledBack,
                    Error::Other(format!("系统代理同步失败，已完整回滚：{e}")),
                )),
                Err(rollback_error) => Err(ConfigCommitFailure::new(
                    ConfigCommitDisposition::Uncertain,
                    Error::Other(format!(
                        "系统代理同步失败（{e}），且配置回滚也失败：{rollback_error}"
                    )),
                )),
            };
        }

        #[cfg(windows)]
        if !(security_target.0 && security_target.1) {
            if let Err(error) = crate::security::reconcile_windows_kill_switch(app).await {
                return Err(ConfigCommitFailure::new(
                    ConfigCommitDisposition::Committed,
                    Error::Other(format!(
                        "配置已提交，但 Windows kill switch 清理失败（{error}）；保护规则仍可能阻断流量"
                    )),
                ));
            }
        }

        crate::core::runtime::sync_doh_endpoints(app);
        Ok(())
    }
}

async fn rollback_config_and_runtime(
    app: &AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    old: Config,
    durable: bool,
) -> Result<()> {
    #[cfg(not(windows))]
    let _ = app;
    #[cfg(windows)]
    if old.general.kill_switch && old.tun.enable {
        // 回滚目标需要保护：先落 restrictive block 再恢复运行时，核心重载
        // 期间不得出现无保护窗口；TUN 放行由最后的 reconcile 补齐。
        crate::security::install_windows_kill_switch(app, None)?;
    }
    {
        let mut guard = state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if durable {
            guard.set_config_durable(old)?;
        } else {
            guard.set_config(old)?;
        }
    }
    if let Err(rb) = reload_running_core(state).await {
        tracing::warn!("Rollback runtime restore failed: {}", rb);
        return Err(rb);
    }
    #[cfg(windows)]
    crate::security::reconcile_windows_kill_switch(app).await?;
    Ok(())
}

#[derive(Debug, Clone)]
enum ProxyTransition {
    None,
    Released(SystemProxyConfig),
    OwnershipUnavailable,
}

#[derive(Clone, Copy)]
enum ConfigCommitDisposition {
    NotCommitted,
    RolledBack,
    Committed,
    Uncertain,
}

struct ConfigCommitFailure {
    disposition: ConfigCommitDisposition,
    error: Error,
}

impl ConfigCommitFailure {
    fn new(disposition: ConfigCommitDisposition, error: Error) -> Self {
        Self { disposition, error }
    }
}

impl From<Error> for ConfigCommitFailure {
    fn from(error: Error) -> Self {
        Self::new(ConfigCommitDisposition::NotCommitted, error)
    }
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

async fn rollback_config_runtime_and_proxy(
    app: &AppHandle,
    state: &tauri::State<'_, crate::AppState>,
    mut old: Config,
    transition: &ProxyTransition,
    durable: bool,
) -> Result<()> {
    if matches!(transition, ProxyTransition::OwnershipUnavailable) {
        old.general.system_proxy = false;
    }
    let old_port = old.general.mixed_port;
    let old_proxy_intent = old.general.system_proxy;

    let mut errors: Vec<String> = Vec::new();

    if let Err(e) = rollback_config_and_runtime(app, state, old, durable).await {
        errors.push(format!("配置/运行时回滚失败：{}", e));
    }

    if old_proxy_intent {
        if let ProxyTransition::Released(expected_baseline) = transition {
            match crate::core::runtime::ensure_core_serving(
                app,
                crate::core::runtime::CoordinationScope::NestedInCommit,
            )
            .await
            {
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
        crate::core::runtime::ensure_core_serving(
            app,
            crate::core::runtime::CoordinationScope::NestedInCommit,
        )
        .await?;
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
        info!("Windows system proxy synced OFF per config intent");
        Ok(())
    }
}

/// 错误必须向上传播：吞掉 reload 失败会留下「新配置已写盘但 Mihomo 仍用
async fn reload_running_core(state: &tauri::State<'_, crate::AppState>) -> Result<()> {
    let core_guard = state.core_manager.get();
    if let Some(core) = core_guard.as_ref() {
        core.reload_config().await?;
    }
    Ok(())
}
