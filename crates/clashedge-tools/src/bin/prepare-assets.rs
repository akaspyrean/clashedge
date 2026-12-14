//! Download, verify and stage the third-party assets pinned in assets.lock.json.
//!
//! Migrated from `scripts/assets/prepare.ps1`. The flow is unchanged:
//!
//! ```text
//! download -> verify archive SHA256 -> extract -> verify extracted SHA256 -> stage
//! ```
//!
//! Everything is cached: an already-staged file with a matching hash is never
//! re-downloaded. Optional Authenticode publisher checks run for assets that
//! declare one (defense in depth on top of the SHA256 pin).

use anyhow::{bail, Context, Result};
use clashedge_tools::{sha256_file, Args};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Deserialize)]
struct AssetLock {
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    version: String,
    url: String,
    sha256: String,
    #[serde(default)]
    extract: Option<String>,
    out: String,
    #[serde(default)]
    extracted_sha256: Option<String>,
    #[serde(default)]
    authenticode_subject: Option<String>,
}

fn main() -> Result<()> {
    let args = Args::parse()?;
    let root = PathBuf::from(args.get("root").unwrap_or("."));
    let lock_path = root.join("assets.lock.json");
    let cache = root.join("build").join("assets").join("cache");
    let stage = root.join("build").join("assets").join("staging");
    let proxy = args.get("proxy");
    std::fs::create_dir_all(&cache)?;
    std::fs::create_dir_all(&stage)?;

    let lock: AssetLock = serde_json::from_str(
        &std::fs::read_to_string(&lock_path)
            .with_context(|| format!("missing asset lock file: {}", lock_path.display()))?,
    )?;

    let mut failed = 0usize;
    for asset in &lock.assets {
        if let Err(error) = process_asset(asset, &cache, &stage, proxy) {
            failed += 1;
            eprintln!("  FAIL  {}: {error:#}", asset.name);
        }
    }
    if failed > 0 {
        bail!("{failed} asset(s) failed verification. Do NOT weaken the lock; fix the source or pin a new verified version.");
    }
    println!("All assets staged and verified under {}", stage.display());
    Ok(())
}

fn out_path(stage: &Path, out: &str) -> PathBuf {
    out.split('/')
        .fold(stage.to_path_buf(), |path, part| path.join(part))
}

fn process_asset(asset: &Asset, cache: &Path, stage: &Path, proxy: Option<&str>) -> Result<()> {
    println!("==> {} {}", asset.name, asset.version);
    let out = out_path(stage, &asset.out);
    let out_hash = asset
        .extracted_sha256
        .as_deref()
        .unwrap_or(&asset.sha256)
        .to_lowercase();

    // 1. Already staged and verified.
    if out.is_file() && sha256_file(&out)?.eq_ignore_ascii_case(&out_hash) {
        println!("  PASS  staged: {}", out.display());
        return Ok(());
    }

    // 2. Cache the artifact, reusing it when its hash matches the lock.
    let archive_name = asset.url.rsplit('/').next().unwrap_or("asset");
    let archive = cache.join(archive_name);
    let expected_cache = if asset.extract.is_some() {
        asset.sha256.to_lowercase()
    } else {
        out_hash.clone()
    };
    let have = archive.is_file() && sha256_file(&archive)?.eq_ignore_ascii_case(&expected_cache);
    if !have {
        println!("  downloading: {}", asset.url);
        download(&asset.url, &archive, proxy)?;
        let actual = sha256_file(&archive)?;
        if !actual.eq_ignore_ascii_case(&expected_cache) {
            bail!(
                "Hash mismatch for {}: expected {expected_cache}, actual {actual}",
                asset.name
            );
        }
    }

    let Some(member) = &asset.extract else {
        // Raw asset: the cached file is the artifact itself.
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(&archive, &out)?;
        println!("  PASS  staged: {}", out.display());
        return Ok(());
    };

    // 3. Extract the pinned member and re-verify the extracted artifact.
    let extract_dir = cache.join(format!("extract_{}", asset.name));
    if extract_dir.exists() {
        std::fs::remove_dir_all(&extract_dir)?;
    }
    extract_archive(&archive, &extract_dir)?;
    let member_path = extract_dir.join(member.replace('/', "\\"));
    if !member_path.is_file() {
        bail!("Member not found in archive: {member}");
    }
    let member_hash = sha256_file(&member_path)?;
    if !member_hash.eq_ignore_ascii_case(&out_hash) {
        bail!(
            "Extracted hash mismatch for {}: expected {out_hash}, actual {member_hash}",
            asset.name
        );
    }

    // Publisher check (Windows only; the signature is an OS capability).
    if let Some(expected) = &asset.authenticode_subject {
        #[cfg(windows)]
        {
            let subject = clashedge_tools::authenticode::signer_subject(&member_path)?;
            if !subject.contains(expected) {
                bail!(
                    "Authenticode check for {} failed: subject '{subject}' (expected publisher '{expected}')",
                    asset.name
                );
            }
            println!("  PASS  Authenticode: {subject}");
        }
        #[cfg(not(windows))]
        {
            println!(
                "  WARN  Authenticode publisher check skipped on this host (expected '{expected}')"
            );
        }
    }

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(&member_path, &out)?;
    println!("  PASS  staged: {}", out.display());
    Ok(())
}

fn download(url: &str, destination: &Path, proxy: Option<&str>) -> Result<()> {
    #[cfg(windows)]
    let curl = "curl.exe";
    #[cfg(not(windows))]
    let curl = "curl";
    let mut command = Command::new(curl);
    command.args([
        "-L",
        "--fail",
        "--retry",
        "3",
        "--connect-timeout",
        "30",
        "-o",
    ]);
    command.arg(destination).arg(url);
    if let Some(proxy) = proxy {
        command.args(["-x", proxy]);
    }
    let status = command
        .status()
        .with_context(|| format!("run {curl} (is curl installed?)"))?;
    if !status.success() {
        bail!("download failed (curl exit {:?}): {url}", status.code());
    }
    Ok(())
}

fn extract_archive(archive: &Path, destination: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)?;
    std::fs::create_dir_all(destination)?;
    let root = std::path::absolute(destination)?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let entry_name = entry
            .name()
            .map(|name| name.into_owned())
            .unwrap_or_else(|_| format!("<entry {index}>"));
        let Some(relative) = entry.enclosed_name() else {
            bail!("archive entry escapes destination: {entry_name}");
        };
        let target = root.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = std::fs::File::create(&target)?;
        std::io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}
