use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use clashedge_tools::{sha256_file, Args};
use std::path::{Path, PathBuf};

const SUMS_FILE: &str = "SHA256SUMS";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AndroidMode {
    Signed,
    Unsigned,
}

impl AndroidMode {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "signed" => Ok(Self::Signed),
            "unsigned" => Ok(Self::Unsigned),
            other => bail!("invalid --android-mode {other:?}; expected signed or unsigned"),
        }
    }

    fn apk_kind(self) -> &'static str {
        match self {
            Self::Signed => "android-apk",
            Self::Unsigned => "android-apk-unsigned",
        }
    }

    fn allows_kind(self, kind: &str) -> bool {
        match self {
            Self::Signed => matches!(kind, "android-apk" | "android-aab"),
            Self::Unsigned => matches!(kind, "android-apk-unsigned" | "android-aab-unsigned"),
        }
    }
}

struct ReleaseExpectation {
    version: String,
    android_mode: AndroidMode,
    abis: Vec<String>,
}

impl ReleaseExpectation {
    fn from_args(args: &Args) -> Result<Self> {
        let version = args.required("version")?.to_string();
        clashedge_tools::release_asset_name("windows-portable", &version, None)?;
        let android_mode = AndroidMode::parse(args.required("android-mode")?)?;
        Ok(Self {
            version,
            android_mode,
            abis: clashedge_tools::release_android_abis()?,
        })
    }
}

fn expected_release_asset_names(expectation: &ReleaseExpectation) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for kind in clashedge_tools::release_asset_kinds()? {
        if kind.starts_with("android-") {
            if !expectation.android_mode.allows_kind(&kind) {
                continue;
            }
            for abi in &expectation.abis {
                names.push(clashedge_tools::release_asset_name(
                    &kind,
                    &expectation.version,
                    Some(abi),
                )?);
            }
        } else {
            names.push(clashedge_tools::release_asset_name(
                &kind,
                &expectation.version,
                None,
            )?);
        }
    }
    Ok(names)
}

fn release_assets(dir: &Path, expectation: &ReleaseExpectation) -> Result<Vec<String>> {
    let expected = expected_release_asset_names(expectation)?;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == SUMS_FILE || name.ends_with(".sha256") || name.ends_with(".sig") {
            continue;
        }
        if matches!(
            name.as_str(),
            "portable-manifest.json" | "portable-manifest.json.minisig"
        ) {
            names.push(name);
            continue;
        }
        let Some(kind) = clashedge_tools::release_asset_kind(&name)? else {
            continue;
        };
        if !expected.iter().any(|allowed| allowed == &name) {
            bail!(
                "unexpected release asset for version {} in {:?} release: {name} ({kind})",
                expectation.version,
                expectation.android_mode
            );
        }
        names.push(name);
    }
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

fn verify_sums(
    dir: &Path,
    sum_path: &Path,
    expectation: &ReleaseExpectation,
) -> Result<Vec<(String, String)>> {
    let mut entries = read_sums(sum_path)?;
    let mut present = release_assets(dir, expectation)?;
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

fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        bail!(
            "usage: release-helper <extract-inner|sha256sums|verify-sha256sums|unwrap-minisig|validate-release|list-assets> [options]"
        );
    }
    let command = argv.remove(0);
    let args = Args::parse_from(argv)?;
    match command.as_str() {
        "extract-inner" => extract_inner(&args),
        "sha256sums" => sha256sums(&args),
        "verify-sha256sums" => verify_sums_command(&args),
        "unwrap-minisig" => unwrap_minisig(&args),
        "validate-release" => validate_release(&args),
        "list-assets" => list_assets_command(&args),
        other => bail!("unknown command: {other}"),
    }
}

fn list_assets_command(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("dir")?);
    let expectation = ReleaseExpectation::from_args(args)?;
    for name in release_assets(&dir, &expectation)? {
        println!("{name}");
    }
    Ok(())
}

