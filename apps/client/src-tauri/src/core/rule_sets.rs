// src-tauri/src/core/rule_sets.rs
//! Rule-provider planning for the managed core.
//!
//! The signed external rule release ships Mihomo MRS files for the built-in
//! domain rule sets. MRS loads far faster and uses much less memory than the
//! classical YAML list. A domain MRS file can only carry domain patterns,
//! while the YAML master of the same set may also contain IP-CIDR lines, so
//! those lines are split out into a small classical companion provider and
//! placed right after the primary provider with the same target. Every rule
//! keeps its match result and priority.
//!
//! If an MRS file or its YAML master is missing or unreadable, the set falls
//! back to the default classical YAML provider (fail-open, never drop rules).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use clashedge_core::contracts::configuration::mrs_rule_sets;
use clashedge_core::RuleSetProvider;
use tracing::{debug, warn};

use crate::util::error::{Error, Result};

/// Companion file content when the YAML master has no extra (non-domain) rules.
/// Keeping a sentinel lets later runs trust the cache without re-parsing a
/// multi-megabyte YAML file on every runtime-config rebuild.
const EMPTY_COMPANION: &[u8] = b"payload: []\n";

pub struct ResolvedRuleProviders {
    pub overrides: BTreeMap<String, RuleSetProvider>,
    /// True when every MRS-capable built-in rule set resolved to MRS.
    pub all_mrs: bool,
}

fn rule_path(data_dir: &Path, name: &str, ext: &str) -> PathBuf {
    data_dir.join("rules").join(format!("{name}{ext}"))
}

pub fn resolve(data_dir: &Path) -> ResolvedRuleProviders {
    let mut overrides = BTreeMap::new();
    let expected = mrs_rule_sets().count();
    for name in mrs_rule_sets() {
        let mrs = rule_path(data_dir, name, ".mrs");
        let yaml = rule_path(data_dir, name, ".yaml");
        let companion = rule_path(data_dir, name, "-extra.yaml");
        if !mrs.is_file() || !yaml.is_file() {
            continue;
        }
        match companion_empty(&yaml, &mrs, &companion) {
            Ok(empty) => {
                let extra_path = if empty {
                    None
                } else {
                    Some(format!("./rules/{name}-extra.yaml"))
                };
                overrides.insert(
                    name.to_string(),
                    RuleSetProvider {
                        behavior: "domain".to_string(),
                        format: "mrs".to_string(),
                        path: format!("./rules/{name}.mrs"),
                        extra_path,
                    },
                );
                debug!("Rule set '{}' uses MRS provider", name);
            }
            Err(e) => warn!(
                "Rule set '{}' cannot use MRS ({}); keeping classical YAML",
                name, e
            ),
        }
    }
    let all_mrs = expected > 0 && overrides.len() == expected;
    ResolvedRuleProviders { overrides, all_mrs }
}

/// Returns whether the companion has no extra rules, regenerating it from the
/// YAML master when it is missing or older than either input file.
fn companion_empty(yaml: &Path, mrs: &Path, companion: &Path) -> Result<bool> {
    if let Some(empty) = fresh_companion(yaml, mrs, companion) {
        return Ok(empty);
    }
    let text = std::fs::read_to_string(yaml)
        .map_err(|e| Error::Other(format!("read {}: {}", yaml.display(), e)))?;
    let extras = parse_extra_rules(&text)?;
    let bytes = if extras.is_empty() {
        EMPTY_COMPANION.to_vec()
    } else {
        let mut map = serde_norway::Mapping::new();
        map.insert(
            serde_norway::Value::from("payload"),
            serde_norway::Value::Sequence(
                extras
                    .iter()
                    .map(|rule| serde_norway::Value::from(rule.as_str()))
                    .collect(),
            ),
        );
        serde_norway::to_string(&serde_norway::Value::Mapping(map))
            .map_err(|e| Error::Other(format!("serialize companion: {}", e)))?
            .into_bytes()
    };
    crate::util::atomic::atomic_write(companion, &bytes)?;
    Ok(extras.is_empty())
}

fn fresh_companion(yaml: &Path, mrs: &Path, companion: &Path) -> Option<bool> {
    let companion_time = std::fs::metadata(companion).ok()?.modified().ok()?;
    for input in [yaml, mrs] {
        let input_time = std::fs::metadata(input).ok()?.modified().ok()?;
        if input_time > companion_time {
            return None;
        }
    }
    let content = std::fs::read(companion).ok()?;
    if content == EMPTY_COMPANION {
        Some(true)
    } else if content.starts_with(b"payload:") {
        Some(false)
    } else {
        None
    }
}

