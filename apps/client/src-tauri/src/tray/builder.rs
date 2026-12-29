use tauri::{menu::*, tray::TrayIconBuilder, AppHandle, Manager};

use crate::config::model::Config;
use crate::core::manager::CoreStatus;
use crate::i18n::loader::I18n;

#[derive(Debug, Clone)]
pub struct ProxyGroupInfo {
    pub name: String,
    pub is_selected: bool,
    pub subgroups: Vec<ProxySubgroupInfo>,
}

#[derive(Debug, Clone)]
pub struct ProxySubgroupInfo {
    pub name: String,
    pub is_selected: bool,
}

/// 「不透明 ID → (组名, 节点名)」映射。调用方必须在 `set_menu` 成功后再
pub fn build_tray_menu(
    app: &AppHandle,
    _core_status: &CoreStatus,
    proxies: &[ProxyGroupInfo],
    config: &Config,
    i18n: &I18n,
) -> crate::util::error::Result<(Menu<tauri::Wry>, crate::tray::TrayMenuMap)> {
    let mut items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = vec![
        Box::new(
            MenuItemBuilder::with_id("control_panel", i18n.t("tray.control_panel")).build(app)?,
        ),
        Box::new(PredefinedMenuItem::separator(app)?),
        Box::new(
            CheckMenuItemBuilder::with_id("system_proxy", i18n.t("tray.system_proxy"))
                .checked(config.general.system_proxy)
                .build(app)?,
        ),
        Box::new(
            CheckMenuItemBuilder::with_id("tun_mode", i18n.t("tray.tun_mode"))
                .checked(config.tun.enable)
                .build(app)?,
        ),
        Box::new(
            CheckMenuItemBuilder::with_id("autostart", i18n.t("tray.autostart"))
                .checked(crate::util::autostart::get_autostart().unwrap_or(false))
                .build(app)?,
        ),
        Box::new(PredefinedMenuItem::separator(app)?),
    ];

    // 注意：mihomo 仅支持 rule/global/direct；script 是 Clash Premium 遗留，
    // 菜单中不提供（否则会出现一个永远无法激活的假选项）。
    let mode_items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = vec![
        Box::new(
            CheckMenuItemBuilder::with_id("mode_global", i18n.t("tray.mode_global"))
                .checked(config.general.proxy_mode == "global")
                .build(app)?,
        ),
        Box::new(
            CheckMenuItemBuilder::with_id("mode_rule", i18n.t("tray.mode_rule"))
                .checked(config.general.proxy_mode == "rule")
                .build(app)?,
        ),
        Box::new(
            CheckMenuItemBuilder::with_id("mode_direct", i18n.t("tray.mode_direct"))
                .checked(config.general.proxy_mode == "direct")
                .build(app)?,
        ),
    ];
    let mode_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
        mode_items.iter().map(|b| b.as_ref()).collect();
    items.push(Box::new(
        SubmenuBuilder::with_id(app, "proxy_mode", i18n.t("tray.proxy_mode"))
            .items(&mode_refs)
            .build()?,
    ));

    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    let (group_items, id_map) = build_proxy_group_items(app, proxies)?;
    let group_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
        group_items.iter().map(|b| b.as_ref()).collect();
    items.push(Box::new(
        SubmenuBuilder::with_id(app, "proxy_groups", i18n.t("tray.proxy_groups"))
            .items(&group_refs)
            .build()?,
    ));

    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    let conn_items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = vec![Box::new(
        MenuItemBuilder::with_id("close_all", i18n.t("tray.close_all")).build(app)?,
    )];
    let conn_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
        conn_items.iter().map(|b| b.as_ref()).collect();
    items.push(Box::new(
        SubmenuBuilder::with_id(app, "connections", i18n.t("tray.connections"))
            .items(&conn_refs)
            .build()?,
    ));

    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    // move_to_monitor 无真实实现（违反「已展示=必须可用」），菜单中移除；
    // dev_tools 是 cfg 条件条目，无法收进 vec![] 字面量：先建非空 Vec，
    #[allow(unused_mut)]
    let mut more_items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = vec![
        Box::new(MenuItemBuilder::with_id("restart", i18n.t("tray.restart")).build(app)?),
        Box::new(MenuItemBuilder::with_id("force_quit", i18n.t("tray.force_quit")).build(app)?),
    ];
    #[cfg(debug_assertions)]
    more_items.insert(
        0,
        Box::new(MenuItemBuilder::with_id("dev_tools", i18n.t("tray.dev_tools")).build(app)?),
    );
    let more_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
        more_items.iter().map(|b| b.as_ref()).collect();
    items.push(Box::new(
        SubmenuBuilder::with_id(app, "more", i18n.t("tray.more"))
            .items(&more_refs)
            .build()?,
    ));

    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    items.push(Box::new(
        MenuItemBuilder::with_id("geodata_update", i18n.t("tray.geodata_update")).build(app)?,
    ));

    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    items.push(Box::new(
        MenuItemBuilder::with_id("quit", i18n.t("tray.quit")).build(app)?,
    ));

    let item_refs: Vec<&dyn IsMenuItem<tauri::Wry>> = items.iter().map(|b| b.as_ref()).collect();
    let menu = MenuBuilder::new(app).items(&item_refs).build()?;
    Ok((menu, id_map))
}

