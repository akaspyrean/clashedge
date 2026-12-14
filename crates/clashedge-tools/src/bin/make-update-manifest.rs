//! Compose the Portable Updater manifest (portable-manifest.json).
//!
//! Migrated from `scripts/release/make-update-manifest.py`; the JSON schema is
//! unchanged because the updater parses it:
//!
//! ```json
//! {
//!   "version": "0.8.10",
//!   "url": "https://github.com/<repo>/releases/download/<tag>/ClashEdge-portable-win64.zip",
//!   "sha256": "<lowercase hex>",
//!   "notes": "...",
//!   "released_at": 1700000000
//! }
//! ```
//!
//! The hash is always computed from the staged ZIP itself, and the URL is
//! tag-pinned (never `latest/`) so a manifest can only describe the artifact it
//! shipped with.

use anyhow::{bail, Result};
use clashedge_tools::{sha256_file, unix_now, Args};
use serde::Serialize;
use std::path::PathBuf;

const ZIP_ASSET: &str = "ClashEdge-portable-win64.zip";

#[derive(Serialize)]
struct Manifest {
    version: String,
    url: String,
    sha256: String,
    notes: String,
    released_at: u64,
}

fn main() -> Result<()> {
    let args = Args::parse()?;
    let version = args.required("version")?;
    let tag = args.required("tag")?;
    let repo = args.required("repo")?;
    let dist = PathBuf::from(args.required("dist")?);
    let out = PathBuf::from(args.get("out").unwrap_or("portable-manifest.json"));
    let notes = args.get("notes").unwrap_or("");

    let artifact = dist.join(ZIP_ASSET);
    if !artifact.is_file() {
        bail!(
            "{ZIP_ASSET} not found in {} - refusing to write a manifest",
            dist.display()
        );
    }

    let manifest = Manifest {
        version: version.to_string(),
        url: format!("https://github.com/{repo}/releases/download/{tag}/{ZIP_ASSET}"),
        sha256: sha256_file(&artifact)?,
        notes: notes.to_string(),
        released_at: unix_now(),
    };
    std::fs::write(&out, serde_json::to_string_pretty(&manifest)? + "\n")?;
    println!(
        "wrote {} ({ZIP_ASSET}, sha256={}...)",
        out.display(),
        &manifest.sha256[..16.min(manifest.sha256.len())]
    );
    Ok(())
}
