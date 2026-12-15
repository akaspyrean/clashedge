//! Release helper for the Mihomo core publishing workflow.
//!
//! Replaces three inline scripts (Python/JavaScript) that lived in
//! `.github/workflows/manual-publish-mihomo-core.yml`:
//!
//! - `mihomo-core-manifest`: hash the core binary and write its compact manifest
//! - `unwrap-minisig`: turn the Tauri signer's base64 output into the standard
//!   4-line minisign text consumed by the client
//! - `minisign-pubkey`: extract the usable public-key line from the configured
//!   secret (raw text or base64-wrapped)

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use clashedge_tools::{sha256_file, Args};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
struct CoreManifest {
    version: String,
    url: String,
    sha256: String,
    notes: String,
}

fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        bail!(
            "usage: release-helper <mihomo-core-manifest|unwrap-minisig|minisign-pubkey> [options]"
        );
    }
    let command = argv.remove(0);
    let args = Args::parse_from(argv)?;
    match command.as_str() {
        "mihomo-core-manifest" => mihomo_core_manifest(&args),
        "unwrap-minisig" => unwrap_minisig(&args),
        "minisign-pubkey" => minisign_pubkey(&args),
        "extract-inner" => extract_inner(&args),
        "validate-release" => validate_release(&args),
        other => bail!("unknown command: {other}"),
    }
}

/// Extract `App/ClashEdge/ClashEdge.exe` from the portable ZIP so the release
/// job can verify the manifest signature with the exact binary being shipped.
fn extract_inner(args: &Args) -> Result<()> {
    let zip_path = PathBuf::from(args.required("zip")?);
    let out = PathBuf::from(args.required("out")?);
    let file = std::fs::File::open(&zip_path).context("open portable ZIP")?;
    let mut archive = zip::ZipArchive::new(file)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry
            .name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        if name
            .replace('\\', "/")
            .ends_with("App/ClashEdge/ClashEdge.exe")
        {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut target = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut target)?;
            return Ok(());
        }
    }
    bail!("inner ClashEdge.exe not found in {}", zip_path.display())
}

/// Pre-publish dry run: every artifact referenced by the manifest, signature,
/// SHA256 files and upload must exist with a consistent hash.
fn validate_release(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("release-dir")?);
    let zip_name = args.required("zip-name")?;
    let zip = dir.join(zip_name);
    if !zip.is_file() {
        bail!("Missing release artifact: {}", zip.display());
    }
    let actual_zip = sha256_file(&zip)?;
    let recorded_zip = std::fs::read_to_string(dir.join(format!("{zip_name}.sha256")))?
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    if recorded_zip != actual_zip {
        bail!("ZIP sha256 file mismatch: file says {recorded_zip}, actual {actual_zip}");
    }

    let mut apks: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("ClashEdge-android-")
                && (name.ends_with(".apk") || name.ends_with(".aab"))
        })
        .collect();
    apks.sort();
    if apks.is_empty() {
        bail!("No Android APK found in {}", dir.display());
    }
    for apk in &apks {
        let name = apk
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let actual = sha256_file(apk)?;
        let recorded = std::fs::read_to_string(dir.join(format!("{name}.sha256")))?
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase();
        if recorded != actual {
            bail!("APK sha256 file mismatch for {name}: file says {recorded}, actual {actual}");
        }
        let mb = apk.metadata()?.len() as f64 / (1024.0 * 1024.0);
        println!("  artifact : {name} ({mb:.1} MB)");
        // Size gate stays on installable APKs; AABs are upload-only bundles.
        if name.ends_with(".apk") && mb > 110.0 {
            bail!("APK SIZE REGRESSION: {name} is {mb:.1} MB (>110 MB limit)");
        }
    }

    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        dir.join("portable-manifest.json"),
    )?)?;
    let url = manifest["url"].as_str().unwrap_or("");
    if !url.ends_with(&format!("/{zip_name}")) {
        bail!("manifest url does not point at {zip_name}: {url}");
    }
    if manifest["sha256"].as_str().unwrap_or("") != actual_zip {
        bail!("manifest sha256 mismatch with actual zip");
    }
    println!("Release artifact dry-run validation passed:");
    println!(
        "  zip      : {zip_name} ({:.1} MB)",
        zip.metadata()?.len() as f64 / (1024.0 * 1024.0)
    );
    println!("  sha256   : {actual_zip}");
    println!(
        "  manifest : v{} -> {url}",
        manifest["version"].as_str().unwrap_or("")
    );
    Ok(())
}

fn mihomo_core_manifest(args: &Args) -> Result<()> {
    let version = args.required("version")?;
    let binary = PathBuf::from(args.required("binary")?);
    let out = PathBuf::from(args.required("out")?);
    let repo = args.get("repo").unwrap_or("akaspyrean/clashedge");
    let manifest = CoreManifest {
        version: version.to_string(),
        url: format!(
            "https://github.com/{repo}/releases/download/mihomo-core-v{version}/mihomo-core-win-x64.exe"
        ),
        sha256: sha256_file(&binary)?,
        notes: format!("Mihomo core {version}"),
    };
    // Compact JSON: the client parses it, humans do not need indentation here.
    std::fs::write(&out, serde_json::to_string(&manifest)? + "\n")?;
    Ok(())
}

fn unwrap_minisig(args: &Args) -> Result<()> {
    let input = PathBuf::from(args.required("in")?);
    let out = PathBuf::from(args.required("out")?);
    let encoded = std::fs::read_to_string(&input).context("read signature")?;
    let decoded = BASE64
        .decode(encoded.trim())
        .context("decode base64 signature")?;
    let text = String::from_utf8(decoded).context("signature is not UTF-8")?;
    if !text.contains("untrusted comment") {
        bail!("unexpected signer output: no minisign header");
    }
    std::fs::write(&out, text)?;
    Ok(())
}

fn minisign_pubkey(args: &Args) -> Result<()> {
    let raw = std::env::var("CLASHEDGE_UPDATE_PUBKEY").unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("CLASHEDGE_UPDATE_PUBKEY is required to verify the core manifest");
    }
    let key_line = |text: &str| -> Option<String> {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.starts_with("untrusted comment"))
            .map(str::to_string)
    };
    let candidate = key_line(raw);
    let key = match candidate {
        Some(candidate) if candidate.len() == 56 && !candidate.contains(' ') => candidate,
        _ => {
            let joined: String = raw.split_whitespace().collect();
            let decoded = BASE64
                .decode(joined)
                .context("decode CLASHEDGE_UPDATE_PUBKEY")?;
            let text = String::from_utf8(decoded).context("public key is not UTF-8")?;
            key_line(&text).context("CLASHEDGE_UPDATE_PUBKEY contains no minisign public key")?
        }
    };
    match args.get("out") {
        Some(out) => std::fs::write(out, key + "\n")?,
        None => println!("{key}"),
    }
    Ok(())
}
