//! Portable application backup: subscriptions, settings and the enabled set.
//!
//! `export_config` only covers the mihomo runtime config. A real backup also
//! has to carry the imported subscription files and the enabled-profile state,
//! otherwise restoring it silently loses nodes or re-enables the wrong ones.
//!
//! The format is versioned JSON. This module owns the schema and every check
//! that must hold on all platforms; the platform shell owns file dialogs and
//! the transactional write. Profile names are validated here (path traversal
//! is the shell's second line of defence, never the only one).

use serde::{Deserialize, Serialize};

/// Marker so a random JSON file can never be mistaken for a backup.
pub const FORMAT: &str = "clashedge-backup";
pub const VERSION: u32 = 1;

/// Hard caps: a backup is user data, not an unbounded transfer.
pub const MAX_BACKUP_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PROFILES: usize = 200;
pub const MAX_PROFILE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_PROFILE_NAME_CHARS: usize = 64;

/// One subscription file, stored verbatim (header + nodes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupProfile {
    pub name: String,
    pub content: String,
}

/// The complete portable state of one installation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Backup {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub created_at: u64,
    /// App configuration as JSON (controller secret redacted by the shell).
    #[serde(default)]
    pub config: Option<serde_json::Value>,
    /// Active profile name at export time.
    #[serde(default)]
    pub active: Option<String>,
    /// Profiles participating in the unified node pool.
    #[serde(default)]
    pub enabled: Vec<String>,
    #[serde(default)]
    pub profiles: Vec<BackupProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupError {
    TooLarge {
        actual: usize,
        limit: usize,
    },
    InvalidJson(String),
    WrongFormat(String),
    UnsupportedVersion(u32),
    InvalidProfileName(String),
    DuplicateProfile(String),
    TooManyProfiles(usize),
    ProfileTooLarge {
        name: String,
        actual: usize,
        limit: usize,
    },
    TotalProfilesTooLarge {
        actual: usize,
        limit: usize,
    },
    EnabledUnknownProfile(String),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { actual, limit } => {
                write!(f, "backup is {actual} bytes, limit is {limit}")
            }
            Self::InvalidJson(detail) => write!(f, "backup is not valid JSON: {detail}"),
            Self::WrongFormat(format) => {
                write!(f, "not a ClashEdge backup (format '{format}')")
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "backup version {version} is not supported")
            }
            Self::InvalidProfileName(name) => {
                write!(f, "invalid profile name in backup: {name:?}")
            }
            Self::DuplicateProfile(name) => {
                write!(f, "duplicate profile in backup: {name:?}")
            }
            Self::TooManyProfiles(count) => {
                write!(f, "backup has {count} profiles, limit is {MAX_PROFILES}")
            }
            Self::ProfileTooLarge {
                name,
                actual,
                limit,
            } => write!(f, "profile {name:?} is {actual} bytes, limit is {limit}"),
            Self::TotalProfilesTooLarge { actual, limit } => {
                write!(f, "backup profiles total {actual} bytes, limit is {limit}")
            }
            Self::EnabledUnknownProfile(name) => {
                write!(f, "enabled set references missing profile {name:?}")
            }
        }
    }
}

impl std::error::Error for BackupError {}

/// Whether a profile name from untrusted backup data is safe to use as a file
/// stem: no separators, no traversal, no control characters, bounded length.
pub fn is_safe_profile_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed == name
        && trimmed == trimmed.trim_matches('.')
        && !trimmed.starts_with('.')
        && trimmed.chars().count() <= MAX_PROFILE_NAME_CHARS
        && !trimmed.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
}

fn validate(backup: &Backup) -> Result<(), BackupError> {
    if backup.format != FORMAT {
        return Err(BackupError::WrongFormat(backup.format.clone()));
    }
    if backup.version != VERSION {
        return Err(BackupError::UnsupportedVersion(backup.version));
    }
    if backup.profiles.len() > MAX_PROFILES {
        return Err(BackupError::TooManyProfiles(backup.profiles.len()));
    }
    let mut names = std::collections::HashSet::new();
    let mut total = 0usize;
    for profile in &backup.profiles {
        if !is_safe_profile_name(&profile.name) {
            return Err(BackupError::InvalidProfileName(profile.name.clone()));
        }
        if !names.insert(profile.name.trim()) {
            return Err(BackupError::DuplicateProfile(profile.name.clone()));
        }
        if profile.content.len() > MAX_PROFILE_BYTES {
            return Err(BackupError::ProfileTooLarge {
                name: profile.name.clone(),
                actual: profile.content.len(),
                limit: MAX_PROFILE_BYTES,
            });
        }
        total = total.saturating_add(profile.content.len());
    }
    if total > MAX_BACKUP_BYTES {
        return Err(BackupError::TotalProfilesTooLarge {
            actual: total,
            limit: MAX_BACKUP_BYTES,
        });
    }
    for name in &backup.enabled {
        if !names.contains(name.trim()) {
            return Err(BackupError::EnabledUnknownProfile(name.clone()));
        }
    }
    Ok(())
}

