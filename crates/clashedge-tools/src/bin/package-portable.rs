//! Assemble, validate and archive the ClashEdge portable package.
//!
//! Migrated from `scripts/windows/build-portable.ps1`. The output layout and
//! the stable ZIP name are part of the updater protocol, so they are unchanged:
//!
//! ```text
//! <out>/ClashEdge.exe                 Rust launcher
//! <out>/App/ClashEdge/ClashEdge.exe   Tauri app
//! <out>/App/ClashEdge/sidecar/        mihomo core + wintun.dll
//! <out>/App/DefaultData/              factory defaults
//! <out>/Data/                        pre-seeded user data
//! <out>/Other/                       help + licenses
//! <zip>                              single-file distributable (stable name)
//! ```
//!
//! It also performs the absolute-path leak scan that guarantees the package is
//! relocatable, so packaging has no hidden step left in PowerShell.

use anyhow::{bail, Context, Result};
use clashedge_tools::{sha256_file, Args};
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};

const ZIP_NAME: &str = "ClashEdge-portable-win64.zip";
const MIN_RELEASE_EXE_BYTES: u64 = 5 * 1024 * 1024;

fn main() -> Result<()> {
    let args = Args::parse()?;
    let root = PathBuf::from(args.required("root")?);
    let release_exe = args
        .get("release-exe")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("apps/windows/src-tauri/target/release/ClashEdge.exe"));
    let launcher_exe = args
        .get("launcher-exe")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("apps/windows/src-tauri/target/release/clash-edge-launcher.exe")
        });
    let assets = args
        .get("assets")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("build/assets/staging"));
    let template = args
        .get("template")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("packaging/windows/portable"));
    let out = args
        .get("out")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("release/portable-out"));
    let zip_path = args
        .get("zip")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("release").join(ZIP_NAME));

    package(
        &root,
        &release_exe,
        &launcher_exe,
        &assets,
        &template,
        &out,
        &zip_path,
    )
}

