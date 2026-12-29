//! 安全：所有 `profiles/<name>.yaml` 路径构造必须先过

use std::path::Path;

use tauri::{command, AppHandle, Manager};
use tracing::{info, warn};

use crate::util::atomic::atomic_write;
use crate::util::error::{Error, Result};
use crate::util::paths::get_profiles_dir;

mod files;
mod subscription;
mod validate;

pub use subscription::{
    auto_refresh_stale_subscriptions, refresh_all_subscriptions, refresh_subscription,
    retry_failed_subscriptions,
};

use files::{
    activate_with_rollback, active_profile, commit_profile_file, pending_delete_path_for,
    profile_path, reserve_new, temp_path_for,
};
use subscription::{
    append_etag, append_last_modified, apply_header_user_agent, build_header,
    download_subscription_streaming, extract_subscribe_url, extract_subscribe_user_agent,
    extract_subscription_userinfo, normalize_subscription_body, read_profile_head,
    redact_subscribe_url, redact_url, same_subscription_url, sanitize_user_agent,
    strip_subscribe_header,
};
use validate::{validate_profile_strict, validate_subscription_content};

pub(crate) async fn rename_profile_locked(
    app: &AppHandle,
    old_name: &str,
    new_name: &str,
    old_path: &Path,
    new_path: &Path,
) -> Result<()> {
    let was_active = active_profile(app) == old_name;
    std::fs::rename(old_path, new_path)?;
    match crate::util::paths::get_app_data_dir(app) {
        Ok(data_dir) => {
            if let Err(error) = crate::config::profile_state::rename_profile(
                &data_dir,
                &active_profile(app),
                old_name,
                new_name,
            ) {
                warn!(
                    "Profile renamed but enabled state was not migrated: {}",
                    error
                );
            }
        }
        Err(error) => warn!("Profile renamed but data dir is unavailable: {}", error),
    }

    if !was_active {
        return Ok(());
    }

    if let Err(e) = crate::core::runtime::activate_profile_locked(app, new_name).await {
        let restored = std::fs::rename(new_path, old_path).is_ok();
        if let Err(e2) = crate::core::runtime::activate_profile_locked(app, old_name).await {
            warn!("Rename rollback: re-activate '{}' failed: {}", old_name, e2);
        }
        if !restored {
            return Err(Error::Other(format!(
                "重命名激活失败，且恢复原文件也失败（'{}' 仍位于 '{}'）：{}",
                old_name, new_name, e
            )));
        }
        return Err(Error::Other(format!("重命名激活失败，已回滚：{}", e)));
    }

    Ok(())
}

pub(crate) fn create_profile_locked(file_path: &Path, content: &[u8]) -> Result<()> {
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    reserve_new(file_path)?;
    if let Err(error) = atomic_write(file_path, content) {
        let _ = std::fs::remove_file(file_path);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn commit_new_profile_locked(temp_path: &Path, file_path: &Path) -> Result<()> {
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    reserve_new(file_path)?;
    if let Err(error) = commit_profile_file(temp_path, file_path) {
        let _ = std::fs::remove_file(file_path);
        return Err(error);
    }
    Ok(())
}

pub(crate) async fn update_profile_content_locked(
    app: &AppHandle,
    name: &str,
    file_path: &Path,
    content: &str,
) -> Result<()> {
    if !file_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }
    let temp_path = temp_path_for(file_path);
    std::fs::write(&temp_path, content.as_bytes())?;
    commit_profile_file(&temp_path, file_path)?;

    if active_profile(app) == name {
        activate_with_rollback(app, name, file_path).await?;
    }

    Ok(())
}

pub(crate) async fn commit_subscription_update_locked(
    app: &AppHandle,
    name: &str,
    file_path: &Path,
    temp_path: &Path,
    final_text: &str,
    expected_content: &str,
) -> Result<()> {
    ensure_profile_content_unchanged(file_path, expected_content)?;
    std::fs::write(temp_path, final_text.as_bytes())?;
    commit_profile_file(temp_path, file_path)?;

    if active_profile(app) == name {
        activate_with_rollback(app, name, file_path).await?;
    }

    Ok(())
}

fn ensure_profile_content_unchanged(file_path: &Path, expected_content: &str) -> Result<()> {
    let current = std::fs::read_to_string(file_path)?;
    if current != expected_content {
        return Err(Error::InvalidState(
            "Profile changed while its subscription refresh was in progress".to_string(),
        ));
    }
    Ok(())
}

#[command]
pub async fn list_profiles(app: AppHandle) -> Result<Vec<serde_json::Value>> {
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = data_dir.join("profiles");
    let active = active_profile(&app);
    let enabled = crate::config::profile_state::enabled_profiles(&data_dir, &active);
    let mut profiles = Vec::new();

    if profiles_dir.exists() {
        for entry in std::fs::read_dir(profiles_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("yaml") {
                let head = read_profile_head(&path);
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                profiles.push(serde_json::json!({
                    "name": name,
                    "path": path
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    "active": name == active,
                    "enabled": enabled.contains(&name),
                    "url": extract_subscribe_url(&head)
                        .and_then(|u| redact_subscribe_url(&u)),
                    "userinfo": extract_subscription_userinfo(&head),
                    "user_agent": extract_subscribe_user_agent(&head),
                }));
            }
        }
    }

    Ok(profiles)
}

#[command]
pub async fn set_profile_enabled(app: AppHandle, name: String, enabled: bool) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state
        .controller
        .set_profile_enabled(&app, &name, enabled)
        .await
}

