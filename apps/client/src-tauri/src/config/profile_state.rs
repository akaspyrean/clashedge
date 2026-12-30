use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const STATE_FILE: &str = "subscriptions.json";
const STATE_VERSION: u32 = 1;

#[derive(Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    enabled: BTreeSet<String>,
}

pub fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STATE_FILE)
}

pub fn existing_profiles(data_dir: &Path) -> Vec<String> {
    let entries = match std::fs::read_dir(data_dir.join("profiles")) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                return None;
            }
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names
}

fn legacy_enabled(active: &str, existing: &[String]) -> BTreeSet<String> {
    let mut enabled = BTreeSet::new();
    if !active.is_empty() && existing.iter().any(|name| name == active) {
        enabled.insert(active.to_string());
    }
    enabled
}

fn read_file(data_dir: &Path) -> Option<StateFile> {
    let bytes = std::fs::read(state_path(data_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn enabled_profiles(data_dir: &Path, active: &str) -> BTreeSet<String> {
    let existing = existing_profiles(data_dir);
    match read_file(data_dir) {
        Some(mut state) if state.version == STATE_VERSION => {
            state.enabled.retain(|name| existing.contains(name));
            state.enabled
        }
        Some(mut state) => {
            // downgrade cannot enable arbitrary entries.
            state.enabled.retain(|name| existing.contains(name));
            state.enabled
        }
        None => legacy_enabled(active, &existing),
    }
}

fn write(data_dir: &Path, enabled: &BTreeSet<String>) -> crate::util::error::Result<()> {
    write_with_durability(data_dir, enabled, false)
}

fn write_with_durability(
    data_dir: &Path,
    enabled: &BTreeSet<String>,
    durable: bool,
) -> crate::util::error::Result<()> {
    let state = StateFile {
        version: STATE_VERSION,
        enabled: enabled.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&state).map_err(|error| {
        crate::util::error::Error::Other(format!("serialize {STATE_FILE}: {error}"))
    })?;
    if durable {
        crate::util::atomic::atomic_write_durable(&state_path(data_dir), &bytes)
    } else {
        crate::util::atomic::atomic_write(&state_path(data_dir), &bytes)
    }
}

pub fn set_enabled(
    data_dir: &Path,
    active: &str,
    name: &str,
    enabled: bool,
) -> crate::util::error::Result<()> {
    let mut current = enabled_profiles(data_dir, active);
    if enabled {
        current.insert(name.to_string());
    } else {
        current.remove(name);
    }
    write(data_dir, &current)
}

pub fn remove_profile(data_dir: &Path, active: &str, name: &str) -> crate::util::error::Result<()> {
    set_enabled(data_dir, active, name, false)
}

#[cfg(test)]
pub fn replace_enabled(
    data_dir: &Path,
    enabled: &BTreeSet<String>,
) -> crate::util::error::Result<()> {
    write(data_dir, enabled)
}

pub fn replace_enabled_durable(
    data_dir: &Path,
    enabled: &BTreeSet<String>,
) -> crate::util::error::Result<()> {
    write_with_durability(data_dir, enabled, true)
}

pub fn rename_profile(
    data_dir: &Path,
    active: &str,
    old_name: &str,
    new_name: &str,
) -> crate::util::error::Result<()> {
    let mut current = enabled_profiles(data_dir, active);
    if current.remove(old_name) {
        current.insert(new_name.to_string());
    }
    write(data_dir, &current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "clashedge-sub-state-{}-{unique}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        dir
    }

    fn profile(dir: &Path, name: &str) {
        std::fs::write(
            dir.join("profiles").join(format!("{name}.yaml")),
            "proxies: []\n",
        )
        .unwrap();
    }

    #[test]
    fn legacy_install_enables_only_the_active_profile() {
        let dir = temp_dir();
        profile(&dir, "active");
        profile(&dir, "unused");
        let enabled = enabled_profiles(&dir, "active");
        assert_eq!(enabled.into_iter().collect::<Vec<_>>(), vec!["active"]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn toggles_are_persisted_and_unknown_names_filtered() {
        let dir = temp_dir();
        profile(&dir, "a");
        profile(&dir, "b");
        set_enabled(&dir, "a", "b", true).unwrap();
        assert_eq!(
            enabled_profiles(&dir, "a").into_iter().collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        set_enabled(&dir, "a", "a", false).unwrap();
        assert_eq!(
            enabled_profiles(&dir, "a").into_iter().collect::<Vec<_>>(),
            vec!["b"]
        );
        std::fs::remove_file(dir.join("profiles").join("b.yaml")).unwrap();
        assert!(enabled_profiles(&dir, "a").is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rename_and_delete_follow_the_enabled_set() {
        let dir = temp_dir();
        profile(&dir, "old");
        set_enabled(&dir, "old", "old", true).unwrap();
        rename_profile(&dir, "old", "old", "new").unwrap();
        profile(&dir, "new");
        std::fs::remove_file(dir.join("profiles").join("old.yaml")).unwrap();
        assert_eq!(
            enabled_profiles(&dir, "new")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["new"]
        );
        remove_profile(&dir, "new", "new").unwrap();
        assert!(enabled_profiles(&dir, "new").is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn corrupt_state_falls_back_to_the_active_profile() {
        let dir = temp_dir();
        profile(&dir, "active");
        std::fs::write(state_path(&dir), b"not json").unwrap();
        assert_eq!(
            enabled_profiles(&dir, "active")
                .into_iter()
                .collect::<Vec<_>>(),
            vec!["active"]
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
