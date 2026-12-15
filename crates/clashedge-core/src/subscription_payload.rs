//! Subscription payload decoding shared by every shell.
//!
//! A subscription body is one of three shapes:
//!
//! 1. Clash YAML with a top-level `proxies:` list (optionally plus inline
//!    `proxy-providers`);
//! 2. a Base64-encoded share-link list;
//! 3. a plain-text share-link list (one link per line).
//!
//! This module owns the *pure* parts: YAML extraction, inline-provider
//! expansion, URI/Base64 parsing and normalization (limit, de-duplicate,
//! reserved-name renaming). Network / filesystem provider fetching stays in the
//! platform shell because it needs SSRF policy and an async HTTP client.
//!
//! The output is the same `NormalizedSubscription` the Windows shell already
//! builds, so Android no longer needs a second parser.

use serde_norway::Value;

use crate::normalize::{
    append_prefixed, finalize, validate_provider_count, NormalizeError, NormalizedSubscription,
};
use crate::uri_list::parse as parse_uri_list;
use crate::validate::{validate_yaml_complexity, RESERVED_NODE_NAMES};

/// Hard cap for one payload; matches the platform shells' 10 MB download bound.
pub const MAX_PAYLOAD_BYTES: usize = 10 * 1024 * 1024;

/// Deterministic payload decoding failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    /// The payload exceeds [`MAX_PAYLOAD_BYTES`].
    TooLarge { actual: usize, limit: usize },
    /// YAML bomb / alias bomb guard rejected the document.
    YamlComplexity(String),
    /// The body parsed as YAML but is neither a mapping nor a share-link list.
    InvalidRoot,
    /// The YAML document itself is malformed.
    InvalidYaml(String),
    /// Providers were declared but none could be expanded (would import zero nodes).
    NoUsableNodes(String),
    /// A `proxy-providers` declaration exceeds the provider cap.
    Normalize(NormalizeError),
}

