//! Compose the signed rule-set manifest (rules-manifest.json).
//!
//! Migrated from `scripts/release/make-rules-manifest.py`. Run in the external
//! rules repository from the exact commit being published; the output format is
//! unchanged because the client (`src-tauri/src/geodata/rules.rs`) verifies it.
//!
//! URLs always contain the full commit SHA (immutable), never a branch name.

use anyhow::{bail, Result};
use clashedge_tools::{sha256_file, unix_now, utc_components, Args};
use serde::Serialize;
use std::path::{Path, PathBuf};

const RAW_BASE: &str = "https://raw.githubusercontent.com/akaspyrean/external";
const GEO_FILES: [(&str, &str); 3] = [
    ("geodata/GeoIP.dat", "GeoIP.dat"),
    ("geodata/GeoSite.dat", "GeoSite.dat"),
    ("geodata/Country.mmdb", "Country.mmdb"),
];

#[derive(Serialize)]
struct FileEntry {
    path: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Serialize)]
struct Manifest {
    version: u64,
    released_at: u64,
    min_client_version: String,
    files: Vec<FileEntry>,
}

/// Client whitelist: lowercase letters/digits/_/- plus `.yaml`, max 64 stem chars.
fn valid_rule_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".yaml") else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 64
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn entry(target: &str, repo_path: &str, file: &Path, commit: &str) -> Result<FileEntry> {
    Ok(FileEntry {
        path: target.to_string(),
        url: format!("{RAW_BASE}/{commit}/{repo_path}"),
        sha256: sha256_file(file)?,
        size: file.metadata()?.len(),
    })
}

fn main() -> Result<()> {
    let args = Args::parse()?;
    let repo_dir = PathBuf::from(args.required("repo-dir")?);
    let commit = args.required("commit")?;
    let out = PathBuf::from(args.get("out").unwrap_or("rules-manifest.json"));
    let min_client_version = args.get("min-client-version").unwrap_or("");

    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("--commit must be a full 40-hex SHA (never a branch name)");
    }

    let rules_dir = repo_dir.join("rules");
    let mut rule_files: Vec<PathBuf> = std::fs::read_dir(&rules_dir)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", rules_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("yaml"))
        .collect();
    rule_files.sort();

    let mut files = Vec::new();
    for file in rule_files {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !valid_rule_name(&name) {
            bail!("rule file name not allowed by the client whitelist: {name}");
        }
        let repo_path = format!("rules/{name}");
        files.push(entry(&repo_path, &repo_path, &file, commit)?);
    }
    if files.is_empty() {
        bail!("no rules/*.yaml under {}", repo_dir.display());
    }
    if !args.flag("no-geodata") {
        for (repo_path, target) in GEO_FILES {
            let file = repo_dir.join(repo_path);
            if file.is_file() {
                files.push(entry(target, repo_path, &file, commit)?);
            }
        }
    }

    let now = unix_now();
    let (year, month, day, hour, minute) = utc_components(now);
    let version: u64 = format!("{year}{month:02}{day:02}{hour:02}{minute:02}").parse()?;
    let manifest = Manifest {
        version,
        released_at: now,
        min_client_version: min_client_version.to_string(),
        files,
    };
    std::fs::write(&out, serde_json::to_string_pretty(&manifest)? + "\n")?;
    println!(
        "wrote {}: v{}, {} files",
        out.display(),
        manifest.version,
        manifest.files.len()
    );
    Ok(())
}
