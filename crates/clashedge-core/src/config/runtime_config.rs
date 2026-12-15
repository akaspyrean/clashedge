//! 运行时配置合成（MihomoConfig）：平台无关纯逻辑。
//!
//! 与平台无关的确定性合成：`ApplicationConfig` + 激活 Profile → 只含
//! mihomo 顶层合法键的运行时配置。结构化错误经 `ApplicationError` 上抛，
//! 平台壳层负责落盘（原子写入）与进程下发。

use serde_norway::{Mapping, Value};

use crate::contracts::configuration::model::{
    migrate_builtin_proxy_groups, migrate_builtin_rule_providers, migrate_tun_and_dns,
    normalize_per_app,
};
use crate::contracts::configuration::product_data::{
    GROUP_AI, GROUP_AUTO, GROUP_GLOBAL, GROUP_LADDER, GROUP_MANUAL, GROUP_MEDIA,
};
use crate::contracts::configuration::{default_rule_providers, default_tun_stack};
use crate::contracts::{ApplicationConfig, ApplicationError, ErrorCategory};

use crate::config::constants::{
    APP_GEODATA_MODES, MANUAL_FALLBACK_GROUP, PROFILE_SECTION_YAML, SNIFFER_YAML,
    VALID_FIND_PROCESS_MODES, VALID_LOG_LEVELS, VALID_PROXY_MODES, VALID_TUN_STACKS,
};

static SNIFFER_VAL: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
static PROFILE_SECTION_VAL: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

/// Suffix of the per-scenario url-test group created at runtime.
pub const SCENARIO_AUTO_SUFFIX: &str = " · 自动优选";

/// Give every traffic scenario (AI, media) its own url-test group.
///
/// One shared `自动优选` is not enough for real scenario routing: the fastest
/// node for AI traffic and for media traffic can differ, and a `select` group
/// has no health logic of its own. Each scenario gets a dedicated, `lazy`
/// url-test child (probes only while that scenario is in use, so the extra
/// groups don't multiply background probes), inserted as its first member.
fn add_scenario_auto_groups(groups: &mut Vec<Value>, node_names: &[String]) {
    use std::collections::HashSet;

    let mut used: HashSet<String> = groups
        .iter()
        .filter_map(|group| {
            group
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let mut children = Vec::new();
    for scenario in [GROUP_AI, GROUP_MEDIA] {
        let Some(group) = groups
            .iter_mut()
            .find(|group| group.get("name").and_then(Value::as_str) == Some(scenario))
        else {
            continue;
        };
        let mut name = format!("{scenario}{SCENARIO_AUTO_SUFFIX}");
        let mut suffix = 2;
        while used.contains(&name) {
            name = format!("{scenario}{SCENARIO_AUTO_SUFFIX} ({suffix})");
            suffix += 1;
        }
        used.insert(name.clone());

        let mut child = Mapping::new();
        for (key, value) in [
            ("name", Value::from(name.clone())),
            ("type", Value::from("url-test")),
            ("url", Value::from("https://cp.cloudflare.com/generate_204")),
            ("interval", Value::from(120)),
            ("max-failed-times", Value::from(2)),
            ("tolerance", Value::from(100)),
            ("expected-status", Value::from(204)),
            ("timeout", Value::from(5000)),
            ("lazy", Value::Bool(true)),
        ] {
            child.insert(Value::String(key.to_string()), value);
        }
        child.insert(
            Value::String("proxies".to_string()),
            Value::Sequence(node_names.iter().cloned().map(Value::from).collect()),
        );
        children.push(Value::Mapping(child));

        if let Some(proxies) = group.get_mut("proxies").and_then(Value::as_sequence_mut) {
            proxies.retain(|value| value.as_str() != Some(name.as_str()));
            proxies.insert(0, Value::from(name));
        }
    }
    groups.extend(children);
}

fn sniffer_val() -> &'static Value {
    SNIFFER_VAL.get_or_init(|| serde_norway::from_str(SNIFFER_YAML).expect("SNIFFER_YAML"))
}
fn profile_section_val() -> &'static Value {
    PROFILE_SECTION_VAL
        .get_or_init(|| serde_norway::from_str(PROFILE_SECTION_YAML).expect("PROFILE_SECTION_YAML"))
}

/// 序列化失败统一映射为结构化配置错误（普通配置数据不会失败；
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

