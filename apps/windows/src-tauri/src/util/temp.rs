use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub struct TempFile {
    path: PathBuf,
}

impl TempFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn sweep_stale(dir: &Path, max_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.contains(".tmp.") || name.ends_with(".pending-delete")) {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .map(|d| d >= max_age)
            .unwrap_or(false);
        if old_enough && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clashedge-temp-{}-{}", tag, std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn drop_removes_uncommitted_file() {
        let d = scratch("drop");
        let p = d.join("a.tmp.1-0");
        std::fs::write(&p, b"x").unwrap();
        {
            let _g = TempFile::new(p.clone());
        }
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sweep_only_removes_old_tmp_files() {
        let d = scratch("sweep");
        let tmp = d.join("sub.yaml.tmp.9-1");
        let keep = d.join("sub.yaml");
        std::fs::write(&tmp, b"x").unwrap();
        std::fs::write(&keep, b"y").unwrap();
        assert_eq!(sweep_stale(&d, Duration::ZERO), 1);
        assert!(!tmp.exists());
        assert!(keep.exists());
        std::fs::write(&tmp, b"x").unwrap();
        assert_eq!(sweep_stale(&d, Duration::from_secs(3600)), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
