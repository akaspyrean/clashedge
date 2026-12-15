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

/// Build the complete system tray menu
///
/// The tray menu includes:
/// - Fixed items: control panel, system proxy, TUN mode, autostart
/// - Proxy mode selection (global/rule/direct/script)
/// - Dynamic proxy groups submenu
/// - Connections submenu
/// - More items (dev tools, restart, force quit, quit)
/// - Geo data update item
///
/// # Arguments
///
/// * `app` - Tauri app handle
/// * `_core_status` - Current core (mihomo) status (reserved for future tray status/speed display)
/// * `proxies` - List of proxy group info
/// * `config` - Application configuration
/// * `i18n` - Internationalization strings
///
/// # Returns
///
/// `Result<(Menu, TrayMenuMap)>` - 构建好的托盘菜单，以及本次构建生成的
/// 「不透明 ID → (组名, 节点名)」映射。调用方必须在 `set_menu` 成功后再
/// 用该映射调用 `replace_tray_menu_map`——先换映射后换菜单会让窗口期内
/// 的点击查到新映射、选错节点（A2 竞态）。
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

    // Proxy mode submenu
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

    // More submenu
    // dev_tools（打开 devtools）仅 debug 构建展示；release 不暴露调试面。
    // move_to_monitor 无真实实现（违反「已展示=必须可用」），菜单中移除；
    // Portable Updater 由设置页和 Launcher 链路承载，托盘不重复增加入口。
    // dev_tools 是 cfg 条件条目，无法收进 vec![] 字面量：先建非空 Vec，
    // debug 构建再把 dev_tools 插到队首，保持菜单顺序稳定。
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

/// 托盘图标：系统代理开 → 绿（活跃态）；系统代理关 → 蓝（闲置态）。
/// 运行时解码内置 32x32 PNG，按 RGBA 重绘成 `tauri::image::Image`，
/// 不额外引入图标资源文件。托盘尺寸小，32x32 源图由 Windows 自行缩放。
///
/// WCAG 1.4.3/1.4.11 对比度：单一纯色不可能同时对纯黑和纯白任务栏都 ≥4.5:1
/// （对白 ≥4.5 需 L≤0.175，对黑 ≥4.5 需 L≥0.175，二者互斥），所以按系统主题
/// 取两套配色——浅色任务栏用深色猫身+白眼，深色任务栏用浅色猫身+深眼：
/// - 浅色任务栏（AppsUseLightTheme=1）：
///   开=深绿 #0A5A2A (8.37:1)  关=深蓝 #174FA0 (7.89:1)  眼睛=白 #FFFFFF
/// - 深色任务栏（AppsUseLightTheme=0）：
///   开=浅绿 #96DFB0 (13.48:1) 关=浅蓝 #A8C8F5 (12.25:1) 眼睛=深 #242428
///
/// 眼睛-猫身对比度（小尺寸细节，按 AAA 文本级 ≥7:1 复核）：
/// 浅色开 8.37:1 / 浅色关 7.89:1 / 深色开 9.93:1 / 深色关 9.02:1 —— 均 ≥7:1。
///
/// 猫身-任务栏背景对比度（整图）：浅色开 8.37 / 浅色关 7.89 / 深色开 12.18 /
/// 深色关 11.07 —— 均 ≥7:1。眼睛永远被猫身包围（眼睛区域只在猫身内部，
/// 不触透明背景），故「眼睛-任务栏」不作为衡量项。
///
/// 源图（32x32.png）是参考包原图标：深蓝猫身 + 纯黑轮廓/耳朵 + 两个白色
/// 眼睛点。眼睛点已在源图上扩大为约 4x4（用户要求「把白点扩大一点点」），
/// 运行时不再做膨胀，直接按 sum≥380 识别白点着色，保持参考包原貌。
///
/// 阈值约束：
/// - `sum>=380`：白眼睛是亮白像素（sum≈765），而深蓝猫身 sum≈159、纯黑的
///   耳朵/轮廓像素 sum 更低——低于该阈值会把猫身或耳朵误判为眼睛；
/// - 不做膨胀：源图眼睛点已扩大为约 4x4，再膨胀会把白点扩成大斑块，
///   失去参考包原貌。
/// - 当前：阈值 `sum>=380` 精准匹配白点眼睛，猫身与眼睛各自正确着色，无膨胀。
pub fn build_tray_icon(
    config: &Config,
) -> crate::util::error::Result<tauri::image::Image<'static>> {
    let bytes = include_bytes!("../../icons/cat-32x32.png");
    let img = image::load_from_memory(bytes)
        .map_err(|e| crate::util::error::Error::Other(format!("tray icon decode failed: {}", e)))?
        .to_rgba8();
    let (w, h) = img.dimensions();

    let light_taskbar = crate::util::autostart::is_light_taskbar();
    let (body_r, body_g, body_b, _) = match (config.general.system_proxy, light_taskbar) {
        (true, true) => crate::design_tokens::TRAY_ON_LIGHT,
        (false, true) => crate::design_tokens::TRAY_OFF_LIGHT,
        (true, false) => crate::design_tokens::TRAY_ON_DARK,
        (false, false) => crate::design_tokens::TRAY_OFF_DARK,
    };
    let (eye_r, eye_g, eye_b, _) = if light_taskbar {
        crate::design_tokens::TRAY_EYE_LIGHT
    } else {
        crate::design_tokens::TRAY_EYE_DARK
    };

    // 识别眼睛像素（亮白，sum>=380）并着色。源图白点已扩为 4x4，不做膨胀。
    // 猫身是深蓝（sum≈159），轮廓/耳朵是纯黑（sum≈0），阈值 380 精准匹配白点。
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            if a == 0 {
                rgba.extend_from_slice(&[r, g, b, a]);
                continue;
            }
            let sum = (r as u32) + (g as u32) + (b as u32);
            if sum >= 380 {
                rgba.extend_from_slice(&[eye_r, eye_g, eye_b, a]);
            } else {
                rgba.extend_from_slice(&[body_r, body_g, body_b, a]);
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

    builder = builder.icon(build_tray_icon(&config)?);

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
    tray.set_icon(Some(build_tray_icon(config)?))
        .map_err(crate::util::error::Error::from)?;
    let tooltip = tray_tooltip(config);
    tray.set_tooltip(Some(&tooltip))
        .map_err(crate::util::error::Error::from)
}

#[cfg(test)]
mod tests {
    use super::elide_middle;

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
