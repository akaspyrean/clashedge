use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tauri::{command, AppHandle, State};
use tracing::info;

use crate::config::model::{Config, SECRET_REDACTED};
use crate::util::error::{Error, Result};
use clashedge_core::backup::{Backup, BackupProfile, FORMAT, VERSION};

static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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
) -> Result<(Vec<BackupProfile>, tokio::time::Instant)> {
    // 备份是唯一绕过订阅落盘校验的 profile 入口；恢复前必须按订阅标准校验，
    // 否则恶意备份可植入内网/本机 server 节点直达运行时配置。
    let mut budget = crate::util::normalizer::NormalizationBudget::default();
    let deadline = tokio::time::Instant::now() + crate::util::normalizer::TOTAL_NORMALIZE_TIMEOUT;
    tokio::time::timeout_at(deadline, async {
        let mut validated = Vec::with_capacity(backup.profiles.len());
        for profile in &backup.profiles {
            let normalized = crate::util::normalizer::normalize_subscription_with_budget(
                app,
                &profile.content,
                &mut budget,
            )
            .await
            .map_err(|error| {
                Error::InvalidArgument(format!(
                    "备份中的 profile '{}' 未通过订阅解析：{}",
                    profile.name, error
                ))
            })?;
            validated.push(canonical_backup_profile(profile, normalized.proxies)?);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(Error::InvalidArgument(
                "备份 profile 规范化超时".to_string(),
            ));
        }
        Ok((validated, deadline))
    })
    .await
    .map_err(|_| Error::InvalidArgument("备份 profile 规范化超时".to_string()))?
}

fn canonical_backup_profile(
    profile: &BackupProfile,
    proxies: Vec<serde_norway::Value>,
) -> Result<BackupProfile> {
    validate_backup_profile_nodes(&profile.name, &proxies)?;
    let mut map = serde_norway::Mapping::new();
    map.insert(
        serde_norway::Value::String("proxies".to_string()),
        serde_norway::Value::Sequence(proxies),
    );
    let yaml = serde_norway::to_string(&serde_norway::Value::Mapping(map))?;
    let header = preserved_profile_header(&profile.content);
    let content = format!("{header}{yaml}");
    let runtime_nodes =
        clashedge_core::subscription_payload::parse_payload(&content).map_err(|error| {
            Error::InvalidArgument(format!(
                "备份中的 profile '{}' 规范化后无法进入运行时：{}",
                profile.name, error
            ))
        })?;
    validate_backup_profile_nodes(&profile.name, &runtime_nodes.proxies)?;
    Ok(BackupProfile {
        name: profile.name.clone(),
        content,
    })
}

fn preserved_profile_header(content: &str) -> String {
    let has_bom = content.starts_with('\u{feff}');
    let content = content.trim_start_matches('\u{feff}');
    let mut lines: Vec<&str> = content
        .lines()
        .take_while(|line| {
            let line = line.trim();
            let document_start = line.strip_prefix("---").is_some_and(|suffix| {
                suffix.trim().is_empty() || suffix.trim_start().starts_with('#')
            });
            line.is_empty() || document_start || line.starts_with('#')
        })
        .collect();
    let bom = if has_bom { "\u{feff}" } else { "" };
    if lines.is_empty() {
        return bom.to_string();
    }
    lines.push("");
    format!("{bom}{}\n", lines.join("\n"))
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
    let transaction_dir = loop {
        let sequence = STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = data_dir.join(format!(
            "profiles.restore-{}-{sequence}",
            std::process::id()
        ));
        match std::fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let staging = transaction_dir.join("staging");
    let expected = transaction_dir.join("expected");
    if let Err(error) = std::fs::create_dir(&staging) {
        let _ = std::fs::remove_dir(&transaction_dir);
        return Err(error.into());
    }
    if let Err(error) = std::fs::create_dir(&expected) {
        let _ = std::fs::remove_dir_all(&transaction_dir);
        return Err(error.into());
    }
    crate::util::atomic::sync_directory(&transaction_dir)?;
    crate::util::atomic::sync_directory(data_dir)?;
    for profile in profiles {
        let safe = match crate::util::paths::sanitize_profile_name(profile.name.trim()) {
            Ok(safe) => safe,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&transaction_dir);
                return Err(error);
            }
        };
        let path = staging.join(format!("{safe}.yaml"));
        if let Err(error) =
            crate::util::atomic::atomic_write_durable(&path, profile.content.as_bytes())
        {
            let _ = std::fs::remove_dir_all(&transaction_dir);
            return Err(error);
        }
        let expected_path = expected.join(format!("{safe}.yaml"));
        if let Err(error) =
            crate::util::atomic::atomic_write_durable(&expected_path, profile.content.as_bytes())
        {
            let _ = std::fs::remove_dir_all(&transaction_dir);
            return Err(error);
        }
    }
    Ok(transaction_dir)
}