#[command]
pub async fn create_profile(app: AppHandle, name: String, content: Option<String>) -> Result<()> {
    let profiles_dir = crate::util::paths::get_app_data_dir(&app)?.join("profiles");
    let file_path = profile_path(&profiles_dir, &name)?;

    if let Some(ref c) = content {
        validate_profile_strict(c)?;
    }

    let yaml = content.unwrap_or_else(|| "proxies: []\n".to_string());

    app.state::<crate::AppState>()
        .controller
        .create_profile(&app, &file_path, yaml.as_bytes())
        .await
}

#[command]
pub async fn delete_profile(app: AppHandle, name: String) -> Result<()> {
    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = data_dir.join("profiles");
    let file_path = profile_path(&profiles_dir, &name)?;

    if !file_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }
    let state = app.state::<crate::AppState>();
    state
        .controller
        .delete_profile(&app, &name, &file_path)
        .await?;
    if let Err(error) = crate::core::runtime::refresh_tray(&app).await {
        warn!("Profile was deleted but tray refresh failed: {}", error);
    }
    Ok(())
}

pub(crate) async fn delete_profile_locked(
    app: &AppHandle,
    name: &str,
    file_path: &Path,
) -> Result<()> {
    let was_active = active_profile(app) == name;
    let pending = pending_delete_path_for(file_path);
    std::fs::rename(file_path, &pending)?;

    if was_active {
        if let Err(e) = crate::core::runtime::activate_profile_locked(app, "DIRECT").await {
            let _ = std::fs::rename(&pending, file_path);
            return Err(Error::Other(format!(
                "激活状态重置失败，已恢复原 Profile：{}",
                e
            )));
        }
    }

    if let Err(e) = std::fs::remove_file(&pending) {
        warn!("Profile deleted but pending file cleanup failed: {}", e);
    }
    match crate::util::paths::get_app_data_dir(app) {
        Ok(data_dir) => {
            if let Err(e) =
                crate::config::profile_state::remove_profile(&data_dir, &active_profile(app), name)
            {
                warn!("Profile deleted but enabled state was not updated: {}", e);
            }
        }
        Err(e) => warn!("Profile deleted but data dir is unavailable: {}", e),
    }
    Ok(())
}

#[command]
pub async fn rename_profile(app: AppHandle, old_name: String, new_name: String) -> Result<()> {
    let profiles_dir = get_profiles_dir(&app)?;
    let old_path = profile_path(&profiles_dir, &old_name)?;
    let new_path = profile_path(&profiles_dir, &new_name)?;

    if !old_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }
    if new_path.exists() {
        return Err(Error::InvalidArgument("Profile already exists".to_string()));
    }

    let state = app.state::<crate::AppState>();
    state
        .controller
        .rename_profile(&app, &old_name, &new_name, &old_path, &new_path)
        .await?;
    if let Err(error) = crate::core::runtime::refresh_tray(&app).await {
        warn!("Profile was renamed but tray refresh failed: {}", error);
    }
    Ok(())
}

