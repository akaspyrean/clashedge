//! Release helper for the Mihomo core publishing workflow.
//!
//! Replaces three inline scripts (Python/JavaScript) that lived in
//! `.github/workflows/publish-mihomo-core.yml`:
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
        other => bail!("unknown command: {other}"),
    }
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