/// 生成 mihomo 运行时配置（平台无关纯函数）。
///
/// `external_controller_pipe` 由平台壳层提供（Windows：named pipe 名；
/// 其他平台：回环 TCP 地址）。其余输入全部来自 `ApplicationConfig`，
/// 保证跨平台合成结果字节一致。
pub fn build_runtime_config(
    app: &ApplicationConfig,
    profile_content: Option<&str>,
    external_controller_pipe: &str,
) -> Result<Value, ApplicationError> {
    let profile_proxies = parse_profile_proxies(profile_content)?;
    build_runtime_config_with_proxies(app, profile_proxies, external_controller_pipe)
}

/// Parse the `proxies` list out of one subscription body.
///
/// An empty `proxies:` list is treated as "not provided" so it cannot mask
/// nodes imported explicitly through `extra`.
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

/// Build the runtime config from an already merged / de-duplicated node list.
///
/// The platform shell owns subscription I/O and pooling; this function keeps
/// the single Mihomo config shape (groups, whitelist, zero-node fallback)
/// identical for one subscription or many.
pub fn build_runtime_config_with_proxies(
    app: &ApplicationConfig,
    profile_proxies: Option<Vec<Value>>,
    external_controller_pipe: &str,
) -> Result<Value, ApplicationError> {
    let mut map = Mapping::new();
    macro_rules! put {
        ($k:expr, $v:expr) => {
            map.insert(Value::String($k.to_string()), $v);
        };
    }

    // 1) AppConfig 受控运行时设置（订阅不得覆盖）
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
    put!("tun", ser(&app.tun)?);
    if app.general.sniffer {
        put!("sniffer", sniffer_val().clone());
    }

    // 2) DNS：应用级 disable-doh 兜底（不透传 mihomo）；TUN 开启时强制
    //    DNS + 保全 NCSI/STUN 域名（防连通性误报与 WebRTC 假 IP）。
    let mut dns_val = ser(&app.dns)?;
    if let Some(dns_map) = dns_val.as_mapping_mut() {
        dns_map.remove(Value::String("disable-doh".to_string()));
        if app.dns.disable_doh {
            dns_map.insert(
                Value::String("nameserver".to_string()),
                ser(&app.dns.proxy_server_nameserver)?,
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

    // 3) 高级开关显式写出（false 也写出：防订阅/用户配置渗透顶层键）
    put!("tcp-concurrent", Value::from(app.advanced.tcp_concurrent));
    put!("unified-delay", Value::from(app.advanced.unified_delay));
    // P0-1 选择持久化（store-selected / store-fake-ip）
    put!("profile", profile_section_val().clone());
    // P0-5 TCP keep-alive：显式固定，防默认随 mihomo 版本漂移
    put!("keep-alive-interval", Value::from(15));
    put!("keep-alive-idle", Value::from(60));
    // P0-5 TLS Client Hello 统一伪装 Chrome 指纹，降低节点侧风控误杀
    put!("global-client-fingerprint", Value::from("chrome"));

    // 4) geodata-mode：仅透传 mihomo 语义值（bool / "metax" / "v2ray"）；
    //    应用级值（manual / use-external / remote）与空值不写给 mihomo。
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

    // 5) 订阅顶层键严格白名单：仅 `proxies` 进入（hosts/sniffer/script/listeners
    //    等一律不透传——防止订阅改写控制器或绕过应用分流结构）。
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
                    // 自动优选（url-test）：只放真实节点（DIRECT 不是代理节点，
                    // 注入会让 url-test 把直连当零延迟最优节点永久霸占）
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        plist.clear();
                        for n in &node_names {
                            plist.push(Value::from(n.clone()));
                        }
                    }
                } else if gname == GROUP_MANUAL {
                    // 人工优选（select）：全部有效节点扁平注入，纯手动选择
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        plist.clear();
                        for n in &node_names {
                            plist.push(Value::from(n.clone()));
                        }
                    }
                } else if matches!(gname.as_str(), GROUP_LADDER | GROUP_AI | GROUP_MEDIA) {
                    // 非叶子分流组：保留原选项，追加全部节点供独立直选（分流隔离）
                    if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                        for n in &node_names {
                            if !plist.iter().any(|v| v.as_str() == Some(n)) {
                                plist.push(Value::from(n.clone()));
                            }
                        }
                    }
                }
            }
            // Each scenario gets its own health-based choice instead of sharing
            // the single 自动优选 group.
            add_scenario_auto_groups(&mut groups, &node_names);
        }
        put!("proxies", Value::Sequence(proxies.clone()));
    }

    // 7) 零节点兜底：mihomo 拒绝 proxies 为空的代理组。
    //    自动优选（url-test）零节点时整组删除并剔除全部引用；
    //    人工优选（select）补 DIRECT 兜底。
    let mut drop_auto_group = false;
    let has_real_nodes = effective_proxies.as_ref().is_some_and(|proxies| {
        proxies
            .iter()
            .any(|p| p.get("name").and_then(|n| n.as_str()).is_some())
    });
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
        for group in groups.iter_mut() {
            let Some(gmap) = group.as_mapping_mut() else {
                continue;
            };
            if let Some(plist) = gmap.get_mut("proxies").and_then(|p| p.as_sequence_mut()) {
                plist.retain(|v| v.as_str() != Some(GROUP_AUTO));
            }
            let Some(gname) = gmap
                .get("name")
                .and_then(|n| n.as_str())
                .map(str::to_string)
            else {
                continue;
            };
            if gname == GROUP_MANUAL {
                let is_empty = gmap
                    .get("proxies")
                    .and_then(|p| p.as_sequence())
                    .map(|s| s.is_empty())
                    .unwrap_or(true);
                if is_empty {
                    gmap.insert(
                        Value::from("proxies"),
                        Value::Sequence(vec![Value::from("DIRECT")]),
                    );
                }
            }
        }
    }
    if has_real_nodes {
        // 人工兜底（fallback 组）：真实节点存在时接管"人工优选"引用，
        // 人工优选全挂时自动回退自动优选（确定性故障切换，非无限重试）。
        groups.retain(|group| {
            group.get("name").and_then(|name| name.as_str()) != Some(MANUAL_FALLBACK_GROUP)
        });
        let mut fallback = Mapping::new();
        fallback.insert(
            Value::String("name".to_string()),
            Value::from(MANUAL_FALLBACK_GROUP),
        );
        fallback.insert(Value::String("type".to_string()), Value::from("fallback"));
        fallback.insert(
            Value::String("url".to_string()),
            Value::from("https://cp.cloudflare.com/generate_204"),
        );
        fallback.insert(Value::String("interval".to_string()), Value::from(60));
        fallback.insert(
            Value::String("max-failed-times".to_string()),
            Value::from(2),
        );
        fallback.insert(Value::String("timeout".to_string()), Value::from(5000));
        fallback.insert(
            Value::String("proxies".to_string()),
            Value::Sequence(vec![Value::from(GROUP_MANUAL), Value::from(GROUP_AUTO)]),
        );
        groups.push(Value::Mapping(fallback));
        let route_groups = [GROUP_GLOBAL, GROUP_LADDER, GROUP_AI, GROUP_MEDIA];
        for group in groups.iter_mut() {
            let Some(name) = group.get("name").and_then(|name| name.as_str()) else {
                continue;
            };
            if !route_groups.contains(&name) {
                continue;
            }
            let Some(proxies) = group
                .get_mut("proxies")
                .and_then(|proxies| proxies.as_sequence_mut())
            else {
                continue;
            };
            for value in proxies.iter_mut() {
                if value.as_str() == Some(GROUP_MANUAL) {
                    *value = Value::from(MANUAL_FALLBACK_GROUP);
                }
            }
            if !proxies
                .iter()
                .any(|value| value.as_str() == Some(MANUAL_FALLBACK_GROUP))
            {
                proxies.push(Value::from(MANUAL_FALLBACK_GROUP));
            }
        }
    }
    put!("proxy-groups", ser(&groups)?);
    put!("rules", ser(&app.rules)?);

    // 8) rule-providers 兜底：订阅未提供时用 AppConfig 内置 5 组（本地 file）
    if !map.contains_key("rule-providers") {
        put!("rule-providers", ser(&default_rule_providers())?);
    }

    Ok(Value::Mapping(map))
}

