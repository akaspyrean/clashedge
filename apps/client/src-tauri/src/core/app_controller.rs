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
        let _tx = self.tx.lock().await;
        crate::core::runtime::apply_system_proxy_locked(app, false).await?;

        {
            let state = app.state::<crate::AppState>();
            let core_guard = state.core_manager.get();
            if let Some(core) = core_guard.as_ref() {
                core.stop().await?;
            }
        }

        crate::core::runtime::refresh_tray(app).await?;
        Ok(())
    }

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
        crate::core::runtime::refresh_tray(app).await
    }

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
        crate::core::runtime::mark_system_proxy_failed(app, reason).await;
    }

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
    ) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::commit_subscription_update_locked(
            app, name, file_path, temp_path, final_text,
        )
        .await
    }

    pub async fn update_profile_metadata(&self, file_path: &Path, content: &str) -> Result<()> {
        let _tx = self.tx.lock().await;
        crate::commands::profiles::update_profile_metadata_locked(file_path, content)
    }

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

        if let Err(e) = reload_running_core(state).await {
            error!("Config change failed to apply ({}); rolling back", e);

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

        crate::core::runtime::sync_doh_endpoints(app);
        Ok(())
    }
}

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
    None,
    Released(SystemProxyConfig),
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