#[allow(clippy::too_many_arguments)]
fn package(
    root: &Path,
    release_exe: &Path,
    launcher_exe: &Path,
    assets: &Path,
    template: &Path,
    out: &Path,
    zip_path: &Path,
) -> Result<()> {
    if !release_exe.is_file() {
        bail!(
            "Missing release binary: {} (run the Tauri build first)",
            release_exe.display()
        );
    }
    let release_len = fs::metadata(release_exe)?.len();
    if release_len < MIN_RELEASE_EXE_BYTES {
        bail!(
            "Release binary looks like a stale launcher stub ({release_len} B < {MIN_RELEASE_EXE_BYTES} B): {}",
            release_exe.display()
        );
    }
    if !launcher_exe.is_file() {
        bail!("Missing launcher binary: {}", launcher_exe.display());
    }

    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    let app_dir = out.join("App").join("ClashEdge");
    let sidecar = app_dir.join("sidecar");
    fs::create_dir_all(&sidecar)?;
    fs::create_dir_all(out.join("Data"))?;
    fs::create_dir_all(out.join("App").join("DefaultData"))?;

    // 1. Root launcher + inner Tauri app.
    fs::copy(launcher_exe, out.join("ClashEdge.exe"))?;
    fs::copy(release_exe, app_dir.join("ClashEdge.exe"))?;

    // 2. Sidecars staged by the asset preparation (hashes pinned in assets.lock.json).
    let mihomo = assets.join("mihomo").join("clash-edge-core.exe");
    let wintun = assets.join("wintun").join("wintun.dll");
    if !mihomo.is_file() || !wintun.is_file() {
        bail!(
            "Missing staged sidecar(s): {} / {} - run the asset preparation first",
            mihomo.display(),
            wintun.display()
        );
    }
    fs::copy(&mihomo, sidecar.join("mihomo-win64.exe"))?;
    fs::copy(&wintun, sidecar.join("wintun.dll"))?;

    // 3. Default data + pre-seeded user data.
    let template_default = template.join("App").join("DefaultData");
    copy_dir(&template_default, &out.join("App").join("DefaultData"))?;
    copy_dir(&template_default, &out.join("Data"))?;
    fs::copy(&wintun, out.join("App/DefaultData/wintun.dll"))?;
    fs::copy(&wintun, out.join("Data/wintun.dll"))?;

    let staged_rules = assets.join("rules");
    if staged_rules.is_dir() {
        copy_dir(&staged_rules, &out.join("App/DefaultData/rules"))?;
        copy_dir(&staged_rules, &out.join("Data/rules"))?;
    }
    for name in ["GeoIP.dat", "GeoSite.dat", "Country.mmdb"] {
        let source = assets.join("geodata").join(name);
        fs::copy(&source, out.join("App/DefaultData").join(name))
            .with_context(|| format!("copy geodata {}", source.display()))?;
        fs::copy(&source, out.join("Data").join(name))?;
    }

    // 4. Help + licenses.
    copy_dir(&template.join("Other"), &out.join("Other"))?;
    write_licenses(root, out)?;

    // 5. Invariants the layout depends on.
    let required = [
        (
            out.join("ClashEdge.exe"),
            "root Rust launcher ClashEdge.exe",
        ),
        (app_dir.join("ClashEdge.exe"), "inner Tauri app"),
        (sidecar.join("mihomo-win64.exe"), "mihomo core"),
        (sidecar.join("wintun.dll"), "TUN driver"),
        (
            out.join("App/DefaultData/wintun.dll"),
            "DefaultData TUN driver",
        ),
        (out.join("App/DefaultData/GeoIP.dat"), "DefaultData GeoIP"),
        (
            out.join("App/DefaultData/GeoSite.dat"),
            "DefaultData GeoSite",
        ),
        (
            out.join("App/DefaultData/Country.mmdb"),
            "DefaultData Country",
        ),
        (out.join("Data"), "Data directory"),
        (out.join("Other/Help/README.md"), "Other/Help/README.md"),
        (out.join("Other/Licenses/GPL-3.0.txt"), "GPL-3.0 text"),
        (
            out.join("Other/Licenses/MIHOMO-SOURCE.txt"),
            "mihomo source notice",
        ),
    ];
    for (path, label) in &required {
        if !path.exists() {
            bail!(
                "Post-assembly validation failed: missing {label} at {}",
                path.display()
            );
        }
    }
    let root_len = fs::metadata(out.join("ClashEdge.exe"))?.len();
    if root_len >= MIN_RELEASE_EXE_BYTES {
        bail!(
            "Post-assembly validation failed: root ClashEdge.exe is {root_len} B - expected the small launcher"
        );
    }
    println!(
        "Post-assembly validation passed: {} invariants OK.",
        required.len()
    );

    // 6. Relocatability scan.
    let leaks = scan_absolute_paths(root, out)?;
    if !leaks.is_empty() {
        for leak in &leaks {
            eprintln!("  {leak}");
        }
        bail!("Absolute-path leak scan FAILED - portable is not relocatable");
    }
    println!("Path scan OK: package is relocatable.");

    // 7. Single-file distributable with a top-level ClashEdge/ folder.
    if let Some(parent) = zip_path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_zip(out, zip_path)?;
    let zip_len = fs::metadata(zip_path)?.len();
    println!(
        "  {:.1} MB  {}",
        zip_len as f64 / (1024.0 * 1024.0),
        zip_path.display()
    );

    let sha = sha256_file(zip_path)?;
    let sha_file = zip_path.with_extension("zip.sha256");
    let name = zip_path.file_name().unwrap_or_default().to_string_lossy();
    fs::write(&sha_file, format!("{sha}  {name}\n"))?;
    println!("  SHA256: {sha}");
    Ok(())
}

