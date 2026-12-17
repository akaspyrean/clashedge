use base64::{engine::general_purpose, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use crate::util::error::{Error, Result};
use crate::util::hash::{hex_encode, sha256_file};
use crate::util::version::Version;

pub const UPDATE_ENDPOINT: &str =
    "https://github.com/akaspyrean/clashedge/releases/latest/download/portable-manifest.json";

pub const UPDATE_PUBLIC_KEY: &str = match option_env!("CLASHEDGE_UPDATE_PUBKEY") {
    Some(k) => k,
    None => "",
};

/// 更新包下载地址必须落在本仓库的 Release 下载路径（纵深防御：清单已验签，
/// 但签名密钥一旦泄露也不能把客户端导向任意主机）。
pub const DOWNLOAD_URL_PREFIX: &str = "https://github.com/akaspyrean/clashedge/releases/download/";

const MAX_UPDATE_BYTES: u64 = 300 * 1024 * 1024;
const DOWNLOAD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(900);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub released_at: u64,
}

#[derive(Debug, Clone)]
pub struct VerifiedUpdate {
    pub manifest: UpdateManifest,
    pub raw: Vec<u8>,
    pub signature: String,
    pub at: std::time::Instant,
}

pub struct CheckOutcome {
    pub status: UpdateStatus,
    pub raw: Vec<u8>,
    pub signature: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpdateStatus {
    UpToDate {
        current: String,
    },
    Available {
        current: String,
        #[serde(flatten)]
        manifest: UpdateManifest,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub version: String,
    pub zip_path: String,
    pub sha256: String,
}

pub fn current_version() -> &'static str {
    option_env!("CLASHEDGE_RELEASE_VERSION").unwrap_or("dev")
}

fn is_newer(remote: &str, current: &str) -> bool {
    match (Version::parse(remote), Version::parse(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

fn parse_update_pubkey(
    raw: &str,
) -> std::result::Result<minisign_verify::PublicKey, minisign_verify::Error> {
    let trimmed = raw.trim();
    if let Ok(pk) = minisign_verify::PublicKey::from_base64(trimmed) {
        return Ok(pk);
    }
    if let Ok(pk) = minisign_verify::PublicKey::decode(trimmed) {
        return Ok(pk);
    }
    let cleaned: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = general_purpose::STANDARD
        .decode(&cleaned)
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(&cleaned))
        .map_err(|_| minisign_verify::Error::InvalidEncoding)?;
    let text = String::from_utf8(bytes).map_err(|_| minisign_verify::Error::InvalidEncoding)?;
    minisign_verify::PublicKey::decode(text.trim())
}

pub fn verify_manifest_signature(
    pubkey_b64: &str,
    manifest_bytes: &[u8],
    sig_file_text: &str,
) -> Result<()> {
    if pubkey_b64.trim().is_empty() {
        return Err(Error::Other(
            "更新验签公钥未配置（CLASHEDGE_UPDATE_PUBKEY）；拒绝接受未签名清单".to_string(),
        ));
    }
    let pk = parse_update_pubkey(pubkey_b64)
        .map_err(|e| Error::Other(format!("内置更新公钥非法：{}", e)))?;
    let signature = minisign_verify::Signature::decode(sig_file_text)
        .map_err(|e| Error::Other(format!("签名解码失败（.minisig 格式非法）：{}", e)))?;
    match pk.verify(manifest_bytes, &signature, false) {
        Ok(()) => Ok(()),
        Err(minisign_verify::Error::UnexpectedAlgorithm) => pk
            .verify(manifest_bytes, &signature, true)
            .map_err(|_| Error::Other("更新清单签名验证失败：来源不可信，已拒绝".to_string())),
        Err(_) => Err(Error::Other(
            "更新清单签名验证失败：来源不可信，已拒绝".to_string(),
        )),
    }
}

async fn fetch_signature_text(app: &tauri::AppHandle) -> Result<String> {
    const MAX_SIGNATURE_BYTES: u64 = 4096;
    let sig_url = format!("{}.minisig", UPDATE_ENDPOINT);
    let resp = crate::util::fetch::get_direct_first(app, &sig_url).await?;
    if !resp.status().is_success() {
        return Err(Error::Other(format!(
            "update manifest signature fetch failed: HTTP {}（未签名发布不受信任）",
            resp.status()
        )));
    }
    let sig_bytes = resp
        .bytes()
        .await
        .map_err(|e| Error::Other(format!("invalid update manifest signature read: {}", e)))?;
    if sig_bytes.len() as u64 > MAX_SIGNATURE_BYTES {
        return Err(Error::Other(format!(
            "update manifest signature too large: {} bytes (limit {} bytes)",
            sig_bytes.len(),
            MAX_SIGNATURE_BYTES
        )));
    }
    String::from_utf8(sig_bytes.to_vec())
        .map_err(|e| Error::Other(format!("invalid update manifest signature: {}", e)))
}

pub async fn check_for_update(app: &tauri::AppHandle) -> Result<CheckOutcome> {
    if UPDATE_PUBLIC_KEY.trim().is_empty() {
        return Err(Error::Other(
            "自动更新不可用：客户端未内置更新公钥（构建配置缺失）".to_string(),
        ));
    }

    let resp = crate::util::fetch::get_direct_first(app, UPDATE_ENDPOINT).await?;
    if !resp.status().is_success() {
        return Err(Error::Other(format!(
            "update manifest fetch failed: HTTP {}",
            resp.status()
        )));
    }
    const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
    let manifest_bytes = resp
        .bytes()
        .await
        .map_err(|e| Error::Other(format!("update manifest read failed: {}", e)))?;
    if manifest_bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(Error::Other(format!(
            "update manifest too large: {} bytes (limit {} bytes)",
            manifest_bytes.len(),
            MAX_MANIFEST_BYTES
        )));
    }

    let sig_text = fetch_signature_text(app).await?;
    verify_manifest_signature(UPDATE_PUBLIC_KEY, &manifest_bytes, &sig_text)?;

    let manifest: UpdateManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| Error::Other(format!("invalid update manifest: {}", e)))?;
    if manifest.url.is_empty() || manifest.sha256.len() != 64 {
        return Err(Error::Other(
            "update manifest missing url or sha256".to_string(),
        ));
    }
    // sha256 必须是纯十六进制（0-9a-f），防止非十六进制字符串仅靠长度绕过
    if !manifest.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Other(
            "update manifest sha256 is not valid hexadecimal".to_string(),
        ));
    }
    if !manifest.url.starts_with(DOWNLOAD_URL_PREFIX) {
        return Err(Error::Other(format!(
            "update manifest url is outside the release download path: {}",
            crate::util::fetch::redact_url_for_log(&manifest.url)
        )));
    }
    guard_against_rollback(app, &manifest.version)?;
    // SSRF：manifest 的 url 也必须过禁段校验（下载时 get_direct_first 还会再验）
    crate::util::fetch::validate_url_app(app, &manifest.url).await?;

    info!(
        "Update manifest signature verified (v{}, sha256 {}...)",
        manifest.version,
        &manifest.sha256[..12]
    );

    let current = current_version().to_string();
    let status = if is_newer(&manifest.version, &current) {
        UpdateStatus::Available { current, manifest }
    } else {
        UpdateStatus::UpToDate { current }
    };
    Ok(CheckOutcome {
        status,
        raw: manifest_bytes.to_vec(),
        signature: sig_text,
    })
}

