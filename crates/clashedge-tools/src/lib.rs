#[cfg(windows)]
pub mod authenticode;

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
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

const RELEASE_ASSET_TEMPLATES: &str = include_str!("../../../packaging/release-assets.json");

#[derive(Deserialize)]
struct AndroidAbiConfig {
    abi: String,
}

#[derive(Deserialize)]
struct ReleaseAssetConfig {
    #[serde(rename = "androidAbis")]
    android_abis: Vec<AndroidAbiConfig>,
    templates: BTreeMap<String, String>,
}

fn release_asset_config() -> Result<ReleaseAssetConfig> {
    serde_json::from_str(RELEASE_ASSET_TEMPLATES).context("parse packaging/release-assets.json")
}

fn template_regex(template: &str) -> Result<Regex> {
    let mut pattern = String::from("^");
    let mut rest = template;
    while let Some(index) = rest.find(['{', '}']) {
        pattern.push_str(&regex::escape(&rest[..index]));
        let tail = &rest[index..];
        let token = if tail.starts_with("{version}") {
            "{version}"
        } else if tail.starts_with("{abi}") {
            "{abi}"
        } else {
            bail!("unknown placeholder in release asset template: {template}");
        };
        pattern.push_str(r"[A-Za-z0-9._+-]+");
        rest = &tail[token.len()..];
    }
    pattern.push_str(&regex::escape(rest));
    pattern.push('$');
    Regex::new(&pattern).context("compile release asset template pattern")
}

fn validate_asset_token(label: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        bail!("invalid release asset {label}: {value:?}");
    }
    Ok(())
}

fn android_abi_names(config: &ReleaseAssetConfig) -> Result<Vec<String>> {
    if config.android_abis.is_empty() {
        bail!("packaging/release-assets.json: androidAbis must not be empty");
    }
    let mut names: Vec<String> = Vec::with_capacity(config.android_abis.len());
    for entry in &config.android_abis {
        validate_asset_token("abi", &entry.abi)?;
        if entry.abi.ends_with("-unsigned") {
            bail!("Android ABI must not end with -unsigned: {}", entry.abi);
        }
        if names.contains(&entry.abi) {
            bail!("duplicate Android ABI: {}", entry.abi);
        }
        names.push(entry.abi.clone());
    }
    Ok(names)
}

pub fn release_android_abis() -> Result<Vec<String>> {
    android_abi_names(&release_asset_config()?)
}

pub fn release_asset_name(kind: &str, version: &str, abi: Option<&str>) -> Result<String> {
    validate_asset_token("version", version)?;
    let config = release_asset_config()?;
    let template = config
        .templates
        .get(kind)
        .with_context(|| format!("unknown release asset kind: {kind}"))?;
    if let Some(abi) = abi {
        validate_asset_token("abi", abi)?;
        if !android_abi_names(&config)?
            .iter()
            .any(|allowed| allowed == abi)
        {
            bail!("unknown Android ABI: {abi}");
        }
    }
    let mut name = template.replace("{version}", version);
    if let Some(abi) = abi {
        name = name.replace("{abi}", abi);
    }
    if name.contains('{') || name.contains('}') {
        bail!("unresolved placeholder in release asset template for {kind}: {template}");
    }
    Ok(name)
}

pub fn release_asset_kinds() -> Result<Vec<String>> {
    Ok(release_asset_config()?.templates.into_keys().collect())
}

pub fn release_asset_kind(name: &str) -> Result<Option<String>> {
    let mut best: Option<(usize, String)> = None;
    for (kind, template) in release_asset_config()?.templates {
        if !template_regex(&template)?.is_match(name) {
            continue;
        }
        // Unsigned templates extend the signed pattern; prefer the most specific match.
        let literal_len = template.replace("{version}", "").replace("{abi}", "").len();
        if best
            .as_ref()
            .is_none_or(|(best_len, _)| literal_len > *best_len)
        {
            best = Some((literal_len, kind));
        }
    }
    Ok(best.map(|(_, kind)| kind))
}

pub fn portable_zip_name(version: &str) -> Result<String> {
    release_asset_name("windows-portable", version, None)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_asset_names_match_the_naming_contract() {
        let version = "0.1.7-beta.6";
        assert_eq!(
            portable_zip_name(version).unwrap(),
            format!("ClashEdge-desktop-{version}-win64.zip")
        );
        assert_eq!(
            release_asset_name("android-apk", version, Some("arm64-v8a")).unwrap(),
            format!("ClashEdge-android-{version}-arm64-v8a.apk")
        );
        assert_eq!(
            release_asset_name("ios-project", version, None).unwrap(),
            format!("ClashEdge-ios-{version}-project.zip")
        );
    }

    #[test]
    fn release_asset_kinds_follow_the_shared_templates() {
        let zip = portable_zip_name("9.9.9").unwrap();
        assert_eq!(
            release_asset_kind(&zip).unwrap().as_deref(),
            Some("windows-portable")
        );
        assert_eq!(
            release_asset_kind("ClashEdge-android-1.0.0-arm64-v8a-unsigned.apk")
                .unwrap()
                .as_deref(),
            Some("android-apk-unsigned")
        );
        assert_eq!(
            release_asset_kind("ClashEdge-portable-win64.zip").unwrap(),
            None
        );
        assert_eq!(release_asset_kind("ClashEdge-inner.exe").unwrap(), None);
    }

    #[test]
    fn template_patterns_reject_unknown_placeholders() {
        assert!(template_regex("ClashEdge-{flavor}-{version}.zip").is_err());
        let regex = template_regex("ClashEdge-desktop-{version}-win64.zip").unwrap();
        assert!(regex.is_match("ClashEdge-desktop-1.0.0-win64.zip"));
        assert!(!regex.is_match("ClashEdge-portable-win64.zip"));
    }

    #[test]
    fn shared_config_exposes_android_abis_and_kinds() {
        assert_eq!(
            release_android_abis().unwrap(),
            vec!["arm64-v8a", "armeabi-v7a"]
        );
        assert!(release_asset_kinds()
            .unwrap()
            .contains(&"android-aab-unsigned".to_string()));
    }

    #[test]
    fn release_asset_names_reject_unsafe_or_incomplete_inputs() {
        assert!(release_asset_name("unknown", "1.0.0", None).is_err());
        assert!(release_asset_name("android-apk", "1.0.0", None).is_err());
        assert!(portable_zip_name("../1.0.0").is_err());
        assert!(release_asset_name("android-apk", "1.0.0", Some("../arm64")).is_err());
        assert!(release_asset_name("android-apk", "1.0.0", Some("x86_64")).is_err());
    }
}