fn unwrap_minisig(args: &Args) -> Result<()> {
    let input = PathBuf::from(args.required("in")?);
    let output = PathBuf::from(args.required("out")?);
    let raw = std::fs::read(&input).with_context(|| format!("read {}", input.display()))?;
    let signature = decode_tauri_signature(&raw)
        .with_context(|| format!("invalid signature file {}", input.display()))?;
    std::fs::write(&output, signature).with_context(|| format!("write {}", output.display()))?;
    println!("wrote {} (Minisign signature)", output.display());
    Ok(())
}

fn decode_tauri_signature(raw: &[u8]) -> Result<String> {
    let outer = std::str::from_utf8(raw).context("signature file is not UTF-8 text")?;
    let compact: String = outer.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        bail!("signature file is empty");
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(compact.as_bytes())
        .context("signature is not valid Base64")?;
    let decoded = String::from_utf8(decoded).context("decoded signature is not UTF-8 text")?;
    let normalized = decoded.replace("\r\n", "\n").replace('\r', "\n");
    let text = normalized.trim_end_matches('\n');
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() != 4 {
        bail!(
            "decoded signature must contain exactly 4 Minisign lines, found {}",
            lines.len()
        );
    }
    if !lines[0].starts_with("untrusted comment: ") {
        bail!("decoded signature has no Minisign untrusted comment");
    }
    minisign_verify::Signature::decode(text)
        .map_err(|error| anyhow!("decoded signature is not a valid Minisign signature: {error}"))?;
    Ok(format!("{text}\n"))
}

