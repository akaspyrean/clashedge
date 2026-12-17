use std::path::Path;

use crate::util::error::{Error, Result};
use crate::util::hash::sha256_file;
use crate::util::version::Version;

const ASSET_LOCK: &str = include_str!("../../../../../scripts/assets.lock.json");

pub fn verify_core_binary(path: &Path) -> Result<()> {
    let expected_hash = bundled_core_hash()?;
    let actual_hash = sha256_file(path)?;
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err(Error::Other(format!(
            "mihomo integrity check failed for {}: expected SHA-256 {}, got {}",
            path.display(),
            expected_hash,
            actual_hash
        )));
    }
    Ok(())
}

fn bundled_core_hash() -> Result<String> {
    let (_, hash) = bundled_core_metadata()?;
    Ok(hash)
}

fn bundled_core_metadata() -> Result<(String, String)> {
    let lock: serde_json::Value = serde_json::from_str(ASSET_LOCK)
        .map_err(|e| Error::Other(format!("invalid embedded assets.lock.json: {}", e)))?;
    let (platform, arch) = target_platform()?;
    select_bundled_core(&lock, platform, arch)
}

/// The bundled desktop core is a platform/architecture-specific executable.
/// Mobile targets bundle the core as a library (AAR / XCFramework) and never
/// reach this check; macOS/Linux desktop have no bundled core asset.
fn target_platform() -> Result<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok(("windows", "amd64")),
        (os, arch) => Err(Error::Other(format!(
            "no bundled Mihomo core for {os}/{arch}: this target uses the library build (AAR/XCFramework)"
        ))),
    }
}

/// Select the Mihomo asset for one platform/architecture instead of assuming
/// the single Windows entry - the old lookup silently verified the wrong
/// binary on every other target.
fn select_bundled_core(
    lock: &serde_json::Value,
    platform: &str,
    arch: &str,
) -> Result<(String, String)> {
    let assets = lock
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Error::Other("embedded assets.lock.json has no assets list".to_string()))?;
    let asset = assets
        .iter()
        .find(|asset| {
            asset.get("name").and_then(serde_json::Value::as_str) == Some("mihomo")
                && asset.get("platform").and_then(serde_json::Value::as_str) == Some(platform)
                && asset.get("arch").and_then(serde_json::Value::as_str) == Some(arch)
        })
        .ok_or_else(|| {
            Error::Other(format!(
                "embedded assets.lock.json has no Mihomo entry for {platform}/{arch}"
            ))
        })?;
    let version = asset
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Other("Mihomo entry has no version".to_string()))?;
    let hash = asset
        .get("extracted_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Other("Mihomo entry has no extracted SHA-256".to_string()))?;
    if Version::parse(version).is_none()
        || hash.len() != 64
        || !hash.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::Other(
            "Mihomo version or pinned SHA-256 in assets.lock.json is invalid".to_string(),
        ));
    }
    Ok((version.to_string(), hash.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HASH: &str = "926bfea2ce48a247d6a7ce4cf641980e416202d5e40fe4ee5c949089ace0e197";

    fn lock() -> serde_json::Value {
        json!({
            "assets": [
                { "name": "mihomo", "platform": "windows", "arch": "amd64",
                  "version": "1.19.33", "extracted_sha256": HASH },
                { "name": "wintun", "version": "0.14.1" }
            ]
        })
    }

    #[test]
    fn selects_the_entry_for_the_requested_target() {
        assert_eq!(
            select_bundled_core(&lock(), "windows", "amd64").unwrap(),
            ("1.19.33".to_string(), HASH.to_string())
        );
    }

    #[test]
    fn a_missing_target_is_an_explicit_error_not_a_wrong_hash() {
        let error = select_bundled_core(&lock(), "windows", "arm64")
            .unwrap_err()
            .to_string();
        assert!(error.contains("windows/arm64"), "{error}");
        assert!(select_bundled_core(&lock(), "linux", "amd64").is_err());
    }

    #[test]
    fn rejects_invalid_version_or_hash() {
        let mut invalid = lock();
        invalid["assets"][0]["extracted_sha256"] = json!("not-a-hash");
        assert!(select_bundled_core(&invalid, "windows", "amd64").is_err());

        let mut invalid = lock();
        invalid["assets"][0]["version"] = json!("not-a-version");
        assert!(select_bundled_core(&invalid, "windows", "amd64").is_err());
    }

    #[test]
    fn rejects_a_lock_without_assets() {
        assert!(select_bundled_core(&json!({}), "windows", "amd64").is_err());
    }
}
