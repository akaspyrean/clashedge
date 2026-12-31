use serde_norway::{Mapping, Value};

use crate::contracts::configuration::model::{
    migrate_builtin_proxy_groups, migrate_builtin_rule_providers, migrate_tun_and_dns,
    normalize_per_app, NameserverPolicyValue,
};
use crate::contracts::configuration::product_data::{
    GROUP_AI, GROUP_AUTO, GROUP_LADDER, GROUP_MANUAL, GROUP_MEDIA,
};
use crate::contracts::configuration::{default_rule_providers, default_tun_stack};
use crate::contracts::{ApplicationConfig, ApplicationError, ErrorCategory};

use crate::config::constants::{
    APP_GEODATA_MODES, PROFILE_SECTION_YAML, SNIFFER_YAML, VALID_FIND_PROCESS_MODES,
    VALID_LOG_LEVELS, VALID_PROXY_MODES, VALID_TUN_STACKS,
};

static SNIFFER_VAL: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
static PROFILE_SECTION_VAL: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

fn sniffer_val() -> &'static Value {
    SNIFFER_VAL.get_or_init(|| serde_norway::from_str(SNIFFER_YAML).expect("SNIFFER_YAML"))
}
fn profile_section_val() -> &'static Value {
    PROFILE_SECTION_VAL
        .get_or_init(|| serde_norway::from_str(PROFILE_SECTION_YAML).expect("PROFILE_SECTION_YAML"))
}

/// 一旦失败说明模型出现了非法值，必须明确报错而非静默跳过）。
fn ser<T: serde::Serialize>(value: &T) -> Result<Value, ApplicationError> {
    serde_norway::to_value(value).map_err(|e| {
        ApplicationError::new(
            "config.serialize_error",
            ErrorCategory::Configuration,
            "errors.config_serialize_failed",
            true,
            false,
            [("detail", e.to_string())],
        )
    })
}

pub fn build_runtime_config(
    app: &ApplicationConfig,
    profile_content: Option<&str>,
    external_controller_pipe: &str,
) -> Result<Value, ApplicationError> {
    let profile_proxies = parse_profile_proxies(profile_content)?;
    build_runtime_config_with_proxies(app, profile_proxies, external_controller_pipe)
}

/// An empty `proxies:` list is treated as "not provided" so it cannot mask
fn parse_profile_proxies(
    profile_content: Option<&str>,
) -> Result<Option<Vec<Value>>, ApplicationError> {
    let profile_map = match profile_content {
        Some(content) if !content.trim().is_empty() => {
            let value: Value = serde_norway::from_str(content).map_err(|e| {
                ApplicationError::new(
                    "config.parse_error",
                    ErrorCategory::Configuration,
                    "errors.config_parse_failed",
                    true,
                    false,
                    [("detail", e.to_string())],
                )
            })?;
            value.as_mapping().cloned().unwrap_or_default()
        }
        _ => Mapping::new(),
    };
    Ok(profile_map
        .get("proxies")
        .and_then(|value| value.as_sequence())
        .filter(|sequence| !sequence.is_empty())
        .cloned())
}

/// file cannot represent (a domain MRS file carries only domain patterns;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSetProvider {
    pub behavior: String,
    pub format: String,
    pub path: String,
    pub extra_path: Option<String>,
}

pub fn build_runtime_config_with_providers(
    app: &ApplicationConfig,
    profile_proxies: Option<Vec<Value>>,
    external_controller_pipe: &str,
    providers: &std::collections::BTreeMap<String, RuleSetProvider>,
) -> Result<Value, ApplicationError> {
    build_runtime_config_inner(app, profile_proxies, external_controller_pipe, providers)
}

pub fn build_runtime_config_with_proxies(
    app: &ApplicationConfig,
    profile_proxies: Option<Vec<Value>>,
    external_controller_pipe: &str,
) -> Result<Value, ApplicationError> {
    build_runtime_config_inner(
        app,
        profile_proxies,
        external_controller_pipe,
        &std::collections::BTreeMap::new(),
    )
}

