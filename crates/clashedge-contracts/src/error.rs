//! Structured IPC error contract (T05.6).
//!
//! Built on top of the existing `thiserror`-based `util::error::Error` of the
//! Windows shell: the shell keeps its internal error enum (with its platform
//! variants) and converts into this structured shape at the IPC boundary.
//! The error chain is preserved inside `details` (`cause` key) after
//! sanitization.
//!
//! Hard rule: errors crossing the IPC boundary never contain subscription
//! tokens, controller secrets or proxy passwords. `details` is scrubbed by
//! [`sanitize_details`] and tested for it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 错误类别：前端据此选择展示与恢复策略，而不是解析原始字符串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum ErrorCategory {
    InvalidArgument,
    NotFound,
    InvalidState,
    Configuration,
    Network,
    /// 平台不支持该能力（不得伪造成功）。
    PlatformUnsupported,
    /// Mihomo 内核运行时错误。
    Core,
    Io,
    Internal,
}

/// 结构化 IPC 错误。
///
/// - `code`：稳定的机器可读码（snake_case，如 `network.port_in_use`）。
/// - `message_key`：i18n 键；原始错误文本永不进入该字段。
/// - `details`：经 [`sanitize_details`] 脱敏的补充键值（含 `cause` 错误链）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct ApplicationError {
    pub code: String,
    pub category: ErrorCategory,
    pub message_key: String,
    pub recoverable: bool,
    pub retryable: bool,
    pub details: BTreeMap<String, String>,
}

/// 视为敏感、必须脱敏的 details 键（大小写不敏感）。
const SECRET_KEY_FRAGMENTS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "authorization",
    "credential",
    "api_key",
    "apikey",
];

/// 从值中脱敏 URL userinfo / 常见凭据查询参数 / Bearer 头。
pub fn sanitize_value(key: &str, value: &str) -> String {
    let key_lower = key.to_ascii_lowercase();
    if SECRET_KEY_FRAGMENTS.iter().any(|f| key_lower.contains(f)) {
        return "***redacted***".to_string();
    }
    sanitize_text(value)
}

/// 对自由文本脱敏：`scheme://user:pass@host` 的 userinfo、
/// `token=...` / `secret=...` / `password=...` 查询参数 / 路径中的裸键值、`Bearer ...` 头。
pub fn sanitize_text(text: &str) -> String {
    let mut out = text.to_string();
    // URL userinfo：scheme://anything@ -> scheme://***@（多行文本逐行处理）
    if out.contains("://") {
        let mut scrubbed = String::with_capacity(out.len());
        for (i, line) in out.split('\n').enumerate() {
            if i > 0 {
                scrubbed.push('\n');
            }
            scrubbed.push_str(&scrub_userinfo(line));
        }
        out = scrubbed;
    }
    for param in ["token", "secret", "password", "access_token", "api_key"] {
        out = scrub_query_param(&out, param);
        // 兼容 URL 路径中的裸 key=value（如 /d/token=abc&x=1）
        out = scrub_bare_key_value(&out, param);
    }
    out = scrub_bearer(&out);
    out
}

fn scrub_bare_key_value(text: &str, param: &str) -> String {
    let mut out = text.to_string();
    let pattern = format!("{param}=");
    let mut search_from = 0;
    while let Some(pos) = out[search_from..].find(&pattern) {
        let start = search_from + pos;
        let value_start = start + param.len() + 1; // param + '='
        let value_end = out[value_start..]
            .find(['&', '?', ' ', '\n', '/'])
            .map(|i| value_start + i)
            .unwrap_or(out.len());
        // 仅在非字母数字字符前或开头处匹配，避免误伤单词
        let is_bare = start == 0
            || matches!(
                out.chars().nth(start - 1),
                Some(c) if !c.is_ascii_alphanumeric() && c != '_'
            );
        if is_bare {
            out.replace_range(value_start..value_end, "***");
        }
        search_from = value_start;
    }
    out
}

fn scrub_userinfo(line: &str) -> String {
    let Some(scheme_end) = line.find("://") else {
        return line.to_string();
    };
    let (scheme, rest) = line.split_at(scheme_end + 3);
    match rest.split_once('@') {
        Some((_userinfo, host_part)) => {
            // userinfo 中可能再含 ':'（user:pass）
            format!("{scheme}***@{host_part}")
        }
        None => line.to_string(),
    }
}

