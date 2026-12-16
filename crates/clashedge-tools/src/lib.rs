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

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    // Heap-allocated: a 1 MiB stack frame overflows the default stack on some
    // Windows runners (observed as exit 127 in prepare-assets / sha256sums).
    let mut buffer = vec![0u8; 1024 * 1024];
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

pub struct Args {
    values: HashMap<String, String>,
    flags: Vec<String>,
}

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
