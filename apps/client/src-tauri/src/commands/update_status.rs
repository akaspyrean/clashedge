use crate::util::error::Result;
use crate::util::update_status;
use tauri::{command, Manager, State};

const AUTO_RECOVERY_COOLDOWN_SECS: u64 = 10 * 60;

const KEY_LAST_RECOVERY_TRIGGER: &str = "__last_timeout_trigger";

#[command]
pub fn get_auto_update_status(
    app: tauri::AppHandle,
    state: State<'_, crate::AppState>,
) -> Result<serde_json::Value> {
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let all = update_status::read_all(&data_dir);

    let geo = update_status::read_one(&data_dir, update_status::KEY_GEO).unwrap_or_default();
    let mut subscriptions = serde_json::Map::new();
    for (key, rec) in &all {
        if let Some(name) = key.strip_prefix(update_status::KEY_SUBSCRIPTION_PREFIX) {
            subscriptions.insert(
                name.to_string(),
                serde_json::to_value(rec).unwrap_or_default(),
            );
        }
    }

    let (geo_enabled, subscription_enabled) = {
        let cfg = state.config_manager.lock().unwrap().get_config();
        (
            cfg.general.geo_auto_update,
            cfg.general.auto_update_subscription,
        )
    };

    Ok(serde_json::json!({
        "geo": serde_json::to_value(geo).unwrap_or_default(),
        "subscriptions": serde_json::Value::Object(subscriptions),
        "geo_enabled": geo_enabled,
        "subscription_enabled": subscription_enabled,
    }))
}

pub(crate) async fn run_auto_recovery(app: &tauri::AppHandle) -> Result<serde_json::Value> {
    let data_dir = crate::util::paths::get_app_data_dir(app)?;

    let (subscription_enabled, geo_enabled) = {
        let state = app.state::<crate::AppState>();
        let guard = state.config_manager.lock().unwrap();
        let cfg = guard.get_config();
        (
            cfg.general.auto_update_subscription,
            cfg.general.geo_auto_update,
        )
    };
    if !subscription_enabled && !geo_enabled {
        return Ok(serde_json::json!({
            "triggered": false,
            "refreshed": 0,
            "geo_updated": false,
            "reason": "auto-update disabled by user",
        }));
    }

    let now = update_status::now_secs();
    let last = update_status::read_one(&data_dir, KEY_LAST_RECOVERY_TRIGGER)
        .map(|r| r.attempt)
        .unwrap_or(0);
    if last > 0 && now.saturating_sub(last) < AUTO_RECOVERY_COOLDOWN_SECS {
        return Ok(serde_json::json!({
            "triggered": false,
            "refreshed": 0,
            "geo_updated": false,
            "reason": "cooldown",
        }));
    }

    update_status::record(&data_dir, KEY_LAST_RECOVERY_TRIGGER, true, "");

    let refreshed = if subscription_enabled {
        crate::commands::profiles::refresh_all_subscriptions(app).await
    } else {
        0
    };

    let geo_updated = if geo_enabled {
        match crate::geodata::updater::update_geodata(app).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("Auto-recovery geo/rules update failed: {}", e);
                false
            }
        }
    } else {
        false
    };

    tracing::info!(
        "Auto-recovery after degraded node pool: {} profile(s) refreshed, geo/rules updated={}",
        refreshed,
        geo_updated
    );
    Ok(serde_json::json!({
        "triggered": true,
        "refreshed": refreshed,
        "geo_updated": geo_updated,
        "reason": "all nodes unavailable (timeout or abnormally slow)",
    }))
}

#[command]
pub async fn trigger_auto_recovery(app: tauri::AppHandle) -> Result<serde_json::Value> {
    run_auto_recovery(&app).await
}
