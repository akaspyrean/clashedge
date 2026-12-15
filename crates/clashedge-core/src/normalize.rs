use std::collections::HashSet;

use serde_norway::Value;

pub const MAX_NODE_COUNT: usize = 1000;

pub const MAX_PROVIDER_COUNT: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NormalizeError {
    TooManyNodes { actual: usize, limit: usize },
    TooManyProviders { actual: usize, limit: usize },
}

impl std::fmt::Display for NormalizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyNodes { actual, limit } => {
                write!(f, "Normalized node count {actual} exceeds limit of {limit}")
            }
            Self::TooManyProviders { actual, limit } => {
                write!(f, "proxy-providers count {actual} exceeds limit of {limit}")
            }
        }
    }
}

impl std::error::Error for NormalizeError {}

#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedSubscription {
    pub proxies: Vec<Value>,
    pub warnings: Vec<String>,
}

pub fn is_reserved_node_name(name: &str, reserved: &[&str]) -> bool {
    let n = name.trim();
    reserved.iter().any(|r| r.eq_ignore_ascii_case(n))
}

pub fn dedupe_by_name(nodes: Vec<Value>) -> Vec<Value> {
    let mut seen = HashSet::with_capacity(nodes.len());
    nodes
        .into_iter()
        .filter(|n| {
            let name = n
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            seen.insert(name)
        })
        .collect()
}

pub fn append_prefixed(out: &mut Vec<Value>, provider: &str, nodes: Vec<Value>) {
    for mut node in nodes {
        if !provider.is_empty() {
            if let Some(m) = node.as_mapping_mut() {
                if let Some(name) = m.get_mut("name") {
                    let original = name.as_str().unwrap_or("");
                    *name = Value::from(format!("{provider}-{original}"));
                }
            }
        }
        out.push(node);
    }
}

pub fn validate_provider_count(count: usize) -> Result<(), NormalizeError> {
    if count > MAX_PROVIDER_COUNT {
        return Err(NormalizeError::TooManyProviders {
            actual: count,
            limit: MAX_PROVIDER_COUNT,
        });
    }
    Ok(())
}

pub fn finalize(
    proxies: Vec<Value>,
    warnings: Vec<String>,
    reserved_names: &[&str],
    max_nodes: usize,
) -> Result<NormalizedSubscription, NormalizeError> {
    if proxies.len() > max_nodes {
        return Err(NormalizeError::TooManyNodes {
            actual: proxies.len(),
            limit: max_nodes,
        });
    }

    let mut proxies = dedupe_by_name(proxies);
    let mut warnings = warnings;

    // Renaming a reserved node must not collide with a node that already has
    // the generated name (e.g. "DIRECT" + "DIRECT (node)"). Track every name
    // and pick the first free suffix; otherwise mihomo receives duplicate
    // proxy names and rejects the config.
    let mut names: HashSet<String> = proxies
        .iter()
        .filter_map(|node| node.get("name").and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect();

    for node in proxies.iter_mut() {
        let Some(mapping) = node.as_mapping_mut() else {
            continue;
        };
        if let Some(Value::String(name)) = mapping.get("name").cloned() {
            if is_reserved_node_name(&name, reserved_names) {
                let mut renamed = format!("{name} (node)");
                let mut suffix = 2;
                while names.contains(&renamed) {
                    renamed = format!("{name} (node {suffix})");
                    suffix += 1;
                }
                names.remove(&name);
                names.insert(renamed.clone());
                warnings.push(format!(
                    "node '{name}' conflicts with a built-in name; renamed to '{renamed}'"
                ));
                mapping.insert(Value::String("name".into()), Value::String(renamed));
            }
        }
    }

    Ok(NormalizedSubscription { proxies, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> Value {
        serde_norway::from_str(&format!(
            "name: \"{name}\"\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n"
        ))
        .unwrap()
    }

    fn names(nodes: &[Value]) -> Vec<&str> {
        nodes
            .iter()
            .filter_map(|n| n.get("name").and_then(|v| v.as_str()))
            .collect()
    }

    #[test]
    fn dedupe_keeps_first() {
        let out = dedupe_by_name(vec![node("a"), node("b"), node("a")]);
        assert_eq!(names(&out), vec!["a", "b"]);
    }

    #[test]
    fn prefix_provider_nodes() {
        let mut out = Vec::new();
        append_prefixed(&mut out, "p1", vec![node("n1")]);
        assert_eq!(names(&out), vec!["p1-n1"]);
    }

    #[test]
    fn provider_count_boundary() {
        assert!(validate_provider_count(0).is_ok());
        assert!(validate_provider_count(MAX_PROVIDER_COUNT).is_ok());
        assert!(validate_provider_count(MAX_PROVIDER_COUNT + 1).is_err());
    }

    #[test]
    fn finalize_renames_reserved_and_dedupes() {
        let out = finalize(
            vec![node("DIRECT"), node("人工优选"), node("ok"), node("ok")],
            vec![],
            &["DIRECT", "人工优选"],
            MAX_NODE_COUNT,
        )
        .unwrap();
        assert_eq!(
            names(&out.proxies),
            vec!["DIRECT (node)", "人工优选 (node)", "ok"]
        );
        assert_eq!(out.warnings.len(), 2);
    }

    #[test]
    fn reserved_rename_avoids_existing_suffix() {
        let out = finalize(
            vec![node("DIRECT"), node("DIRECT (node)")],
            vec![],
            &["DIRECT"],
            MAX_NODE_COUNT,
        )
        .unwrap();
        assert_eq!(
            names(&out.proxies),
            vec!["DIRECT (node 2)", "DIRECT (node)"]
        );
        assert_eq!(out.warnings.len(), 1);
    }

    #[test]
    fn finalize_enforces_node_limit() {
        let err = finalize(vec![node("a"), node("b")], vec![], &[], 1).unwrap_err();
        assert_eq!(
            err,
            NormalizeError::TooManyNodes {
                actual: 2,
                limit: 1
            }
        );
    }
}
