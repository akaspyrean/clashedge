use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::util::error::{Error, Result};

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
    let assets = lock
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Error::Other("embedded assets.lock.json has no assets list".to_string()))?;
    let asset = assets
        .iter()
        .find(|asset| asset.get("name").and_then(serde_json::Value::as_str) == Some("mihomo"))
        .ok_or_else(|| Error::Other("embedded assets.lock.json has no Mihomo entry".to_string()))?;
    let version = asset
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Other("Mihomo entry has no version".to_string()))?;
    let hash = asset
        .get("extracted_sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| Error::Other("Mihomo entry has no extracted SHA-256".to_string()))?;
    if parse_version(version).is_none()
        || hash.len() != 64
        || !hash.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::Other(
            "Mihomo version or pinned SHA-256 in assets.lock.json is invalid".to_string(),
        ));
    }
    Ok((version.to_string(), hash.to_string()))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(hex_encode(&digest.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CoreVersion(u64, u64, u64);

fn parse_version(version: &str) -> Option<CoreVersion> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let numeric = version.split(['-', '+']).next()?;
    let mut parts = numeric.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts
        .next()
        .is_none()
        .then_some(CoreVersion(major, minor, patch))
}
