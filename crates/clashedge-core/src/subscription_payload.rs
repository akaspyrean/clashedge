//! Unified subscription payload parsing shared by every platform shell.
//!
//! A subscription arrives in one of three interchangeable forms:
//!   1. a plain-text share-link list (one URI per line);
//!   2. the same list wrapped in Base64;
//!   3. a Clash YAML document with a top-level `proxies:` list and/or inline
//!      `proxy-providers:`.
//!
//! This module is the single entry point that turns any of them into raw
//! proxy mappings. Platform shells must not implement a second decoder:
//! Windows Tauri, Android JNI and iOS all call `parse_payload`, then feed the
//! result through `normalize::finalize` (node count / de-duplication / reserved
//! names). Keeping the dispatch here also keeps the resource limits identical
//! on every platform — a malicious oversized or deeply nested payload cannot
//! be accepted by one shell while rejected by another.

use crate::normalize::append_prefixed;
use crate::uri_list;
use crate::validate::{validate_yaml_complexity, ValidationError, MAX_YAML_CONTENT_BYTES};
use serde_norway::Value;

/// Raw nodes plus human-readable warnings. No node is silently dropped:
/// unsupported provider types are reported instead of ignored.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSubscription {
    pub proxies: Vec<Value>,
    pub warnings: Vec<String>,
}

/// Parse any supported subscription payload into raw proxy mappings.
///
/// Resource limits are enforced before any parse work: total byte size and
/// YAML anchor/alias/depth complexity. These limits apply to *all* payload
/// shapes, including Base64 blobs, so a hostile subscription cannot bypass
/// them by switching format.
pub fn parse_payload(text: &str) -> Result<ParsedSubscription, ValidationError> {
    if text.len() > MAX_YAML_CONTENT_BYTES as usize {
        return Err(ValidationError::ContentTooLarge {
            limit: MAX_YAML_CONTENT_BYTES,
        });
    }
    validate_yaml_complexity(text)?;

    if uri_list::looks_like_uri_list(text) {
        let parsed = uri_list::parse(text);
        return Ok(ParsedSubscription {
            proxies: parsed.proxies,
            warnings: parsed.warnings,
        });
    }

    parse_yaml(text)
}

/// Parse a Clash YAML subscription. Only `proxies:` and inline
/// `proxy-providers:` contribute nodes; groups/rules/hosts/listeners in the
/// document are deliberately ignored (the client injects its own rule chain).
fn parse_yaml(text: &str) -> Result<ParsedSubscription, ValidationError> {
    let document: Value = serde_norway::from_str(text).map_err(|_| {
        // Keep one error type for "not a valid subscription" so callers do not
        // need to distinguish malformed YAML from other malformed payloads.
        ValidationError::ContentTooLarge {
            limit: MAX_YAML_CONTENT_BYTES,
        }
    })?;

    let Some(root) = document.as_mapping() else {
        return Ok(ParsedSubscription {
            proxies: Vec::new(),
            warnings: vec!["subscription root is not a mapping".to_string()],
        });
    };

    let mut proxies: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if let Some(list) = root
        .get(Value::String("proxies".to_string()))
        .and_then(|v| v.as_sequence())
    {
        proxies.extend(list.iter().cloned());
    }

    if let Some(providers) = root
        .get(Value::String("proxy-providers".to_string()))
        .and_then(|v| v.as_mapping())
    {
        for (key, provider) in providers {
            let name = key.as_str().unwrap_or("provider");
            let kind = provider
                .get(Value::String("type".to_string()))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if kind != "inline" {
                warnings.push(format!(
                    "proxy-provider '{name}' has type '{kind}'; only inline providers are importable"
                ));
                continue;
            }
            if let Some(list) = provider
                .get(Value::String("proxies".to_string()))
                .and_then(|v| v.as_sequence())
            {
                append_prefixed(&mut proxies, name, list.iter().cloned().collect());
            }
        }
    }

    Ok(ParsedSubscription { proxies, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_yaml_proxies() {
        let yaml = "proxies:\n  - name: a\n    type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: p\n";
        let parsed = parse_payload(yaml).expect("yaml subscription must parse");
        assert_eq!(parsed.proxies.len(), 1);
        assert_eq!(
            parsed.proxies[0]
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap(),
            "a"
        );
    }

    #[test]
    fn parses_inline_provider_with_prefix() {
        let yaml = "proxy-providers:\n  sub1:\n    type: inline\n    proxies:\n      - name: b\n        type: ss\n        server: 1.1.1.1\n        port: 8388\n        cipher: aes-128-gcm\n        password: p\n";
        let parsed = parse_payload(yaml).expect("inline provider must parse");
        assert_eq!(parsed.proxies.len(), 1);
        assert_eq!(
            parsed.proxies[0]
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap(),
            "sub1-b"
        );
    }

    #[test]
    fn reports_non_inline_provider() {
        let yaml = "proxy-providers:\n  remote:\n    type: http\n    url: https://example.com/x\n";
        let parsed = parse_payload(yaml).expect("document must parse");
        assert!(parsed.proxies.is_empty());
        assert!(parsed.warnings.iter().any(|w| w.contains("only inline")));
    }

    #[test]
    fn rejects_oversized_payload() {
        let huge = "x".repeat(MAX_YAML_CONTENT_BYTES as usize + 1);
        assert!(matches!(
            parse_payload(&huge),
            Err(ValidationError::ContentTooLarge { .. })
        ));
    }

    #[test]
    fn uri_list_still_uses_the_shared_decoder() {
        let links = "ss://YWVzLTEyOC1nY206cA==@1.1.1.1:8388#a\n";
        let parsed = parse_payload(links).expect("share links must parse");
        assert_eq!(parsed.proxies.len(), 1);
    }
}