fn guard_against_rollback(app: &tauri::AppHandle, version: &str) -> Result<()> {
    let path = crate::util::paths::get_app_data_dir(app)?.join("update-state.json");
    let seen: Option<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).ok())
        .and_then(|v| {
            v.get("highest_version")
                .and_then(|x| x.as_str())
                .map(str::to_string)
        });
    if let (Some(seen), Some(new)) = (
        seen.as_deref().and_then(Version::parse),
        Version::parse(version),
    ) {
        if new < seen {
            return Err(Error::Other(format!(
                "update manifest v{} is older than a previously seen v{}; rejected (rollback protection)",
                version, seen
            )));
        }
    }
    let record = match (
        seen.as_deref().and_then(Version::parse),
        Version::parse(version),
    ) {
        (Some(s), Some(n)) if s >= n => seen.unwrap_or_else(|| version.to_string()),
        _ => version.to_string(),
    };
    let body = serde_json::json!({ "highest_version": record });
    crate::util::atomic::atomic_write(&path, body.to_string().as_bytes())?;
    Ok(())
}

fn safe_version_component(v: &str) -> String {
    v.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect()
}

fn staging_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf> {
    let dir = crate::util::paths::get_app_data_dir(app)?.join("update-staging");
    std::fs::create_dir_all(&dir)
        .map_err(|e| Error::Io(std::io::Error::new(e.kind(), e.to_string())))?;
    Ok(dir)
}

