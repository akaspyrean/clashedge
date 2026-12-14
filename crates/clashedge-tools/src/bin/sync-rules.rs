//! Materialize the staged built-in rule set into the legacy Android app assets.
//!
//! Migrated from `scripts/android/sync-rules.ps1`: the rules are pinned in
//! `assets.lock.json` and staged by `prepare-assets`; this copies the YAML files
//! into `apps/android/app/src/main/assets/rules` so the Gradle build bundles them.

use anyhow::{bail, Result};
use clashedge_tools::Args;
use std::path::PathBuf;

fn main() -> Result<()> {
    let args = Args::parse()?;
    let root = PathBuf::from(args.get("root").unwrap_or("."));
    let source = root
        .join("build")
        .join("assets")
        .join("staging")
        .join("rules");
    let destination = args
        .get("dest")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("apps/android/app/src/main/assets/rules"));

    if !source.is_dir() {
        bail!(
            "staged rules not found: {} (run prepare-assets first)",
            source.display()
        );
    }
    std::fs::create_dir_all(&destination)?;
    let mut copied = 0;
    for entry in std::fs::read_dir(&source)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("yaml") {
            continue;
        }
        let target = destination.join(entry.file_name());
        std::fs::copy(&path, &target)?;
        copied += 1;
        println!("  copied {}", target.display());
    }
    println!(
        "Done. Android assets ready: {} ({copied} files)",
        destination.display()
    );
    Ok(())
}