fn build_runtime_config_inner(
    app: &ApplicationConfig,
    profile_proxies: Option<Vec<Value>>,
    external_controller_pipe: &str,
    rule_provider_overrides: &std::collections::BTreeMap<String, RuleSetProvider>,
) -> Result<Value, ApplicationError> {
    let mut map = Mapping::new();
    macro_rules! put {
        ($k:expr, $v:expr) => {
            map.insert(Value::String($k.to_string()), $v);
        };
    }

    put!("mixed-port", Value::from(app.general.mixed_port));
    put!("allow-lan", Value::from(app.general.allow_lan));
    if app.general.allow_lan {
        let bind = app.general.bind_address.as_deref().unwrap_or("").trim();
        let bind_valid = !bind.is_empty()
            && (bind == "*"
                || bind.parse::<std::net::IpAddr>().is_ok()
                || (!bind.chars().any(|c| c.is_whitespace() || c.is_control())
                    && !bind.contains('|')));
        if bind_valid {
            put!("bind-address", Value::from(bind.to_string()));
        }
        let allowed: Vec<String> = app
            .general
            .lan_allowed_ips
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .filter(|s| s.parse::<ipnet::IpNet>().is_ok() || s.parse::<std::net::IpAddr>().is_ok())
            .collect();
        if !allowed.is_empty() {
            put!("lan-allowed-ips", ser(&allowed)?);
        }
    }
    put!("mode", Value::from(app.general.proxy_mode.clone()));
    let log_level = {
        let l = app.general.log_level.trim().to_ascii_lowercase();
        if VALID_LOG_LEVELS.contains(&l.as_str()) {
            l
        } else {
            "info".to_string()
        }
    };
    put!("log-level", Value::from(log_level));
    put!("ipv6", Value::from(app.general.ipv6));
    put!(
        "find-process-mode",
        Value::from(app.general.find_process_mode.clone())
    );
    put!(
        "external-controller",
        Value::from(app.proxy.external_controller.clone())
    );
    put!("secret", Value::from(app.proxy.secret.clone()));
    put!(
        "external-controller-pipe",
        Value::from(external_controller_pipe.to_string())
    );
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
    let mut tun_value = ser(&app.tun)?;
    #[cfg(target_os = "windows")]
    if let Some(tun_map) = tun_value.as_mapping_mut() {
        tun_map.remove(Value::String("interface-name".to_string()));
        tun_map.insert(
            Value::String("device".to_string()),
            Value::String(app.tun.effective_windows_interface_name().to_string()),
        );
    }
    put!("tun", tun_value);
    if app.general.sniffer {
        put!("sniffer", sniffer_val().clone());
    }

    let mut dns_val = ser(&app.dns)?;
    if let Some(dns_map) = dns_val.as_mapping_mut() {
        dns_map.remove(Value::String("disable-doh".to_string()));
        dns_map.remove(Value::String("doh-endpoints".to_string()));
        if app.dns.disable_doh {
            dns_map.remove(Value::String("nameserver-policy".to_string()));
            dns_map.insert(
                Value::String("nameserver".to_string()),
                ser(&app.dns.proxy_server_nameserver)?,
            );
        }
        // mihomo requires proxy-server-nameserver for respect-rules; without
        // it the core refuses to start. Upstream DNS queries then follow the
        // routing rules instead of always egressing directly.
        if !app.dns.proxy_server_nameserver.is_empty() {
            dns_map.insert(
                Value::String("respect-rules".to_string()),
                Value::Bool(true),
            );
        }
    }
    if app.tun.enable {
        if let Some(dns_map) = dns_val.as_mapping_mut() {
            dns_map.insert(Value::String("enable".to_string()), Value::Bool(true));
            let filter_key = Value::String("fake-ip-filter".to_string());
            let mut filter_list: Vec<String> = dns_map
                .get(&filter_key)
                .and_then(|v| v.as_sequence())
                .map(|seq| {
                    seq.iter()
                        .filter_map(|item| item.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            for domain in [
                "+.msftconnecttest.com",
                "+.msftncsi.com",
                "msftconnecttest.com",
                "msftncsi.com",
                "stun.*",
            ] {
                if !filter_list.iter().any(|item| item == domain) {
                    filter_list.push(domain.to_string());
                }
            }
            dns_map.insert(filter_key, ser(&filter_list)?);
        }
    }
    put!("dns", dns_val);

    put!("tcp-concurrent", Value::from(app.advanced.tcp_concurrent));
    put!("unified-delay", Value::from(app.advanced.unified_delay));
    put!("profile", profile_section_val().clone());
    put!("keep-alive-interval", Value::from(15));
    put!("keep-alive-idle", Value::from(60));
    put!("global-client-fingerprint", Value::from("chrome"));
    // Pin the low-memory geodata paths explicitly: upstream defaults are
    // `memconservative` + `succinct` today, and a default flip must not
    put!("geodata-loader", Value::from("memconservative"));
    put!("geosite-matcher", Value::from("succinct"));
    put!("geo-auto-update", Value::from(false));

    let geodata_is_app_level = app
        .general
        .geodata_mode
        .as_str()
        .is_some_and(|s| APP_GEODATA_MODES.contains(&s));
    let geodata_is_empty = app
        .general
        .geodata_mode
        .as_str()
        .is_some_and(|s| s.is_empty());
    if !geodata_is_app_level && !geodata_is_empty {
        put!("geodata-mode", app.general.geodata_mode.clone());
    }

    let mut groups = app.proxy_groups.clone();
    let effective_proxies = profile_proxies.or_else(|| {
        app.extra
            .get("proxies")
            .and_then(|v| v.as_sequence())
            .filter(|s| !s.is_empty())
            .cloned()
    });
    if let Some(proxies) = &effective_proxies {
        let node_names: Vec<String> = proxies
            .iter()
            .filter_map(|p| p.get("name").and_then(|n| n.as_str()).map(str::to_string))
            .collect();
        if !node_names.is_empty() {
            for group in groups.iter_mut() {
                let Some(gmap) = group.as_mapping_mut() else {
                    continue;
                };
                let Some(gname) = gmap
                    .get("name")
                    .and_then(|n| n.as_str())
                    .map(str::to_string)
                else {
                    continue;
                };
                if gname == GROUP_AUTO {
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        plist.clear();
                        for n in &node_names {
                            plist.push(Value::from(n.clone()));
                        }
                    }
                } else if gname == GROUP_MANUAL {
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        plist.clear();
                        for n in &node_names {
                            plist.push(Value::from(n.clone()));
                        }
                    }
                } else if matches!(gname.as_str(), GROUP_LADDER | GROUP_AI | GROUP_MEDIA) {
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        for n in &node_names {
                            if !plist.iter().any(|v| v.as_str() == Some(n)) {
                                plist.push(Value::from(n.clone()));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut drop_auto_group = false;
    if let Some(proxies) = effective_proxies {
        put!("proxies", Value::Sequence(proxies));
    }
    for group in groups.iter_mut() {
        let Some(gmap) = group.as_mapping_mut() else {
            continue;
        };
        let Some(gname) = gmap
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        if gname == GROUP_AUTO {
            let is_empty = gmap
                .get("proxies")
                .and_then(|p| p.as_sequence())
                .map(|s| s.is_empty())
                .unwrap_or(true);
            if is_empty {
                drop_auto_group = true;
            }
        }
    }
    if drop_auto_group {
        groups.retain(|g| g.get("name").and_then(|n| n.as_str()).unwrap_or("") != GROUP_AUTO);
    }
    let auto_group_present = groups
        .iter()
        .any(|group| group.get("name").and_then(Value::as_str) == Some(GROUP_AUTO));
    if !auto_group_present {
        for group in groups.iter_mut() {
            let Some(gmap) = group.as_mapping_mut() else {
                continue;
            };
            if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                plist.retain(|v| v.as_str() != Some(GROUP_AUTO));
            }
        }
    }
    for group in groups.iter_mut() {
        let Some(gmap) = group.as_mapping_mut() else {
            continue;
        };
        if gmap.get("name").and_then(Value::as_str) != Some(GROUP_MANUAL) {
            continue;
        }
        let is_empty = gmap
            .get("proxies")
            .and_then(Value::as_sequence)
            .is_none_or(|proxies| proxies.is_empty());
        if is_empty {
            let fallback = if app.general.kill_switch && app.tun.enable {
                "REJECT"
            } else {
                "DIRECT"
            };
            gmap.insert(
                Value::from("proxies"),
                Value::Sequence(vec![Value::from(fallback)]),
            );
        }
    }
    put!("proxy-groups", Value::Sequence(groups));

    // can never fire) but Mihomo keeps every entry. Keep the first occurrence.
    let mut seen_rules = std::collections::HashSet::new();
    let mut rules: Vec<String> = Vec::with_capacity(app.rules.len());
    for rule in &app.rules {
        if !seen_rules.insert(rule.clone()) {
            continue;
        }
        rules.push(rule.clone());
        if let Some((set, target)) = rule
            .strip_prefix("RULE-SET,")
            .and_then(|rest| rest.split_once(','))
        {
            if rule_provider_overrides
                .get(set)
                .is_some_and(|provider| provider.extra_path.is_some())
            {
                let extra_rule = format!("RULE-SET,{set}-extra,{target}");
                if seen_rules.insert(extra_rule.clone()) {
                    rules.push(extra_rule);
                }
            }
        }
    }
    put!("rules", ser(&rules)?);

    if !map.contains_key("rule-providers") {
        let mut providers = default_rule_providers();
        for (name, provider) in rule_provider_overrides {
            let mut entry = Mapping::new();
            entry.insert(Value::from("type"), Value::from("file"));
            entry.insert(
                Value::from("behavior"),
                Value::from(provider.behavior.as_str()),
            );
            if !provider.format.is_empty() {
                entry.insert(Value::from("format"), Value::from(provider.format.as_str()));
            }
            entry.insert(Value::from("path"), Value::from(provider.path.as_str()));
            providers.insert(name.clone(), Value::Mapping(entry));
            if let Some(extra_path) = provider.extra_path.as_deref() {
                let mut entry = Mapping::new();
                entry.insert(Value::from("type"), Value::from("file"));
                entry.insert(Value::from("behavior"), Value::from("classical"));
                entry.insert(Value::from("format"), Value::from("yaml"));
                entry.insert(Value::from("path"), Value::from(extra_path));
                providers.insert(format!("{name}-extra"), Value::Mapping(entry));
            }
        }
        put!("rule-providers", ser(&providers)?);
    }

    Ok(Value::Mapping(map))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv6Support {
    pub available: bool,
}

impl Ipv6Support {
    pub fn unknown() -> Self {
        Self { available: true }
    }
}

pub fn is_ipv6_dns_server(entry: &str) -> bool {
    let entry = entry.trim();
    let rest = entry
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(entry);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if let Some(inner) = authority
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']').map(|(host, _)| host))
    {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    authority.parse::<std::net::Ipv6Addr>().is_ok()
}

pub fn adapt_ipv6(app: &mut ApplicationConfig, support: Ipv6Support) -> bool {
    if support.available {
        return false;
    }
    let mut changed = false;
    if app.general.ipv6 {
        app.general.ipv6 = false;
        changed = true;
    }
    if app.dns.ipv6 {
        app.dns.ipv6 = false;
        changed = true;
    }
    let mut list_remove_keys = Vec::new();
    for (key, value) in app.dns.nameserver_policy.iter_mut() {
        match value {
            NameserverPolicyValue::Server(entry) => {
                if is_ipv6_dns_server(entry) {
                    list_remove_keys.push(key.clone());
                    changed = true;
                }
            }
            NameserverPolicyValue::Servers(entries) => {
                let before = entries.len();
                entries.retain(|entry| !is_ipv6_dns_server(entry));
                if entries.len() != before {
                    changed = true;
                }
                if entries.is_empty() {
                    list_remove_keys.push(key.clone());
                }
            }
        }
    }
    for key in list_remove_keys {
        app.dns.nameserver_policy.remove(&key);
    }
    for list in [
        &mut app.dns.default_nameserver,
        &mut app.dns.nameserver,
        &mut app.dns.proxy_server_nameserver,
    ] {
        let before = list.len();
        list.retain(|entry| !is_ipv6_dns_server(entry));
        changed |= list.len() != before;
    }
    changed
}

pub fn merge_rules(mut config: ApplicationConfig) -> ApplicationConfig {
    migrate_builtin_rule_providers(&mut config.rule_providers);
    migrate_builtin_proxy_groups(&mut config.proxy_groups);
    migrate_tun_and_dns(&mut config);

    if config.general.proxy_mode.is_empty()
        || !VALID_PROXY_MODES.contains(&config.general.proxy_mode.as_str())
    {
        config.general.proxy_mode = "rule".to_string();
    }
    if let Some(s) = config.general.geodata_mode.as_str() {
        if s.is_empty() {
            config.general.geodata_mode = Value::String("manual".to_string());
        }
    }
    if config.general.find_process_mode.is_empty()
        || !VALID_FIND_PROCESS_MODES.contains(&config.general.find_process_mode.as_str())
    {
        config.general.find_process_mode = "off".to_string();
    }
    if config.tun.stack.is_empty() || !VALID_TUN_STACKS.contains(&config.tun.stack.as_str()) {
        config.tun.stack = default_tun_stack();
    }
    if config.general.profile.is_empty() {
        config.general.profile = "DIRECT".to_string();
    }
    config.per_app = normalize_per_app(&config.per_app.mode, &config.per_app.packages);
    config
}

pub fn builtin_rule_sets() -> &'static [&'static str] {
    crate::contracts::configuration::BUILTIN_RULE_SETS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::configuration::default_proxy_groups;
    use crate::contracts::configuration::default_rules;
    use crate::contracts::configuration::model::{
        AdvancedConfig, DnsConfig, GeneralConfig, ProxyConfig, TunConfig,
    };
    use crate::contracts::configuration::product_data::GROUP_GLOBAL;

    fn test_app() -> ApplicationConfig {
        ApplicationConfig {
            general: GeneralConfig::default(),
            proxy: ProxyConfig::default(),
            tun: TunConfig::default(),
            dns: DnsConfig::default(),
            advanced: AdvancedConfig::default(),
            locale: "zh-CN".to_string(),
            rule_providers: default_rule_providers(),
            proxy_groups: default_proxy_groups(),
            rules: default_rules(),
            extra: Mapping::new(),
            per_app: Default::default(),
        }
    }

    fn ss_node(name: &str) -> Value {
        serde_norway::from_str(&format!(
            "name: {name}\ntype: ss\nserver: 1.2.3.4\nport: 8388\ncipher: aes-128-gcm\npassword: pwd\n"
        ))
        .unwrap()
    }

    #[test]
    fn strips_app_only_keys() {
        let mut app = test_app();
        app.general.mixed_port = 7788;
        app.proxy.external_controller = "127.0.0.1:11111".to_string();
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let map = runtime.as_mapping().unwrap();
        assert!(map.get("profile").and_then(|v| v.as_mapping()).is_some());
        assert!(map.get("locale").is_none());
        assert!(map.get("advanced").is_none());
        assert!(map.get("profiles").is_none());
        assert_eq!(map.get("mixed-port").unwrap().as_u64(), Some(7788));
        assert_eq!(
            map.get("external-controller").unwrap().as_str(),
            Some("127.0.0.1:11111")
        );
        assert_eq!(
            map.get("external-controller-pipe").unwrap().as_str(),
            Some("pipe:x")
        );
        assert_eq!(map.get("mode").unwrap().as_str(), Some("rule"));
        assert!(map.get("rules").is_some());
        assert!(map.get("proxy-groups").is_some());
        assert!(map.get("rule-providers").is_some());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn maps_configured_tun_interface_name_to_mihomo_device() {
        let mut app = test_app();
        app.tun.interface_name = Some("EdgeTunnel".to_string());
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let tun = runtime.get("tun").unwrap();

        assert_eq!(
            tun.get("device").and_then(Value::as_str),
            Some("EdgeTunnel")
        );
        assert!(tun.get("interface-name").is_none());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn uses_a_stable_windows_tun_device_when_no_name_is_configured() {
        let app = test_app();
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let tun = runtime.get("tun").unwrap();

        assert_eq!(
            tun.get("device").and_then(Value::as_str),
            Some(crate::contracts::configuration::model::DEFAULT_WINDOWS_TUN_INTERFACE_NAME)
        );
    }

    #[test]
    fn injects_nodes_into_leaf_groups() {
        let app = test_app();
        let profile =
            serde_norway::to_string(&Value::Sequence(vec![ss_node("Node1"), ss_node("Node2")]))
                .unwrap();
        let profile = format!("proxies:\n{profile}");
        let runtime = build_runtime_config(&app, Some(&profile), "pipe:x").unwrap();
        let map = runtime.as_mapping().unwrap();
        assert_eq!(
            map.get("proxies").unwrap().as_sequence().map(|s| s.len()),
            Some(2)
        );
        let groups = map.get("proxy-groups").unwrap().as_sequence().unwrap();
        let manual = groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(GROUP_MANUAL))
            .unwrap();
        let names: Vec<&str> = manual
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        assert_eq!(names, vec!["Node1", "Node2"]);
        let auto = groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(GROUP_AUTO))
            .unwrap();
        let names: Vec<&str> = auto
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        assert_eq!(names, vec!["Node1", "Node2"]);
    }

    #[test]
    fn accepts_a_premerged_deduplicated_node_list() {
        let app = test_app();
        let mut other = ss_node("Other");
        if let Some(map) = other.as_mapping_mut() {
            map.insert(Value::String("port".into()), Value::from(9999));
        }
        let pool = crate::node_pool::build_node_pool([
            ("sub-a".to_string(), vec![ss_node("Shared"), other]),
            ("sub-b".to_string(), vec![ss_node("Shared")]),
        ]);
        assert_eq!(pool.nodes.len(), 2);
        assert_eq!(pool.merged, 1);

        let runtime =
            build_runtime_config_with_proxies(&app, Some(pool.into_proxies()), "pipe:x").unwrap();
        let map = runtime.as_mapping().unwrap();
        let names: Vec<&str> = map
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|p| p.get("name").and_then(|n| n.as_str()))
            .collect();
        assert_eq!(names, vec!["Shared", "Other"]);
    }

    #[test]
    fn scenarios_default_to_manual_without_auto_child_groups() {
        let app = test_app();
        let profile =
            serde_norway::to_string(&Value::Sequence(vec![ss_node("Node1"), ss_node("Node2")]))
                .unwrap();
        let profile = format!("proxies:\n{profile}");
        let runtime = build_runtime_config(&app, Some(&profile), "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        let group = |name: &str| {
            groups
                .iter()
                .find(|g| g.get("name").and_then(Value::as_str) == Some(name))
                .unwrap_or_else(|| panic!("missing group {name}"))
        };

        for scenario in [GROUP_AI, GROUP_MEDIA] {
            let first = group(scenario)
                .get("proxies")
                .and_then(Value::as_sequence)
                .and_then(|proxies| proxies.first())
                .and_then(Value::as_str)
                .unwrap();
            assert_eq!(first, GROUP_MANUAL, "{scenario} must default to manual");
        }
        let scenario_groups: Vec<&str> = groups
            .iter()
            .filter_map(|g| g.get("name").and_then(Value::as_str))
            .filter(|name| name.starts_with(GROUP_AI) || name.starts_with(GROUP_MEDIA))
            .collect();
        assert_eq!(scenario_groups, vec![GROUP_AI, GROUP_MEDIA]);
    }

    #[test]
    fn no_manual_fallback_group_is_injected() {
        let app = test_app();
        let profile =
            serde_norway::to_string(&Value::Sequence(vec![ss_node("Node1"), ss_node("Node2")]))
                .unwrap();
        let profile = format!("proxies:\n{profile}");
        let runtime = build_runtime_config(&app, Some(&profile), "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        // The removed fallback group must not come back under any name or be
        assert!(!groups
            .iter()
            .any(|g| g.get("name").and_then(Value::as_str) == Some("人工兜底")));
        for group in groups {
            let proxies = group.get("proxies").and_then(Value::as_sequence);
            assert!(
                !proxies.is_some_and(|list| list.iter().any(|p| p.as_str() == Some("人工兜底"))),
                "group {:?} still references the removed fallback",
                group.get("name").and_then(Value::as_str)
            );
        }
    }

    #[test]
    fn zero_nodes_drops_auto_group_keeps_manual_fail_closed() {
        let mut app = test_app();
        app.general.kill_switch = true;
        app.tun.enable = true;
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        assert!(!groups
            .iter()
            .any(|g| g.get("name").and_then(|n| n.as_str()) == Some(GROUP_AUTO)));
        for name in [GROUP_GLOBAL, GROUP_LADDER, GROUP_AI, GROUP_MEDIA] {
            let group = groups
                .iter()
                .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(name))
                .unwrap();
            let names: Vec<&str> = group
                .get("proxies")
                .unwrap()
                .as_sequence()
                .unwrap()
                .iter()
                .filter_map(|p| p.as_str())
                .collect();
            assert!(
                !names.contains(&GROUP_AUTO),
                "{name} must not reference dropped auto group"
            );
        }
        let manual = groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(GROUP_MANUAL))
            .unwrap();
        let names: Vec<&str> = manual
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        assert_eq!(names, vec!["REJECT"]);
    }

    #[test]
    fn zero_nodes_without_auto_group_keeps_manual_fail_closed() {
        let mut app = test_app();
        app.general.kill_switch = true;
        app.tun.enable = true;
        app.proxy_groups
            .retain(|group| group.get("name").and_then(Value::as_str) != Some(GROUP_AUTO));

        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        let manual = groups
            .iter()
            .find(|group| group.get("name").and_then(Value::as_str) == Some(GROUP_MANUAL))
            .unwrap();
        let proxies = manual.get("proxies").and_then(Value::as_sequence).unwrap();
        assert_eq!(proxies, &[Value::from("REJECT")]);
        let ladder = groups
            .iter()
            .find(|group| group.get("name").and_then(Value::as_str) == Some(GROUP_LADDER))
            .unwrap();
        let ladder_proxies = ladder.get("proxies").and_then(Value::as_sequence).unwrap();
        assert_eq!(
            ladder_proxies.first().and_then(Value::as_str),
            Some(GROUP_MANUAL)
        );
        assert!(!ladder_proxies
            .iter()
            .any(|proxy| proxy.as_str() == Some(GROUP_AUTO)));
    }

    #[test]
    fn zero_nodes_without_kill_switch_keeps_manual_direct() {
        let mut app = test_app();
        app.general.kill_switch = false;
        app.tun.enable = true;
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        let manual = groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(GROUP_MANUAL))
            .unwrap();
        let names: Vec<&str> = manual
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        assert_eq!(names, vec!["DIRECT"]);
    }

    #[test]
    fn respect_rules_is_pinned_only_with_proxy_server_nameserver() {
        let app = test_app();
        assert!(!app.dns.proxy_server_nameserver.is_empty());
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let dns = runtime
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        assert_eq!(
            dns.get("respect-rules").and_then(Value::as_bool),
            Some(true)
        );

        let mut app = test_app();
        app.dns.proxy_server_nameserver.clear();
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let dns = runtime
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        assert!(dns.get("respect-rules").is_none());
    }

    #[test]
    fn disable_doh_falls_back_to_plain_nameservers() {
        let mut app = test_app();
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let dns = runtime
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        let ns = dns.get("nameserver").unwrap().as_sequence().unwrap();
        assert!(
            ns.iter()
                .any(|v| v.as_str().is_some_and(|s| s.starts_with("https://"))),
            "default nameserver must keep DoH endpoints"
        );

        app.dns.disable_doh = true;
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let dns = runtime
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        let ns: Vec<String> = dns
            .get("nameserver")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        assert!(!ns.is_empty() && ns.iter().all(|s| !s.starts_with("https://")));
        assert_eq!(&ns, &app.dns.proxy_server_nameserver);
        assert!(
            dns.get("disable-doh").is_none(),
            "app-level key must not reach runtime"
        );
        assert!(
            dns.get("doh-endpoints").is_none(),
            "app-level DoH endpoint list must not reach runtime"
        );
        assert!(
            dns.get("nameserver-policy").is_none(),
            "plaintext fallback must not keep a DoH policy"
        );
    }

    #[test]
    fn adapt_ipv6_filters_nameserver_policy_servers() {
        use crate::contracts::configuration::model::NameserverPolicyValue;
        use std::collections::BTreeMap;

        let mut app = test_app();
        app.dns.nameserver_policy = BTreeMap::from([
            (
                "v6-only".to_string(),
                NameserverPolicyValue::Server(
                    "https://[2606:4700:4700::1111]/dns-query".to_string(),
                ),
            ),
            (
                "mixed".to_string(),
                NameserverPolicyValue::Servers(vec![
                    "https://1.1.1.1/dns-query".to_string(),
                    "https://[2606:4700:4700::1111]/dns-query".to_string(),
                ]),
            ),
            (
                "all-v6".to_string(),
                NameserverPolicyValue::Servers(vec![
                    "https://[2606:4700:4700::1111]/dns-query".to_string(),
                    "2606:4700:4700::1112".to_string(),
                ]),
            ),
            (
                "v4".to_string(),
                NameserverPolicyValue::Server("https://doh.pub/dns-query".to_string()),
            ),
        ]);

        assert!(adapt_ipv6(&mut app, Ipv6Support { available: false }));
        assert!(!app.dns.nameserver_policy.contains_key("v6-only"));
        assert!(!app.dns.nameserver_policy.contains_key("all-v6"));
        assert_eq!(
            app.dns.nameserver_policy.get("mixed"),
            Some(&NameserverPolicyValue::Servers(vec![
                "https://1.1.1.1/dns-query".to_string()
            ]))
        );
        assert!(app.dns.nameserver_policy.contains_key("v4"));
        assert!(!adapt_ipv6(&mut app, Ipv6Support { available: false }));
    }

    #[test]
    fn runtime_dns_splits_domestic_policy_from_foreign_default() {
        let app = test_app();
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let dns = runtime
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        let nameserver: Vec<&str> = dns
            .get("nameserver")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            nameserver,
            vec!["https://1.1.1.1/dns-query", "https://8.8.8.8/dns-query"]
        );
        let policy = dns
            .get("nameserver-policy")
            .and_then(Value::as_mapping)
            .expect("nameserver-policy must reach runtime");
        let domestic: Vec<&str> = policy
            .get(Value::String("geosite:cn,private".to_string()))
            .and_then(Value::as_sequence)
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            domestic,
            vec![
                "https://dns.alidns.com/dns-query",
                "https://doh.pub/dns-query"
            ]
        );
        assert_eq!(
            dns.get("respect-rules").and_then(Value::as_bool),
            Some(true)
        );

        let yaml = serde_norway::to_string(&runtime).unwrap();
        let reparsed: Value = serde_norway::from_str(&yaml).unwrap();
        let reparsed_dns = reparsed
            .as_mapping()
            .unwrap()
            .get("dns")
            .unwrap()
            .as_mapping()
            .unwrap();
        assert!(reparsed_dns
            .get("nameserver-policy")
            .and_then(Value::as_mapping)
            .unwrap()
            .contains_key(Value::String("geosite:cn,private".to_string())));
    }

    #[test]
    fn subscription_cannot_override_app_switches() {
        let app = test_app();
        let profile = "tcp-concurrent: true\nunified-delay: true\nproxies:\n  - name: N\n    type: ss\n    server: 1.2.3.4\n    port: 8388\n    cipher: aes-128-gcm\n    password: x\n";
        let runtime = build_runtime_config(&app, Some(profile), "pipe:x").unwrap();
        let map = runtime.as_mapping().unwrap();
        assert_eq!(map.get("tcp-concurrent").unwrap().as_bool(), Some(false));
        assert_eq!(map.get("unified-delay").unwrap().as_bool(), Some(false));
    }

    #[test]
    fn duplicate_rules_are_collapsed_keeping_the_first_occurrence() {
        let mut app = test_app();
        app.rules = vec![
            "DOMAIN,first.example,DIRECT".to_string(),
            "MATCH,扶梯出行".to_string(),
            "DOMAIN,first.example,DIRECT".to_string(),
            "MATCH,扶梯出行".to_string(),
        ];
        let runtime = build_runtime_config(&app, None, "pipe:x").unwrap();
        let rules: Vec<&str> = runtime
            .as_mapping()
            .unwrap()
            .get("rules")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(rules, vec!["DOMAIN,first.example,DIRECT", "MATCH,扶梯出行"]);
    }

    #[test]
    fn provider_overrides_split_extra_rules_with_the_same_target() {
        let app = test_app();
        let mut providers = std::collections::BTreeMap::new();
        providers.insert(
            "direct".to_string(),
            RuleSetProvider {
                behavior: "domain".to_string(),
                format: "mrs".to_string(),
                path: "./rules/direct.mrs".to_string(),
                extra_path: Some("./rules/direct-extra.yaml".to_string()),
            },
        );
        providers.insert(
            "ad".to_string(),
            RuleSetProvider {
                behavior: "domain".to_string(),
                format: "mrs".to_string(),
                path: "./rules/ad.mrs".to_string(),
                extra_path: None,
            },
        );
        let runtime =
            build_runtime_config_with_providers(&app, None, "pipe:x", &providers).unwrap();
        let map = runtime.as_mapping().unwrap();

        let rule_providers = map.get("rule-providers").unwrap().as_mapping().unwrap();
        let direct = rule_providers.get("direct").unwrap().as_mapping().unwrap();
        assert_eq!(
            direct.get("behavior").and_then(Value::as_str),
            Some("domain")
        );
        assert_eq!(direct.get("format").and_then(Value::as_str), Some("mrs"));
        assert_eq!(
            direct.get("path").and_then(Value::as_str),
            Some("./rules/direct.mrs")
        );
        let extra = rule_providers
            .get("direct-extra")
            .unwrap()
            .as_mapping()
            .unwrap();
        assert_eq!(
            extra.get("behavior").and_then(Value::as_str),
            Some("classical")
        );
        assert_eq!(
            extra.get("path").and_then(Value::as_str),
            Some("./rules/direct-extra.yaml")
        );
        assert!(rule_providers.get("ad-extra").is_none());
        let ad = rule_providers.get("ad").unwrap().as_mapping().unwrap();
        assert_eq!(ad.get("format").and_then(Value::as_str), Some("mrs"));
        let proxy = rule_providers.get("proxy").unwrap().as_mapping().unwrap();
        assert_eq!(
            proxy.get("behavior").and_then(Value::as_str),
            Some("classical")
        );
        assert_eq!(
            proxy.get("path").and_then(Value::as_str),
            Some("./rules/proxy.yaml")
        );

        let rules: Vec<&str> = map
            .get("rules")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let direct_pos = rules
            .iter()
            .position(|r| *r == "RULE-SET,direct,DIRECT")
            .unwrap();
        assert_eq!(rules[direct_pos + 1], "RULE-SET,direct-extra,DIRECT");
        let ad_pos = rules
            .iter()
            .position(|r| *r == "RULE-SET,ad,REJECT")
            .unwrap();
        assert!(!rules[ad_pos + 1].starts_with("RULE-SET,ad-extra"));
        assert!(rules.contains(&"RULE-SET,proxy,扶梯出行"));
    }

    #[test]
    fn builtin_rule_set_behaviors_drive_mrs_capability() {
        use crate::contracts::configuration::{builtin_rule_set_behavior, mrs_rule_sets};
        assert_eq!(builtin_rule_set_behavior("ad"), Some("domain"));
        assert_eq!(builtin_rule_set_behavior("ai"), Some("classical"));
        let mrs: Vec<&str> = mrs_rule_sets().collect();
        assert_eq!(mrs, vec!["direct", "proxy", "ad"]);
        for name in crate::contracts::configuration::BUILTIN_RULE_SETS {
            assert!(builtin_rule_set_behavior(name).is_some(), "{name}");
        }
    }

    #[test]
    fn low_memory_geodata_modes_are_pinned() {
        let runtime = build_runtime_config(&test_app(), None, "pipe:x").unwrap();
        let map = runtime.as_mapping().unwrap();
        assert_eq!(
            map.get("geodata-loader").and_then(Value::as_str),
            Some("memconservative")
        );
        assert_eq!(
            map.get("geosite-matcher").and_then(Value::as_str),
            Some("succinct")
        );
        assert_eq!(
            map.get("geo-auto-update").and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn ipv6_dns_entries_are_recognized_in_every_supported_shape() {
        for entry in [
            "2606:4700:4700::1111",
            "[2606:4700:4700::1111]:53",
            "tls://[2606:4700:4700::1111]:853",
            "https://[2606:4700:4700::1111]/dns-query",
            "[::1]:1053",
        ] {
            assert!(is_ipv6_dns_server(entry), "{entry}");
        }
        for entry in [
            "1.1.1.1",
            "1.1.1.1:53",
            "https://dns.alidns.com/dns-query",
            "dns.example.com:53",
            "tls://1.1.1.1:853",
            "",
        ] {
            assert!(!is_ipv6_dns_server(entry), "{entry}");
        }
    }

    #[test]
    fn ipv6_config_adapts_to_the_host_capability() {
        let mut app = test_app();
        app.general.ipv6 = true;
        app.dns.ipv6 = true;
        app.dns.default_nameserver = vec!["2606:4700:4700::1111".into(), "223.5.5.5".into()];
        app.dns.nameserver = vec![
            "https://[2606:4700:4700::1111]/dns-query".into(),
            "https://dns.alidns.com/dns-query".into(),
        ];
        app.dns.proxy_server_nameserver =
            vec!["[2606:4700:4700::1111]:53".into(), "119.29.29.29".into()];

        let untouched = app.clone();
        assert!(!adapt_ipv6(&mut app, Ipv6Support { available: true }));
        assert_eq!(app.general.ipv6, untouched.general.ipv6);
        assert_eq!(app.dns.nameserver, untouched.dns.nameserver);

        assert!(adapt_ipv6(&mut app, Ipv6Support { available: false }));
        assert!(!app.general.ipv6);
        assert!(!app.dns.ipv6);
        assert_eq!(app.dns.default_nameserver, vec!["223.5.5.5"]);
        assert_eq!(app.dns.nameserver, vec!["https://dns.alidns.com/dns-query"]);
        assert_eq!(app.dns.proxy_server_nameserver, vec!["119.29.29.29"]);

        // Idempotent (reloads must not keep rewriting the config).
        assert!(!adapt_ipv6(&mut app, Ipv6Support { available: false }));
    }

    #[test]
    fn merge_rules_normalizes_invalid_values() {
        let mut app = test_app();
        app.general.proxy_mode = "bogus".to_string();
        app.general.find_process_mode = String::new();
        app.tun.stack = "bogus".to_string();
        app.general.profile = String::new();
        let out = merge_rules(app);
        assert_eq!(out.general.proxy_mode, "rule");
        assert_eq!(out.general.find_process_mode, "off");
        assert_eq!(out.tun.stack, "mixed");
        assert_eq!(out.general.profile, "DIRECT");
    }
}
