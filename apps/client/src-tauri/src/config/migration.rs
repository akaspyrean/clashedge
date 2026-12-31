use crate::config::model::Config;
use crate::util::error::{Error, Result};

pub fn migrate_content(content: &str) -> Result<Config> {
    let value: serde_norway::Value = serde_norway::from_str(content)
        .map_err(|e| Error::ConfigParse(format!("not valid YAML: {}", e)))?;
    if !value.is_mapping() {
        return Err(Error::ConfigParse(
            "config root must be a YAML mapping".to_string(),
        ));
    }
    let mut config = match serde_norway::from_value::<Config>(value.clone()) {
        Ok(config) => config,
        Err(_) => merge_legacy_value(&value)?,
    };
    merge_nested_proxy_section(&value, &mut config);
    config
        .dns
        .validate_nameserver_policy()
        .map_err(Error::ConfigParse)?;
    if config.proxy.secret == crate::config::model::SECRET_REDACTED {
        config.proxy.secret = String::new();
    }
    Ok(config)
}

fn merge_nested_proxy_section(value: &serde_norway::Value, config: &mut Config) {
    let Some(map) = value.as_mapping() else {
        return;
    };
    if field(map, "external-controller").is_none() {
        if let Some(v) = sub_mapping(map, "proxy")
            .and_then(|m| as_string(field(m, "external-controller")))
            .filter(|s| !s.is_empty())
        {
            config.proxy.external_controller = v;
        }
    }
    if field(map, "secret").is_none() {
        if let Some(v) = sub_mapping(map, "proxy")
            .and_then(|m| as_string(field(m, "secret")))
            .filter(|s| !s.is_empty() && s != crate::config::model::SECRET_REDACTED)
        {
            config.proxy.secret = v;
        }
    }
}

fn field<'a>(map: &'a serde_norway::Mapping, name: &str) -> Option<&'a serde_norway::Value> {
    let kebab = serde_norway::Value::String(name.to_string());
    if let Some(v) = map.get(&kebab) {
        return Some(v);
    }
    let snake = serde_norway::Value::String(name.replace('-', "_"));
    map.get(&snake)
}

fn as_bool(v: Option<&serde_norway::Value>) -> Option<bool> {
    v.and_then(|v| v.as_bool())
}

fn as_string(v: Option<&serde_norway::Value>) -> Option<String> {
    v.and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn as_u16(v: Option<&serde_norway::Value>) -> Option<u16> {
    v.and_then(|v| v.as_u64())
        .and_then(|n| u16::try_from(n).ok())
}

fn as_string_list(v: Option<&serde_norway::Value>) -> Option<Vec<String>> {
    v.and_then(|v| v.as_sequence()).map(|seq| {
        seq.iter()
            .filter_map(|item| item.as_str().map(|s| s.to_string()))
            .collect()
    })
}

fn sub_mapping<'a>(
    map: &'a serde_norway::Mapping,
    name: &str,
) -> Option<&'a serde_norway::Mapping> {
    field(map, name).and_then(|v| v.as_mapping())
}