#[command]
pub async fn activate_profile(app: AppHandle, name: String) -> Result<()> {
    let state = app.state::<crate::AppState>();
    state.controller.activate_profile(&app, &name).await
}

#[command]
pub async fn get_profile_content(app: AppHandle, name: String) -> Result<String> {
    let profiles_dir = get_profiles_dir(&app)?;
    let file_path = profile_path(&profiles_dir, &name)?;

    if !file_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }

    let content = std::fs::read_to_string(file_path)?;
    Ok(content)
}

#[command]
pub async fn update_profile_content(app: AppHandle, name: String, content: String) -> Result<()> {
    let profiles_dir = get_profiles_dir(&app)?;
    let file_path = profile_path(&profiles_dir, &name)?;

    validate_profile_strict(&content)?;

    let state = app.state::<crate::AppState>();
    state
        .controller
        .update_profile_content(&app, &name, &file_path, &content)
        .await
}

#[command]
pub async fn import_profile(app: AppHandle, name: String, content: String) -> Result<()> {
    let profiles_dir = crate::util::paths::get_app_data_dir(&app)?.join("profiles");
    let file_path = profile_path(&profiles_dir, &name)?;

    if file_path.exists() {
        return Err(Error::InvalidArgument("Profile already exists".to_string()));
    }

    validate_subscription_content(&content)?;

    let (normalized, _warnings) = normalize_subscription_body(&app, &name, &content).await?;
    let normalized = format!("# profile: {}\n{}", name, normalized);
    validate_profile_strict(&normalized)?;

    app.state::<crate::AppState>()
        .controller
        .create_profile(&app, &file_path, normalized.as_bytes())
        .await
}

fn find_profile_by_url(profiles_dir: &Path, url: &str) -> Option<String> {
    for entry in std::fs::read_dir(profiles_dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
            continue;
        }
        let Some(existing) = extract_subscribe_url(&read_profile_head(&path)) else {
            continue;
        };
        if same_subscription_url(&existing, url) {
            return path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string);
        }
    }
    None
}

#[command]
pub async fn import_profile_from_url(
    app: AppHandle,
    name: String,
    url: String,
    user_agent: Option<String>,
) -> Result<()> {
    let parsed = reqwest::Url::parse(&url)
        .map_err(|e| Error::InvalidArgument(format!("Invalid URL: {}", e)))?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => {
            return Err(Error::InvalidArgument(
                "URL scheme must be http or https".to_string(),
            ))
        }
    }
    let custom_ua = user_agent.as_deref().and_then(sanitize_user_agent);

    crate::util::fetch::validate_url_app(&app, &url).await?;

    let name = {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            parsed
                .path()
                .trim_end_matches('/')
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or("subscription")
                .to_string()
        } else {
            trimmed.to_string()
        }
    };

    let data_dir = crate::util::paths::get_app_data_dir(&app)?;
    let profiles_dir = data_dir.join("profiles");
    if let Some(existing) = find_profile_by_url(&profiles_dir, &url) {
        return Err(Error::InvalidArgument(format!(
            "This subscription URL is already imported as '{}'",
            existing
        )));
    }
    let file_path = profile_path(&profiles_dir, &name)?;

    if file_path.exists() {
        return Err(Error::InvalidArgument("Profile already exists".to_string()));
    }

    info!("Importing subscription from {}", redact_url(&url));

    let temp_path = temp_path_for(
        &data_dir.join(
            file_path
                .file_name()
                .ok_or_else(|| Error::InvalidArgument("Invalid profile name".to_string()))?,
        ),
    );
    let _temp_guard = crate::util::temp::TempFile::new(temp_path.clone());
    let header = build_header(parsed.as_str(), None, custom_ua.as_deref());
    let downloaded = download_subscription_streaming(
        &app,
        &url,
        &header,
        &temp_path,
        custom_ua.as_deref(),
        None,
        None,
    )
    .await?;
    if downloaded.not_modified {
        return Err(Error::Other(
            "Subscription server returned 304 without a cached profile".to_string(),
        ));
    }
    let userinfo = downloaded.userinfo;
    crate::commands::profiles::subscription::notify_subscription_health(
        &app,
        &name,
        userinfo.as_deref(),
    );
    let mut header = build_header(parsed.as_str(), userinfo.as_deref(), custom_ua.as_deref());
    append_etag(&mut header, downloaded.etag.as_deref());
    append_last_modified(&mut header, downloaded.last_modified.as_deref());

    let text = match std::fs::read_to_string(&temp_path) {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(e.into());
        }
    };
    if let Err(e) = validate_subscription_content(&text) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(e);
    }

    let body = strip_subscribe_header(&text);
    let (normalized, warnings) = normalize_subscription_body(&app, &name, &body).await?;
    if !warnings.is_empty() {
        warn!("Import '{}': {}", redact_url(&url), warnings.join("；"));
    }
    let final_text = format!("{}{}", header, normalized);
    if let Err(e) = validate_profile_strict(&final_text) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(e);
    }
    std::fs::write(&temp_path, final_text.as_bytes())?;

    app.state::<crate::AppState>()
        .controller
        .commit_new_profile(&app, &temp_path, &file_path)
        .await
}

