//! One cross-platform rule for profile names.
//!
//! Profile names become `<name>.yaml` files and travel through backups between
//! Windows, Android and iOS. The rules are therefore the union of what every
//! target filesystem cannot handle: path separators, Windows-reserved names,
//! trailing dots and control characters.

pub const MAX_PROFILE_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileNameError {
    #[error("Profile name cannot be empty")]
    Empty,
    #[error("Invalid profile name")]
    Invalid,
    #[error("Profile name exceeds {MAX_PROFILE_NAME_CHARS} characters")]
    TooLong,
    #[error("Profile name cannot end with '.'")]
    TrailingDot,
    #[error("Profile name contains an illegal character '{0}'")]
    IllegalCharacter(char),
    #[error("'{0}' is a reserved Windows name")]
    ReservedWindowsName(String),
}

/// Validate a name that is already stored on disk (backup entries, enabled
/// sets): it must be identical to its sanitized form, otherwise two distinct
/// raw names could map to one file and silently overwrite each other.
pub fn validate_canonical_profile_name(name: &str) -> Result<(), ProfileNameError> {
    let safe = sanitize_profile_name(name)?;
    if safe != name {
        return Err(ProfileNameError::Invalid);
    }
    Ok(())
}

pub fn sanitize_profile_name(name: &str) -> Result<String, ProfileNameError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ProfileNameError::Empty);
    }
    if trimmed == "." || trimmed == ".." || trimmed.starts_with('.') {
        return Err(ProfileNameError::Invalid);
    }
    if trimmed.chars().count() > MAX_PROFILE_NAME_CHARS {
        return Err(ProfileNameError::TooLong);
    }
    if let Some(character) = trimmed.chars().find(|c| {
        matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || c.is_control()
    }) {
        return Err(ProfileNameError::IllegalCharacter(character));
    }
    if trimmed.ends_with('.') {
        return Err(ProfileNameError::TrailingDot);
    }
    let upper = trimmed.to_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&base) {
        return Err(ProfileNameError::ReservedWindowsName(trimmed.to_string()));
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_names_pass_and_paths_do_not() {
        for name in ["Sub A", "香港节点", "my-sub_1", "A (2)", "foo.bar"] {
            assert_eq!(sanitize_profile_name(name).unwrap(), name);
        }
        for name in [
            "",
            " ",
            ".",
            "..",
            ".hidden",
            "a/b",
            "a\\b",
            "a:b",
            "foo.",
            "CON",
            "com1.yaml",
        ] {
            assert!(sanitize_profile_name(name).is_err(), "{name:?}");
        }
        let long = "x".repeat(MAX_PROFILE_NAME_CHARS + 1);
        assert_eq!(
            sanitize_profile_name(&long).unwrap_err(),
            ProfileNameError::TooLong
        );

        // Stored names must already be canonical: trimming could collide two
        // raw names onto one file.
        assert_eq!(sanitize_profile_name(" x ").unwrap(), "x");
        assert!(validate_canonical_profile_name(" x ").is_err());
        assert!(validate_canonical_profile_name("x\n").is_err());
        assert!(validate_canonical_profile_name("x").is_ok());
    }
}