fn sha256sums(args: &Args) -> Result<()> {
    let dir = PathBuf::from(args.required("dir")?);
    let out = PathBuf::from(args.get("out").unwrap_or(SUMS_FILE));
    let expectation = ReleaseExpectation::from_args(args)?;
    let names = release_assets(&dir, &expectation)?;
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
    let expectation = ReleaseExpectation::from_args(args)?;
    let entries = verify_sums(&dir, &sum_path, &expectation)?;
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
    let expectation = ReleaseExpectation::from_args(args)?;
    let expected_zip = clashedge_tools::portable_zip_name(&expectation.version)?;
    if zip_name != expected_zip {
        bail!(
            "ZIP name {zip_name} does not match version {} (expected {expected_zip})",
            expectation.version
        );
    }
    let zip = dir.join(zip_name);
    if !zip.is_file() {
        bail!("Missing release artifact: {}", zip.display());
    }

    let entries = verify_sums(&dir, &dir.join(SUMS_FILE), &expectation)?;
    let actual_zip = entries
        .iter()
        .find(|(_, name)| name == zip_name)
        .map(|(hash, _)| hash.clone())
        .context("ZIP is not covered by SHA256SUMS")?;
    let mut has_android_apk = false;
    for (_, name) in &entries {
        if clashedge_tools::release_asset_kind(name)?.as_deref()
            == Some(expectation.android_mode.apk_kind())
        {
            has_android_apk = true;
        }
    }
    if !has_android_apk {
        bail!("No Android APK covered by SHA256SUMS in {}", dir.display());
    }

    for (hash, name) in &entries {
        let mb = dir.join(name).metadata()?.len() as f64 / (1024.0 * 1024.0);
        println!("  artifact : {name} ({mb:.1} MB)  {hash}");
        if name.ends_with(".apk") && mb > 110.0 {
            bail!("APK SIZE REGRESSION: {name} is {mb:.1} MB (>110 MB limit)");
        }
    }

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

        fn sums(&self, expectation: &ReleaseExpectation) {
            let args = Args::parse_from(vec![
                "--dir".into(),
                self.0.to_string_lossy().into_owned(),
                "--out".into(),
                self.0.join(SUMS_FILE).to_string_lossy().into_owned(),
                "--version".into(),
                expectation.version.clone(),
                "--android-mode".into(),
                match expectation.android_mode {
                    AndroidMode::Signed => "signed".into(),
                    AndroidMode::Unsigned => "unsigned".into(),
                },
            ])
            .unwrap();
            sha256sums(&args).unwrap();
        }

        fn sum_path(&self) -> PathBuf {
            self.0.join(SUMS_FILE)
        }
    }

    fn signed(version: &str) -> ReleaseExpectation {
        ReleaseExpectation {
            version: version.to_string(),
            android_mode: AndroidMode::Signed,
            abis: clashedge_tools::release_android_abis().unwrap(),
        }
    }

    fn unsigned(version: &str) -> ReleaseExpectation {
        ReleaseExpectation {
            android_mode: AndroidMode::Unsigned,
            ..signed(version)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn covers_only_current_version_assets_for_the_signing_mode() {
        let fx = Fixture::new();
        let expectation = signed("1.0.0");
        let zip = clashedge_tools::portable_zip_name("1.0.0").unwrap();
        let apk =
            clashedge_tools::release_asset_name("android-apk", "1.0.0", Some("arm64-v8a")).unwrap();
        fx.write(&zip, b"zip");
        fx.write(&apk, b"apk");
        fx.write("portable-manifest.json", b"{}");
        fx.write(&format!("{zip}.sha256"), b"per-file");
        fx.write("ClashEdge-portable-win64.zip", b"stale");
        fx.write("make-update-manifest.exe", b"tool");
        fx.sums(&expectation);
        let text = std::fs::read_to_string(fx.sum_path()).unwrap();
        assert!(text.contains(&format!("  {zip}\n")));
        assert!(text.contains(&format!("  {apk}\n")));
        assert!(text.contains("  portable-manifest.json\n"));
        assert!(!text.contains(".sha256"));
        assert!(!text.contains("make-update-manifest.exe"));
        let assets = release_assets(&fx.0, &expectation).unwrap();
        assert_eq!(assets, vec![apk, zip, "portable-manifest.json".to_string()]);
    }

    #[test]
    fn rejects_stale_version_unknown_abi_and_mixed_signing_state() {
        let fx = Fixture::new();
        let expectation = signed("1.0.0");

        let stale = clashedge_tools::release_asset_name("linux-deb", "0.9.0", None).unwrap();
        fx.write(&stale, b"deb");
        assert!(release_assets(&fx.0, &expectation).is_err());
        std::fs::remove_file(fx.0.join(&stale)).unwrap();

        let unknown_abi = "ClashEdge-android-1.0.0-x86_64.apk";
        fx.write(unknown_abi, b"apk");
        assert!(release_assets(&fx.0, &expectation).is_err());
        std::fs::remove_file(fx.0.join(unknown_abi)).unwrap();

        let unsigned_apk =
            clashedge_tools::release_asset_name("android-apk-unsigned", "1.0.0", Some("arm64-v8a"))
                .unwrap();
        fx.write(&unsigned_apk, b"apk");
        assert!(release_assets(&fx.0, &expectation).is_err());
        assert!(release_assets(&fx.0, &unsigned("1.0.0")).is_ok());
        assert!(release_assets(&fx.0, &expectation).is_err());
    }

    #[test]
    fn detects_tampering_and_missing_or_new_assets() {
        let fx = Fixture::new();
        let expectation = signed("1.0.0");
        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"apk");
        fx.sums(&expectation);
        let entries = verify_sums(&fx.0, &fx.sum_path(), &expectation).unwrap();
        assert_eq!(entries.len(), 1);

        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"tampered");
        assert!(verify_sums(&fx.0, &fx.sum_path(), &expectation).is_err());

        fx.write("ClashEdge-android-1.0.0-arm64-v8a.apk", b"apk");
        assert!(verify_sums(&fx.0, &fx.sum_path(), &expectation).is_ok());

        let dmg = clashedge_tools::release_asset_name("macos-dmg", "1.0.0", None).unwrap();
        fx.write(&dmg, b"dmg");
        assert!(verify_sums(&fx.0, &fx.sum_path(), &expectation).is_err());
    }

    #[test]
    fn validate_release_binds_version_signing_mode_and_zip() {
        let fx = Fixture::new();
        let expectation = signed("1.0.0");
        let zip = clashedge_tools::portable_zip_name("1.0.0").unwrap();
        fx.write(&zip, b"zip");
        let apk =
            clashedge_tools::release_asset_name("android-apk", "1.0.0", Some("arm64-v8a")).unwrap();
        fx.write(&apk, b"apk");
        fx.sums(&expectation);

        let validate = |zip_name: &str, mode: &str| {
            let args = Args::parse_from(vec![
                "--release-dir".into(),
                fx.0.to_string_lossy().into_owned(),
                "--zip-name".into(),
                zip_name.into(),
                "--version".into(),
                "1.0.0".into(),
                "--android-mode".into(),
                mode.into(),
            ])
            .unwrap();
            validate_release(&args)
        };
        validate(&zip, "signed").unwrap();
        assert!(validate("ClashEdge-desktop-0.9.0-win64.zip", "signed").is_err());
        assert!(validate(&zip, "unsigned").is_err());

        let fx_aab = Fixture::new();
        fx_aab.write(&zip, b"zip");
        let aab =
            clashedge_tools::release_asset_name("android-aab-unsigned", "1.0.0", Some("arm64-v8a"))
                .unwrap();
        fx_aab.write(&aab, b"aab");
        fx_aab.sums(&unsigned("1.0.0"));
        let args = Args::parse_from(vec![
            "--release-dir".into(),
            fx_aab.0.to_string_lossy().into_owned(),
            "--zip-name".into(),
            zip.clone(),
            "--version".into(),
            "1.0.0".into(),
            "--android-mode".into(),
            "unsigned".into(),
        ])
        .unwrap();
        assert!(validate_release(&args).is_err());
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

    // shared with the client verifier tests. Never a production key.
    const TEST_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const TEST_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==\n";
    const TEST_MESSAGE: &[u8] = b"test";

    fn wrap(bytes: &[u8]) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .encode(bytes)
            .into_bytes()
    }

    fn unwrap_paths(input: &Path, output: &Path) -> Result<()> {
        let args = Args::parse_from(vec![
            "--in".into(),
            input.to_string_lossy().into_owned(),
            "--out".into(),
            output.to_string_lossy().into_owned(),
        ])?;
        unwrap_minisig(&args)
    }

    #[test]
    fn unwraps_a_valid_tauri_signature_for_the_client_verifier() {
        let fx = Fixture::new();
        let input = fx.write("portable-manifest.json.sig", &wrap(TEST_SIG.as_bytes()));
        let output = fx.0.join("portable-manifest.json.minisig");
        unwrap_paths(&input, &output).unwrap();

        let text = std::fs::read_to_string(&output).unwrap();
        assert_eq!(text, TEST_SIG);
        let key = minisign_verify::PublicKey::from_base64(TEST_PUBKEY).unwrap();
        let signature = minisign_verify::Signature::decode(&text).unwrap();
        key.verify(TEST_MESSAGE, &signature, false)
            .expect("the unwrapped signature must verify with the client's parser");
    }

    #[test]
    fn accepts_wrapped_and_crlf_base64() {
        let fx = Fixture::new();
        let crlf = TEST_SIG.replace('\n', "\r\n");
        let encoded = base64::engine::general_purpose::STANDARD.encode(crlf.as_bytes());
        let wrapped = encoded
            .as_bytes()
            .chunks(40)
            .map(|chunk| format!("{}\n", std::str::from_utf8(chunk).unwrap()))
            .collect::<String>();
        let input = fx.write("wrapped.sig", wrapped.as_bytes());
        let output = fx.0.join("wrapped.minisig");
        unwrap_paths(&input, &output).unwrap();
        assert_eq!(std::fs::read_to_string(&output).unwrap(), TEST_SIG);
    }

    #[test]
    fn rejects_invalid_base64_without_writing_output() {
        let fx = Fixture::new();
        for (index, body) in [b"not base64!!!".as_slice(), b"@@@@", b"AA=A"]
            .iter()
            .enumerate()
        {
            let input = fx.write(&format!("bad-{index}.sig"), body);
            let output = fx.0.join(format!("bad-{index}.minisig"));
            assert!(
                unwrap_paths(&input, &output).is_err(),
                "must reject {body:?}"
            );
            assert!(!output.exists(), "no output may be written for {body:?}");
        }
    }

    #[test]
    fn rejects_corrupted_or_non_minisign_payloads() {
        let fx = Fixture::new();
        let cases: &[&[u8]] = &[
            b"hello",
            b"untrusted comment: x\nonly one line\n",
            b"untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB\n",
            b"\xff\xfe\xfd",
        ];
        for (index, case) in cases.iter().enumerate() {
            let input = fx.write(&format!("corrupt-{index}.sig"), &wrap(case));
            let output = fx.0.join(format!("corrupt-{index}.minisig"));
            assert!(
                unwrap_paths(&input, &output).is_err(),
                "corrupted payload must be rejected: {case:?}"
            );
            assert!(!output.exists());
        }
    }

    #[test]
    fn rejects_empty_signature_files() {
        let fx = Fixture::new();
        for (index, body) in [b"".as_slice(), b" \r\n\t"].iter().enumerate() {
            let input = fx.write(&format!("empty-{index}.sig"), body);
            let output = fx.0.join(format!("empty-{index}.minisig"));
            assert!(unwrap_paths(&input, &output).is_err());
            assert!(!output.exists());
        }
    }

    #[test]
    fn reports_input_and_output_file_errors() {
        let fx = Fixture::new();
        let input = fx.write("valid.sig", &wrap(TEST_SIG.as_bytes()));

        let missing_input = fx.0.join("missing.sig");
        assert!(unwrap_paths(&missing_input, &fx.0.join("unused.minisig")).is_err());

        let dir_output = fx.0.join("out-dir");
        std::fs::create_dir_all(&dir_output).unwrap();
        assert!(unwrap_paths(&input, &dir_output).is_err());

        let missing_parent = fx.0.join("missing").join("signature.minisig");
        assert!(unwrap_paths(&input, &missing_parent).is_err());
    }

    #[test]
    fn temporary_key_signs_unwraps_and_client_verifies() {
        use minisign::{KeyAlgorithm, KeyPair};

        let fx = Fixture::new();
        let zip = clashedge_tools::portable_zip_name("9.9.9").unwrap();
        let payload = fx.write(&zip, b"portable zip bytes");
        let payload_sha = sha256_file(&payload).unwrap();
        let manifest = format!(
            "{{\"version\":\"9.9.9\",\"url\":\"https://github.com/akaspyrean/clashedge/releases/download/v9.9.9/{zip}\",\"sha256\":\"{payload_sha}\",\"notes\":\"contract test\",\"released_at\":1700000000}}"
        );
        let manifest_path = fx.write("portable-manifest.json", manifest.as_bytes());

        let KeyPair { pk, sk } =
            KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
        let signature = minisign::sign(
            Some(&pk),
            &sk,
            manifest.as_bytes(),
            Some("timestamp:1700000000\tfile:portable-manifest.json"),
            Some("signature from tauri secret key"),
        )
        .unwrap();
        let tauri_sig = fx.write(
            "portable-manifest.json.sig",
            &wrap(signature.to_string().as_bytes()),
        );

        let minisig = fx.0.join("portable-manifest.json.minisig");
        unwrap_paths(&tauri_sig, &minisig).unwrap();
        let text = std::fs::read_to_string(&minisig).unwrap();

        let public_key =
            minisign_verify::PublicKey::decode(&pk.to_box().unwrap().to_string()).unwrap();
        let parsed = minisign_verify::Signature::decode(&text).unwrap();
        public_key
            .verify(manifest.as_bytes(), &parsed, false)
            .expect("client verifier must accept the unwrapped Tauri signature");

        let manifest_json: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        assert_eq!(
            manifest_json["sha256"].as_str().unwrap(),
            sha256_file(&payload).unwrap()
        );
        // Signing and conversion must never mutate the signed manifest.
        assert_eq!(std::fs::read_to_string(&manifest_path).unwrap(), manifest);
    }

    const HELPER_COMMANDS: &[(&str, &[&str])] = &[
        ("extract-inner", &["zip", "out"]),
        ("sha256sums", &["dir", "out", "version", "android-mode"]),
        (
            "verify-sha256sums",
            &["dir", "file", "version", "android-mode"],
        ),
        ("unwrap-minisig", &["in", "out"]),
        (
            "validate-release",
            &["release-dir", "zip-name", "version", "android-mode"],
        ),
        ("list-assets", &["dir", "version", "android-mode"]),
    ];

    const TOOL_OPTIONS: &[(&str, &[&str])] = &[
        ("prepare-assets", &["root", "proxy"]),
        (
            "package-portable",
            &[
                "version",
                "root",
                "release-exe",
                "launcher-exe",
                "assets",
                "template",
                "out",
                "zip",
            ],
        ),
        ("sign-portable", &["zip", "allow-unsigned"]),
        (
            "make-update-manifest",
            &["version", "tag", "repo", "dist", "out", "notes"],
        ),
        ("check-ui-colors", &["root"]),
    ];

    fn logical_lines(text: &str) -> Vec<String> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for line in text.lines() {
            let line = line.trim_end();
            match line.strip_suffix('\\') {
                Some(prefix) => {
                    current.push_str(prefix);
                    current.push(' ');
                }
                None => {
                    current.push_str(line);
                    lines.push(std::mem::take(&mut current));
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines
    }

    fn invocation(line: &str, marker: &str) -> Option<(Option<String>, Vec<String>)> {
        let index = line.find(marker)?;
        let rest = &line[index + marker.len()..];
        let mut subcommand = None;
        let mut options = Vec::new();
        for token in rest.split_whitespace() {
            let token = token.trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'));
            if let Some(option) = token.strip_prefix("--") {
                if !option.is_empty() {
                    options.push(option.to_string());
                }
            } else if subcommand.is_none() && options.is_empty() && !token.is_empty() {
                subcommand = Some(token.to_string());
            }
        }
        (!options.is_empty()).then_some((subcommand, options))
    }

    #[test]
    fn workflows_only_use_the_documented_tool_interfaces() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let workflows = [
            root.join(".github/workflows/manual-release-clashedge.yml"),
            root.join(".github/workflows/auto-validate-clashedge.yml"),
        ];
        let mut helper_commands = std::collections::BTreeSet::new();

        for workflow in workflows {
            let text = std::fs::read_to_string(&workflow).unwrap();
            for line in logical_lines(&text) {
                if line.trim_start().starts_with('#') {
                    continue;
                }
                for (tool, allowed) in TOOL_OPTIONS {
                    for marker in [format!("{tool}.exe"), format!("--bin {tool}")] {
                        let Some((_, options)) = invocation(&line, &marker) else {
                            continue;
                        };
                        for option in options {
                            assert!(
                                allowed.contains(&option.as_str()),
                                "{} invokes {tool} with undocumented option --{option}",
                                workflow.display()
                            );
                        }
                    }
                }

                for marker in ["release-helper.exe", "--bin release-helper"] {
                    let Some((subcommand, options)) = invocation(&line, marker) else {
                        continue;
                    };
                    let subcommand = subcommand.unwrap_or_default();
                    let Some((_, allowed)) =
                        HELPER_COMMANDS.iter().find(|(name, _)| *name == subcommand)
                    else {
                        panic!(
                            "{} invokes release-helper with unknown subcommand: {subcommand}",
                            workflow.display()
                        );
                    };
                    helper_commands.insert(subcommand.clone());
                    for option in options {
                        assert!(
                            allowed.contains(&option.as_str()),
                            "{} invokes release-helper {subcommand} with undocumented option --{option}",
                            workflow.display()
                        );
                    }
                }
            }
        }
        for required in ["unwrap-minisig", "list-assets", "validate-release"] {
            assert!(
                helper_commands.contains(required),
                "the release workflow must use release-helper {required}, got {helper_commands:?}"
            );
        }
    }
}
