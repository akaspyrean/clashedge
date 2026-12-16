use serde_norway::{Mapping, Value};

use crate::normalize::{
    append_prefixed, finalize, validate_provider_count, NormalizeError, NormalizedSubscription,
};
use crate::uri_list::parse as parse_uri_list;
use crate::validate::{validate_yaml_complexity, RESERVED_NODE_NAMES};

pub const MAX_PAYLOAD_BYTES: usize = 10 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadError {
    TooLarge { actual: usize, limit: usize },
    YamlComplexity(String),
    InvalidRoot,
    InvalidYaml(String),
    NoUsableNodes(String),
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

/// A proxy provider declared in the subscription that needs platform I/O
/// (HTTP fetch or file read) before its nodes can join the pool.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalProvider {
    pub name: String,
    pub kind: String,
    pub spec: Mapping,
}

/// Parsed subscription content that is not finalized yet.
///
/// The platform shell expands [`external_providers`](Self::external_providers)
/// with its own SSRF-guarded client, then hands everything to
/// [`finish_payload`].
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadParts {
    pub proxies: Vec<Value>,
    pub external_providers: Vec<ExternalProvider>,
    pub warnings: Vec<String>,
    had_provider_section: bool,
}

/// Decode a subscription document into normalized pieces without finalizing.
///
/// Pure parsing, limits and inline-provider expansion happen here. Remote
/// (`type: http`) and `type: file` providers are returned for the shell to
/// expand; they are never fetched by the shared core.
pub fn split_payload(text: &str) -> Result<PayloadParts, PayloadError> {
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
        Ok(value) => match value.as_mapping() {
            Some(map) => split_mapping(map),
            None => uri_parts(trimmed),
        },
        Err(yaml_error) => match uri_parts(trimmed) {
            Ok(parts) => Ok(parts),
            Err(PayloadError::InvalidRoot) => {
                Err(PayloadError::InvalidYaml(yaml_error.to_string()))
            }
            Err(other) => Err(other),
        },
    }
}

/// Append externally expanded provider nodes, then finalize the subscription.
///
/// `expanded` holds `(provider-name, nodes)` pairs; each node name receives the
/// provider prefix exactly like inline providers do.
pub fn finish_payload(
    parts: PayloadParts,
    expanded: Vec<(String, Vec<Value>)>,
) -> Result<NormalizedSubscription, PayloadError> {
    let had_provider_section = parts.had_provider_section;
    let mut proxies = parts.proxies;
    let warnings = parts.warnings;
    for (name, nodes) in expanded {
        append_prefixed(&mut proxies, &name, nodes);
    }

    if proxies.is_empty() && had_provider_section && !warnings.is_empty() {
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

/// Decode a subscription body into normalized Mihomo proxy mappings.
///
/// Remote (`type: http`) and `type: file` providers are intentionally *not*
/// expanded here: the platform shell fetches them with its own SSRF-guarded
/// client and appends the nodes. Inline providers are expanded, matching the
/// Windows normalizer, so Android supports the same local-only shape.
pub fn parse_payload(text: &str) -> Result<NormalizedSubscription, PayloadError> {
    let mut parts = split_payload(text)?;
    for provider in std::mem::take(&mut parts.external_providers) {
        parts.warnings.push(format!(
            "provider '{}' type '{}' needs shell I/O; not expanded here",
            provider.name, provider.kind
        ));
    }
    finish_payload(parts, Vec::new())
}

fn split_mapping(map: &Mapping) -> Result<PayloadParts, PayloadError> {
    let mut parts = PayloadParts {
        proxies: map
            .get("proxies")
            .and_then(|value| value.as_sequence())
            .map(|sequence| sequence.to_vec())
            .unwrap_or_default(),
        external_providers: Vec::new(),
        warnings: Vec::new(),
        had_provider_section: map.contains_key("proxy-providers"),
    };

    if let Some(providers) = map
        .get("proxy-providers")
        .and_then(|value| value.as_mapping())
    {
        validate_provider_count(providers.len()).map_err(PayloadError::Normalize)?;
        for (name_value, provider_value) in providers {
            let name = name_value.as_str().unwrap_or("");
            let Some(provider) = provider_value.as_mapping() else {
                parts
                    .warnings
                    .push(format!("provider '{name}' is not a mapping; skipped"));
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
                    append_prefixed(&mut parts.proxies, name, nodes);
                }
                "http" | "compatible" | "file" => {
                    parts.external_providers.push(ExternalProvider {
                        name: name.to_string(),
                        kind,
                        spec: provider.clone(),
                    });
                }
                other => parts.warnings.push(format!(
                    "provider '{name}' has unsupported type '{other}'; skipped"
                )),
            }
        }
    }
    Ok(parts)
}

fn uri_parts(text: &str) -> Result<PayloadParts, PayloadError> {
    let parsed = parse_uri_list(text);
    if parsed.proxies.is_empty() {
        if parsed.warnings.is_empty() {
            return Err(PayloadError::InvalidRoot);
        }
        return Err(PayloadError::InvalidYaml(parsed.warnings.join("; ")));
    }
    Ok(PayloadParts {
        proxies: parsed.proxies,
        external_providers: Vec::new(),
        warnings: parsed.warnings,
        had_provider_section: false,
    })
}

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

    fn node(name: &str) -> Value {
        serde_norway::from_str(&format!(
            "name: \"{name}\"\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n"
        ))
        .unwrap()
    }

    #[test]
    fn batch_parses_identical_content_once_and_shares_it() {
        let body = "proxies:\n  - { name: A, type: ss, server: 1.1.1.1, port: 1, cipher: aes-128-gcm, password: p }\n";
        let other = "proxies:\n  - { name: B, type: ss, server: 2.2.2.2, port: 2, cipher: aes-128-gcm, password: p }\n";
        let results = parse_payloads([body, other, body]);
        assert_eq!(results.len(), 3);
        assert!(std::sync::Arc::ptr_eq(
            results[0].as_ref().unwrap(),
            results[2].as_ref().unwrap()
        ));
        assert!(!std::sync::Arc::ptr_eq(
            results[0].as_ref().unwrap(),
            results[1].as_ref().unwrap()
        ));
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
    fn external_providers_are_left_to_the_shell() {
        let payload = r#"
proxies: []
proxy-providers:
  web:
    type: http
    url: https://example.com/nodes.yaml
  local:
    type: file
    path: extra.yaml
  inline:
    type: inline
    proxies:
      - { name: nested, type: ss, server: 2.2.2.2, port: 8388, cipher: aes-128-gcm, password: p }
"#;
        let mut parts = split_payload(payload).expect("valid YAML");
        assert_eq!(parts.proxies.len(), 1, "inline provider already expanded");
        let kinds: Vec<&str> = parts
            .external_providers
            .iter()
            .map(|provider| provider.kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["http", "file"]);

        let expanded = vec![("web".to_string(), vec![node("from-web")])];
        parts.external_providers.clear();
        let normalized = finish_payload(parts, expanded).expect("finalized");
        assert_eq!(names(&normalized), vec!["inline-nested", "web-from-web"]);
    }

    #[test]
    fn unchanged_external_providers_warn_when_the_shell_is_absent() {
        let payload = "proxies: []\nproxy-providers:\n  web:\n    type: http\n    url: https://example.com/nodes.yaml\n";
        let error = parse_payload(payload).unwrap_err();
        assert!(matches!(error, PayloadError::NoUsableNodes(_)), "{error}");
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