pub fn read_pending(app: &tauri::AppHandle) -> Option<PendingUpdate> {
    let path = staging_dir(app).ok()?.join("pending.json");
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub fn clear_staging(app: &tauri::AppHandle) {
    if let Ok(dir) = staging_dir(app) {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub async fn download_and_stage(
    app: &tauri::AppHandle,
    verified: &VerifiedUpdate,
) -> Result<PendingUpdate> {
    let manifest = &verified.manifest;
    let dir = staging_dir(app)?;
    let zip_path = dir.join(format!(
        "ClashEdge-{}.zip",
        safe_version_component(&manifest.version)
    ));
    let tmp_path = dir.join("update.zip.download");

    let _ = std::fs::remove_file(&tmp_path);

    let expected = manifest.sha256.to_lowercase();
    let download_result = {
        let tmp_path = tmp_path.clone();
        let url = manifest.url.clone();
        tokio::time::timeout(DOWNLOAD_DEADLINE, async move {
            let mut resp = crate::util::fetch::get_direct_first_streaming(app, &url).await?;
            if !resp.status().is_success() {
                return Err(Error::Other(format!(
                    "download failed: HTTP {}",
                    resp.status()
                )));
            }
            if let Some(len) = resp.content_length() {
                if len > MAX_UPDATE_BYTES {
                    return Err(Error::Other(format!(
                        "update package too large: {} bytes",
                        len
                    )));
                }
            }
            use tokio::io::AsyncWriteExt;
            let mut file = tokio::fs::File::create(&tmp_path).await?;
            let mut hasher = Sha256::new();
            let mut total: u64 = 0;
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        total += chunk.len() as u64;
                        if total > MAX_UPDATE_BYTES {
                            let _ = file.flush().await;
                            return Err(Error::Other(format!(
                                "update download exceeds {} MB limit",
                                MAX_UPDATE_BYTES / 1024 / 1024
                            )));
                        }
                        hasher.update(&chunk);
                        file.write_all(&chunk)
                            .await
                            .map_err(|e| Error::Io(std::io::Error::new(e.kind(), e.to_string())))?;
                    }
                    Ok(None) => break,
                    Err(e) => return Err(Error::Other(format!("download interrupted: {}", e))),
                }
            }
            file.flush().await.ok();
            Ok(hex_encode(&hasher.finalize()))
        })
        .await
    };
    let downloaded_sha = match download_result {
        Ok(inner) => inner?,
        Err(_) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(Error::Other("update download timed out".to_string()));
        }
    };

    if downloaded_sha != expected {
        let _ = std::fs::remove_file(&tmp_path);
        warn!(
            "update sha256 mismatch: expected {}, got {}",
            expected, downloaded_sha
        );
        return Err(Error::Other(
            "SHA256 mismatch: update package rejected".to_string(),
        ));
    }

    std::fs::rename(&tmp_path, &zip_path).map_err(|e| {
        Error::Io(std::io::Error::new(
            e.kind(),
            format!("rename staged zip: {}", e),
        ))
    })?;

    let pending = PendingUpdate {
        version: manifest.version.clone(),
        zip_path: zip_path.to_string_lossy().to_string(),
        sha256: expected,
    };
    crate::util::atomic::atomic_write(&dir.join("manifest.json"), &verified.raw)?;
    crate::util::atomic::atomic_write(
        &dir.join("manifest.minisig"),
        verified.signature.as_bytes(),
    )?;
    let pending_json =
        serde_json::to_string_pretty(&pending).map_err(|e| Error::Other(e.to_string()))?;
    crate::util::atomic::atomic_write(&dir.join("pending.json"), pending_json.as_bytes())?;
    info!(
        "Update {} staged and verified (sha256 ok); launcher will apply on next start",
        pending.version
    );
    Ok(pending)
}

