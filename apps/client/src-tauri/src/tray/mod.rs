pub mod builder;
pub mod events;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub type TrayMenuMap = HashMap<String, (String, String)>;

static TRAY_MENU_MAP: OnceLock<Mutex<TrayMenuMap>> = OnceLock::new();

fn tray_menu_map() -> &'static Mutex<TrayMenuMap> {
    TRAY_MENU_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn replace_tray_menu_map(map: TrayMenuMap) {
    *tray_menu_map().lock().unwrap() = map;
}

pub fn lookup_tray_menu_item(id: &str) -> Option<(String, String)> {
    tray_menu_map().lock().unwrap().get(id).cloned()
}
