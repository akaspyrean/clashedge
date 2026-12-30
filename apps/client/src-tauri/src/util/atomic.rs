use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::util::error::{Error, Result};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomic replacement through a same-directory temporary file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_inner(path, bytes, false)
}

pub fn atomic_write_durable(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_inner(path, bytes, true)
}

pub fn rename_durable(source: &Path, destination: &Path) -> Result<()> {
    rename_with_retry(source, destination, true).map_err(|error| Error::RenameDurability {
        performed: error.performed,
        error: error.error.to_string(),
    })
}

pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(path)?.sync_all()?;
        Ok(())
    }
}

pub fn remove_file_durable(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".removed.{}-{n}", std::process::id()));
    let tombstone = path.with_file_name(name);
    rename_durable(path, &tombstone)?;
    let parent = path
        .parent()
        .ok_or_else(|| Error::Other("durable removal path has no parent directory".to_string()))?;
    sync_directory(parent)?;
    match std::fs::remove_file(tombstone) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn atomic_write_inner(path: &Path, bytes: &[u8], durable_rename: bool) -> Result<()> {
    let tmp = temp_path_for(path);
    let result: Result<()> = (|| {
        {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.write_all(bytes)?;
            file.flush()?;
            file.sync_all()?;
        }
        rename_with_retry(&tmp, path, durable_rename).map_err(|e| {
            if e.performed {
                Error::RenameDurability {
                    performed: true,
                    error: e.error.to_string(),
                }
            } else {
                Error::Io(e.error)
            }
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

struct RenameError {
    performed: bool,
    error: std::io::Error,
}

impl From<std::io::Error> for RenameError {
    fn from(error: std::io::Error) -> Self {
        Self {
            performed: false,
            error,
        }
    }
}

#[cfg(windows)]
fn rename_with_retry(
    tmp: &Path,
    path: &Path,
    durable: bool,
) -> std::result::Result<(), RenameError> {
    const RETRY_DELAYS_MS: [u64; 3] = [20, 50, 100];
    let mut attempt = 0usize;
    loop {
        let result = if durable {
            durable_rename(tmp, path)
        } else {
            std::fs::rename(tmp, path).map_err(|error| (false, error))
        };
        match result {
            Ok(()) => return Ok(()),
            Err((performed, error))
                if error
                    .raw_os_error()
                    .is_some_and(|code| code == 5 || code == 32)
                    && attempt < RETRY_DELAYS_MS.len() =>
            {
                std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                attempt += 1;
                let _ = performed;
            }
            Err((performed, error)) => return Err(RenameError { performed, error }),
        }
    }
}

#[cfg(not(windows))]
fn rename_with_retry(
    tmp: &Path,
    path: &Path,
    durable: bool,
) -> std::result::Result<(), RenameError> {
    std::fs::rename(tmp, path).map_err(|error| RenameError {
        performed: false,
        error,
    })?;
    if durable {
        let persist = || -> std::io::Result<()> {
            if let Some(parent) = tmp.parent() {
                std::fs::File::open(parent)?.sync_all()?;
            }
            if let Some(destination_parent) = path.parent() {
                if path.parent() != tmp.parent() {
                    std::fs::File::open(destination_parent)?.sync_all()?;
                }
            }
            Ok(())
        };
        if let Err(error) = persist() {
            return Err(RenameError {
                performed: true,
                error,
            });
        }
    }
    Ok(())
}

#[cfg(windows)]
fn durable_rename(tmp: &Path, path: &Path) -> std::result::Result<(), (bool, std::io::Error)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let source: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let moved = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        Err((false, std::io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

fn temp_path_for(path: &Path) -> std::path::PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp.{}-{}", std::process::id(), n));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_atomic_write_removes_temporary_file() {
        let dir = std::env::temp_dir().join(format!(
            "clash-edge-atomic-{}-{}",
            std::process::id(),
            "cleanup"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target");
        std::fs::create_dir(&target).unwrap();

        assert!(atomic_write(&target, b"content").is_err());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files leaked: {leftovers:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn durable_atomic_write_persists_the_renamed_entry() {
        let dir =
            std::env::temp_dir().join(format!("clash-edge-atomic-{}-durable", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("marker");
        atomic_write_durable(&target, b"pending").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"pending");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn durable_remove_leaves_the_marker_path_absent() {
        let dir =
            std::env::temp_dir().join(format!("clash-edge-atomic-{}-remove", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("marker");
        atomic_write_durable(&marker, b"pending").unwrap();
        remove_file_durable(&marker).unwrap();
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
