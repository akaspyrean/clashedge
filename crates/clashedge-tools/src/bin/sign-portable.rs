//! Authenticode-sign the binaries inside an already built portable ZIP.
//!
//! Merged from `scripts/windows/{codesign,sign-portable}.ps1`. Release CI builds
//! the ZIP in an unprivileged job and signs it here, in the publish job that is
//! the only one holding signing secrets. The archive is re-packed with the same
//! layout (`ClashEdge/` top-level folder) and its SHA256 file is rewritten.
//!
//! Signing itself is delegated to the Windows SDK `signtool.exe`: no signing
//! algorithm is re-implemented here.

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use clashedge_tools::{sha256_file, zip_directory_with_prefix, Args};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const ZIP_TOP: &str = "ClashEdge";

fn main() -> Result<()> {
    let args = Args::parse()?;
    let zip_path = PathBuf::from(args.required("zip")?);
    let allow_unsigned = args.flag("allow-unsigned");
    if !zip_path.is_file() {
        bail!("ZIP not found: {}", zip_path.display());
    }

    let pfx_base64 = std::env::var("WINDOWS_CODESIGN_PFX_BASE64").unwrap_or_default();
    if pfx_base64.trim().is_empty() {
        if allow_unsigned {
            println!("  [WARN] No signing certificate configured - ZIP left unsigned (--allow-unsigned).");
            return Ok(());
        }
        bail!(
            "No signing certificate configured (WINDOWS_CODESIGN_PFX_BASE64 is empty). \
             Release builds must be Authenticode-signed; pass --allow-unsigned only for local dev."
        );
    }

    let signtool = find_signtool()?;
    let work = std::env::temp_dir().join(format!(
        "clashedge-sign-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&work)?;

    let outcome = (|| -> Result<()> {
        let pfx = work.join("cert.pfx");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(pfx_base64.trim())
            .context("decode WINDOWS_CODESIGN_PFX_BASE64")?;
        std::fs::write(&pfx, bytes)?;

        let unpacked = work.join("unpacked");
        extract_zip(&zip_path, &unpacked)?;
        let top = single_top_dir(&unpacked)?;
        let launcher = top.join("ClashEdge.exe");
        let inner = top.join("App").join("ClashEdge").join("ClashEdge.exe");
        for file in [&launcher, &inner] {
            if !file.is_file() {
                bail!("Missing in ZIP: {}", file.display());
            }
        }

        sign(&signtool, &pfx, &launcher)?;
        sign(&signtool, &pfx, &inner)?;

        std::fs::remove_file(&zip_path)?;
        zip_directory_with_prefix(&top, &zip_path, ZIP_TOP)?;
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&work);
    outcome?;

    let sha = sha256_file(&zip_path)?;
    let name = zip_path.file_name().unwrap_or_default().to_string_lossy();
    std::fs::write(
        format!("{}.sha256", zip_path.display()),
        format!("{sha}  {name}\n"),
    )?;
    println!(
        "Signed and re-packed: {} (SHA256 {sha})",
        zip_path.display()
    );
    Ok(())
}

fn find_signtool() -> Result<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("signtool.exe");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let kits_root = std::env::var("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(r"C:\Program Files (x86)"))
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&kits_root) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("x64").join("signtool.exe");
            if candidate.is_file() {
                candidates.push(candidate);
            }
        }
    }
    candidates.sort();
    candidates
        .pop()
        .context("signtool.exe not found (Windows SDK required for code signing)")
}

fn sign(signtool: &Path, pfx: &Path, target: &Path) -> Result<()> {
    println!("==> Authenticode signing {}", target.display());
    let password = std::env::var("WINDOWS_CODESIGN_PFX_PASSWORD").unwrap_or_default();
    let status = Command::new(signtool)
        .arg("sign")
        .arg("/f")
        .arg(pfx)
        .arg("/p")
        .arg(password)
        .arg("/fd")
        .arg("SHA256")
        .arg("/tr")
        .arg("http://timestamp.digicert.com")
        .arg("/td")
        .arg("SHA256")
        .arg(target)
        .status()
        .context("run signtool")?;
    if !status.success() {
        bail!(
            "signtool failed for {} (exit {:?})",
            target.display(),
            status.code()
        );
    }
    // The release certificate is self-signed, so an untrusted root is expected;
    // a missing or broken signature is not.
    let subject = clashedge_tools::authenticode::signer_subject_allow_untrusted(target)?;
    println!("    signer: {subject}");
    Ok(())
}

fn extract_zip(zip_path: &Path, destination: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    std::fs::create_dir_all(destination)?;
    let root = std::path::absolute(destination)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry
            .name()
            .map(|name| name.to_string())
            .unwrap_or_default();
        let Some(relative) = entry.enclosed_name() else {
            bail!("ZIP entry escapes destination: {name}");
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

fn single_top_dir(root: &Path) -> Result<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)?
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|entry| entry.path())
        .collect();
    if dirs.len() != 1 {
        bail!(
            "Unexpected ZIP layout: expected one top-level folder, found {}",
            dirs.len()
        );
    }
    Ok(dirs.remove(0))
}
