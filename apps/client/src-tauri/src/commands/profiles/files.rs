use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tauri::{AppHandle, Manager};
use tracing::warn;

use crate::util::error::{Error, Result};
use crate::util::paths::sanitize_profile_name;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) fn profile_path(
    profiles_dir: &std::path::Path,
    name: &str,
) -> Result<std::path::PathBuf> {
    let safe = sanitize_profile_name(name)?;
    Ok(profiles_dir.join(format!("{}.yaml", safe)))
}

pub(super) fn temp_path_for(path: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp.{}-{}", std::process::id(), n));
    path.with_file_name(name)
}

pub(super) fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

pub(super) fn pending_delete_path_for(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".pending-delete");
    path.with_file_name(name)
}

pub(super) fn reserve_new(path: &Path) -> Result<()> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(Error::InvalidArgument("Profile already exists".to_string()))
        }
        Err(e) => Err(e.into()),
    }
}

pub(super) fn active_profile(app: &AppHandle) -> String {
    app.state::<crate::AppState>()
        .config_manager
        .lock()
        .unwrap()
        .get_config()
        .general
        .profile
}

pub(super) fn commit_profile_file(temp_path: &Path, target: &Path) -> Result<()> {
    let backup = backup_path_for(target);

    if target.exists() {
        let _ = std::fs::remove_file(&backup);
        if let Err(e) = crate::util::atomic::rename_durable(target, &backup) {
            let _ = std::fs::remove_file(&backup);
            return Err(e);
        }
    }

    if let Err(e) = crate::util::atomic::rename_durable(temp_path, target) {
        if backup.exists() && !target.exists() {
            let _ = crate::util::atomic::rename_durable(&backup, target);
        }
        let _ = std::fs::remove_file(temp_path);
        return Err(e);
    }
    Ok(())
}

pub(super) async fn activate_with_rollback(
    app: &AppHandle,
    name: &str,
    file_path: &Path,
) -> Result<()> {
    if let Err(e) = crate::core::runtime::activate_profile_locked(app, name).await {
        // 回滚：用 .bak 恢复旧内容。文件操作必须确认真的成功——若恢复也失败，
        let backup = backup_path_for(file_path);
        let restore_ok = std::fs::rename(&backup, file_path)
            .or_else(|_| {
                let _ = std::fs::remove_file(file_path);
                std::fs::rename(&backup, file_path)
            })
            .is_ok();

        if restore_ok {
            if let Err(e2) = crate::core::runtime::activate_profile_locked(app, name).await {
                warn!("Rollback re-activate failed for '{}': {}", name, e2);
            }
            return Err(Error::Other(format!(
                "Profile '{}' 保存生效失败，已回滚到旧内容：{}",
                name, e
            )));
        }
        warn!(
            "Profile '{}' rollback file restore FAILED; backup preserved at {}",
            name,
            backup.display()
        );
        return Err(Error::Other(format!(
            "Profile '{}' 保存生效失败，且自动恢复文件也失败（备份保留在 {}）：{}",
            name,
            backup.display(),
            e
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "clashedge-profiles-test-{}-{}-{}",
                tag,
                std::process::id(),
                TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn path(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reserve_new_refuses_existing_file() {
        let dir = TempDir::new("reserve");
        let target = dir.path("p.yaml");
        reserve_new(&target).unwrap();
        assert!(target.exists());
        let err = reserve_new(&target).unwrap_err().to_string();
        assert!(err.contains("already exists"), "{}", err);
    }

    #[test]
    fn temp_paths_are_unique_and_suffixed() {
        let dir = TempDir::new("tmpname");
        let target = dir.path("sub.yaml");
        let a = temp_path_for(&target);
        let b = temp_path_for(&target);
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("sub.yaml.tmp."));
        assert!(a.parent() == target.parent(), "temp 必须与目标同目录");
    }

    #[test]
    fn commit_replaces_file_and_keeps_backup() {
        let dir = TempDir::new("commit-ok");
        let target = dir.path("sub.yaml");
        std::fs::write(&target, b"old content").unwrap();
        let temp = temp_path_for(&target);
        std::fs::write(&temp, b"new content").unwrap();

        commit_profile_file(&temp, &target).unwrap();

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new content");
        assert_eq!(
            std::fs::read_to_string(backup_path_for(&target)).unwrap(),
            "old content"
        );
        assert!(!temp.exists());
    }

    #[test]
    fn commit_failure_restores_backup_and_cleans_temp() {
        let dir = TempDir::new("rollback");
        let target = dir.path("sub.yaml");
        std::fs::write(&target, b"original").unwrap();
        let temp = temp_path_for(&target);

        assert!(commit_profile_file(&temp, &target).is_err());

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
        assert!(!backup_path_for(&target).exists());
        assert!(!temp.exists());
    }
}