fn copy_dir(source: &Path, destination: &Path) -> Result<()> {
    if !source.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let to = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn write_licenses(root: &Path, out: &Path) -> Result<()> {
    let licenses = out.join("Other").join("Licenses");
    fs::create_dir_all(&licenses)?;
    fs::copy(root.join("LICENSE"), licenses.join("ClashEdge-MIT.txt"))?;
    fs::copy(
        root.join("THIRD_PARTY_NOTICES.md"),
        licenses.join("THIRD_PARTY_NOTICES.md"),
    )?;
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("assets.lock.json"))?)?;
    let mihomo = lock["assets"]
        .as_array()
        .and_then(|assets| assets.iter().find(|asset| asset["name"] == "mihomo"))
        .context("mihomo asset missing from assets.lock.json")?;
    let text = format!(
        "mihomo (GPL-3.0) - bundled unmodified as App/ClashEdge/sidecar/mihomo-win64.exe\n\
         Version        : {}\n\
         Binary release : {}\n\
         Binary SHA-256 : {}\n\
         Source code    : https://github.com/MetaCubeX/mihomo/tree/v{}\n\
         License text   : GPL-3.0.txt (this folder)\n",
        mihomo["version"].as_str().unwrap_or(""),
        mihomo["url"].as_str().unwrap_or(""),
        mihomo["extracted_sha256"].as_str().unwrap_or(""),
        mihomo["version"].as_str().unwrap_or(""),
    );
    fs::write(licenses.join("MIHOMO-SOURCE.txt"), text)?;
    Ok(())
}

fn write_zip(source_dir: &Path, zip_path: &Path) -> Result<()> {
    let file = fs::File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    add_zip_entries(&mut writer, source_dir, source_dir, options)?;
    writer.finish()?;
    Ok(())
}

fn add_zip_entries(
    writer: &mut zip::ZipWriter<fs::File>,
    root: &Path,
    current: &Path,
    options: zip::write::SimpleFileOptions,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(current)?.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let relative = path.strip_prefix(root)?;
        let name = format!(
            "ClashEdge/{}",
            relative.to_string_lossy().replace('\\', "/")
        );
        if entry.file_type()?.is_dir() {
            writer.add_directory(format!("{name}/"), options)?;
            add_zip_entries(writer, root, &path, options)?;
        } else {
            writer.start_file(name, options)?;
            let mut file = fs::File::open(&path)?;
            std::io::copy(&mut file, writer)?;
        }
    }
    Ok(())
}

/// Port of `scan-portable-paths.ps1`: rejects build-machine absolute paths in the
/// packaged tree so the portable keeps working from any drive or folder.
fn scan_absolute_paths(repo_root: &Path, out: &Path) -> Result<Vec<String>> {
    let mut dev_patterns: Vec<String> = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            dev_patterns.push(profile.to_lowercase());
        }
    }
    dev_patterns.push(repo_root.to_string_lossy().to_lowercase());

    let cargo_registry = Regex::new(r"[A-Za-z]:\\Users\\[^\\]+\\\.cargo\\registry\\src\\[^\\]+\\")?;
    let absolute = Regex::new(r"(^|[^A-Za-z0-9/:])[A-Za-z]:[\\/]")?;
    let format_spec = Regex::new(r"%[sSdD]%|%\{")?;
    let printf_value = Regex::new(r"%[sSxXoOdDeEfFgG]:")?;
    let env_var = Regex::new(r"%\w+%")?;

    let text_ext: [&str; 20] = [
        "json", "toml", "cfg", "config", "ini", "conf", "yaml", "yml", "xml", "txt", "md", "log",
        "env", "rs", "ps1", "html", "js", "css", "ts", "tsx",
    ];

    let mut failures = Vec::new();
    for file in walk_files(out)? {
        let relative = file
            .strip_prefix(out)
            .unwrap_or(&file)
            .display()
            .to_string();
        let bytes = fs::read(&file)?;
        // PowerShell's ASCII decoding maps every byte; lossy UTF-8 keeps the
        // ASCII path fragments intact while never failing on binaries.
        let ascii = String::from_utf8_lossy(&bytes);
        let normalized = cargo_registry
            .replace_all(&ascii, "<cargo-registry>\\")
            .to_lowercase();
        for pattern in &dev_patterns {
            if normalized.contains(pattern) {
                failures.push(format!(
                    "dev source path: {relative}  (matched '{pattern}')"
                ));
            }
        }

        let extension = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !text_ext.contains(&extension.as_str()) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            if line.is_empty() || env_var.is_match(line) {
                continue;
            }
            if format_spec.is_match(line) {
                continue;
            }
            if absolute.is_match(line) && !printf_value.is_match(line) {
                failures.push(format!("absolute path: {relative} :: {}", line.trim()));
            }
        }
    }
    Ok(failures)
}

fn walk_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&directory)?.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    Ok(files)
}
