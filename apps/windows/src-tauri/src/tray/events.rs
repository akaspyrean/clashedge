use crate::util::error::Result;
use tauri::menu::MenuEvent;
use tauri::{AppHandle, Emitter, Manager};
use tracing::{debug, error, info, warn};

pub async fn handle_tray_event(app_handle: &AppHandle, event: &MenuEvent) -> Result<()> {
    // NOTE: `MenuId` does not implement `Display`, use `as_ref()`.
    let item_id = event.id().as_ref().to_string();

    match item_id.as_str() {
        "control_panel" => {
            crate::show_main_window(app_handle);
        }

        "mode_global" | "mode_rule" | "mode_direct" => {
            info!("Tray: switching proxy mode to {}", item_id);
            let mode = item_id["mode_".len()..].to_string();
            let state = app_handle.state::<crate::AppState>();
            state.controller.apply_proxy_mode(app_handle, &mode).await?;
        }

        "system_proxy" => {
            info!("Tray: toggling system proxy");
            let state = app_handle.state::<crate::AppState>();
            let new_val = !state
                .config_manager
                .lock()
                .unwrap()
                .get_config()
                .general
                .system_proxy;
            state
                .controller
                .apply_system_proxy(app_handle, new_val)
                .await?;
        }

        "tun_mode" => {
            info!("Tray: toggling TUN mode");
            let state = app_handle.state::<crate::AppState>();
            let new_val = !state.config_manager.lock().unwrap().get_config().tun.enable;
            if new_val && !crate::util::elevation::is_elevated() {
                prompt_elevation_for_tun(app_handle)?;
            } else {
                state.controller.apply_tun(app_handle, new_val).await?;
            }
        }

        "autostart" => {
            info!("Tray: toggling autostart");
            let new_val = !crate::util::autostart::get_autostart()?;
            crate::util::autostart::set_autostart(new_val)?;
            crate::core::runtime::refresh_tray(app_handle).await?;
            let _ = app_handle.emit(
                "autostart-changed",
                serde_json::json!({ "enable": new_val }),
            );
        }

        name if name.starts_with("proxy-item-") => {
            let Some((group, proxy)) = crate::tray::lookup_tray_menu_item(name) else {
                debug!("Tray: unknown proxy item id: {}", name);
                return Ok(());
            };
            if proxy.is_empty() {
                debug!("Tray: proxy group {} has no selectable node", group);
                return Ok(());
            }
            info!("Tray: selecting proxy in group {}: {}", group, proxy);
            let state = app_handle.state::<crate::AppState>();
            let selected = {
                let core = state.core_manager.get();
                match core.as_ref() {
                    Some(c) => match c.select_proxy_group(group.clone(), proxy.clone()).await {
                        Ok(()) => Some((group, proxy)),
                        Err(e) => {
                            warn!("Failed to select proxy in group {}: {}", group, e);
                            None
                        }
                    },
                    None => None,
                }
            };
            if let Some((group, proxy)) = selected {
                let _ = crate::core::runtime::refresh_tray(app_handle).await;
                let _ = app_handle.emit(
                    "proxy-group-changed",
                    serde_json::json!({ "group": group, "proxy": proxy }),
                );
            }
        }

        "geodata_update" => {
            info!("Tray: initiating geo data update");
            let h = app_handle.clone();
            std::mem::drop(tauri::async_runtime::spawn(async move {
                if let Err(e) = crate::geodata::updater::update_geodata(&h).await {
                    error!("Geo data update failed: {}", e);
                }
            }));
        }

        "close_all" => {
            info!("Tray: closing all connections");
            let state = app_handle.state::<crate::AppState>();
            let core = state.core_manager.get();
            if let Some(c) = core.as_ref() {
                c.close_all_connections().await?;
            }
        }

        "restart" => {
            info!("Tray: restarting core");
            let state = app_handle.state::<crate::AppState>();
            state
                .controller
                .core_op(app_handle, crate::core::app_controller::CoreOp::Restart)
                .await?;
        }

        #[cfg(debug_assertions)]
        "dev_tools" => {
            info!("Tray: opening dev tools");
            if let Some(w) = app_handle.get_webview_window("main") {
                w.open_devtools();
            }
        }

        "force_quit" | "quit" => {
            info!("Tray: quitting application");
            app_handle.exit(0);
        }

        _ => {
            debug!("Tray: unhandled menu item: {}", item_id);
        }
    }

    Ok(())
}

#[cfg(windows)]
fn prompt_elevation_for_tun(app_handle: &AppHandle) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONQUESTION, MB_YESNO,
    };

    let text: Vec<u16> = std::ffi::OsStr::new("开启 TUN 模式需要系统管理员权限创建虚拟网卡并接管路由。\n\n是否立即以管理员身份重新启动 ClashEdge 并自动开启 TUN？")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = std::ffi::OsStr::new("ClashEdge - 需要管理员权限")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let res = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_ICONQUESTION | MB_YESNO,
        )
    };

    if res == IDYES {
        let data_dir = crate::util::paths::get_app_data_dir(app_handle).ok();
        crate::util::elevation::relaunch_elevated(true, data_dir.as_deref())?;
        app_handle.exit(0);
    }
    Ok(())
}

#[cfg(not(windows))]
fn prompt_elevation_for_tun(_app_handle: &AppHandle) -> Result<()> {
    Err(crate::util::error::Error::Other(
        "开启 TUN 需要管理员权限：请以 root 或具备 CAP_NET_ADMIN 的方式运行 ClashEdge".to_string(),
    ))
}