pub fn verify_staged_with<F>(dir: &std::path::Path, verify_sig: F) -> Result<()>
where
    F: Fn(&[u8], &str) -> Result<()>,
{
    let pending: PendingUpdate = serde_json::from_slice(&std::fs::read(dir.join("pending.json"))?)
        .map_err(|e| Error::Other(format!("pending.json invalid: {}", e)))?;
    let raw = std::fs::read(dir.join("manifest.json"))
        .map_err(|e| Error::Other(format!("staged manifest.json missing: {}", e)))?;
    let sig = std::fs::read_to_string(dir.join("manifest.minisig"))
        .map_err(|e| Error::Other(format!("staged manifest.minisig missing: {}", e)))?;
    verify_sig(&raw, &sig)?;
    let manifest: UpdateManifest = serde_json::from_slice(&raw)
        .map_err(|e| Error::Other(format!("staged manifest invalid: {}", e)))?;

    if !manifest.url.starts_with(DOWNLOAD_URL_PREFIX) {
        return Err(Error::Other(
            "staged manifest url outside release path".into(),
        ));
    }
    if manifest.version != pending.version {
        return Err(Error::Other(
            "staged version differs from signed manifest".into(),
        ));
    }
    if !manifest.sha256.eq_ignore_ascii_case(&pending.sha256) {
        return Err(Error::Other(
            "pending sha256 differs from signed manifest".into(),
        ));
    }
    let zip = std::path::PathBuf::from(&pending.zip_path);
    let zip_canon = std::fs::canonicalize(&zip)?;
    let dir_canon = std::fs::canonicalize(dir)?;
    if !zip_canon.starts_with(&dir_canon) {
        return Err(Error::Other(
            "staged zip is outside the staging directory".into(),
        ));
    }
    let actual = sha256_file(&zip_canon)?;
    if !actual.eq_ignore_ascii_case(&manifest.sha256) {
        return Err(Error::Other(
            "staged zip sha256 differs from signed manifest".into(),
        ));
    }
    Ok(())
}

/// 命令行入口 `ClashEdge.exe --verify-signature <file> <sig>`：用**编译进本二进制的公钥**
/// 验证任意文件的 minisign 签名。发布流水线签名后用刚构建出的客户端自己验一遍——
/// 私钥与内置公钥不配对时，发布出去的所有客户端都会永远验签失败，必须在发布前拦住。
pub fn cli_verify_signature() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let idx = args.iter().position(|a| a == "--verify-signature")?;
    let (Some(file), Some(sig)) = (args.get(idx + 1), args.get(idx + 2)) else {
        return Some(2);
    };
    let result = std::fs::read(file).map_err(Error::from).and_then(|bytes| {
        let sig_text = std::fs::read_to_string(sig)?;
        verify_manifest_signature(UPDATE_PUBLIC_KEY, &bytes, &sig_text)
    });
    match result {
        Ok(()) => Some(0),
        Err(e) => {
            let _ = std::fs::write(format!("{}.verify-error.txt", file), e.to_string());
            Some(1)
        }
    }
}