/// Host IPv6 capability detected by the platform shell.
///
/// A Wi-Fi router often advertises IPv6 router advertisements while the
/// upstream IPv6 is broken; blindly handing mihomo IPv6 DNS servers and AAAA
/// resolution then produces timeouts and black-holed connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv6Support {
    pub available: bool,
}

impl Ipv6Support {
    /// No evidence about the host: keep every user setting untouched.
    pub fn unknown() -> Self {
        Self { available: true }
    }
}

/// Whether a DNS server entry points at an IPv6 address.
///
/// Accepts the shapes mihomo accepts: bare literals (`2606:...`), bracketed
/// host:port (`[2606:...]:53`) and URLs (`tls://[2606:...]:853`,
/// `https://[2606:...]/dns-query`). Domain names and IPv4 stay.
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
    // A bare IPv6 literal, optionally followed by a port - the two are
    // indistinguishable without brackets, and both mean "IPv6 endpoint".
    authority.parse::<std::net::Ipv6Addr>().is_ok()
}

/// Adapt IPv6 switches and DNS servers to the host's IPv6 capability.
///
/// Without an IPv6 route both mihomo IPv6 switches are forced off and
/// IPv6-only nameservers are dropped; with IPv6 available the user's settings
/// are left untouched. Returns whether anything changed (for logging).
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