type GroupItemsAndMap = (
    Vec<Box<dyn IsMenuItem<tauri::Wry>>>,
    crate::tray::TrayMenuMap,
);

const TRAY_NAME_MAX_CHARS: usize = 40;

fn elide_middle(name: &str, max_chars: usize) -> String {
    let total = name.chars().count();
    if total <= max_chars {
        return name.to_string();
    }
    let keep = max_chars - 1;
    let head = keep - keep / 2;
    let tail = keep / 2;
    let mut out: String = name.chars().take(head).collect();
    out.push('…');
    out.extend(name.chars().skip(total - tail));
    out
}

fn build_proxy_group_items(
    app: &AppHandle,
    proxies: &[ProxyGroupInfo],
) -> crate::util::error::Result<GroupItemsAndMap> {
    let mut items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = Vec::new();
    let mut id_map: crate::tray::TrayMenuMap = std::collections::HashMap::new();
    let mut next_id: usize = 0;

    macro_rules! alloc_id {
        ($entry:expr) => {{
            let id = format!("proxy-item-{:04}", next_id);
            next_id += 1;
            id_map.insert(id.clone(), $entry);
            id
        }};
    }

    for group in proxies {
        let group_name = &group.name;

        if group.subgroups.is_empty() {
            let id = alloc_id!((group_name.clone(), String::new()));
            let item =
                CheckMenuItemBuilder::with_id(id, elide_middle(group_name, TRAY_NAME_MAX_CHARS))
                    .checked(group.is_selected)
                    .build(app)?;
            items.push(Box::new(item));
        } else {
            let mut subgroup_items: Vec<Box<dyn IsMenuItem<tauri::Wry>>> = Vec::new();
            for subgroup in &group.subgroups {
                let id = alloc_id!((group_name.clone(), subgroup.name.clone()));
                let sub_item = CheckMenuItemBuilder::with_id(
                    id,
                    elide_middle(&subgroup.name, TRAY_NAME_MAX_CHARS),
                )
                .checked(subgroup.is_selected)
                .build(app)?;
                subgroup_items.push(Box::new(sub_item));
            }

            let subgroup_refs: Vec<&dyn IsMenuItem<tauri::Wry>> =
                subgroup_items.iter().map(|b| b.as_ref()).collect();
            let submenu_id = format!("proxy-group-sub-{:04}", next_id);
            next_id += 1;
            let submenu = SubmenuBuilder::with_id(
                app,
                submenu_id,
                elide_middle(group_name, TRAY_NAME_MAX_CHARS),
            )
            .items(&subgroup_refs)
            .build()?;
            items.push(Box::new(submenu));
        }
    }

    Ok((items, id_map))
}

fn tray_status_color(
    config: &Config,
    core_status: &CoreStatus,
    light_taskbar: bool,
) -> (u8, u8, u8, u8) {
    use crate::design_tokens as token;
    let (idle, rule, global, direct) = if light_taskbar {
        (
            token::TRAY_INDICATOR_IDLE_LIGHT,
            token::TRAY_INDICATOR_RULE_LIGHT,
            token::TRAY_INDICATOR_GLOBAL_LIGHT,
            token::TRAY_INDICATOR_DIRECT_LIGHT,
        )
    } else {
        (
            token::TRAY_INDICATOR_IDLE_DARK,
            token::TRAY_INDICATOR_RULE_DARK,
            token::TRAY_INDICATOR_GLOBAL_DARK,
            token::TRAY_INDICATOR_DIRECT_DARK,
        )
    };
    if !matches!(core_status, CoreStatus::Running) {
        return idle;
    }
    match config.general.proxy_mode.as_str() {
        "global" => global,
        "direct" => direct,
        _ => rule,
    }
}