impl std::fmt::Display for PayloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { actual, limit } => {
                write!(
                    f,
                    "subscription payload is {actual} bytes, limit is {limit}"
                )
            }
            Self::YamlComplexity(detail) => write!(f, "subscription YAML rejected: {detail}"),
            Self::InvalidRoot => write!(
                f,
                "subscription root must be a YAML mapping or a share-link / Base64 list"
            ),
            Self::InvalidYaml(detail) => write!(f, "invalid subscription YAML: {detail}"),
            Self::NoUsableNodes(detail) => {
                write!(f, "proxy-providers expanded no nodes: {detail}")
            }
            Self::Normalize(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PayloadError {}

/// Decode a subscription body into normalized Mihomo proxy mappings.
///
/// Remote (`type: http`) and `type: file` providers are intentionally *not*
/// expanded here: the platform shell fetches them with its own SSRF-guarded
/// client and appends the nodes. Inline providers are expanded, matching the
/// Windows normalizer, so Android supports the same local-only shape.
pub fn parse_payload(text: &str) -> Result<NormalizedSubscription, PayloadError> {
    if text.len() > MAX_PAYLOAD_BYTES {
        return Err(PayloadError::TooLarge {
            actual: text.len(),
            limit: MAX_PAYLOAD_BYTES,
        });
    }

    let trimmed = text.trim_start_matches('\u{feff}');
    validate_yaml_complexity(trimmed)
        .map_err(|error| PayloadError::YamlComplexity(error.to_string()))?;
    match serde_norway::from_str::<Value>(trimmed) {
        Ok(value) => {
            let Some(map) = value.as_mapping() else {
                // A YAML scalar / sequence is not a Clash document. It may still
                // be a share-link list (e.g. a bare `ss://...` line).
                return parse_uri_or_reject(trimmed);
            };
            let mut warnings = Vec::new();
            let mut proxies: Vec<Value> = map
                .get("proxies")
                .and_then(|value| value.as_sequence())
                .map(|sequence| sequence.to_vec())
                .unwrap_or_default();

            if let Some(providers) = map
                .get("proxy-providers")
                .and_then(|value| value.as_mapping())
            {
                validate_provider_count(providers.len()).map_err(PayloadError::Normalize)?;
                for (name_value, provider_value) in providers {
                    let name = name_value.as_str().unwrap_or("");
                    let Some(provider) = provider_value.as_mapping() else {
                        warnings.push(format!("provider '{name}' is not a mapping; skipped"));
                        continue;
                    };
                    let kind = provider
                        .get("type")
                        .and_then(|value| value.as_str())
                        .unwrap_or("compatible")
                        .to_ascii_lowercase();
                    match kind.as_str() {
                        "inline" => {
                            let nodes = provider
                                .get("proxies")
                                .and_then(|value| value.as_sequence())
                                .cloned()
                                .unwrap_or_default();
                            append_prefixed(&mut proxies, name, nodes);
                        }
                        // Shell-owned I/O: surfaced as a warning, never silent.
                        "http" | "compatible" | "file" => warnings.push(format!(
                            "provider '{name}' type '{kind}' needs shell I/O; not expanded here"
                        )),
                        other => warnings.push(format!(
                            "provider '{name}' has unsupported type '{other}'; skipped"
                        )),
                    }
                }
            }

            if proxies.is_empty() && map.contains_key("proxy-providers") && !warnings.is_empty() {
                return Err(PayloadError::NoUsableNodes(warnings.join("; ")));
            }

            finalize(
                proxies,
                warnings,
                RESERVED_NODE_NAMES,
                crate::normalize::MAX_NODE_COUNT,
            )
            .map_err(PayloadError::Normalize)
        }
        Err(yaml_error) => match parse_uri_or_reject(trimmed) {
            Ok(normalized) => Ok(normalized),
            Err(PayloadError::InvalidRoot) => {
                Err(PayloadError::InvalidYaml(yaml_error.to_string()))
            }
            Err(other) => Err(other),
        },
    }
}

/// Parse a share-link / Base64 list, or report that the body is not one.
fn parse_uri_or_reject(text: &str) -> Result<NormalizedSubscription, PayloadError> {
    let parsed = parse_uri_list(text);
    if parsed.proxies.is_empty() {
        if parsed.warnings.is_empty() {
            return Err(PayloadError::InvalidRoot);
        }
        // It looked like a link list but every line failed / was unsupported.
        return Err(PayloadError::InvalidYaml(parsed.warnings.join("; ")));
    }
    finalize(
        parsed.proxies,
        parsed.warnings,
        RESERVED_NODE_NAMES,
        crate::normalize::MAX_NODE_COUNT,
    )
    .map_err(PayloadError::Normalize)
}

/// One decoded payload, shared between byte-identical inputs.
pub type SharedPayload = Result<std::sync::Arc<NormalizedSubscription>, PayloadError>;

/// Decode a batch of subscription bodies, parsing each distinct content once.
///
/// Multi-subscription merges call `parse_payload` for every enabled profile;
/// byte-identical bodies (the same subscription imported under two names, a
/// copied local profile) must not be decoded twice. The result keeps input
/// order and equal payloads share one `Arc`, so callers can also tell cheaply
/// whether two sources are the same content.
pub fn parse_payloads<'a>(payloads: impl IntoIterator<Item = &'a str>) -> Vec<SharedPayload> {
    let mut cache: std::collections::HashMap<&'a str, SharedPayload> =
        std::collections::HashMap::new();
    payloads
        .into_iter()
        .map(|payload| {
            cache
                .entry(payload)
                .or_insert_with(|| parse_payload(payload).map(std::sync::Arc::new))
                .clone()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(normalized: &NormalizedSubscription) -> Vec<String> {
        normalized
            .proxies
            .iter()
            .filter_map(|node| node.get("name").and_then(|value| value.as_str()))
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn batch_parses_identical_content_once_and_shares_it() {
        let body = "proxies:\n  - { name: A, type: ss, server: 1.1.1.1, port: 1, cipher: aes-128-gcm, password: p }\n";
        let other = "proxies:\n  - { name: B, type: ss, server: 2.2.2.2, port: 2, cipher: aes-128-gcm, password: p }\n";
        let results = parse_payloads([body, other, body]);
        assert_eq!(results.len(), 3);
        // Same bytes -> the exact same decoded value, no second parse.
        assert!(std::sync::Arc::ptr_eq(
            results[0].as_ref().unwrap(),
            results[2].as_ref().unwrap()
        ));
        assert!(!std::sync::Arc::ptr_eq(
            results[0].as_ref().unwrap(),
            results[1].as_ref().unwrap()
        ));
        // Input order is preserved.
        assert_eq!(names(results[0].as_ref().unwrap()), vec!["A"]);
        assert_eq!(names(results[1].as_ref().unwrap()), vec!["B"]);
    }

    #[test]
    fn batch_shares_errors_for_identical_content_too() {
        let results = parse_payloads(["not a subscription", "not a subscription"]);
        let first = results[0].as_ref().unwrap_err().clone();
        let second = results[1].as_ref().unwrap_err().clone();
        assert_eq!(first, second);
    }

    #[test]
    fn parses_yaml_proxies_and_inline_providers() {
        let payload = r#"
proxies:
  - { name: top, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }
proxy-providers:
  prov:
    type: inline
    proxies:
      - { name: nested, type: ss, server: 2.2.2.2, port: 8388, cipher: aes-128-gcm, password: p }
"#;
        let normalized = parse_payload(payload).expect("valid YAML");
        assert_eq!(names(&normalized), vec!["top", "prov-nested"]);
    }

    #[test]
    fn parses_uri_list_and_base64() {
        let plain = "ss://YWVzLTI1Ni1nY206cA==@1.1.1.1:8388#a\n";
        assert_eq!(names(&parse_payload(plain).unwrap()), vec!["a"]);

        let encoded = "c3M6Ly9ZV1Z6TFRJMU5pMW5ZMjA2Y0E9PUAxLjEuMS4xOjgzODgjYQo=";
        assert_eq!(names(&parse_payload(encoded).unwrap()), vec!["a"]);
    }

    #[test]
    fn renames_reserved_names() {
        let payload = "proxies:\n  - { name: DIRECT, type: ss, server: 1.1.1.1, port: 1, cipher: aes-128-gcm, password: p }\n";
        let normalized = parse_payload(payload).unwrap();
        assert_eq!(names(&normalized), vec!["DIRECT (node)"]);
    }

    #[test]
    fn rejects_unparseable_body() {
        assert!(matches!(
            parse_payload("not a subscription"),
            Err(PayloadError::InvalidRoot) | Err(PayloadError::InvalidYaml(_))
        ));
    }

    #[test]
    fn rejects_yaml_bombs() {
        let bomb = format!(
            "a: &a {}\n",
            (0..40)
                .map(|i| format!("k{i}: *a"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert!(matches!(
            parse_payload(&bomb),
            Err(PayloadError::YamlComplexity(_)) | Err(PayloadError::InvalidYaml(_))
        ));
    }
}