pub(crate) fn swap_profiles(
    profiles_dir: &Path,
    transaction_dir: &Path,
    deadline: Option<tokio::time::Instant>,
) -> Result<PathBuf> {
    let staging = transaction_dir.join("staging");
    let previous = transaction_dir.join("previous");
    if profiles_dir.exists() {
        crate::util::atomic::rename_durable(profiles_dir, &previous)?;
    }
    if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
        if previous.exists() {
            if let Err(error) = restore_previous_profiles(&previous, profiles_dir) {
                return Err(Error::Other(format!(
                    "备份 profile 切换超时，旧 profiles 保留于 {}：{error}",
                    previous.display()
                )));
            }
        }
        let _ = std::fs::remove_dir_all(transaction_dir);
        return Err(Error::InvalidArgument("备份 profile 切换超时".to_string()));
    }
    if let Err(error) = install_profiles_directory(&staging, profiles_dir) {
        if previous.exists() {
            if let Err(restore_error) = restore_previous_profiles(&previous, profiles_dir) {
                return Err(Error::Other(format!(
                    "安装备份 profiles 失败（{error}），恢复旧 profiles 失败；旧 profiles 保留于 {}：{restore_error}",
                    previous.display()
                )));
            }
        }
        let _ = std::fs::remove_dir_all(transaction_dir);
        return Err(error.into());
    }
    Ok(previous)
}

fn install_profiles_directory(staging: &Path, profiles_dir: &Path) -> std::io::Result<()> {
    if profiles_dir.exists() {
        let mut entries = std::fs::read_dir(profiles_dir)?;
        if entries.next().is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "profiles directory was recreated and is not empty",
            ));
        }
        std::fs::remove_dir(profiles_dir)?;
    }
    crate::util::atomic::rename_durable(staging, profiles_dir)
        .map_err(|error| std::io::Error::other(error.to_string()))
}

fn restore_previous_profiles(previous: &Path, profiles_dir: &Path) -> std::io::Result<()> {
    if profiles_dir.exists() {
        let mut entries = std::fs::read_dir(profiles_dir)?;
        if entries.next().is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "profiles directory was recreated and is not empty",
            ));
        }
        std::fs::remove_dir(profiles_dir)?;
    }
    crate::util::atomic::rename_durable(previous, profiles_dir)
        .map_err(|error| std::io::Error::other(error.to_string()))
}