#[command]
pub async fn update_profile_subscription(app: AppHandle, name: String) -> Result<()> {
    refresh_subscription(&app, &name).await
}

#[command]
pub async fn set_profile_user_agent(
    app: AppHandle,
    name: String,
    user_agent: Option<String>,
) -> Result<()> {
    let profiles_dir = get_profiles_dir(&app)?;
    let file_path = profile_path(&profiles_dir, &name)?;
    if !file_path.exists() {
        return Err(Error::NotFound("Profile not found".to_string()));
    }
    let custom_ua = user_agent.as_deref().and_then(sanitize_user_agent);
    let state = app.state::<crate::AppState>();
    state
        .controller
        .set_profile_user_agent(&app, &name, &file_path, custom_ua)
        .await
}

/// deliberately avoids a core reload because a 304 response leaves proxy YAML intact.
pub(crate) fn update_profile_metadata_locked(
    file_path: &Path,
    expected_content: &str,
    content: &str,
) -> Result<()> {
    ensure_profile_content_unchanged(file_path, expected_content)?;
    let current = expected_content;
    if current == content {
        let file = std::fs::OpenOptions::new().write(true).open(file_path)?;
        file.set_modified(std::time::SystemTime::now())?;
        return Ok(());
    }
    let temp_path = temp_path_for(file_path);
    let _guard = crate::util::temp::TempFile::new(temp_path.clone());
    std::fs::write(&temp_path, content.as_bytes())?;
    commit_profile_file(&temp_path, file_path)?;
    Ok(())
}

pub(crate) async fn set_profile_user_agent_locked(
    file_path: &Path,
    user_agent: Option<String>,
) -> Result<()> {
    let content = std::fs::read_to_string(file_path)?;
    let updated = apply_header_user_agent(&content, user_agent.as_deref());
    if updated == content {
        return Ok(());
    }
    let temp_path = temp_path_for(file_path);
    let _guard = crate::util::temp::TempFile::new(temp_path.clone());
    std::fs::write(&temp_path, updated.as_bytes())?;
    commit_profile_file(&temp_path, file_path)?;
    Ok(())
}

#[cfg(test)]
mod metadata_tests {
    use super::*;

    #[test]
    fn unchanged_subscription_metadata_still_refreshes_file_time() {
        let path = std::env::temp_dir().join(format!(
            "clash-edge-profile-metadata-{}.yaml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "# subscription-url: https://example.com\nproxies: []\n",
        )
        .unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1);
        file.set_modified(old).unwrap();

        update_profile_metadata_locked(
            &path,
            "# subscription-url: https://example.com\nproxies: []\n",
            "# subscription-url: https://example.com\nproxies: []\n",
        )
        .unwrap();
        assert!(std::fs::metadata(&path).unwrap().modified().unwrap() > old);
        let _ = std::fs::remove_file(path);
    }
}