/// Split a classical YAML rule master into the rules a domain MRS file covers
/// (`DOMAIN` / `DOMAIN-SUFFIX`, or bare domain patterns) and the rules that
/// must stay in the classical companion (IP-CIDR and any other rule type).
fn parse_extra_rules(yaml_text: &str) -> Result<Vec<String>> {
    let document: serde_norway::Value = serde_norway::from_str(yaml_text)
        .map_err(|e| Error::Other(format!("invalid rule YAML: {}", e)))?;
    let payload = document
        .get("payload")
        .and_then(|value| value.as_sequence())
        .ok_or_else(|| Error::Other("rule YAML has no payload list".to_string()))?;
    let mut extras = Vec::new();
    for item in payload {
        let rule = item
            .as_str()
            .ok_or_else(|| Error::Other("rule payload contains a non-string entry".to_string()))?
            .trim();
        if rule.is_empty() {
            continue;
        }
        let covered_by_mrs = match rule.split_once(',') {
            Some((kind, _)) => matches!(kind.trim(), "DOMAIN" | "DOMAIN-SUFFIX"),
            None => true,
        };
        if !covered_by_mrs {
            extras.push(rule.to_string());
        }
    }
    Ok(extras)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn scratch(tag: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "clashedge-rule-sets-{}-{}-{}",
            tag,
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("rules")).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    const MIXED_YAML: &str = r#"
payload:
  - "DOMAIN,exact.example.com"
  - "DOMAIN-SUFFIX,example.org"
  - "IP-CIDR,149.154.160.0/20"
  - "IP-CIDR6,2001:67c:4e8::/48"
"#;

    #[test]
    fn no_mrs_files_keeps_default_providers() {
        let dir = scratch("none");
        write(&dir.join("rules/direct.yaml"), MIXED_YAML);
        let resolved = resolve(&dir);
        assert!(resolved.overrides.is_empty());
        assert!(!resolved.all_mrs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mrs_splits_non_domain_rules_into_a_classical_companion() {
        let dir = scratch("split");
        write(&dir.join("rules/direct.mrs"), "mrs-bytes");
        write(&dir.join("rules/direct.yaml"), MIXED_YAML);
        let resolved = resolve(&dir);
        let provider = resolved
            .overrides
            .get("direct")
            .expect("direct must use MRS");
        assert_eq!(provider.behavior, "domain");
        assert_eq!(provider.format, "mrs");
        assert_eq!(provider.path, "./rules/direct.mrs");
        assert_eq!(
            provider.extra_path.as_deref(),
            Some("./rules/direct-extra.yaml")
        );

        let extra_text = std::fs::read_to_string(dir.join("rules/direct-extra.yaml")).unwrap();
        let extra: serde_norway::Value = serde_norway::from_str(&extra_text).unwrap();
        let rules: Vec<&str> = extra
            .get("payload")
            .and_then(|v| v.as_sequence())
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(
            rules,
            vec!["IP-CIDR,149.154.160.0/20", "IP-CIDR6,2001:67c:4e8::/48"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn domain_only_mrs_has_no_extra_provider_and_uses_cache() {
        let dir = scratch("domain-only");
        let yaml = dir.join("rules/ad.yaml");
        write(&yaml, "payload:\n  - \"DOMAIN-SUFFIX,ads.example\"\n");
        write(&dir.join("rules/ad.mrs"), "mrs-bytes");
        let resolved = resolve(&dir);
        let provider = resolved.overrides.get("ad").unwrap();
        assert_eq!(provider.extra_path, None);
        let companion = dir.join("rules/ad-extra.yaml");
        assert_eq!(std::fs::read(&companion).unwrap(), EMPTY_COMPANION);

        // Second run trusts the cached sentinel and leaves the file untouched.
        let before = std::fs::metadata(&companion).unwrap().modified().unwrap();
        let again = resolve(&dir).overrides.get("ad").unwrap().clone();
        assert_eq!(again, *provider);
        assert_eq!(
            std::fs::metadata(&companion).unwrap().modified().unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_mrs_sets_report_complete_coverage() {
        let dir = scratch("all");
        for name in mrs_rule_sets() {
            write(&dir.join(format!("rules/{name}.mrs")), "mrs-bytes");
            write(
                &dir.join(format!("rules/{name}.yaml")),
                "payload:\n  - \"DOMAIN-SUFFIX,example.com\"\n",
            );
        }
        let resolved = resolve(&dir);
        assert!(resolved.all_mrs);
        assert_eq!(resolved.overrides.len(), mrs_rule_sets().count());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_yaml_falls_back_instead_of_dropping_rules() {
        let dir = scratch("bad");
        write(&dir.join("rules/proxy.mrs"), "mrs-bytes");
        write(&dir.join("rules/proxy.yaml"), "not: [valid");
        let resolved = resolve(&dir);
        assert!(!resolved.overrides.contains_key("proxy"));
        assert!(!dir.join("rules/proxy-extra.yaml").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_string_payload_entry_disables_mrs_for_that_set() {
        let dir = scratch("non-string");
        write(&dir.join("rules/ad.mrs"), "mrs-bytes");
        write(
            &dir.join("rules/ad.yaml"),
            "payload:\n  - DOMAIN-SUFFIX,a.com\n  - 123\n",
        );
        assert!(!resolve(&dir).overrides.contains_key("ad"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_companion_is_regenerated_after_master_changes() {
        let dir = scratch("stale");
        let yaml = dir.join("rules/proxy.yaml");
        write(&yaml, MIXED_YAML);
        write(&dir.join("rules/proxy.mrs"), "mrs-bytes");
        assert!(resolve(&dir).overrides.contains_key("proxy"));
        let companion = dir.join("rules/proxy-extra.yaml");
        assert!(std::fs::read_to_string(&companion)
            .unwrap()
            .contains("IP-CIDR"));

        std::thread::sleep(std::time::Duration::from_millis(30));
        write(&yaml, "payload:\n  - \"DOMAIN-SUFFIX,example.org\"\n");
        let resolved = resolve(&dir);
        assert_eq!(resolved.overrides.get("proxy").unwrap().extra_path, None);
        assert_eq!(std::fs::read(&companion).unwrap(), EMPTY_COMPANION);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