pub(crate) fn rollback_profiles(
    profiles_dir: &Path,
    previous: &Path,
    enabled: &BTreeSet<String>,
    data_dir: &Path,
) -> Result<()> {
    let mut failures = Vec::new();
    let transaction_dir = previous.parent();
    let expected = transaction_dir.map(|dir| dir.join("expected"));
    if previous.exists() {
        let displaced = transaction_dir
            .map(|dir| dir.join("displaced-current"))
            .unwrap_or_else(|| {
                profiles_dir.with_file_name(format!(
                    "profiles.failed-{}-{}",
                    std::process::id(),
                    STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ))
            });
        let had_current = profiles_dir.exists();
        if had_current {
            if let Err(error) = crate::util::atomic::rename_durable(profiles_dir, &displaced) {
                failures.push(format!("preserve failed profile set: {error}"));
            }
        }
        if failures.is_empty() {
            if let Err(error) = restore_previous_profiles(previous, profiles_dir) {
                failures.push(format!("restore previous profiles: {error}"));
                if had_current {
                    if let Err(restore_error) =
                        crate::util::atomic::rename_durable(&displaced, profiles_dir)
                    {
                        failures.push(format!("restore displaced profiles: {restore_error}"));
                    }
                }
            } else if had_current
                && !expected
                    .as_deref()
                    .is_some_and(|expected| directory_matches_staged(&displaced, expected))
            {
                failures.push(format!(
                    "profiles changed during restore; preserved files at {}",
                    displaced.display()
                ));
            } else if had_current {
                tracing::warn!(
                    "Restored profiles; displaced transaction copy retained at {}",
                    displaced.display()
                );
            }
        }
    } else if profiles_dir.exists() {
        let displaced = transaction_dir
            .map(|dir| dir.join("displaced-current"))
            .unwrap_or_else(|| {
                profiles_dir.with_file_name(format!(
                    "profiles.failed-{}-{}",
                    std::process::id(),
                    STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ))
            });
        if let Err(error) = crate::util::atomic::rename_durable(profiles_dir, &displaced) {
            failures.push(format!("preserve newly installed profiles: {error}"));
        } else if !expected
            .as_deref()
            .is_some_and(|expected| directory_matches_staged(&displaced, expected))
        {
            failures.push(format!(
                "profiles changed during restore; preserved files at {}",
                displaced.display()
            ));
        } else {
            tracing::warn!(
                "Removed newly installed profiles from active path; retained transaction copy at {}",
                displaced.display()
            );
        }
        if profiles_dir.exists() {
            failures.push(format!(
                "profiles were recreated during restore; preserved files at {}",
                profiles_dir.display()
            ));
        }
    }
    if let Err(error) = crate::config::profile_state::replace_enabled_durable(data_dir, enabled) {
        failures.push(format!("restore enabled profile set: {error}"));
    }
    if failures.is_empty() {
        if let Some(transaction_dir) = previous.parent() {
            if !transaction_dir.join("displaced-current").exists() {
                if let Err(error) = std::fs::remove_dir_all(transaction_dir) {
                    tracing::warn!(
                        "Profiles rolled back but transaction cleanup failed at {}: {error}",
                        transaction_dir.display()
                    );
                }
            }
        }
        Ok(())
    } else {
        Err(Error::Other(failures.join("; ")))
    }
}

fn directory_matches_staged(current: &Path, expected: &Path) -> bool {
    let read_files = |dir: &Path| -> std::io::Result<BTreeMap<String, Vec<u8>>> {
        let mut files = BTreeMap::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "profile directory contains a non-file entry",
                ));
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "profile filename is not UTF-8",
                ));
            };
            if files.insert(name, std::fs::read(entry.path())?).is_some() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "duplicate profile filename",
                ));
            }
        }
        Ok(files)
    };
    match (read_files(current), read_files(expected)) {
        (Ok(current), Ok(expected)) => current == expected,
        _ => false,
    }
}

