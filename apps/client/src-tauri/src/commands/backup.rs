use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use tauri::{command, AppHandle, State};
use tracing::info;

use crate::config::model::{Config, SECRET_REDACTED};
use crate::util::error::{Error, Result};
use clashedge_core::backup::{Backup, BackupProfile, FORMAT, VERSION};

fn build_backup(
    data_dir: &Path,
    profiles_dir: &Path,
    config: &Config,
    created_at: u64,
) -> Result<Backup> {
    let mut config_json = serde_json::to_value(config)?;
    if let Some(object) = config_json.as_object_mut() {
        if object.contains_key("secret") {
            object.insert(
                "secret".to_string(),
                serde_json::Value::String(SECRET_REDACTED.to_string()),
            );
        }
    }
    let active = config.general.profile.clone();
    let enabled: Vec<String> = crate::config::profile_state::enabled_profiles(data_dir, &active)
        .into_iter()
        .collect();

    let mut profiles = Vec::new();
    if profiles_dir.exists() {
        for entry in std::fs::read_dir(profiles_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            profiles.push(BackupProfile {
                name: name.to_string(),
                content: std::fs::read_to_string(&path)?,
            });
        }
    }
    profiles.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(Backup {
        format: FORMAT.to_string(),
        version: VERSION,
        created_at,
        config: Some(config_json),
        active: Some(active),
        enabled,
        profiles,
    })
}

async fn validate_backup_profiles(
    app: &AppHandle,
    backup: &clashedge_core::backup::Backup,
) -> Result<()> {
    // 备份是唯一绕过订阅落盘校验的 profile 入口；恢复前必须按订阅标准校验，
    // 否则恶意备份可植入内网/本机 server 节点直达运行时配置。
    for profile in &backup.profiles {
        let normalized = crate::util::normalizer::normalize_subscription(app, &profile.content)
            .await
            .map_err(|error| {
                Error::InvalidArgument(format!(
                    "备份中的 profile '{}' 未通过订阅解析：{}",
                    profile.name, error
                ))
            })?;
        validate_backup_profile_nodes(&profile.name, &normalized.proxies)?;
    }
    Ok(())
}

fn validate_backup_profile_nodes(name: &str, proxies: &[serde_norway::Value]) -> Result<()> {
    clashedge_core::validate::validate_proxies_nodes(proxies).map_err(|error| {
        Error::InvalidArgument(format!(
            "备份中的 profile '{}' 未通过节点校验：{}",
            name, error
        ))
    })
}

fn stage_profiles(data_dir: &Path, profiles: &[BackupProfile]) -> Result<PathBuf> {
    let staging = data_dir.join(format!("profiles.restore-{}", std::process::id()));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::create_dir_all(&staging)?;
    for profile in profiles {
        let safe = crate::util::paths::sanitize_profile_name(profile.name.trim())?;
        let path = staging.join(format!("{safe}.yaml"));
        if let Err(error) = crate::util::atomic::atomic_write(&path, profile.content.as_bytes()) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    }
    Ok(staging)
}

fn swap_profiles(profiles_dir: &Path, staging: &Path) -> Result<PathBuf> {
    let previous = profiles_dir.with_file_name(format!("profiles.previous-{}", std::process::id()));
    if previous.exists() {
        std::fs::remove_dir_all(&previous)?;
    }
    if profiles_dir.exists() {
        std::fs::rename(profiles_dir, &previous)?;
    } else if let Some(parent) = profiles_dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Err(error) = std::fs::rename(staging, profiles_dir) {
        if previous.exists() {
            let _ = std::fs::rename(&previous, profiles_dir);
        }
        let _ = std::fs::remove_dir_all(staging);
        return Err(error.into());
    }
    Ok(previous)
}

fn rollback_profiles(
    profiles_dir: &Path,
    previous: &Path,
    enabled: &BTreeSet<String>,
    data_dir: &Path,
) {
    let _ = std::fs::remove_dir_all(profiles_dir);
    if previous.exists() {
        let _ = std::fs::rename(previous, profiles_dir);
    }
    let _ = crate::config::profile_state::replace_enabled(data_dir, enabled);
}