fn merge_legacy_value(value: &serde_norway::Value) -> Result<Config> {
    let mut config = Config::default();
    let Some(map) = value.as_mapping() else {
        return Ok(config);
    };

    let general = &mut config.general;
    if let Some(v) = as_u16(field(map, "mixed-port")) {
        general.mixed_port = v;
    }
    if let Some(v) = as_bool(field(map, "allow-lan")) {
        general.allow_lan = v;
    }
    if let Some(v) = as_string(field(map, "log-level")).filter(|s| !s.is_empty()) {
        general.log_level = v;
    }
    if let Some(v) = as_bool(field(map, "ipv6")) {
        general.ipv6 = v;
    }
    if let Some(v) = field(map, "geodata-mode").cloned().filter(|v| !v.is_null()) {
        general.geodata_mode = v;
    }
    if let Some(v) = as_bool(field(map, "geo-auto-update")) {
        general.geo_auto_update = v;
    }
    if let Some(v) = as_string(field(map, "find-process-mode")).filter(|s| !s.is_empty()) {
        general.find_process_mode = v;
    }
    if let Some(v) =
        as_string(field(map, "mode").or_else(|| field(map, "proxy-mode"))).filter(|s| !s.is_empty())
    {
        general.proxy_mode = v;
    }
    if let Some(v) = as_string(field(map, "profile")) {
        general.profile = v;
    }
    if let Some(v) = as_bool(field(map, "kill-switch")) {
        general.kill_switch = v;
    }

    let controller_section = sub_mapping(map, "proxy");
    if let Some(v) = as_string(
        field(map, "external-controller")
            .or_else(|| controller_section.and_then(|m| field(m, "external-controller"))),
    )
    .filter(|s| !s.is_empty())
    {
        config.proxy.external_controller = v;
    }
    if let Some(v) = as_string(
        field(map, "secret").or_else(|| controller_section.and_then(|m| field(m, "secret"))),
    ) {
        if !v.is_empty() && v != crate::config::model::SECRET_REDACTED {
            config.proxy.secret = v;
        }
    }

    if let Some(tun) = sub_mapping(map, "tun") {
        if let Some(v) = as_bool(field(tun, "enable")) {
            config.tun.enable = v;
        }
        if let Some(v) = as_string(field(tun, "stack")).filter(|s| !s.is_empty()) {
            config.tun.stack = v;
        }
        if let Some(v) = as_bool(field(tun, "auto-route")) {
            config.tun.auto_route = v;
        }
        if let Some(v) = as_bool(field(tun, "auto-detect-interface")) {
            config.tun.auto_detect_interface = v;
        }
        if let Some(v) = as_string(field(tun, "interface-name")).filter(|s| !s.is_empty()) {
            config.tun.interface_name = Some(v);
        }
        if let Some(v) = as_bool(field(tun, "strict-route")) {
            config.tun.strict_route = v;
        }
        if let Some(v) = as_bool(field(tun, "endpoint-independent-nat")) {
            config.tun.endpoint_independent_nat = v;
        }
        if let Some(v) = as_string_list(field(tun, "dns-hijack")) {
            if !v.is_empty() {
                config.tun.dns_hijack = v;
            }
        }
    }

    if let Some(dns) = sub_mapping(map, "dns") {
        if let Some(v) = as_bool(field(dns, "enable")) {
            config.dns.enable = v;
        }
        if let Some(v) = as_bool(field(dns, "ipv6")) {
            config.dns.ipv6 = v;
        }
        if let Some(v) = as_bool(field(dns, "prefer-h3")) {
            config.dns.prefer_h3 = v;
        }
        if let Some(v) = as_string(field(dns, "listen")).filter(|s| !s.is_empty()) {
            config.dns.listen = v;
        }
        if let Some(v) = as_string(field(dns, "enhanced-mode")).filter(|s| !s.is_empty()) {
            config.dns.enhanced_mode = v;
        }
        if let Some(v) = as_string(field(dns, "fake-ip-range")).filter(|s| !s.is_empty()) {
            config.dns.fake_ip_range = v;
        }
        if let Some(v) = as_string_list(field(dns, "fake-ip-filter")) {
            if !v.is_empty() {
                config.dns.fake_ip_filter = v;
            }
        }
        if let Some(v) = as_string_list(field(dns, "default-nameserver")) {
            if !v.is_empty() {
                config.dns.default_nameserver = v;
            }
        }
        let mut nameserver_overridden = false;
        if let Some(v) = as_string_list(field(dns, "nameserver")) {
            if !v.is_empty() {
                config.dns.nameserver = v;
                nameserver_overridden = true;
            }
        }
        if let Some(policy_value) = field(dns, "nameserver-policy") {
            let policy = serde_norway::from_value::<
                std::collections::BTreeMap<
                    String,
                    clashedge_core::contracts::configuration::model::NameserverPolicyValue,
                >,
            >(policy_value.clone())
            .map_err(|e| Error::ConfigParse(format!("dns.nameserver-policy 无效: {}", e)))?;
            config.dns.nameserver_policy = policy;
        } else if nameserver_overridden {
            config.dns.nameserver_policy.clear();
        }
        if let Some(v) = as_bool(field(dns, "disable-doh")) {
            config.dns.disable_doh = v;
        }
        if let Some(v) = as_string_list(field(dns, "doh-endpoints")) {
            config.dns.doh_endpoints = v;
        }
        if let Some(v) = as_string_list(field(dns, "proxy-server-nameserver")) {
            if !v.is_empty() {
                config.dns.proxy_server_nameserver = v;
            }
        }
    }

    if let Some(advanced) = sub_mapping(map, "advanced") {
        if let Some(v) = as_string(field(advanced, "geoip-url")) {
            config.advanced.geoip_url = v;
        }
        if let Some(v) = as_string(field(advanced, "geosite-url")) {
            config.advanced.geosite_url = v;
        }
    }

    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_flat_layout() {
        let yaml = r#"
mixed-port: 7897
allow-lan: true
log-level: warning
find-process-mode: strict
proxy-mode: global
external-controller: 127.0.0.1:9091
secret: mysecret

dns:
  enable: false
  listen: 127.0.0.1:1053

tun:
  enable: true
  stack: gvisor
"#;
        let config = migrate_content(yaml).unwrap();
        assert_eq!(config.general.mixed_port, 7897);
        assert!(config.general.allow_lan);
        assert_eq!(config.general.log_level, "warning");
        assert_eq!(config.general.find_process_mode, "strict");
        assert_eq!(config.general.proxy_mode, "global");
        assert_eq!(config.proxy.external_controller, "127.0.0.1:9091");
        assert_eq!(config.proxy.secret, "mysecret");
        assert!(!config.dns.enable);
        assert_eq!(config.dns.listen, "127.0.0.1:1053");
        assert!(config.tun.enable);
        assert_eq!(config.tun.stack, "gvisor");
        assert!(!config.dns.nameserver.is_empty());
    }

    #[test]
    fn legacy_layout_defaults_kill_switch_on_and_preserves_explicit_off() {
        let legacy = migrate_content("mixed-port: 7897\n").unwrap();
        assert!(
            legacy.general.kill_switch,
            "legacy config without kill-switch must migrate to enabled"
        );

        let explicit_off = migrate_content("mixed-port: 7897\nkill-switch: false\n").unwrap();
        assert!(!explicit_off.general.kill_switch);
    }

    #[test]
    fn migrates_sectioned_layout() {
        let yaml = r#"
mixed-port: 7890
proxy:
  external-controller: 127.0.0.1:9090
  secret: section-secret
"#;
        let config = migrate_content(yaml).unwrap();
        assert_eq!(config.proxy.external_controller, "127.0.0.1:9090");
        assert_eq!(config.proxy.secret, "section-secret");
    }

    #[test]
    fn legacy_fallback_dns_keeps_empty_policy_for_unified_migration() {
        let yaml = r#"
mixed-port: 7897
kill-switch: legacy-invalid-bool
dns:
  nameserver:
    - https://dns.alidns.com/dns-query
    - https://doh.pub/dns-query
"#;
        let config = migrate_content(yaml).unwrap();
        assert!(
            config.dns.nameserver_policy.is_empty(),
            "fallback path must not prefill the default policy"
        );
        let migrated = clashedge_core::config::merge_rules(config);
        assert_eq!(
            migrated.dns.nameserver,
            vec![
                "https://1.1.1.1/dns-query".to_string(),
                "https://8.8.8.8/dns-query".to_string()
            ]
        );
        assert!(migrated
            .dns
            .nameserver_policy
            .contains_key("geosite:cn,private"));
    }

    #[test]
    fn legacy_fallback_keeps_dns_safety_fields_and_rejects_bad_policy() {
        let yaml = r#"
kill-switch: legacy-invalid-bool
dns:
  disable-doh: true
  doh-endpoints:
    - https://doh.example/dns-query
  nameserver-policy:
    "+.internal":
      - 10.0.0.1
"#;
        let config = migrate_content(yaml).unwrap();
        assert!(config.dns.disable_doh);
        assert_eq!(
            config.dns.doh_endpoints,
            vec!["https://doh.example/dns-query".to_string()]
        );
        assert!(config.dns.nameserver_policy.contains_key("+.internal"));

        let bad = r#"
kill-switch: legacy-invalid-bool
dns:
  disable-doh: true
  nameserver-policy:
    "+.good": 10.0.0.1
    "+.bad": null
"#;
        assert!(migrate_content(bad).is_err());
    }

    #[test]
    fn legacy_fallback_dns_without_resolvers_gets_split_defaults() {
        let yaml = "kill-switch: legacy-invalid-bool\ndns:\n  enable: true\n";
        let config = migrate_content(yaml).unwrap();
        let migrated = clashedge_core::config::merge_rules(config);
        assert_eq!(
            migrated.dns.nameserver,
            vec![
                "https://1.1.1.1/dns-query".to_string(),
                "https://8.8.8.8/dns-query".to_string()
            ]
        );
        assert!(migrated
            .dns
            .nameserver_policy
            .contains_key("geosite:cn,private"));
    }

    #[test]
    fn parses_nameserver_policy_in_sectioned_and_new_configs() {
        let yaml = r#"
mixed-port: 7890
dns:
  nameserver:
    - https://1.1.1.1/dns-query
  nameserver-policy:
    geosite:cn:
      - https://doh.pub/dns-query
"#;
        let config = migrate_content(yaml).unwrap();
        assert_eq!(
            config.dns.nameserver,
            vec!["https://1.1.1.1/dns-query".to_string()]
        );
        assert_eq!(config.dns.nameserver_policy.len(), 1);
        assert!(config.dns.nameserver_policy.contains_key("geosite:cn"));
    }

    #[test]
    fn passes_new_format_through() {
        let mut config = Config::default();
        config.general.mixed_port = 7899;
        config.general.allow_lan = true;
        let yaml = serde_norway::to_string(&config).unwrap();
        let migrated = migrate_content(&yaml).unwrap();
        assert_eq!(migrated.general.mixed_port, 7899);
        assert!(migrated.general.allow_lan);
    }

    #[test]
    fn loads_legacy_tun_with_or_without_dns_hijack() {
        let yaml = "mixed-port: 7890\ntun:\n  enable: true\n  stack: gvisor\n";
        let config = migrate_content(yaml).unwrap();
        assert_eq!(config.tun.stack, "gvisor");
        assert_eq!(
            config.tun.dns_hijack,
            vec!["any:53".to_string(), "tcp://any:53".to_string()],
            "missing dns-hijack must default"
        );

        let yaml = "mixed-port: 7890\ntun:\n  enable: true\n  stack: mixed\n  dns-hijack:\n    - 1.1.1.1:53\n";
        let config = migrate_content(yaml).unwrap();
        assert_eq!(
            config.tun.dns_hijack,
            vec!["1.1.1.1:53".to_string()],
            "existing dns-hijack must be preserved"
        );
    }

    /// 非 YAML / 根节点非 mapping → 明确报错（绝不返回默认配置冒充成功）
    #[test]
    fn rejects_invalid_yaml() {
        assert!(migrate_content("key: [unclosed").is_err());
        assert!(migrate_content("{broken").is_err());
        assert!(migrate_content("- just\n- a\n- list\n").is_err());
        assert!(migrate_content("").is_err());
    }

    /// 注意占位符以 `*` 开头，YAML 中必须加引号（否则是 alias 语法）。
    #[test]
    fn redacted_secret_not_merged() {
        let yaml = format!(
            "mixed-port: 7890\nsecret: \"{}\"\n",
            crate::config::model::SECRET_REDACTED
        );
        let config = migrate_content(&yaml).unwrap();
        assert_ne!(config.proxy.secret, crate::config::model::SECRET_REDACTED);
    }
}
