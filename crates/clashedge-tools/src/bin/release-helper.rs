use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use clashedge_tools::{sha256_file, Args};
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

fn main() -> Result<()> {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.is_empty() {
        bail!(
            "usage: release-helper <extract-inner|sha256sums|verify-sha256sums|unwrap-minisig|validate-release> [options]"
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
        other => bail!("unknown command: {other}"),
    }
}

/// The Tauri signer writes the complete Minisign signature text Base64-encoded
/// into `<file>.sig`. The updater verifies the plain 4-line Minisign text, so
/// unwrap the outer Base64 and validate it with the same parser the client uses.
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
    // The Tauri CLI writes one Base64 line, but tolerate wrapped or padded text.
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

    // A public Minisign test vector (key + prehashed signature over "test"),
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

    /// Full contract loop with a throwaway key: sign a manifest exactly like the
    /// Tauri CLI does, unwrap it, verify it with the client's verifier crate and
    /// check the manifest still describes the artifact's SHA256. No production
    /// key or secret is involved.
    #[test]
    fn temporary_key_signs_unwraps_and_client_verifies() {
        use minisign::{KeyAlgorithm, KeyPair};

        let fx = Fixture::new();
        let payload = fx.write("ClashEdge-portable-win64.zip", b"portable zip bytes");
        let payload_sha = sha256_file(&payload).unwrap();
        let manifest = format!(
            "{{\"version\":\"9.9.9\",\"url\":\"https://github.com/akaspyrean/clashedge/releases/download/v9.9.9/ClashEdge-portable-win64.zip\",\"sha256\":\"{payload_sha}\",\"notes\":\"contract test\",\"released_at\":1700000000}}"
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
        ("sha256sums", &["dir", "out"]),
        ("verify-sha256sums", &["dir", "file"]),
        ("unwrap-minisig", &["in", "out"]),
        ("validate-release", &["release-dir", "zip-name"]),
    ];

    const TOOL_OPTIONS: &[(&str, &[&str])] = &[
        ("prepare-assets", &["root", "proxy"]),
        (
            "package-portable",
            &[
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

    /// Join bash line continuations so an invocation split over several YAML
    /// lines is inspected as one command.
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

    /// Returns `(subcommand, --options)` for one invocation of `marker`.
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
        assert!(
            helper_commands.contains("unwrap-minisig"),
            "the release workflow must unwrap the Tauri signature, got {helper_commands:?}"
        );
    }
}