fn scrub_query_param(text: &str, param: &str) -> String {
    let mut out = text.to_string();
    for sep in ['&', '?'] {
        let mut search_from = 0;
        while let Some(pos) = out[search_from..].find(&format!("{sep}{param}=")) {
            let start = search_from + pos;
            let value_start = start + param.len() + 1 + 1; // sep + param + '='
            let value_end = out[value_start..]
                .find(['&', '\n'])
                .map(|i| value_start + i)
                .unwrap_or(out.len());
            out.replace_range(start + 1..value_end, &format!("{param}=***"));
            search_from = start + 1;
        }
    }
    out
}

fn scrub_bearer(text: &str) -> String {
    let mut out = text.to_string();
    let lower = out.to_ascii_lowercase();
    if let Some(pos) = lower.find("bearer ") {
        let value_start = pos + "bearer ".len();
        let value_end = out[value_start..]
            .find([' ', '\n'])
            .map(|i| value_start + i)
            .unwrap_or(out.len());
        out.replace_range(value_start..value_end, "***");
    }
    out
}

/// 构建 `ApplicationError` 时对 details 统一脱敏。
pub fn sanitize_details(
    details: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
) -> BTreeMap<String, String> {
    details
        .into_iter()
        .map(|(k, v)| {
            let k = k.into();
            let v = v.into();
            (k.clone(), sanitize_value(&k, &v))
        })
        .collect()
}

impl ApplicationError {
    pub fn new(
        code: impl Into<String>,
        category: ErrorCategory,
        message_key: impl Into<String>,
        recoverable: bool,
        retryable: bool,
        details: impl IntoIterator<Item = (impl Into<String>, impl Into<String>)>,
    ) -> Self {
        Self {
            code: code.into(),
            category,
            message_key: message_key.into(),
            recoverable,
            retryable,
            details: sanitize_details(details),
        }
    }

    /// 平台不支持某能力（T05.4：明确返回 UnsupportedCapability，禁止伪造成功）。
    pub fn unsupported_capability(capability: &str) -> Self {
        Self::new(
            "platform.unsupported_capability",
            ErrorCategory::PlatformUnsupported,
            "errors.unsupported_capability",
            false,
            false,
            [("capability", capability.to_string())],
        )
    }

    pub fn is_unsupported_capability(&self) -> bool {
        self.category == ErrorCategory::PlatformUnsupported
    }
}

impl std::fmt::Display for ApplicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message_key)
    }
}

impl std::error::Error for ApplicationError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_details_are_redacted() {
        let err = ApplicationError::new(
            "subscription.import_failed",
            ErrorCategory::Network,
            "errors.subscription_import_failed",
            true,
            true,
            [
                (
                    "subscribe_url",
                    "https://user:hunter2@example.com/sub?token=abc123".to_string(),
                ),
                ("access_token", "sk-live-123".to_string()),
                ("controller_secret", "topsecret".to_string()),
                ("proxy_password", "p@ss".to_string()),
                ("cause", "reqwest error sending request".to_string()),
            ],
        );
        assert_eq!(err.details.get("access_token").unwrap(), "***redacted***");
        assert_eq!(
            err.details.get("controller_secret").unwrap(),
            "***redacted***"
        );
        assert_eq!(err.details.get("proxy_password").unwrap(), "***redacted***");
        let url = err.details.get("subscribe_url").unwrap();
        assert!(url.starts_with("https://***@example.com/sub"));
        assert!(!url.contains("abc123"));
        assert!(url.contains("token=***"));
    }

    #[test]
    fn free_text_is_scrubbed() {
        let scrubbed = sanitize_text(
            "GET https://sub.example.com/d/token=abc&x=1 failed; Authorization: Bearer xyz",
        );
        assert!(!scrubbed.contains("abc"));
        assert!(!scrubbed.contains("xyz"));
    }

    #[test]
    fn error_serialization_roundtrips() {
        let err = ApplicationError::unsupported_capability("notification_service");
        assert!(err.is_unsupported_capability());
        assert_eq!(
            err.details.get("capability").map(String::as_str),
            Some("notification_service")
        );
        let json = serde_json::to_string(&err).unwrap();
        assert!(json.contains("platform-unsupported"));
        let again: ApplicationError = serde_json::from_str(&json).unwrap();
        assert_eq!(err, again);
    }
}
