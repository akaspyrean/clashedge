//! Shared helpers for the release tools.
//!
//! The two manifest generators used to be Python scripts. They are Rust
//! binaries now so the release pipeline needs no Python runtime; their output
//! format is unchanged because the updater protocol parses it.

#[cfg(windows)]
pub mod authenticode;

use anyhow::{bail, Result};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// UTC calendar fields from unix seconds (Howard Hinnant's civil algorithm).
pub fn utc_components(unix_secs: u64) -> (i64, u32, u32, u32, u32) {
    let secs = unix_secs as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
    )
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        sha2::Digest::update(&mut hasher, &buffer[..read]);
    }
    let digest = sha2::Digest::finalize(hasher);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Minimal `--key value` / `--flag` parser matching the old argparse surface.
pub struct Args {
    values: HashMap<String, String>,
    flags: Vec<String>,
}

/// Creates a ZIP archive from `source_dir`, storing every entry under
/// `prefix` (the portable package keeps its historical `ClashEdge/` top-level
/// folder). Deterministic order keeps the archive reproducible.
pub fn zip_directory_with_prefix(
    source_dir: &std::path::Path,
    zip_path: &std::path::Path,
    prefix: &str,
) -> Result<()> {
    let file = std::fs::File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    add_zip_entries(&mut writer, source_dir, source_dir, prefix, options)?;
    writer.finish()?;
    Ok(())
}

fn add_zip_entries(
    writer: &mut zip::ZipWriter<std::fs::File>,
    root: &std::path::Path,
    current: &std::path::Path,
    prefix: &str,
    options: zip::write::SimpleFileOptions,
) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(current)?.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let relative = path.strip_prefix(root)?;
        let name = format!("{prefix}/{}", relative.to_string_lossy().replace('\\', "/"));
        if entry.file_type()?.is_dir() {
            writer.add_directory(format!("{name}/"), options)?;
            add_zip_entries(writer, root, &path, prefix, options)?;
        } else {
            writer.start_file(name, options)?;
            let mut file = std::fs::File::open(&path)?;
            std::io::copy(&mut file, writer)?;
        }
    }
    Ok(())
}

impl Args {
    pub fn parse() -> Result<Self> {
        Self::parse_from(std::env::args().skip(1).collect())
    }

    pub fn parse_from(tokens: Vec<String>) -> Result<Self> {
        let mut values = HashMap::new();
        let mut flags = Vec::new();
        let mut index = 0;
        while index < tokens.len() {
            let token = &tokens[index];
            let Some(name) = token.strip_prefix("--") else {
                bail!("unexpected positional argument: {token}");
            };
            index += 1;
            match tokens.get(index) {
                Some(value) if !value.starts_with("--") => {
                    values.insert(name.to_string(), value.clone());
                    index += 1;
                }
                _ => flags.push(name.to_string()),
            }
        }
        Ok(Args { values, flags })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn required(&self, key: &str) -> Result<&str> {
        match self.get(key) {
            Some(value) => Ok(value),
            None => bail!("missing required option --{key}"),
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        self.flags.iter().any(|f| f == key)
    }
}
