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

fn tray_status_color(config: &Config, core_status: &CoreStatus) -> (u8, u8, u8, u8) {
    use crate::design_tokens as token;
    match core_status {
        CoreStatus::Error(_) => token::TRAY_DROP_ERROR_LIGHT,
        CoreStatus::Stopped | CoreStatus::Stopping => token::TRAY_DROP_STOPPED_LIGHT,
        CoreStatus::Degraded { .. } => token::TRAY_DROP_GLOBAL_LIGHT,
        CoreStatus::Running | CoreStatus::Starting | CoreStatus::Recovering { .. } => {
            match config.general.proxy_mode.as_str() {
                "global" => token::TRAY_DROP_GLOBAL_LIGHT,
                "direct" => token::TRAY_DROP_DIRECT_LIGHT,
                _ => token::TRAY_DROP_RULE_LIGHT,
            }
        }
    }
}

fn status_drop_mask(img: &image::RgbaImage) -> Vec<bool> {
    let (width, height) = img.dimensions();
    let mut visited = vec![false; (width * height) as usize];
    let mut top_component = Vec::new();
    let mut top_y = height;
    for y in 0..height {
        for x in 0..width {
            let start = (y * width + x) as usize;
            if visited[start] || !is_drop_coverage(img.get_pixel(x, y).0) {
                continue;
            }
            let mut component = Vec::new();
            let mut pending = vec![start];
            let mut component_top = y;
            visited[start] = true;
            while let Some(index) = pending.pop() {
                component.push(index);
                let current_x = index as u32 % width;
                let current_y = index as u32 / width;
                component_top = component_top.min(current_y);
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
                    if !visited[next] && is_drop_coverage(img.get_pixel(next_x, next_y).0) {
                        visited[next] = true;
                        pending.push(next);
                    }
                }
            }
            if component.len() > 20 && component_top < top_y {
                top_component = component;
                top_y = component_top;
            }
        }
    }
    let mut mask = vec![false; (width * height) as usize];
    for index in top_component {
        mask[index] = true;
    }
    mask
}

fn is_drop_coverage([r, g, b, a]: [u8; 4]) -> bool {
    a >= 0x80 && r > 38 && g > 103 && b > 242
}

fn tint_drop_pixel(pixel: [u8; 4], color: (u8, u8, u8)) -> [u8; 4] {
    let coverage = (pixel[0].saturating_sub(0x24) as f32 / (0xFF - 0x24) as f32).clamp(0.0, 1.0);
    let blend = |foreground: u8, background: u8| {
        (foreground as f32 * coverage + background as f32 * (1.0 - coverage)).round() as u8
    };
    [
        blend(color.0, 0x24),
        blend(color.1, 0x65),
        blend(color.2, 0xF0),
        pixel[3],
    ]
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
    let status_mask = status_drop_mask(&img);
    let (status_r, status_g, status_b, _) = tray_status_color(config, core_status);

    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            let index = (y * w + x) as usize;
            if a == 0 {
                rgba.extend_from_slice(&[r, g, b, a]);
            } else if status_mask[index] {
                rgba.extend_from_slice(&tint_drop_pixel(
                    [r, g, b, a],
                    (status_r, status_g, status_b),
                ));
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
        let idle = tray_status_color(&config, &CoreStatus::Stopped);
        config.general.proxy_mode = "rule".to_string();
        let rule = tray_status_color(&config, &CoreStatus::Running);
        config.general.proxy_mode = "global".to_string();
        let global = tray_status_color(&config, &CoreStatus::Running);
        config.general.proxy_mode = "direct".to_string();
        let direct = tray_status_color(&config, &CoreStatus::Running);
        for (a, b) in [
            (idle, rule),
            (rule, global),
            (global, direct),
            (direct, idle),
        ] {
            assert_ne!(a, b, "each state needs its own colour");
        }
        config.general.proxy_mode = "rule".to_string();
        assert_eq!(tray_status_color(&config, &CoreStatus::Running), rule);
        config.general.proxy_mode = "direct".to_string();
        assert_eq!(tray_status_color(&config, &CoreStatus::Running), direct);
        assert_eq!(tray_status_color(&config, &CoreStatus::Stopped), idle);
        assert_eq!(
            tray_status_color(&config, &CoreStatus::Error("missing core".into())),
            crate::design_tokens::TRAY_DROP_ERROR_LIGHT
        );
        assert_eq!(
            tray_status_color(
                &config,
                &CoreStatus::Degraded {
                    reason: "link".into()
                }
            ),
            crate::design_tokens::TRAY_DROP_GLOBAL_LIGHT
        );
        assert_eq!(
            tray_status_color(
                &config,
                &CoreStatus::Recovering {
                    reason: "restart".into(),
                    attempt: 1,
                },
            ),
            direct
        );
        assert_eq!(tray_status_color(&config, &CoreStatus::Starting), direct);
    }

    #[test]
    fn tray_status_recolours_the_separate_top_drop_only() {
        let source = image::load_from_memory(include_bytes!("../../icons/32x32.png"))
            .expect("source icon")
            .to_rgba8();
        let status_mask = status_drop_mask(&source);
        let (width, _) = source.dimensions();
        assert!(status_mask[(7 * width + 16) as usize]);
        assert!(!status_mask[(20 * width + 16) as usize]);
        assert!(!status_mask[(7 * width + 4) as usize]);
        assert!(!status_mask[1]);
        assert!(!status_mask[3]);
        assert!(status_mask.iter().filter(|selected| **selected).count() > 20);

        let mut rule_config = crate::config::model::Config::default();
        rule_config.general.system_proxy = true;
        rule_config.general.proxy_mode = "rule".to_string();
        let mut global_config = rule_config.clone();
        global_config.general.proxy_mode = "global".to_string();
        let rule = build_tray_icon(&rule_config, &CoreStatus::Running).expect("rule icon");
        let global = build_tray_icon(&global_config, &CoreStatus::Running).expect("global icon");
        let changed: Vec<usize> = rule
            .rgba()
            .chunks_exact(4)
            .zip(global.rgba().chunks_exact(4))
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
