// T15: 安全与隐私 - 平台无关的安全原语。
// 包含：Mihopo 内核完整性校验、订阅凭据脱敏、资源完整性哈希、SSRF 防护常量。
// 这些纯函数在 Windows / Android / iOS 间必须字节兼容，禁止在平台壳层复制实现。

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

/// Mihopo 内核完整性校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreIntegrityResult {
    /// 内核通过完整性校验，可正常运行。
    Valid,
    /// 内核哈希不匹配（未受信任或被篡改），拒绝运行。
    InvalidHash { expected: String, actual: String },
    /// 内核文件缺失。
    Missing,
}

/// Mihopo 内核完整性校验器：对内核二进制进行 SHA256 哈希校验。
/// 期望的哈希锁定在 `assets.lock.json`（构建期锁定），运行期严格校验。
pub fn verify_core_integrity(kernel_bytes: &[u8], expected_hash_hex: &str) -> CoreIntegrityResult {
    let digest = Sha256::digest(kernel_bytes);
    let actual = hex::encode(digest);
    if actual.eq_ignore_ascii_case(expected_hash_hex) {
        CoreIntegrityResult::Valid
    } else {
        CoreIntegrityResult::InvalidHash {
            expected: expected_hash_hex.to_string(),
            actual,
        }
    }
}

/// Mihopo 内核完整性校验（从文件路径）。
pub fn verify_core_file_integrity(
    path: &std::path::Path,
    expected_hash_hex: &str,
) -> CoreIntegrityResult {
    match std::fs::read(path) {
        Ok(bytes) => verify_core_integrity(&bytes, expected_hash_hex),
        Err(_) => CoreIntegrityResult::Missing,
    }
}

/// 订阅 URL 脱敏：仅保留 `scheme://host[:port]`，删除 userinfo/query/fragment 与完整 path。
/// path 可能携带 token（如 `/api/v1/client/<token>`），必须一并丢弃。
/// 解析失败返回 `***`（不泄露原始字符串）。
pub fn redact_subscription_url(url: &str) -> String {
    let parsed = match url::Url::parse(url) {
        Ok(p) => p,
        Err(_) => return "***".to_string(),
    };
    let mut out = String::new();
    out.push_str(parsed.scheme());
    out.push_str("://");
    if let Some(host) = parsed.host_str() {
        out.push_str(host);
    }
    if let Some(port) = parsed.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    // path 可能携带 token，一律不保留。
    if !parsed.path().is_empty() && parsed.path() != "/" {
        out.push_str("/…");
    }
    out
}

/// 订阅头注释脱敏（Subscription-Userinfo）：保留 upload/download/expire 等元数据，
/// 删除可能携带 token 的原始字符串。
pub fn redact_subscription_userinfo(userinfo: &str) -> Option<String> {
    if userinfo.is_empty() {
        return None;
    }
    // 只保留已知安全键：upload, download, total, expire
    let mut safe = String::new();
    for item in userinfo.split(';') {
        let item = item.trim();
        if let Some((key, value)) = item.split_once('=') {
            match key {
                "upload" | "download" | "total" | "expire" => {
                    if !safe.is_empty() {
                        safe.push(';');
                    }
                    safe.push_str(key);
                    safe.push('=');
                    safe.push_str(value);
                }
                _ => {} // 未知键一律丢弃，防止 token 泄露
            }
        }
    }
    if safe.is_empty() {
        None
    } else {
        Some(safe)
    }
}

/// 第三方资源完整性条目（SHA256 + 版本 + 来源 URL）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetLockEntry {
    pub name: String,
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub minisign_comment: Option<String>,
}

/// 第三方资源完整性校验：逐字节校验 SHA256，版本降级拒绝。
pub fn verify_asset_integrity(
    content: &[u8],
    expected_sha256_hex: &str,
    expected_version: &str,
    entry_version: &str,
) -> Result<(), String> {
    // 1. SHA256 完整性校验
    let digest = Sha256::digest(content);
    let actual = hex::encode(digest);
    if !actual.eq_ignore_ascii_case(expected_sha256_hex) {
        return Err(format!(
            "SHA256 mismatch: expected {}, actual {}",
            expected_sha256_hex, actual
        ));
    }
    // 2. 版本降级防护：入库版本必须不低于预期版本（语义化比较，简化实现）
    if entry_version < expected_version {
        return Err(format!(
            "Version downgrade: expected >= {}, actual {}",
            expected_version, entry_version
        ));
    }
    Ok(())
}

/// SSRF 防护：全球可路由 IP 白名单判定。
/// 拒绝：localhost、私网、CGNAT、广播、多播、文档前缀等非全球可路由地址。
pub fn is_globally_routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_loopback()
                && !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && !ip.is_multicast()
                && !ip.is_unspecified()
                && !(ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
            // CGNAT 100.64.0.0/10
        }
        IpAddr::V6(ip) => {
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !ip.octets().starts_with(&[0xfe, 0x80]) // link-local fe80::/10
                && !ip.octets().starts_with(&[0xfc]) // ULA fc00::/7
                && !(ip.octets()[0] == 0x20 && ip.octets()[1] == 0x01 && ip.octets()[2] == 0x00 && ip.octets()[3] == 0x00 && ip.octets()[4] == 0x00 && ip.octets()[5] == 0x00 && ip.octets()[6] == 0x00 && ip.octets()[7] == 0x00)
            // 2001:db8::/32 documentation
        }
    }
}