#[command]
pub async fn export_backup(app: AppHandle, state: State<'_, crate::AppState>) -> Result<String> {
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = crate::util::paths::get_profiles_dir(&app)?;
    let config = state
        .config_manager
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get_config();
    let created_at = crate::util::update_status::now_secs();
    let backup = build_backup(&data_dir, &profiles_dir, &config, created_at)?;
    let text = clashedge_core::backup::encode(&backup)
        .map_err(|error| Error::Other(format!("serialize backup: {error}")))?;
    let path = data_dir.join(format!("clashedge-backup-{created_at}.json"));
    crate::util::atomic::atomic_write(&path, text.as_bytes())?;
    info!(
        "Backup written to {} ({} profiles)",
        crate::util::paths::redact_path_for_log(&path),
        backup.profiles.len()
    );
    Ok(path.to_string_lossy().to_string())
}

#[command]
pub async fn pick_backup_file(app: AppHandle) -> Result<Option<String>> {
    let picked = tokio::task::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .add_filter("ClashEdge backup", &["json"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| Error::Other(format!("文件对话框任务失败：{e}")))?;

    let Some(path) = picked else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| Error::Other(format!("无效的文件路径：{e}")))?;
    if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
        return Err(Error::InvalidArgument(
            "仅支持导入 .json 备份文件".to_string(),
        ));
    }
    if !path.is_file() {
        return Err(Error::NotFound(format!("文件不存在：{}", path.display())));
    }
    let meta = std::fs::metadata(&path)?;
    if meta.len() > clashedge_core::backup::MAX_BACKUP_BYTES as u64 {
        return Err(Error::InvalidArgument("备份文件超过大小限制".to_string()));
    }
    std::fs::read_to_string(&path)
        .map(Some)
        .map_err(|e| Error::InvalidArgument(format!("读取文件失败：{e}")))
}