/// 运行时语义校验与归一（配置加载/保存路径共用）。
///
/// - proxy_mode / find_process_mode / tun.stack / log_level 非法值归一为默认；
/// - geodata_mode 应用级空串回退 "manual"；
/// - 激活 Profile 名为空时回退内置 "DIRECT"。
pub fn merge_rules(mut config: ApplicationConfig) -> ApplicationConfig {
    // 旧版配置迁移：内置 http provider → 本地 file；内置代理组骨架更新；TUN/DNS 兼容性自愈。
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
    // Android per-app routing: unknown modes / invalid package ids must never
    // reach VpnService.Builder (an empty allow list would mean "all apps").
    config.per_app = normalize_per_app(&config.per_app.mode, &config.per_app.packages);
    config
}

/// 内置规则集名称（单一来源 shared/product.json，与平台壳层同源）。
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
            // ss_node shares every connection parameter; change one so the pool
            // has two distinct identities.
            map.insert(Value::String("port".into()), Value::from(9999));
        }
        let pool = crate::node_pool::build_node_pool(&[
            ("sub-a".to_string(), vec![ss_node("Shared"), other]),
            ("sub-b".to_string(), vec![ss_node("Shared")]),
        ]);
        assert_eq!(pool.nodes.len(), 2);
        assert_eq!(pool.merged, 1);

        let runtime =
            build_runtime_config_with_proxies(&app, Some(pool.proxies()), "pipe:x").unwrap();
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
    fn scenarios_get_independent_lazy_auto_groups() {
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

        let first_member = |name: &str| {
            group(name)
                .get("proxies")
                .and_then(Value::as_sequence)
                .and_then(|proxies| proxies.first())
                .and_then(Value::as_str)
                .unwrap()
                .to_string()
        };
        let ai_child = first_member(GROUP_AI);
        let media_child = first_member(GROUP_MEDIA);
        assert_eq!(ai_child, format!("{GROUP_AI}{SCENARIO_AUTO_SUFFIX}"));
        assert_eq!(media_child, format!("{GROUP_MEDIA}{SCENARIO_AUTO_SUFFIX}"));
        assert_ne!(ai_child, media_child, "each scenario needs its own group");

        let child = group(&ai_child);
        assert_eq!(child.get("type").and_then(Value::as_str), Some("url-test"));
        assert_eq!(child.get("lazy").and_then(Value::as_bool), Some(true));
        let names: Vec<&str> = child
            .get("proxies")
            .unwrap()
            .as_sequence()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(names, vec!["Node1", "Node2"]);
    }

    #[test]
    fn scenario_auto_group_name_avoids_custom_group_collision() {
        let mut app = test_app();
        let collision = format!("{GROUP_AI}{SCENARIO_AUTO_SUFFIX}");
        app.proxy_groups.push(
            serde_norway::from_str(&format!(
                "name: {collision}\ntype: select\nproxies: [DIRECT]\n"
            ))
            .unwrap(),
        );
        let profile = format!(
            "proxies:\n{}",
            serde_norway::to_string(&Value::Sequence(vec![ss_node("Node1")])).unwrap()
        );
        let runtime = build_runtime_config(&app, Some(&profile), "pipe:x").unwrap();
        let groups = runtime
            .as_mapping()
            .unwrap()
            .get("proxy-groups")
            .unwrap()
            .as_sequence()
            .unwrap();
        let ai = groups
            .iter()
            .find(|g| g.get("name").and_then(Value::as_str) == Some(GROUP_AI))
            .unwrap();
        let first = ai
            .get("proxies")
            .and_then(Value::as_sequence)
            .and_then(|p| p.first())
            .and_then(Value::as_str)
            .unwrap();
        assert_eq!(first, format!("{collision} (2)"));
        // The user's group is untouched.
        assert!(groups.iter().any(|g| {
            g.get("name").and_then(Value::as_str) == Some(collision.as_str())
                && g.get("type").and_then(Value::as_str) == Some("select")
        }));
    }

    #[test]
    fn zero_nodes_drops_auto_group_keeps_manual_direct() {
        let app = test_app();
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
        assert_eq!(names, vec!["DIRECT"]);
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

        // With IPv6 available nothing changes.
        let untouched = app.clone();
        assert!(!adapt_ipv6(&mut app, Ipv6Support { available: true }));
        assert_eq!(app.general.ipv6, untouched.general.ipv6);
        assert_eq!(app.dns.nameserver, untouched.dns.nameserver);

        // Without IPv6 both switches and every IPv6-only server go.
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