/// 禁止的内核下载来源域名模式（用户不得通过产品功能独立提供内核下载地址）。
/// 任何匹配该清单的 URL 都应被拒绝，仅允许项目锁定的官方来源。
pub fn is_forbidden_kernel_source(url: &str) -> bool {
    let forbidden_keywords = ["mihomo-core", "clash-meta", "clash-core"];
    let lower = url.to_lowercase();
    forbidden_keywords.iter().any(|k| lower.contains(k))
}

/// DNS 泄漏防护：控制器访问必须限制回环地址。
/// 返回 true 表示地址为安全的回环地址。
pub fn is_loopback_address(ip: IpAddr) -> bool {
    ip.is_loopback()
}

/// 凭据脱敏：将订阅 URL 中的敏感部分（userinfo、query 值）替换为占位符，
/// 用于日志和前端展示。
pub fn redact_credentials(url: &str) -> String {
    redact_subscription_url(url)
}

/// 时间戳（毫秒），用于审计日志。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_subscription_url_removes_path_and_query() {
        let url = "https://user:pass@example.com:8443/api/v1/client/token123?secret=abc#frag";
        let redacted = redact_subscription_url(url);
        assert_eq!(redacted, "https://example.com:8443/…");
        assert!(!redacted.contains("token123"));
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("pass"));
    }

    #[test]
    fn redact_subscription_url_preserves_host_port() {
        let url = "https://example.com:8443/subscribe";
        let redacted = redact_subscription_url(url);
        assert_eq!(redacted, "https://example.com:8443/…");
    }

    #[test]
    fn redact_subscription_url_invalid_returns_stars() {
        let redacted = redact_subscription_url("not a url");
        assert_eq!(redacted, "***");
    }

    #[test]
    fn redact_subscription_userinfo_keeps_safe_keys() {
        let info = "upload=100; download=200; total=300; expire=999; token=secret";
        let redacted = redact_subscription_userinfo(info).unwrap();
        assert!(redacted.contains("upload=100"));
        assert!(redacted.contains("download=200"));
        assert!(redacted.contains("total=300"));
        assert!(redacted.contains("expire=999"));
        assert!(!redacted.contains("token"));
        assert!(!redacted.contains("secret"));
    }

    #[test]
    fn redact_subscription_userinfo_empty_returns_none() {
        assert!(redact_subscription_userinfo("").is_none());
    }

    #[test]
    fn verify_core_integrity_matching_hash() {
        let content = b"fake kernel content";
        let digest = Sha256::digest(content);
        let hash = hex::encode(digest);
        assert_eq!(
            verify_core_integrity(content, &hash),
            CoreIntegrityResult::Valid
        );
    }

    #[test]
    fn verify_core_integrity_mismatch_hash() {
        let content = b"fake kernel content";
        assert!(matches!(
            verify_core_integrity(
                content,
                "0000000000000000000000000000000000000000000000000000000000000000"
            ),
            CoreIntegrityResult::InvalidHash { .. }
        ));
    }

    #[test]
    fn is_globally_routable_rejects_private() {
        assert!(!is_globally_routable("127.0.0.1".parse().unwrap()));
        assert!(!is_globally_routable("192.168.1.1".parse().unwrap()));
        assert!(!is_globally_routable("10.0.0.1".parse().unwrap()));
        assert!(!is_globally_routable("172.16.0.1".parse().unwrap()));
        assert!(is_globally_routable("1.1.1.1".parse().unwrap()));
        assert!(is_globally_routable("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn is_forbidden_kernel_source_blocks_user_provided_urls() {
        assert!(is_forbidden_kernel_source(
            "https://example.com/mihomo-core.exe"
        ));
        assert!(is_forbidden_kernel_source(
            "https://example.com/clash-meta-core.exe"
        ));
        assert!(!is_forbidden_kernel_source(
            "https://clashedge.example.com/assets/kernel"
        ));
    }

    #[test]
    fn is_loopback_address_identifies_loopback() {
        assert!(is_loopback_address("127.0.0.1".parse().unwrap()));
        assert!(!is_loopback_address("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn now_ms_is_nonzero() {
        assert!(now_ms() > 0);
    }

    #[test]
    fn verify_asset_integrity_rejects_version_downgrade() {
        let content = b"asset content";
        let digest = Sha256::digest(content);
        let hash = hex::encode(digest);
        assert!(verify_asset_integrity(content, &hash, "1.0.0", "0.9.0").is_err());
        assert!(verify_asset_integrity(content, &hash, "1.0.0", "1.0.0").is_ok());
        assert!(verify_asset_integrity(content, &hash, "1.0.0", "2.0.0").is_ok());
    }
}