/// Serialize a backup after validating it.
pub fn encode(backup: &Backup) -> Result<String, BackupError> {
    validate(backup)?;
    serde_json::to_string_pretty(backup)
        .map_err(|error| BackupError::InvalidJson(error.to_string()))
}

/// Parse and validate untrusted backup text.
pub fn decode(text: &str) -> Result<Backup, BackupError> {
    if text.len() > MAX_BACKUP_BYTES {
        return Err(BackupError::TooLarge {
            actual: text.len(),
            limit: MAX_BACKUP_BYTES,
        });
    }
    let backup: Backup =
        serde_json::from_str(text).map_err(|error| BackupError::InvalidJson(error.to_string()))?;
    validate(&backup)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup() -> Backup {
        Backup {
            format: FORMAT.to_string(),
            version: VERSION,
            created_at: 1,
            config: Some(serde_json::json!({"mixed-port": 7890})),
            active: Some("Sub A".to_string()),
            enabled: vec!["Sub A".to_string()],
            profiles: vec![BackupProfile {
                name: "Sub A".to_string(),
                content: "proxies: []\n".to_string(),
            }],
        }
    }

    #[test]
    fn roundtrips_a_full_backup() {
        let original = backup();
        let text = encode(&original).unwrap();
        assert_eq!(decode(&text).unwrap(), original);
    }

    #[test]
    fn rejects_foreign_or_future_documents() {
        let mut foreign = backup();
        foreign.format = "something-else".to_string();
        assert!(matches!(encode(&foreign), Err(BackupError::WrongFormat(_))));
        let mut future = backup();
        future.version = VERSION + 1;
        assert_eq!(
            encode(&future).unwrap_err(),
            BackupError::UnsupportedVersion(VERSION + 1)
        );
        assert!(matches!(
            decode("{\"hello\": 1}"),
            Err(BackupError::InvalidJson(_))
        ));
        assert!(matches!(
            decode("not json"),
            Err(BackupError::InvalidJson(_))
        ));
    }

    #[test]
    fn rejects_traversal_and_duplicate_profile_names() {
        let mut traversal = backup();
        traversal.profiles[0].name = "../config".to_string();
        assert_eq!(
            encode(&traversal).unwrap_err(),
            BackupError::InvalidProfileName("../config".to_string())
        );
        let mut absolute = backup();
        absolute.profiles[0].name = "C:\\Windows\\evil".to_string();
        assert!(matches!(
            encode(&absolute),
            Err(BackupError::InvalidProfileName(_))
        ));
        let mut duplicate = backup();
        duplicate.profiles.push(duplicate.profiles[0].clone());
        assert_eq!(
            encode(&duplicate).unwrap_err(),
            BackupError::DuplicateProfile("Sub A".to_string())
        );
    }

    #[test]
    fn rejects_enabled_entries_without_a_profile() {
        let mut orphan = backup();
        orphan.enabled = vec!["Missing".to_string()];
        assert_eq!(
            encode(&orphan).unwrap_err(),
            BackupError::EnabledUnknownProfile("Missing".to_string())
        );
    }

    #[test]
    fn rejects_oversized_profiles_and_documents() {
        let mut huge = backup();
        huge.profiles[0].content = "x".repeat(MAX_PROFILE_BYTES + 1);
        assert!(matches!(
            encode(&huge),
            Err(BackupError::ProfileTooLarge { .. })
        ));
        let text = format!(
            "{{\"format\":\"{FORMAT}\"}}{}",
            " ".repeat(MAX_BACKUP_BYTES)
        );
        assert!(matches!(decode(&text), Err(BackupError::TooLarge { .. })));
    }

    #[test]
    fn profile_name_rules_allow_real_names_but_not_paths() {
        for name in ["Sub A", "香港节点", "my-sub_1", "A (2)"] {
            assert!(is_safe_profile_name(name), "{name}");
        }
        for name in ["", " ", ".", "..", ".hidden", "a/b", "a\\b", "a:b", "x\n"] {
            assert!(!is_safe_profile_name(name), "{name:?}");
        }
    }
}
