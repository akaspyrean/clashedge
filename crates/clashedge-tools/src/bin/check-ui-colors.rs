//! Reject colour literals in the shared UI views/components.
//!
//! Views and components may only reference `--ce-*` design tokens, never hex or
//! `rgb()/rgba()` literals: a literal bypasses the light/dark theme and breaks
//! the single palette. Migrated from the colour check in `quality.ps1`.

use anyhow::{bail, Result};
use clashedge_tools::Args;
use regex::Regex;
use std::path::{Path, PathBuf};

fn main() -> Result<()> {
    let args = Args::parse()?;
    let root = PathBuf::from(args.get("root").unwrap_or("."));
    let source = root.join("shared/ui/src");
    let literal = Regex::new(r"#[0-9a-fA-F]{3}([0-9a-fA-F]{3}([0-9a-fA-F]{2})?)?\b|\brgba?\(")?;

    let mut files: Vec<PathBuf> = Vec::new();
    collect(&source.join("views"), &mut files)?;
    collect(&source.join("components"), &mut files)?;
    files.push(source.join("App.vue"));

    let mut hits = 0usize;
    for file in files {
        if file.to_string_lossy().ends_with(".spec.ts") {
            continue;
        }
        let text = std::fs::read_to_string(&file)?;
        for (index, line) in text.lines().enumerate() {
            if literal.is_match(line) {
                hits += 1;
                println!(
                    "{}:{}: {}",
                    file.strip_prefix(&root).unwrap_or(&file).display(),
                    index + 1,
                    line.trim()
                );
            }
        }
    }
    if hits > 0 {
        bail!("{hits} colour literal(s) found in views/components; use --ce-* tokens");
    }
    println!("check-ui-colors: OK (no colour literals)");
    Ok(())
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect(&path, files)?;
            continue;
        }
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("vue") | Some("ts") => files.push(path),
            _ => {}
        }
    }
    Ok(())
}
