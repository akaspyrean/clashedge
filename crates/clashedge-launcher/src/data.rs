//! Default data seeding and incremental baseline sync.
//!
//! `copy_missing` never touches an existing user file. Baseline files that
//! ship with the package (rules, geodata) are upgraded only when the file in
//! `Data/` is byte-identical to the previously recorded bundled copy - i.e. the
//! user or the signed rule updater never modified it. A modified file is never
//! overwritten.

use crate::hash::sha256_file;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BASELINE_ROOT_FILES: [&str; 3] = ["GeoIP.dat", "GeoSite.dat", "Country.mmdb"];
const HASH_MANIFEST: &str = ".default-hashes.txt";

/// Re-anchors `path` from `source` onto `destination`, replacing only the
/// prefix (a plain string replace would rewrite repeated substrings too).
pub(crate) fn rebase(path: &Path, source: &Path, destination: &Path) -> PathBuf {
    match path.strip_prefix(source) {
        Ok(relative) => destination.join(relative),
        Err(_) => path.to_path_buf(),
    }
}

/// Recursively copies files that do not exist yet; existing files win.
pub(crate) fn copy_missing(source: &Path, destination: &Path) -> Result<()> {
    if !source.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(destination)
        .with_context(|| format!("create {}", destination.display()))?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_missing(&from, &to)?;
        } else if !to.exists() {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&from, &to)
                .with_context(|| format!("copy {} -> {}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

/// Moves the contents of `source` into `destination` (used when a real data
/// directory has to become a junction). Existing destination files win and the
/// source copy is deleted.
pub(crate) fn move_contents(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination)?;
    if !source.is_dir() {
        return Ok(());
    }
    let mut directories = Vec::new();
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            move_contents(&from, &to)?;
            directories.push(from);
        } else if to.exists() {
            std::fs::remove_file(&from)?;
        } else {
            std::fs::rename(&from, &to)?;
        }
    }
    for directory in directories {
        // Only remove directories that are now empty.
        if std::fs::read_dir(&directory)?.next().is_none() {
            let _ = std::fs::remove_dir(&directory);
        }
    }
    Ok(())
}

pub(crate) fn read_default_hashes(data_dir: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Ok(text) = std::fs::read_to_string(data_dir.join(HASH_MANIFEST)) {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('\t') {
                map.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    map
}

fn write_default_hashes(data_dir: &Path, map: &BTreeMap<String, String>) {
    let mut text = String::new();
    for (key, value) in map {
        text.push_str(key);
        text.push('\t');
        text.push_str(value);
        text.push('\n');
    }
    let _ = std::fs::write(data_dir.join(HASH_MANIFEST), text);
}

fn sync_baseline_file(
    default_file: &Path,
    data_file: &Path,
    rel: &str,
    hashes: &mut BTreeMap<String, String>,
) -> Result<()> {
    let default_hash = sha256_file(default_file)?;
    if !data_file.exists() {
        if let Some(parent) = data_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(default_file, data_file)?;
        hashes.insert(rel.to_string(), default_hash);
        return Ok(());
    }
    let data_hash = sha256_file(data_file)?;
    let Some(recorded) = hashes.get(rel).cloned() else {
        // First upgrade of an old install: only start tracking when the file
        // still matches the bundled copy; otherwise treat it as user-modified.
        if data_hash.eq_ignore_ascii_case(&default_hash) {
            hashes.insert(rel.to_string(), default_hash);
        }
        return Ok(());
    };
    if data_hash.eq_ignore_ascii_case(&recorded) && !default_hash.eq_ignore_ascii_case(&recorded) {
        let tmp = data_file.with_extension("new");
        std::fs::copy(default_file, &tmp)?;
        #[cfg(windows)]
        crate::platform::replace_file(&tmp, data_file, None)?;
        #[cfg(not(windows))]
        std::fs::rename(&tmp, data_file)?;
        hashes.insert(rel.to_string(), default_hash);
    }
    Ok(())
}

/// Seeds missing files and upgrades untouched baseline files. Errors are
/// returned to the caller: the launcher must not abort startup because a
/// read-only data directory could not be refreshed.
pub(crate) fn sync_default_data(default_dir: &Path, data_dir: &Path) -> Result<()> {
    if !default_dir.is_dir() {
        return Ok(());
    }
    let mut hashes = read_default_hashes(data_dir);
    for name in BASELINE_ROOT_FILES {
        let source = default_dir.join(name);
        if source.is_file() {
            sync_baseline_file(&source, &data_dir.join(name), name, &mut hashes)?;
        }
    }
    let rules = default_dir.join("rules");
    if rules.is_dir() {
        for entry in std::fs::read_dir(&rules)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            let name = entry.file_name();
            let rel = format!("rules/{}", name.to_string_lossy());
            sync_baseline_file(
                &path,
                &data_dir.join("rules").join(&name),
                &rel,
                &mut hashes,
            )?;
        }
    }
    write_default_hashes(data_dir, &hashes);
    Ok(())
}
