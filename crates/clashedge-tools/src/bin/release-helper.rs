use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use clashedge_tools::{sha256_file, Args};
use serde::Serialize;
use std::path::{Path, PathBuf};

const SUMS_FILE: &str = "SHA256SUMS";

/// A file is a downloadable release asset only if its name is a product asset.
/// Intermediate build tools, detached signatures and per-file checksums are not.
fn is_release_asset(name: &str) -> bool {
    if name == SUMS_FILE
        || name == "ClashEdge-inner.exe"
        || name.ends_with(".sha256")
        || name.ends_with(".sig")
    {
        return false;
    }
    name.starts_with("ClashEdge-")
        || matches!(
            name,
            "portable-manifest.json" | "portable-manifest.json.minisig"
        )
}

fn release_assets(dir: &Path) -> Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            if !is_file {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            is_release_asset(&name).then_some(name)
        })
        .collect();
    names.sort();
    Ok(names)
}

fn read_sums(path: &Path) -> Result<Vec<(String, String)>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (hash, name) = line
            .split_once("  ")
            .with_context(|| format!("malformed checksum line: {line}"))?;
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("malformed sha256 in checksum line: {hash}");
        }
        if name.is_empty() || name.contains(['/', '\\']) {
            bail!("unsafe file name in checksum file: {name}");
        }
        entries.push((hash.to_lowercase(), name.to_string()));
    }
    if entries.is_empty() {
        bail!("checksum file is empty: {}", path.display());
    }
    Ok(entries)
}

/// Returns the verified entries so callers can inspect asset names/hashes.
fn verify_sums(dir: &Path, sum_path: &Path) -> Result<Vec<(String, String)>> {
    let mut entries = read_sums(sum_path)?;
    let mut present = release_assets(dir)?;
    let mut covered: Vec<String> = entries.iter().map(|(_, name)| name.clone()).collect();
    covered.sort();
    if covered != present {
        present.sort();
        bail!("checksum asset set mismatch: covered={covered:?}, present={present:?}");
    }
    for (hash, name) in &entries {
        let actual = sha256_file(&dir.join(name))?;
        if actual != *hash {
            bail!("checksum mismatch for {name}: file says {hash}, actual {actual}");
        }
    }
    entries.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(entries)
}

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
            "usage: release-helper <mihomo-core-manifest|unwrap-minisig|minisign-pubkey|extract-inner|sha256sums|verify-sha256sums|validate-release> [options]"
        );
    }
    let command = argv.remove(0);
    let args = Args::parse_from(argv)?;
    match command.as_str() {
        "mihomo-core-manifest" => mihomo_core_manifest(&args),
        "unwrap-minisig" => unwrap_minisig(&args),
        "minisign-pubkey" => minisign_pubkey(&args),
        "extract-inner" => extract_inner(&args),
        "sha256sums" => sha256sums(&args),
        "verify-sha256sums" => verify_sums_command(&args),
        "validate-release" => validate_release(&args),
        other => bail!("unknown command: {other}"),
    }
}

fn sha256sums(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("dir")?);
    let out = PathBuf::from(args.get("out").unwrap_or(SUMS_FILE));
    let names = release_assets(&dir)?;
    if names.is_empty() {
        bail!("no release assets found in {}", dir.display());
    }
    let mut lines = Vec::with_capacity(names.len());
    for name in &names {
        lines.push(format!("{}  {name}", sha256_file(&dir.join(name))?));
    }
    std::fs::write(&out, lines.join("\n") + "\n")?;
    println!("wrote {} ({} assets)", out.display(), names.len());
    Ok(())
}

fn verify_sums_command(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("dir")?);
    let sum_path = dir.join(args.get("file").unwrap_or(SUMS_FILE));
    let entries = verify_sums(&dir, &sum_path)?;
    for (hash, name) in &entries {
        println!("  ok  {name}  {hash}");
    }
    println!("{} verified ({} assets)", sum_path.display(), entries.len());
    Ok(())
}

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