fn status_line_mask(img: &image::RgbaImage) -> Vec<bool> {
    let (width, height) = img.dimensions();
    let mut mask = vec![false; (width * height) as usize];
    let mut visited = vec![false; mask.len()];
    let mut selected = Vec::new();
    let mut selected_bottom = 0;
    // The middle ribbon reaches furthest down; the short right sweep stays decorative.
    for y in 0..height {
        for x in 0..width {
            let start = (y * width + x) as usize;
            if visited[start] {
                continue;
            }
            let [r, g, b, a] = img.get_pixel(x, y).0;
            if a == 0 || r < 128 || g < 128 || b < 160 {
                continue;
            }

            let mut component = Vec::new();
            let mut pending = vec![start];
            let mut bottom = y;
            visited[start] = true;
            while let Some(index) = pending.pop() {
                component.push(index);
                let current_x = index as u32 % width;
                let current_y = index as u32 / width;
                bottom = bottom.max(current_y);
                for (next_x, next_y) in [
                    (current_x.saturating_sub(1), current_y),
                    (current_x + 1, current_y),
                    (current_x, current_y.saturating_sub(1)),
                    (current_x, current_y + 1),
                ] {
                    if next_x >= width || next_y >= height {
                        continue;
                    }
                    let next = (next_y * width + next_x) as usize;
                    if visited[next] {
                        continue;
                    }
                    let [r, g, b, a] = img.get_pixel(next_x, next_y).0;
                    if a > 0 && r >= 128 && g >= 128 && b >= 160 {
                        visited[next] = true;
                        pending.push(next);
                    }
                }
            }
            if bottom > selected_bottom
                || (bottom == selected_bottom && component.len() > selected.len())
            {
                selected = component;
                selected_bottom = bottom;
            }
        }
    }
    for index in selected {
        mask[index] = true;
    }
    mask
}

pub fn build_tray_icon(
    config: &Config,
    core_status: &CoreStatus,
) -> crate::util::error::Result<tauri::image::Image<'static>> {
    let bytes = include_bytes!("../../icons/32x32.png");
    let img = image::load_from_memory(bytes)
        .map_err(|e| crate::util::error::Error::Other(format!("tray icon decode failed: {}", e)))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    let status_mask = status_line_mask(&img);
    let (status_r, status_g, status_b, _) = tray_status_color(
        config,
        core_status,
        crate::util::autostart::is_light_taskbar(),
    );

    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            let index = (y * w + x) as usize;
            if a == 0 {
                rgba.extend_from_slice(&[r, g, b, a]);
            } else if status_mask[index] {
                rgba.extend_from_slice(&[status_r, status_g, status_b, a]);
            } else {
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
    }
    Ok(tauri::image::Image::new_owned(rgba, w, h))
}

const TRAY_APP_NAME: &str = "ClashEdge";
const TRAY_PROFILE_TOOLTIP_MAX_CHARS: usize = 72;

fn tray_tooltip(config: &Config) -> String {
    let profile = config.general.profile.trim();
    if profile.is_empty() || profile.eq_ignore_ascii_case("DIRECT") {
        return TRAY_APP_NAME.to_string();
    }
    format!(
        "{} · {}",
        TRAY_APP_NAME,
        elide_middle(profile, TRAY_PROFILE_TOOLTIP_MAX_CHARS)
    )
}

pub fn build_tray(app: &AppHandle) -> crate::util::error::Result<()> {
    let config = {
        let state = app.state::<crate::AppState>();
        let cfg_mgr = state.config_manager.lock().unwrap();
        cfg_mgr.get_config()
    };
    let locale = if config.locale.trim().is_empty() {
        crate::i18n::loader::default_locale()
    } else {
        config.locale.as_str()
    };
    let i18n = I18n::new(locale);
    let (menu, id_map) = build_tray_menu(app, &CoreStatus::default(), &[], &config, &i18n)?;

    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .tooltip(tray_tooltip(&config))
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = crate::tray::events::handle_tray_event(&app, &event).await {
                    tracing::error!("Tray event error: {}", e);
                }
            });
        });

    builder = builder.icon(build_tray_icon(&config, &CoreStatus::default())?);

    let tray = builder
        .build(app)
        .map_err(crate::util::error::Error::from)?;

    let state = app.state::<crate::AppState>();
    *state.tray.lock().unwrap() = Some(tray);

    crate::tray::replace_tray_menu_map(id_map);

    Ok(())
}