#[command]
pub async fn export_backup(app: AppHandle, state: State<'_, crate::AppState>) -> Result<String> {
    let _transaction_guard = state.controller.acquire_backup_export_gate(&state).await?;
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = data_dir.join("profiles");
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
    let complete_snapshot = backup_contains_complete_snapshot(&json)?;
    let backup = clashedge_core::backup::decode(&json)
        .map_err(|error| Error::InvalidArgument(error.to_string()))?;
    let (validated_profiles, normalization_deadline) =
        validate_backup_profiles(&app, &backup).await?;
    let prepared_config = backup
        .config
        .clone()
        .map(|config| {
            state
                .config_manager
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .prepare_update(config)
        })
        .transpose()?;
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = data_dir.join("profiles");
    if tokio::time::Instant::now() >= normalization_deadline {
        return Err(Error::InvalidArgument(
            "备份 profile 规范化超时".to_string(),
        ));
    }
    let staging = stage_profiles(&data_dir, &validated_profiles)?;
    if tokio::time::Instant::now() >= normalization_deadline {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(Error::InvalidArgument(
            "备份 profile staging 超时".to_string(),
        ));
    }
    let enabled: BTreeSet<String> = backup.enabled.iter().cloned().collect();
    state
        .controller
        .restore_backup(
            &app,
            crate::core::app_controller::BackupRestoreRequest {
                profiles_dir: &profiles_dir,
                staging: &staging,
                data_dir: &data_dir,
                enabled: &enabled,
                new_config: prepared_config,
                complete_snapshot,
                deadline: normalization_deadline,
            },
        )
        .await?;

    info!(
        "Backup restored: {} profiles, {} enabled",
        backup.profiles.len(),
        backup.enabled.len()
    );
    Ok(())
}