pub fn cli_verify_staged() -> Option<i32> {
    let args: Vec<String> = std::env::args().collect();
    let idx = args.iter().position(|a| a == "--verify-staged")?;
    let Some(dir) = args.get(idx + 1) else {
        return Some(2);
    };
    let dir = std::path::PathBuf::from(dir);
    let result = verify_staged_with(&dir, |raw, sig| {
        verify_manifest_signature(UPDATE_PUBLIC_KEY, raw, sig)
    });
    match result {
        Ok(()) => Some(0),
        Err(e) => {
            let _ = std::fs::write(dir.join("verify-error.txt"), e.to_string());
            Some(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("0.8.10", "0.8.9"));
        assert!(is_newer("0.9.0", "0.8.99"));
        assert!(!is_newer("0.8.9", "0.8.9"));
        assert!(!is_newer("0.8.8", "0.8.9"));
        assert!(!is_newer("garbage", "0.8.9"));
    }

    #[test]
    fn parses_v_prefixed_and_partial() {
        assert_eq!(
            Version::parse("v1.2.3").map(|v| v.to_string()),
            Some("1.2.3".to_string())
        );
        assert_eq!(
            Version::parse("1.2").map(|v| v.to_string()),
            Some("1.2.0".to_string())
        );
        assert_eq!(Version::parse(""), None);
    }

    #[test]
    fn prerelease_updates_are_ordered_not_dropped() {
        // 0.1.5-rc1 used to fail parsing, so is_newer returned false and the
        // update was silently missed.
        assert!(Version::parse("0.1.5-rc1").is_some());
        assert!(is_newer("0.1.5-rc1", "0.1.4"));
        assert!(is_newer("0.1.6-beta.2", "0.1.6-beta.1"));
        assert!(is_newer("0.1.6", "0.1.6-beta.2"));
        assert!(!is_newer("0.1.6-beta.1", "0.1.6"));
        assert!(!is_newer("0.1.5-rc1", "0.1.5"));
    }

    #[test]
    fn dev_build_never_reports_updates() {
        assert_eq!(Version::parse("dev"), None);
        assert!(!is_newer("v999.999.999", "dev"));
        if current_version() != "dev" {
            assert!(Version::parse(current_version()).is_some());
        }
    }

    fn stage_fixture(tag: &str, zip_bytes: &[u8], tamper_manifest_sha: bool) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("clashedge-stage-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("ClashEdge-9.9.9.zip");
        std::fs::write(&zip, zip_bytes).unwrap();
        let sha = hex_encode(&Sha256::digest(zip_bytes));
        let manifest_sha = if tamper_manifest_sha {
            "0".repeat(64)
        } else {
            sha.clone()
        };
        let manifest = serde_json::json!({
            "version": "9.9.9",
            "url": format!("{}v9.9.9/ClashEdge-portable-win64.zip", DOWNLOAD_URL_PREFIX),
            "sha256": manifest_sha,
            "notes": ""
        });
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        std::fs::write(dir.join("manifest.minisig"), "sig").unwrap();
        let pending = PendingUpdate {
            version: "9.9.9".into(),
            zip_path: zip.to_string_lossy().to_string(),
            sha256: sha,
        };
        std::fs::write(
            dir.join("pending.json"),
            serde_json::to_vec(&pending).unwrap(),
        )
        .unwrap();
        dir
    }

    #[test]
    fn verify_staged_accepts_consistent_staging() {
        let dir = stage_fixture("ok", b"zip-bytes", false);
        verify_staged_with(&dir, |_, _| Ok(())).unwrap();
        assert!(verify_staged_with(&dir, |_, _| Err(Error::Other("bad sig".into()))).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_staged_rejects_swapped_zip_or_manifest_mismatch() {
        let dir = stage_fixture("mismatch", b"zip-bytes", true);
        assert!(verify_staged_with(&dir, |_, _| Ok(())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let dir = stage_fixture("swap", b"zip-bytes", false);
        std::fs::write(dir.join("ClashEdge-9.9.9.zip"), b"malicious").unwrap();
        assert!(verify_staged_with(&dir, |_, _| Ok(())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_component_is_filename_safe() {
        assert_eq!(safe_version_component("1.2.3"), "1.2.3");
        assert_eq!(safe_version_component("..\\evil/x"), ".._evil_x");
        assert!(!safe_version_component("a/b\\c:d").contains(['/', '\\', ':']));
    }

    const TEST_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const TEST_SIG_PREHASHED: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1556193335\tfile:test\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==\n";
    const TEST_SIG_LEGACY: &str = "untrusted comment: signature from minisign secret key\nRWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\ntrusted comment: timestamp:1555779966\tfile:test\nQtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==\n";
    const TEST_MESSAGE: &[u8] = b"test";

    #[test]
    fn valid_signature_accepted() {
        verify_manifest_signature(TEST_PUBKEY, TEST_MESSAGE, TEST_SIG_PREHASHED)
            .expect("prehashed minisign signature must verify");
        verify_manifest_signature(TEST_PUBKEY, TEST_MESSAGE, TEST_SIG_LEGACY)
            .expect("legacy minisign signature must verify via fallback");
    }

    /// 回归：CLASHEDGE_UPDATE_PUBKEY 可能以完整 minisign.pub 格式（含
    /// untrusted comment 行）注入。minisign-verify 0.3 的 from_base64 只吃纯
    /// base64，必须经 decode fallback 才能解析完整格式——这条路径正是
    /// 0.2.5 -> 0.3.0 升级后 release publish 验签失败的根因。
    #[test]
    fn full_minisign_pub_format_pubkey_accepted() {
        let full = format!("untrusted comment: minisign public key\n{}\n", TEST_PUBKEY);
        verify_manifest_signature(&full, TEST_MESSAGE, TEST_SIG_PREHASHED)
            .expect("full minisign.pub format pubkey must verify via decode fallback");
        verify_manifest_signature(&full, TEST_MESSAGE, TEST_SIG_LEGACY)
            .expect("legacy signature must also verify with full-format pubkey");
    }

    /// 回归：CLASHEDGE_UPDATE_PUBKEY 的实际形态——整份 minisign.pub 文件被
    /// base64 后存入 Secret（诊断工作流实测：152 字符单行 base64，解开为
    /// 114 字节双行文本）。必须解开外层 base64 取出公钥行才能验签，这正是
    /// release publish「内置更新公钥非法：Invalid encoding」的根因。
    #[test]
    fn base64_wrapped_pubkey_file_accepted() {
        let file_text = format!("untrusted comment: minisign public key\n{}\n", TEST_PUBKEY);
        let wrapped = general_purpose::STANDARD.encode(file_text.as_bytes());
        verify_manifest_signature(&wrapped, TEST_MESSAGE, TEST_SIG_PREHASHED)
            .expect("base64-wrapped minisign.pub file must verify");
        verify_manifest_signature(&wrapped, TEST_MESSAGE, TEST_SIG_LEGACY)
            .expect("legacy signature must verify with base64-wrapped pubkey file");
    }

    #[test]
    fn tampered_manifest_rejected() {
        assert!(verify_manifest_signature(TEST_PUBKEY, b"Test", TEST_SIG_PREHASHED).is_err());
        assert!(verify_manifest_signature(TEST_PUBKEY, b"Test", TEST_SIG_LEGACY).is_err());
    }

    #[test]
    fn wrong_key_rejected() {
        let other_key = "RWTSM+4HvQhTm9D4BpOT5d6cN0zW8KsvX8lbSFSbE9WxWpS2mEXWLmuO";
        assert!(verify_manifest_signature(other_key, TEST_MESSAGE, TEST_SIG_PREHASHED).is_err());
    }

    #[test]
    fn unsigned_and_malformed_rejected() {
        assert!(verify_manifest_signature("", TEST_MESSAGE, TEST_SIG_PREHASHED).is_err());
        assert!(verify_manifest_signature("   ", TEST_MESSAGE, TEST_SIG_PREHASHED).is_err());
        assert!(verify_manifest_signature(TEST_PUBKEY, TEST_MESSAGE, "").is_err());
        assert!(
            verify_manifest_signature(TEST_PUBKEY, TEST_MESSAGE, "untrusted comment only\n")
                .is_err()
        );
        let forged = "untrusted comment: forged\nRUQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\ntrusted comment: x\ny/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==\n".to_string();
        assert!(verify_manifest_signature(TEST_PUBKEY, TEST_MESSAGE, &forged).is_err());
    }

    /// app 写出、launcher 读取的 `pending.json` 与发布端清单共享同一组
    /// 测试向量；任何一侧改字段名都会在这里被发现。
    #[test]
    fn shared_update_fixtures_match_the_wire_format() {
        let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("update");
        let manifest: UpdateManifest =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("manifest.json")).unwrap())
                .unwrap();
        let pending: PendingUpdate =
            serde_json::from_str(&std::fs::read_to_string(fixtures.join("pending.json")).unwrap())
                .unwrap();
        assert_eq!(manifest.version, "9.9.9");
        assert_eq!(pending.version, manifest.version);
        assert_eq!(pending.sha256, manifest.sha256);
    }
}