fn validate_release(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("release-dir")?);
    let zip_name = args.required("zip-name")?;
    let zip = dir.join(zip_name);
    if !zip.is_file() {
        bail!("Missing release artifact: {}", zip.display());
    }

    // One checksum file is the single source of truth for every uploaded asset.
    let entries = verify_sums(&dir, &dir.join(SUMS_FILE))?;
    let actual_zip = entries
        .iter()
        .find(|(_, name)| name == zip_name)
        .map(|(hash, _)| hash.clone())
        .context("ZIP is not covered by SHA256SUMS")?;
    if !entries
        .iter()
        .any(|(_, name)| name.starts_with("ClashEdge-android-") && name.ends_with(".apk"))
    {
        bail!("No Android APK covered by SHA256SUMS in {}", dir.display());
    }

    for (hash, name) in &entries {
        let mb = dir.join(name).metadata()?.len() as f64 / (1024.0 * 1024.0);
        println!("  artifact : {name} ({mb:.1} MB)  {hash}");
        if name.ends_with(".apk") && mb > 110.0 {
            bail!("APK SIZE REGRESSION: {name} is {mb:.1} MB (>110 MB limit)");
        }
    }

    // The update manifest is optional: a release without an update-signing key
    // ships no manifest, so clients fall back to manual download and refuse to
    // install any unverified package. When present it must describe the final
    // ZIP exactly.
    let manifest_path = dir.join("portable-manifest.json");
    if manifest_path.is_file() {
        let raw = std::fs::read_to_string(&manifest_path)?;
        let manifest: serde_json::Value = serde_json::from_str(&raw)?;
        let url = manifest["url"].as_str().unwrap_or("");
        if !url.ends_with(&format!("/{zip_name}")) {
            bail!("manifest url does not point at {zip_name}: {url}");
        }
        if manifest["sha256"].as_str().unwrap_or("") != actual_zip {
            bail!("manifest sha256 mismatch with actual zip");
        }
        let sig = dir.join("portable-manifest.json.minisig");
        if !sig.is_file() {
            bail!("manifest is present but portable-manifest.json.minisig is missing");
        }
        println!(
            "  manifest : v{} -> {url}",
            manifest["version"].as_str().unwrap_or("")
        );
    }

    println!("Release artifact dry-run validation passed:");
    println!(
        "  zip      : {zip_name} ({:.1} MB)",
        zip.metadata()?.len() as f64 / (1024.0 * 1024.0)
    );
    println!("  sha256   : {actual_zip}");
    println!("  assets   : {}", entries.len());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("clashedge-sums-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }

        fn sums(&self) {
            let args = Args::parse_from(vec![
                "--dir".into(),
                self.0.to_string_lossy().into_owned(),
                "--out".into(),
                self.0.join(SUMS_FILE).to_string_lossy().into_owned(),
            ])
            .unwrap();
            sha256sums(&args).unwrap();
        }

        fn sum_path(&self) -> PathBuf {
            self.0.join(SUMS_FILE)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn covers_only_product_assets() {
        let fx = Fixture::new();
        fx.write("ClashEdge-portable-win64.zip", b"zip");
        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"apk");
        fx.write("portable-manifest.json", b"{}");
        fx.write("ClashEdge-portable-win64.zip.sha256", b"per-file");
        fx.write("make-update-manifest.exe", b"tool");
        fx.sums();
        let text = std::fs::read_to_string(fx.sum_path()).unwrap();
        assert!(text.contains("  ClashEdge-portable-win64.zip\n"));
        assert!(text.contains("  ClashEdge-android-1.0.0-arm64-v8a.apk\n"));
        assert!(text.contains("  portable-manifest.json\n"));
        assert!(!text.contains(".sha256"));
        assert!(!text.contains("make-update-manifest.exe"));
    }

    #[test]
    fn detects_tampering_and_missing_or_new_assets() {
        let fx = Fixture::new();
        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"apk");
        fx.sums();
        let entries = verify_sums(&fx.0, &fx.sum_path()).unwrap();
        assert_eq!(entries.len(), 1);

        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"tampered");
        assert!(verify_sums(&fx.0, &fx.sum_path()).is_err());

        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"apk");
        assert!(verify_sums(&fx.0, &fx.sum_path()).is_ok());

        fx.write("ClashEdge-desktop-1.0.0.dmg", b"dmg");
        assert!(verify_sums(&fx.0, &fx.sum_path()).is_err());
    }

    #[test]
    fn rejects_unsafe_checksum_lines() {
        let fx = Fixture::new();
        fx.write(
            SUMS_FILE,
            format!("{}  ../escape\n", "a".repeat(64)).as_bytes(),
        );
        assert!(read_sums(&fx.sum_path()).is_err());

        fx.write(SUMS_FILE, b"not-a-hash  ClashEdge-x.zip\n");
        assert!(read_sums(&fx.sum_path()).is_err());
    }
}