pub fn update_tray_menu(
    app: &AppHandle,
    tray: &tauri::tray::TrayIcon,
    core_status: &CoreStatus,
    proxies: &[ProxyGroupInfo],
    config: &Config,
    i18n: &I18n,
) -> crate::util::error::Result<()> {
    let (menu, id_map) = build_tray_menu(app, core_status, proxies, config, i18n)?;
    tray.set_menu(Some(menu))
        .map_err(crate::util::error::Error::from)?;
    crate::tray::replace_tray_menu_map(id_map);
    tray.set_icon(Some(build_tray_icon(config, core_status)?))
        .map_err(crate::util::error::Error::from)?;
    let tooltip = tray_tooltip(config);
    tray.set_tooltip(Some(&tooltip))
        .map_err(crate::util::error::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_palette_tracks_proxy_state_and_mode() {
        let mut config = crate::config::model::Config::default();
        config.general.system_proxy = false;
        config.tun.enable = false;
        let idle = tray_status_color(&config, &CoreStatus::Stopped, true);
        config.general.proxy_mode = "rule".to_string();
        let rule = tray_status_color(&config, &CoreStatus::Running, true);
        config.general.proxy_mode = "global".to_string();
        let global = tray_status_color(&config, &CoreStatus::Running, true);
        config.general.proxy_mode = "direct".to_string();
        let direct = tray_status_color(&config, &CoreStatus::Running, true);
        for (a, b) in [
            (idle, rule),
            (rule, global),
            (global, direct),
            (direct, idle),
        ] {
            assert_ne!(a, b, "each state needs its own colour");
        }
        config.general.proxy_mode = "rule".to_string();
        assert_eq!(tray_status_color(&config, &CoreStatus::Running, true), rule);
        config.general.proxy_mode = "direct".to_string();
        assert_eq!(
            tray_status_color(&config, &CoreStatus::Running, true),
            direct
        );
        assert_eq!(tray_status_color(&config, &CoreStatus::Stopped, true), idle);
        assert_eq!(
            tray_status_color(&config, &CoreStatus::Error("missing core".into()), true),
            idle
        );
        assert_eq!(
            tray_status_color(
                &config,
                &CoreStatus::Recovering {
                    reason: "restart".into(),
                    attempt: 1,
                },
                true,
            ),
            idle
        );
    }

    #[test]
    fn tray_status_recolours_the_middle_ribbon_only() {
        let source = image::load_from_memory(include_bytes!("../../icons/32x32.png"))
            .expect("source icon")
            .to_rgba8();
        let status_mask = status_line_mask(&source);
        let (width, _) = source.dimensions();
        assert!(status_mask[(24 * width + 10) as usize]);
        assert!(!status_mask[(18 * width + 27) as usize]);
        assert!(!status_mask[(9 * width + 15) as usize]);

        let mut rule_config = crate::config::model::Config::default();
        rule_config.general.system_proxy = true;
        rule_config.general.proxy_mode = "rule".to_string();
        let mut global_config = rule_config.clone();
        global_config.general.proxy_mode = "global".to_string();
        let rule = build_tray_icon(&rule_config, &CoreStatus::Running).expect("rule icon");
        let global = build_tray_icon(&global_config, &CoreStatus::Running).expect("global icon");
        let changed: Vec<usize> = rule
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(global.rgba().as_chunks::<4>().0)
            .enumerate()
            .filter_map(|(index, (a, b))| (a != b).then_some(index))
            .collect();
        assert!(!changed.is_empty());
        assert!(changed.iter().all(|index| status_mask[*index]));
    }

    #[test]
    fn short_name_unchanged() {
        assert_eq!(elide_middle("香港 01", 40), "香港 01");
        assert_eq!(elide_middle("", 40), "");
        assert_eq!(elide_middle("x", 1), "x");
    }

    #[test]
    fn long_name_elided_to_max_chars() {
        let name = "a".repeat(100);
        let out = elide_middle(&name, 40);
        assert_eq!(out.chars().count(), 40);
        assert!(out.contains('\u{2026}'));
        assert_eq!(&out[..20], &"a".repeat(20));
        assert!(out.ends_with(&"a".repeat(19)));
    }

    #[test]
    fn multibyte_counts_chars_not_bytes() {
        let name = "\u{4e2d}".repeat(60);
        let out = elide_middle(&name, 40);
        assert_eq!(out.chars().count(), 40);
        assert!(out.starts_with('\u{4e2d}'));
        assert!(out.ends_with('\u{4e2d}'));
    }
}