#[command]
pub async fn import_backup(
    app: AppHandle,
    state: State<'_, crate::AppState>,
    json: String,
) -> Result<()> {
    let backup = clashedge_core::backup::decode(&json)
        .map_err(|error| Error::InvalidArgument(error.to_string()))?;
    validate_backup_profiles(&app, &backup).await?;
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = crate::util::paths::get_profiles_dir(&app)?;
    let old_enabled = crate::config::profile_state::enabled_profiles(
        &data_dir,
        &state
            .config_manager
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_config()
            .general
            .profile,
    );

    let staging = stage_profiles(&data_dir, &backup.profiles)?;
    let previous = swap_profiles(&profiles_dir, &staging)?;

    let enabled: BTreeSet<String> = backup.enabled.iter().cloned().collect();
    if let Err(error) = crate::config::profile_state::replace_enabled(&data_dir, &enabled) {
        rollback_profiles(&profiles_dir, &previous, &old_enabled, &data_dir);
        return Err(error);
    }

    if let Some(config) = backup.config.clone() {
        let outcome = async {
            let new_config = {
                let guard = state
                    .config_manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.prepare_update(config)?
            };
            state.controller.update_config(&app, new_config).await
        }
        .await;
        if let Err(error) = outcome {
            rollback_profiles(&profiles_dir, &previous, &old_enabled, &data_dir);
            return Err(error);
        }
    }

    let _ = std::fs::remove_dir_all(&previous);
    crate::core::runtime::refresh_tray(&app).await?;
    info!(
        "Backup restored: {} profiles, {} enabled",
        backup.profiles.len(),
        backup.enabled.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "clashedge-backup-{tag}-{}-{}",
            std::process::id(),
            crate::util::update_status::now_secs()
        ));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        dir
    }

    fn write_profile(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join("profiles").join(format!("{name}.yaml")), content).unwrap();
    }

    #[test]
    fn export_and_restore_roundtrip_keeps_profiles_and_enabled_set() {
        let dir = scratch("roundtrip");
        let profiles_dir = dir.join("profiles");
        write_profile(&dir, "A", "proxies: []\n");
        write_profile(&dir, "B", "proxies: []\n");
        let mut config = Config::default();
        config.general.profile = "A".to_string();
        crate::config::profile_state::set_enabled(&dir, "A", "B", true).unwrap();

        let backup = build_backup(&dir, &profiles_dir, &config, 1).unwrap();
        assert_eq!(backup.profiles.len(), 2);
        let text = clashedge_core::backup::encode(&backup).unwrap();
        let decoded = clashedge_core::backup::decode(&text).unwrap();
        assert_eq!(
            decoded
                .config
                .as_ref()
                .and_then(|config| config.get("secret"))
                .and_then(|secret| secret.as_str()),
            Some(SECRET_REDACTED)
        );

        std::fs::remove_dir_all(&profiles_dir).unwrap();
        std::fs::remove_file(crate::config::profile_state::state_path(&dir)).unwrap();
        let staging = stage_profiles(&dir, &decoded.profiles).unwrap();
        let _previous = swap_profiles(&profiles_dir, &staging).unwrap();
        crate::config::profile_state::replace_enabled(
            &dir,
            &decoded.enabled.iter().cloned().collect(),
        )
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(profiles_dir.join("A.yaml")).unwrap(),
            "proxies: []\n"
        );
        let enabled = crate::config::profile_state::enabled_profiles(&dir, "A");
        assert_eq!(
            enabled.into_iter().collect::<Vec<_>>(),
            vec!["A".to_string(), "B".to_string()]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rollback_restores_previous_profiles_and_enabled_set() {
        let dir = scratch("rollback");
        let profiles_dir = dir.join("profiles");
        write_profile(&dir, "Old", "proxies: []\n");
        crate::config::profile_state::set_enabled(&dir, "Old", "Old", true).unwrap();

        let staging = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "New".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();
        let previous = swap_profiles(&profiles_dir, &staging).unwrap();
        let restored_enabled: BTreeSet<String> = ["New".to_string()].into_iter().collect();
        crate::config::profile_state::replace_enabled(&dir, &restored_enabled).unwrap();
        assert!(profiles_dir.join("New.yaml").exists());

        let old_enabled: BTreeSet<String> = ["Old".to_string()].into_iter().collect();
        rollback_profiles(&profiles_dir, &previous, &old_enabled, &dir);

        assert!(profiles_dir.join("Old.yaml").exists());
        assert!(!profiles_dir.join("New.yaml").exists());
        assert_eq!(
            crate::config::profile_state::enabled_profiles(&dir, "Old")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["Old".to_string()]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backup_profile_nodes_from_yaml_inline_and_uri_are_validated() {
        let unsafe_profiles = [
            "proxies: [{name: n, type: ss, server: 127.0.0.1, port: 8388, cipher: aes-256-gcm, password: x}]",
            "proxy-providers:\n  P:\n    type: inline\n    proxies:\n      - {name: n, type: ss, server: 192.168.1.1, port: 8388, cipher: aes-256-gcm, password: x}\n",
            "trojan://x@169.254.169.254:443#n",
        ];
        for content in unsafe_profiles {
            let parsed = clashedge_core::subscription_payload::parse_payload(content).unwrap();
            let error = validate_backup_profile_nodes("A", &parsed.proxies).unwrap_err();
            assert!(error.to_string().contains('A'), "got: {error}");
        }

        let safe = clashedge_core::subscription_payload::parse_payload(
            "proxies: [{name: n, type: ss, server: 1.2.3.4, port: 8388, cipher: aes-256-gcm, password: x}]",
        )
        .unwrap();
        validate_backup_profile_nodes("A", &safe.proxies).unwrap();
    }

    #[test]
    fn backup_profiles_allow_empty_proxies() {
        let parsed = clashedge_core::subscription_payload::parse_payload("proxies: []\n").unwrap();
        validate_backup_profile_nodes("A", &parsed.proxies).unwrap();
    }

    #[test]
    fn staged_names_are_sanitized_again_by_the_shell() {
        let dir = scratch("names");
        let staging = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "Safe Name".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();
        assert!(staging.join("Safe Name.yaml").exists());
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(dir);
    }
}
