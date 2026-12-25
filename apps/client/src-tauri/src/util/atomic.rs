use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::util::error::{Error, Result};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 必须把数据刷到存储介质。（Windows 上 rename 前对文件句柄 sync 已足够，
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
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
        rename_with_retry(&tmp, path).map_err(|e| Error::Other(e.to_string()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(windows)]
fn rename_with_retry(tmp: &Path, path: &Path) -> std::io::Result<()> {
    const RETRY_DELAYS_MS: [u64; 3] = [20, 50, 100];
    let mut attempt = 0usize;
    loop {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(error)
                if error
                    .raw_os_error()
                    .is_some_and(|code| code == 5 || code == 32)
                    && attempt < RETRY_DELAYS_MS.len() =>
            {
                std::thread::sleep(std::time::Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(not(windows))]
fn rename_with_retry(tmp: &Path, path: &Path) -> std::io::Result<()> {
    std::fs::rename(tmp, path)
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
}
