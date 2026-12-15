//! Stable node identity and cross-subscription de-duplication.
//!
//! Two proxy entries describe the same logical node only when every field that
//! affects the connection is equivalent. The fingerprint is a SHA-256 over a
//! canonicalized mapping (sorted keys, normalized host/port spellings, display
//! name removed), so it never exposes credentials and stays stable across
//! subscription refreshes and YAML field order.
//!
//! De-duplication is deliberately conservative: unknown fields are part of the
//! fingerprint, and nodes that cannot be proven equivalent are kept separate.

use std::collections::{HashMap, HashSet};

use serde_norway::{Mapping, Value};
use sha2::{Digest, Sha256};

/// Display-only fields that do not affect the connection.
const IGNORED_FIELDS: &[&str] = &["name"];

/// Fields where an empty value is meaningful (and case matters).
const SENSITIVE_FIELDS: &[&str] = &[
    "auth", "auth-str", "cipher", "key", "password", "psk", "token", "username", "uuid",
];

/// Fields holding a host name that is case-insensitive and may carry a
/// trailing root dot.
const HOST_FIELDS: &[&str] = &["host", "server-name", "servername", "sni"];

/// Canonicalize one proxy mapping for hashing.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Mapping(map) => {
            let mut entries: Vec<(&str, &Value)> = map
                .iter()
                .filter_map(|(key, value)| key.as_str().map(|key| (key, value)))
                .collect();
            entries.sort_by_key(|(key, _)| key.to_ascii_lowercase());
            let mut out = Mapping::new();
            for (key, value) in entries {
                let key = key.to_ascii_lowercase();
                if IGNORED_FIELDS.contains(&key.as_str()) {
                    continue;
                }
                let value = canonical_field(&key, value);
                if is_empty(&value) && !SENSITIVE_FIELDS.contains(&key.as_str()) {
                    continue;
                }
                out.insert(Value::String(key), value);
            }
            Value::Mapping(out)
        }
        Value::Sequence(sequence) => Value::Sequence(sequence.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

fn canonical_field(key: &str, value: &Value) -> Value {
    match value {
        Value::Mapping(_) | Value::Sequence(_) => canonical(value),
        Value::String(text) => {
            let text = text.trim();
            if key == "server" {
                Value::String(normalize_host(text))
            } else if HOST_FIELDS.contains(&key) {
                Value::String(text.trim_end_matches('.').to_ascii_lowercase())
            } else if key == "port" {
                // Same representation for numeric and string YAML spellings.
                match text.parse::<u16>() {
                    Ok(port) => Value::String(port.to_string()),
                    Err(_) => Value::String(text.to_string()),
                }
            } else if key == "type" {
                Value::String(text.to_ascii_lowercase())
            } else {
                Value::String(text.to_string())
            }
        }
        Value::Number(number) if key == "port" => Value::String(number.to_string()),
        other => other.clone(),
    }
}

fn normalize_host(host: &str) -> String {
    let host = host.trim().trim_end_matches('.');
    let host = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    host.to_ascii_lowercase()
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

/// Stable, credential-free identity of a proxy entry.
pub fn node_fingerprint(node: &Value) -> String {
    let canonical = canonical(node);
    // serde_json preserves the (already sorted) mapping order and gives a
    // single unambiguous byte representation.
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// One logical node in the unified pool.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolNode {
    /// Unique display name (renamed on collision, never on identity).
    pub name: String,
    /// Stable identity shared by every equivalent source entry.
    pub fingerprint: String,
    /// First-seen proxy mapping; connection behavior is never rewritten.
    pub proxy: Value,
    /// Every subscription that currently provides this node.
    pub sources: Vec<String>,
}

/// Result of merging all enabled subscriptions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodePool {
    pub nodes: Vec<PoolNode>,
    /// Equivalent entries that were folded into an existing logical node.
    pub merged: usize,
}

impl NodePool {
    /// Names in pool order, suitable for mihomo proxy groups.
    pub fn names(&self) -> Vec<String> {
        self.nodes.iter().map(|node| node.name.clone()).collect()
    }

    /// Proxy mappings in pool order.
    pub fn proxies(&self) -> Vec<Value> {
        self.nodes.iter().map(|node| node.proxy.clone()).collect()
    }
}

/// Merge `(source, proxies)` inputs into one logical pool.
///
/// Input order is priority order: the first source that provides a node owns
/// its display name. A name collision between *different* identities renames
/// the later node instead of dropping either one.
pub fn build_node_pool(inputs: &[(String, Vec<Value>)]) -> NodePool {
    let mut pool = NodePool::default();
    let mut by_fingerprint: HashMap<String, usize> = HashMap::new();
    let mut used_names: HashSet<String> = HashSet::new();

    for (source, proxies) in inputs {
        for proxy in proxies {
            let fingerprint = node_fingerprint(proxy);
            if let Some(index) = by_fingerprint.get(&fingerprint).copied() {
                let node = &mut pool.nodes[index];
                if !node.sources.contains(source) {
                    node.sources.push(source.clone());
                }
                pool.merged += 1;
                continue;
            }

            let base = proxy
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("node")
                .to_string();
            let name = unique_name(&base, &mut used_names);
            let mut proxy = proxy.clone();
            if name != base {
                if let Some(map) = proxy.as_mapping_mut() {
                    map.insert(
                        Value::String("name".to_string()),
                        Value::String(name.clone()),
                    );
                }
            }
            by_fingerprint.insert(fingerprint.clone(), pool.nodes.len());
            pool.nodes.push(PoolNode {
                name,
                fingerprint,
                proxy,
                sources: vec![source.clone()],
            });
        }
    }

    pool
}

fn unique_name(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base} ({suffix})");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(yaml: &str) -> Value {
        serde_norway::from_str(yaml).expect("node yaml")
    }

    fn pool(inputs: &[(&str, Vec<Value>)]) -> NodePool {
        let owned: Vec<(String, Vec<Value>)> = inputs
            .iter()
            .map(|(source, nodes)| ((*source).to_string(), nodes.clone()))
            .collect();
        build_node_pool(&owned)
    }

    #[test]
    fn identity_ignores_name_field_order_and_host_spelling() {
        let a = node(
            "name: HK-1\ntype: trojan\nserver: Example.COM.\nport: 443\npassword: p\nsni: A.example.com\ntls: true",
        );
        let b = node(
            "tls: true\nsni: a.example.com\npassword: p\nport: \"443\"\ntype: TROJAN\nserver: example.com\nname: Other",
        );
        assert_eq!(node_fingerprint(&a), node_fingerprint(&b));
    }

    #[test]
    fn identity_keeps_different_credentials_apart() {
        let a = node(
            "name: n\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: one",
        );
        let b = node(
            "name: n\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: two",
        );
        assert_ne!(node_fingerprint(&a), node_fingerprint(&b));
    }

    #[test]
    fn fingerprint_does_not_expose_credentials() {
        let n = node("name: n\ntype: ss\nserver: 1.1.1.1\nport: 8388\npassword: super-secret");
        let fingerprint = node_fingerprint(&n);
        assert!(!fingerprint.contains("super-secret"));
        assert_eq!(fingerprint.len(), 64);
    }

    #[test]
    fn equivalent_nodes_merge_and_keep_every_source() {
        let a = node("name: A\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: p");
        let b = node("name: B\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: p");
        let merged = pool(&[("sub-1", vec![a]), ("sub-2", vec![b])]);
        assert_eq!(merged.nodes.len(), 1);
        assert_eq!(merged.merged, 1);
        assert_eq!(merged.nodes[0].name, "A");
        assert_eq!(merged.nodes[0].sources, vec!["sub-1", "sub-2"]);
    }

    #[test]
    fn same_name_different_params_are_both_kept() {
        let a = node("name: Same\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: one");
        let b = node("name: Same\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: two");
        let merged = pool(&[("sub", vec![a, b])]);
        assert_eq!(merged.nodes.len(), 2);
        assert_eq!(merged.nodes[0].name, "Same");
        assert_eq!(merged.nodes[1].name, "Same (2)");
        assert_eq!(
            merged.nodes[1].proxy.get("name").and_then(Value::as_str),
            Some("Same (2)")
        );
    }

    #[test]
    fn removing_one_source_keeps_the_node_for_other_sources() {
        let a = node("name: A\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: p");
        let b = node("name: B\ntype: ss\nserver: 1.1.1.1\nport: 1\npassword: p");
        let with_both = pool(&[("sub-1", vec![a.clone()]), ("sub-2", vec![b.clone()])]);
        let only_second = pool(&[("sub-2", vec![b])]);
        assert_eq!(with_both.nodes.len(), 1);
        assert_eq!(only_second.nodes.len(), 1);
        // Identity is stable across pool rebuilds (health history can follow it).
        assert_eq!(
            with_both.nodes[0].fingerprint,
            only_second.nodes[0].fingerprint
        );
    }
}
