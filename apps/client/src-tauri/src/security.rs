use clashedge_core::security::{
    build_security_status, KillSwitchBackendStatus, SecurityRuntimeFacts, SecurityStatus,
};
use tauri::{AppHandle, Manager};

use crate::config::model::Config;
#[cfg(windows)]
use crate::util::error::{Error, Result};

#[cfg(windows)]
mod windows_wfp;

/// 反映实际生效的保护状态：Windows 看持久 WFP 规则是否安装；移动端
/// 要求 TUN 确实存在且 VPN 服务的 kill switch 处于 armed 状态；其余
/// 桌面平台无 kill switch 能力。
pub fn kill_switch_backend_status(app: &AppHandle, tun_active: bool) -> KillSwitchBackendStatus {
    #[cfg(windows)]
    {
        let _ = (app, tun_active);
        match windows_wfp::is_installed() {
            Ok(true) => KillSwitchBackendStatus {
                enforced: true,
                mechanism: "windows-wfp-persistent".to_string(),
                reason: None,
            },
            Ok(false) => KillSwitchBackendStatus::not_installed(
                "Persistent Windows protection is not installed; administrator permission may be required",
            ),
            Err(error) => KillSwitchBackendStatus::not_installed(format!(
                "Persistent Windows protection status could not be verified: {error}"
            )),
        }
    }
    #[cfg(not(windows))]
    {
        if !tun_active {
            return KillSwitchBackendStatus::not_installed(
                "VPN tunnel is not running; kill switch cannot protect traffic without it",
            );
        }
        #[cfg(mobile)]
        {
            if tauri_plugin_vpn::status(app)
                .map(|status| status.kill_switch)
                .unwrap_or(false)
            {
                return KillSwitchBackendStatus {
                    enforced: true,
                    mechanism: "mobile-vpnservice".to_string(),
                    reason: None,
                };
            }
            KillSwitchBackendStatus::not_installed(
                "VPN tunnel is running but kill switch is not armed; traffic may fall back to DIRECT",
            )
        }
        #[cfg(not(mobile))]
        {
            let _ = app;
            KillSwitchBackendStatus::not_installed(
                "Kill switch enforcement is not available on this platform",
            )
        }
    }
}

#[cfg(windows)]
pub fn install_windows_kill_switch(app: &AppHandle, tun_luid: Option<u64>) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let path = state
        .core_manager
        .get()
        .map(|core| core.mihomo_binary_path())
        .map(Ok)
        .unwrap_or_else(|| crate::util::paths::get_mihomo_path(app))?;
    windows_wfp::install(&path, tun_luid)
}

#[cfg(windows)]
pub fn remove_windows_kill_switch_if_installed() -> Result<()> {
    if windows_wfp::has_owned_filters()? {
        windows_wfp::remove()
    } else {
        Ok(())
    }
}

#[cfg(windows)]
pub async fn reconcile_windows_kill_switch(app: &AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();
    if !config.general.kill_switch || !config.tun.enable {
        return remove_windows_kill_switch_if_installed();
    }
    let tun_state = match state.core_manager.get() {
        Some(core) if core.is_running() => Some(core.get_tun_enable().await),
        _ => None,
    };
    let (core_running, tun_active) = match tun_state {
        Some(Ok(active)) => (true, active),
        Some(Err(error)) => {
            install_windows_kill_switch(app, None)?;
            return Err(error);
        }
        None => (false, false),
    };
    if core_running && !tun_active {
        // 核心运行中但 TUN 未激活：配置要求保护时按失败处理，保持 restrictive
        // block，不得让调用方误判为已放行 TUN。
        install_windows_kill_switch(app, None)?;
        return Err(Error::Other(
            "Mihomo TUN is not active while the core is running; restrictive Windows \
             protection remains active"
                .to_string(),
        ));
    }
    let tun_luid = if tun_active {
        match crate::util::route_watch::active_tun_interface_luid(
            config.tun.effective_windows_interface_name(),
        ) {
            Some(luid) => Some(luid),
            None => {
                install_windows_kill_switch(app, None)?;
                return Err(Error::Other(
                    "Mihomo TUN interface could not be identified by its configured name; \
                     restrictive Windows protection remains active"
                        .to_string(),
                ));
            }
        }
    } else {
        None
    };
    install_windows_kill_switch(app, tun_luid)
}

/// 只收紧不解除：配置要求保护时直接安装无 TUN 放行的 restrictive block，
/// 绝不按当前（可能已失效的）TUN 接口 reconcile；供配置事务内的嵌套
/// 生命周期协调使用，解除保护只允许最终提交步骤执行，避免回滚期间
/// 出现无保护窗口。
#[cfg(windows)]
pub async fn tighten_windows_kill_switch(app: &AppHandle) -> Result<()> {
    let state = app.state::<crate::AppState>();
    let config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();
    if config.general.kill_switch && config.tun.enable {
        install_windows_kill_switch(app, None)
    } else {
        Ok(())
    }
}

pub async fn tun_active(app: &AppHandle) -> bool {
    #[cfg(mobile)]
    {
        tauri_plugin_vpn::status(app)
            .map(|status| status.tunnel_active)
            .unwrap_or(false)
    }
    #[cfg(not(mobile))]
    {
        let state = app.state::<crate::AppState>();
        let Some(core) = state.core_manager.get() else {
            return false;
        };
        if !core.is_running() {
            return false;
        }
        core.get_tun_enable().await.unwrap_or(false)
    }
}

pub fn status_for(app: &AppHandle, config: &Config, tun_active: bool) -> SecurityStatus {
    let ipv6_captured = {
        #[cfg(windows)]
        {
            // WFP's persistent rules include the v6 outbound block; without
            // them nothing stops v6 traffic bypassing the v4-only TUN.
            windows_wfp::is_installed().unwrap_or(false)
        }
        #[cfg(mobile)]
        {
            // The VpnService tunnel always routes ::/0, so v6 cannot bypass.
            tun_active
        }
        #[cfg(all(not(mobile), not(windows)))]
        {
            let _ = tun_active;
            false
        }
    };
    build_security_status(
        config,
        SecurityRuntimeFacts {
            kill_switch: kill_switch_backend_status(app, tun_active),
            tun_active,
            ipv6_captured,
        },
    )
}