fn backup_contains_complete_snapshot(json: &str) -> Result<bool> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| Error::InvalidArgument(format!("backup is not valid JSON: {error}")))?;
    let Some(object) = value.as_object() else {
        return Ok(false);
    };
    let complete_config = object
        .get("config")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|config| !config.is_empty());
    Ok(complete_config
        && object
            .get("profiles")
            .is_some_and(serde_json::Value::is_array)
        && object
            .get("enabled")
            .is_some_and(serde_json::Value::is_array))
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
        let _previous = swap_profiles(&profiles_dir, &staging, None).unwrap();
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
        let previous = swap_profiles(&profiles_dir, &staging, None).unwrap();
        let restored_enabled: BTreeSet<String> = ["New".to_string()].into_iter().collect();
        crate::config::profile_state::replace_enabled(&dir, &restored_enabled).unwrap();
        assert!(profiles_dir.join("New.yaml").exists());

        let old_enabled: BTreeSet<String> = ["Old".to_string()].into_iter().collect();
        rollback_profiles(&profiles_dir, &previous, &old_enabled, &dir).unwrap();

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
    fn rollback_preserves_external_profile_files_outside_restored_directory() {
        let dir = scratch("rollback-external");
        let profiles_dir = dir.join("profiles");
        write_profile(&dir, "Old", "proxies: []\n");
        let staging = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "New".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();
        let previous = swap_profiles(&profiles_dir, &staging, None).unwrap();
        std::fs::write(profiles_dir.join("external.yaml"), "external data\n").unwrap();

        let error = rollback_profiles(
            &profiles_dir,
            &previous,
            &["Old".to_string()].into_iter().collect(),
            &dir,
        )
        .unwrap_err();
        assert!(profiles_dir.join("Old.yaml").exists());
        assert!(error
            .to_string()
            .contains("profiles changed during restore"));
        let preserved = previous.parent().unwrap().join("displaced-current");
        assert_eq!(
            std::fs::read_to_string(preserved.join("external.yaml")).unwrap(),
            "external data\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_restore_requests_receive_exclusive_staging_directories() {
        let dir = scratch("parallel-staging");
        let first = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "First".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();
        let second = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "Second".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();

        assert_ne!(first, second);
        assert!(first.join("staging/First.yaml").exists());
        assert!(!first.join("staging/Second.yaml").exists());
        assert!(second.join("staging/Second.yaml").exists());
        assert!(!second.join("staging/First.yaml").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_swap_restores_previous_profiles_before_returning() {
        let dir = scratch("swap-failure");
        let profiles_dir = dir.join("profiles");
        write_profile(&dir, "Old", "proxies: []\n");
        let transaction = stage_profiles(
            &dir,
            &[BackupProfile {
                name: "New".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        )
        .unwrap();
        std::fs::remove_dir_all(transaction.join("staging")).unwrap();

        let error = swap_profiles(&profiles_dir, &transaction, None).unwrap_err();
        assert!(profiles_dir.join("Old.yaml").exists());
        assert!(!transaction.exists());
        assert!(!error.to_string().is_empty());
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
    fn provider_only_backup_is_staged_as_runtime_nodes() {
        let original = BackupProfile {
            name: "Provider".to_string(),
            content: "\u{feff}# profile: Provider\n--- # document start\n# subscribe-url: https://example.com/sub?token=x\nproxy-providers:\n  P:\n    type: inline\n    proxies:\n      - {name: n, type: ss, server: 1.2.3.4, port: 8388, cipher: aes-256-gcm, password: x}\n".to_string(),
        };
        let parsed =
            clashedge_core::subscription_payload::parse_payload(&original.content).unwrap();
        let normalized = canonical_backup_profile(&original, parsed.proxies).unwrap();
        assert!(normalized
            .content
            .starts_with("\u{feff}# profile: Provider\n"));
        assert_eq!(
            clashedge_core::subscription::extract_subscribe_url(&normalized.content).as_deref(),
            Some("https://example.com/sub?token=x")
        );
        assert!(normalized
            .content
            .contains("--- # document start\n# subscribe-url:"));
        assert!(!normalized.content.contains("proxy-providers:"));
        let runtime = clashedge_core::config::build_runtime_config(
            &clashedge_core::contracts::configuration::ApplicationConfig::default(),
            Some(&normalized.content),
            "pipe:x",
        )
        .unwrap();
        assert_eq!(
            runtime
                .get("proxies")
                .and_then(serde_norway::Value::as_sequence)
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn profile_header_preserves_bom_without_comments_and_first_line_url() {
        let bom_only = preserved_profile_header("\u{feff}proxies: []\n");
        assert_eq!(bom_only, "\u{feff}");

        let first_line = preserved_profile_header(
            "\u{feff}# subscribe-url: https://example.com/first\nproxies: []\n",
        );
        assert!(first_line.starts_with('\u{feff}'));
        assert_eq!(
            clashedge_core::subscription::extract_subscribe_url(&first_line).as_deref(),
            Some("https://example.com/first")
        );
    }

    #[test]
    fn recovery_snapshot_requires_explicit_config_profiles_and_enabled_fields() {
        let complete = r#"{"config":{"mixed-port":7890},"profiles":[],"enabled":[]}"#;
        let missing_profiles = r#"{"config":{"mixed-port":7890},"enabled":[]}"#;
        let missing_enabled = r#"{"config":{"mixed-port":7890},"profiles":[]}"#;
        let empty_config = r#"{"config":{},"profiles":[],"enabled":[]}"#;

        assert!(backup_contains_complete_snapshot(complete).unwrap());
        assert!(!backup_contains_complete_snapshot(missing_profiles).unwrap());
        assert!(!backup_contains_complete_snapshot(missing_enabled).unwrap());
        assert!(!backup_contains_complete_snapshot(empty_config).unwrap());
    }

    #[test]
    fn canonical_backup_profile_rejects_runtime_size_over_limit() {
        let profile = BackupProfile {
            name: "Large".to_string(),
            content: format!(
                "#{}\n",
                "x".repeat(clashedge_core::subscription_payload::MAX_PAYLOAD_BYTES)
            ),
        };
        let proxies = clashedge_core::subscription_payload::parse_payload(
            "proxies: [{name: n, type: ss, server: 1.2.3.4, port: 8388, cipher: aes-256-gcm, password: x}]",
        )
        .unwrap()
        .proxies;
        assert!(canonical_backup_profile(&profile, proxies).is_err());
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
        assert!(staging.join("staging/Safe Name.yaml").exists());
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(dir);
    }
}
