use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ApplicationConfig {
    #[serde(flatten)]
    pub general: GeneralConfig,

    #[serde(default, flatten)]
    pub proxy: ProxyConfig,

    #[serde(default)]
    pub tun: TunConfig,

    #[serde(default)]
    pub dns: DnsConfig,

    #[serde(default)]
    pub advanced: AdvancedConfig,

    #[serde(default = "default_locale")]
    pub locale: String,

    #[serde(default = "default_rule_providers")]
    pub rule_providers: HashMap<String, serde_norway::Value>,

    #[serde(default = "default_proxy_groups")]
    pub proxy_groups: Vec<serde_norway::Value>,

    #[serde(default = "default_rules")]
    pub rules: Vec<String>,

    #[serde(default, flatten)]
    pub extra: serde_norway::Mapping,

    #[serde(default)]
    pub per_app: PerAppConfig,
}

impl Default for ApplicationConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            proxy: ProxyConfig::default(),
            tun: TunConfig::default(),
            dns: DnsConfig::default(),
            advanced: AdvancedConfig::default(),
            locale: default_locale(),
            rule_providers: default_rule_providers(),
            proxy_groups: default_proxy_groups(),
            rules: default_rules(),
            extra: serde_norway::Mapping::new(),
            per_app: PerAppConfig::default(),
        }
    }
}

pub fn default_locale() -> String {
    "zh-CN".to_string()
}

/// 与用户意图相反，必须显式归一）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub struct PerAppConfig {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub packages: Vec<String>,
}

pub const PER_APP_MAX_PACKAGES: usize = 200;
pub const PER_APP_MAX_PACKAGE_CHARS: usize = 128;

pub fn is_valid_package_name(raw: &str) -> bool {
    let raw = raw.trim();
    !raw.is_empty()
        && raw.chars().count() <= PER_APP_MAX_PACKAGE_CHARS
        && raw.split('.').all(|segment| {
            let mut chars = segment.chars();
            matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRoute {
    All,
    Allow(Vec<String>),
    Disallow(Vec<String>),
}

impl PerAppConfig {
    pub fn route(&self) -> AppRoute {
        match self.mode.as_str() {
            "allow" if !self.packages.is_empty() => AppRoute::Allow(self.packages.clone()),
            "disallow" if !self.packages.is_empty() => AppRoute::Disallow(self.packages.clone()),
            _ => AppRoute::All,
        }
    }
}

pub fn normalize_per_app(mode: &str, packages: &[String]) -> PerAppConfig {
    let mode = match mode.trim().to_ascii_lowercase().as_str() {
        "allow" => "allow",
        "disallow" => "disallow",
        _ => "off",
    };
    let mut seen = std::collections::HashSet::new();
    let packages: Vec<String> = packages
        .iter()
        .map(|package| package.trim().to_string())
        .filter(|package| is_valid_package_name(package))
        .filter(|package| seen.insert(package.clone()))
        .take(PER_APP_MAX_PACKAGES)
        .collect();
    if packages.is_empty() {
        return PerAppConfig {
            mode: "off".to_string(),
            packages,
        };
    }
    PerAppConfig {
        mode: mode.to_string(),
        packages,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct GeneralConfig {
    #[serde(default = "default_mixed_port")]
    pub mixed_port: u16,

    #[serde(default)]
    pub allow_lan: bool,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_address: Option<String>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan_allowed_ips: Vec<String>,

    #[serde(default = "default_log_level")]
    pub log_level: String,

    #[serde(default)]
    pub ipv6: bool,

    #[serde(default = "default_geodata_mode")]
    pub geodata_mode: serde_norway::Value,

    #[serde(default = "default_geo_auto_update")]
    pub geo_auto_update: bool,

    #[serde(default = "default_auto_update_subscription")]
    pub auto_update_subscription: bool,

    #[serde(default = "default_auto_check_update")]
    pub auto_check_update: bool,

    #[serde(default)]
    pub sniffer: bool,

    #[serde(default = "default_find_process_mode")]
    pub find_process_mode: String,

    #[serde(default = "default_proxy_mode", rename = "mode", alias = "proxy-mode")]
    pub proxy_mode: String,

    #[serde(default)]
    pub profile: String,

    #[serde(default)]
    pub system_proxy: bool,

    #[serde(default = "default_kill_switch")]
    pub kill_switch: bool,
}

fn default_mixed_port() -> u16 {
    7890
}
pub fn default_kill_switch() -> bool {
    true
}
fn default_log_level() -> String {
    "error".to_string()
}
pub fn default_geodata_mode() -> serde_norway::Value {
    serde_norway::Value::String("manual".to_string())
}
fn default_find_process_mode() -> String {
    "off".to_string()
}
fn default_auto_update_subscription() -> bool {
    true
}
fn default_geo_auto_update() -> bool {
    true
}
fn default_auto_check_update() -> bool {
    true
}
fn default_proxy_mode() -> String {
    "rule".to_string()
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            mixed_port: default_mixed_port(),
            allow_lan: false,
            bind_address: None,
            lan_allowed_ips: Vec::new(),
            log_level: default_log_level(),
            ipv6: false,
            geodata_mode: default_geodata_mode(),
            geo_auto_update: default_geo_auto_update(),
            auto_update_subscription: true,
            auto_check_update: default_auto_check_update(),
            sniffer: false,
            find_process_mode: default_find_process_mode(),
            proxy_mode: default_proxy_mode(),
            profile: String::new(),
            system_proxy: false,
            kill_switch: default_kill_switch(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ProxyConfig {
    #[serde(default = "default_external_controller")]
    pub external_controller: String,

    #[serde(default = "default_secret")]
    pub secret: String,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            external_controller: default_external_controller(),
            secret: default_secret(),
        }
    }
}

fn default_external_controller() -> String {
    "127.0.0.1:9090".to_string()
}

pub fn default_secret_placeholder() -> &'static str {
    "clash-edge-secret"
}

pub const SECRET_REDACTED: &str = "********";

fn default_secret() -> String {
    default_secret_placeholder().to_string()
}

/// 并内置 DNS 劫持（any:53 + tcp://any:53）保证 TUN 内核接管系统 DNS。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TunConfig {
    #[serde(default)]
    pub enable: bool,

    #[serde(default = "default_tun_stack")]
    pub stack: String,

    #[serde(default = "default_tun_auto_route")]
    pub auto_route: bool,

    #[serde(default = "default_tun_auto_detect_interface")]
    pub auto_detect_interface: bool,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,

    #[serde(default = "default_tun_strict_route")]
    pub strict_route: bool,

    #[serde(default = "default_tun_endpoint_independent_nat")]
    pub endpoint_independent_nat: bool,

    #[serde(default = "default_dns_hijack")]
    pub dns_hijack: Vec<String>,
}

pub const DEFAULT_WINDOWS_TUN_INTERFACE_NAME: &str = "ClashEdge";

impl Default for TunConfig {
    fn default() -> Self {
        Self {
            enable: false,
            stack: default_tun_stack(),
            auto_route: default_tun_auto_route(),
            auto_detect_interface: default_tun_auto_detect_interface(),
            interface_name: None,
            strict_route: default_tun_strict_route(),
            endpoint_independent_nat: default_tun_endpoint_independent_nat(),
            dns_hijack: default_dns_hijack(),
        }
    }
}

impl TunConfig {
    pub fn effective_windows_interface_name(&self) -> &str {
        self.interface_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(DEFAULT_WINDOWS_TUN_INTERFACE_NAME)
    }
}

pub fn default_tun_stack() -> String {
    "mixed".to_string()
}
fn default_tun_auto_route() -> bool {
    true
}
fn default_tun_auto_detect_interface() -> bool {
    true
}
pub fn default_tun_strict_route() -> bool {
    true
}
pub fn default_tun_endpoint_independent_nat() -> bool {
    true
}
fn default_dns_hijack() -> Vec<String> {
    vec!["any:53".to_string(), "tcp://any:53".to_string()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NameserverPolicyValue {
    Server(String),
    Servers(Vec<String>),
}

impl NameserverPolicyValue {
    pub fn servers(&self) -> &[String] {
        match self {
            Self::Server(server) => std::slice::from_ref(server),
            Self::Servers(servers) => servers,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct DnsConfig {
    #[serde(default = "default_dns_enable")]
    pub enable: bool,

    #[serde(default = "default_dns_listen")]
    pub listen: String,

    #[serde(default)]
    pub ipv6: bool,

    #[serde(default = "default_dns_enhanced_mode")]
    pub enhanced_mode: String,

    #[serde(default = "default_dns_fake_ip_range")]
    pub fake_ip_range: String,

    #[serde(default = "default_dns_prefer_h3")]
    pub prefer_h3: bool,

    #[serde(default = "default_dns_fake_ip_filter")]
    pub fake_ip_filter: Vec<String>,

    #[serde(default = "default_dns_default_nameserver")]
    pub default_nameserver: Vec<String>,

    #[serde(default = "default_dns_nameserver")]
    pub nameserver: Vec<String>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nameserver_policy: BTreeMap<String, NameserverPolicyValue>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doh_endpoints: Vec<String>,

    /// 必须是明文 IP（非 DoH/DoT），mihomo 要求该字段仅接受明文 DNS。
    /// 避免节点域名解析走 DoH 导致循环依赖（DoH 域名自身需要先解析）。
    #[serde(default = "default_dns_proxy_server_nameserver")]
    pub proxy_server_nameserver: Vec<String>,

    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_doh: bool,
}

/// "NameServer cannot be empty" 等错误。手写 Default 对齐字段默认值。
impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            enable: default_dns_enable(),
            listen: default_dns_listen(),
            ipv6: false,
            enhanced_mode: default_dns_enhanced_mode(),
            fake_ip_range: default_dns_fake_ip_range(),
            prefer_h3: default_dns_prefer_h3(),
            fake_ip_filter: default_dns_fake_ip_filter(),
            default_nameserver: default_dns_default_nameserver(),
            nameserver: default_dns_nameserver(),
            nameserver_policy: default_dns_nameserver_policy(),
            doh_endpoints: default_dns_doh_endpoints(),
            proxy_server_nameserver: default_dns_proxy_server_nameserver(),
            disable_doh: false,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct DnsConfigRaw {
    #[serde(default = "default_dns_enable")]
    enable: bool,
    #[serde(default = "default_dns_listen")]
    listen: String,
    #[serde(default)]
    ipv6: bool,
    #[serde(default = "default_dns_enhanced_mode")]
    enhanced_mode: String,
    #[serde(default = "default_dns_fake_ip_range")]
    fake_ip_range: String,
    #[serde(default = "default_dns_prefer_h3")]
    prefer_h3: bool,
    #[serde(default = "default_dns_fake_ip_filter")]
    fake_ip_filter: Vec<String>,
    #[serde(default = "default_dns_default_nameserver")]
    default_nameserver: Vec<String>,
    #[serde(default)]
    nameserver: Option<Vec<String>>,
    #[serde(default)]
    nameserver_policy: Option<BTreeMap<String, NameserverPolicyValue>>,
    #[serde(default)]
    doh_endpoints: Vec<String>,
    #[serde(default = "default_dns_proxy_server_nameserver")]
    proxy_server_nameserver: Vec<String>,
    #[serde(default)]
    disable_doh: bool,
}

impl<'de> Deserialize<'de> for DnsConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = DnsConfigRaw::deserialize(deserializer)?;
        let mut config = Self {
            enable: raw.enable,
            listen: raw.listen,
            ipv6: raw.ipv6,
            enhanced_mode: raw.enhanced_mode,
            fake_ip_range: raw.fake_ip_range,
            prefer_h3: raw.prefer_h3,
            fake_ip_filter: raw.fake_ip_filter,
            default_nameserver: raw.default_nameserver,
            nameserver: default_dns_nameserver(),
            nameserver_policy: default_dns_nameserver_policy(),
            doh_endpoints: raw.doh_endpoints,
            proxy_server_nameserver: raw.proxy_server_nameserver,
            disable_doh: raw.disable_doh,
        };
        match (raw.nameserver, raw.nameserver_policy) {
            (Some(nameserver), Some(policy)) => {
                config.nameserver = nameserver;
                config.nameserver_policy = policy;
            }
            (Some(nameserver), None) => {
                config.nameserver = nameserver;
                config.nameserver_policy.clear();
            }
            (None, Some(policy)) => {
                config.nameserver_policy = policy;
            }
            (None, None) => {}
        }
        Ok(config)
    }
}

impl DnsConfig {
    pub fn validate_nameserver_policy(&self) -> std::result::Result<(), String> {
        for (key, value) in &self.nameserver_policy {
            if key.trim().is_empty() {
                return Err("nameserver-policy 的匹配规则不能为空".to_string());
            }
            if value.servers().is_empty() {
                return Err(format!(
                    "nameserver-policy '{}' 的 DNS 服务器列表不能为空",
                    key
                ));
            }
            if value
                .servers()
                .iter()
                .any(|server| server.trim().is_empty())
            {
                return Err(format!("nameserver-policy '{}' 包含空 DNS 服务器", key));
            }
        }
        Ok(())
    }
}

fn default_dns_enable() -> bool {
    true
}
fn default_dns_listen() -> String {
    "127.0.0.1:9053".to_string()
}
fn default_dns_enhanced_mode() -> String {
    "fake-ip".to_string()
}
fn default_dns_fake_ip_range() -> String {
    "198.18.0.1/16".to_string()
}
fn default_dns_prefer_h3() -> bool {
    false
}
fn default_dns_fake_ip_filter() -> Vec<String> {
    vec![
        "+.lan".to_string(),
        "+.local".to_string(),
        "+.home.arpa".to_string(),
        "localhost.ptlogin2.qq.com".to_string(),
        "+.msftconnecttest.com".to_string(),
        "+.msftncsi.com".to_string(),
        "time.*.com".to_string(),
        "time.*.gov".to_string(),
        "pool.ntp.org".to_string(),
        "time.windows.com".to_string(),
        "stun.*".to_string(),
        "*.n.n.srv.nintendo.net".to_string(),
    ]
}
fn default_dns_default_nameserver() -> Vec<String> {
    vec!["223.5.5.5".to_string(), "119.29.29.29".to_string()]
}
fn default_dns_nameserver() -> Vec<String> {
    vec![
        "https://1.1.1.1/dns-query".to_string(),
        "https://8.8.8.8/dns-query".to_string(),
    ]
}
fn default_dns_nameserver_policy() -> BTreeMap<String, NameserverPolicyValue> {
    BTreeMap::from([(
        "geosite:cn,private".to_string(),
        NameserverPolicyValue::Servers(vec![
            "https://dns.alidns.com/dns-query".to_string(),
            "https://doh.pub/dns-query".to_string(),
        ]),
    )])
}
fn default_dns_doh_endpoints() -> Vec<String> {
    Vec::new()
}
/// mihomo 要求该字段必须是明文 IP（非 DoH/DoT），否则会报错拒绝启动。
fn default_dns_proxy_server_nameserver() -> Vec<String> {
    vec!["223.5.5.5".to_string(), "119.29.29.29".to_string()]
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub struct AdvancedConfig {
    #[serde(default)]
    pub geoip_url: String,

    #[serde(default)]
    pub geosite_url: String,

    /// 保持现网行为；开关变更直接写入运行时配置（B9：每个开关必须有
    #[serde(default)]
    pub tcp_concurrent: bool,

    #[serde(default)]
    pub unified_delay: bool,
}

pub const BUILTIN_RULE_SETS: &[&str] = product_data::BUILTIN_RULE_SETS_SHARED;

pub fn builtin_rule_set_behavior(name: &str) -> Option<&'static str> {
    product_data::BUILTIN_RULE_SET_BEHAVIORS_SHARED
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, behavior)| *behavior)
}

pub fn mrs_rule_sets() -> impl Iterator<Item = &'static str> {
    product_data::BUILTIN_RULE_SET_BEHAVIORS_SHARED
        .iter()
        .filter(|(_, behavior)| *behavior == "domain")
        .map(|(name, _)| *name)
}

pub mod product_data {
    include!(concat!(env!("OUT_DIR"), "/product_data.rs"));
}

pub fn default_rule_providers() -> HashMap<String, serde_norway::Value> {
    BUILTIN_RULE_SETS
        .iter()
        .map(|name| (name.to_string(), builtin_rule_provider(name)))
        .collect()
}

fn builtin_rule_provider(name: &str) -> serde_norway::Value {
    serde_norway::from_str(&format!(
        "type: file\nbehavior: classical\npath: ./rules/{}.yaml\n",
        name
    ))
    .unwrap_or_default()
}

pub fn migrate_builtin_rule_providers(
    providers: &mut HashMap<String, serde_norway::Value>,
) -> bool {
    let mut changed = false;
    for name in BUILTIN_RULE_SETS {
        let Some(v) = providers.get(*name) else {
            providers.insert(name.to_string(), builtin_rule_provider(name));
            changed = true;
            continue;
        };
        let is_old_http = v.get("type").and_then(|t| t.as_str()) == Some("http")
            && v.get("url").and_then(|u| u.as_str()).is_some_and(|u| {
                u.starts_with("https://raw.githubusercontent.com/akaspyrean/external/")
            });
        if is_old_http {
            providers.insert(name.to_string(), builtin_rule_provider(name));
            changed = true;
        }
    }
    changed
}

/// 注意：`自动优选` 是 `url-test` 类型，mihomo 仅对真实代理节点做延迟测速，
pub fn default_proxy_groups() -> Vec<serde_norway::Value> {
    let yaml = format!(
        r#"
- name: {global}
  type: select
  proxies: [DIRECT, REJECT, {manual}, {auto}]
- name: {ladder}
  type: select
  proxies: [{auto}, {manual}, DIRECT]
- name: {ai}
  type: select
  proxies: [{manual}, {auto}, DIRECT]
- name: {media}
  type: select
  proxies: [{manual}, {auto}, DIRECT]
- name: {manual}
  type: select
  proxies: []
- name: {auto}
  type: url-test
  url: https://cp.cloudflare.com/generate_204
  # P0-2 探测盲区收敛：interval 300→120（死节点最长霸占时间 5 分钟→2 分钟）；
  # max-failed-times=2：连续失败即刻触发强制检查，不再等下一个定时周期
  # （被动熔断，mihomo 支持）。
  # tolerance=100ms：只有新节点比当前快 100ms 以上才切换，
  # 避免延迟抖动导致的频繁跳变。
  # expected-status=204 + timeout=5000：与 cp.cloudflare.com 的
  # generate_204 端点契约对齐（仅 204 视为健康），并限制单次测速 5s，
  # 避免慢节点拖累整组切换决策（mihomo 当前版本支持这两个字段）。
  interval: 120
  max-failed-times: 2
  tolerance: 100
  expected-status: 204
  timeout: 5000
  proxies: []
"#,
        global = product_data::GROUP_GLOBAL,
        ladder = product_data::GROUP_LADDER,
        ai = product_data::GROUP_AI,
        media = product_data::GROUP_MEDIA,
        manual = product_data::GROUP_MANUAL,
        auto = product_data::GROUP_AUTO,
    );
    serde_norway::from_str(&yaml).unwrap_or_default()
}

pub fn migrate_builtin_proxy_groups(groups: &mut Vec<serde_norway::Value>) -> bool {
    let mut changed = false;
    for d in default_proxy_groups() {
        let Some(name) = d.get("name").and_then(|n| n.as_str()).map(str::to_string) else {
            continue;
        };
        match groups
            .iter_mut()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
        {
            Some(slot) => {
                if *slot != d {
                    *slot = d;
                    changed = true;
                }
            }
            None => {
                groups.push(d);
                changed = true;
            }
        }
    }
    changed
}

pub fn default_rules() -> Vec<String> {
    use product_data as pd;
    pd::RULES_CHAIN_TEMPLATES
        .iter()
        .map(|tpl| {
            tpl.replace("{GROUP_AI}", pd::GROUP_AI)
                .replace("{GROUP_MEDIA}", pd::GROUP_MEDIA)
                .replace("{GROUP_LADDER}", pd::GROUP_LADDER)
        })
        .collect()
}

/// 2. 补齐 Windows NCSI 与 WebRTC STUN 域名至 fake-ip-filter，避免连通性误报和 STUN 假 IP。
pub fn migrate_tun_and_dns(config: &mut ApplicationConfig) -> bool {
    let mut changed = false;
    if config.tun.dns_hijack.is_empty() {
        config.tun.dns_hijack = default_dns_hijack();
        changed = true;
    }
    // default_dns_fake_ip_filter; bare duplicates are never re-added.
    const REQUIRED_FAKE_IP_FILTER: &[&str] = &["+.msftconnecttest.com", "+.msftncsi.com", "stun.*"];
    for domain in REQUIRED_FAKE_IP_FILTER {
        if !config.dns.fake_ip_filter.iter().any(|d| d == domain) {
            config.dns.fake_ip_filter.push(domain.to_string());
            changed = true;
        }
    }
    if config.dns.nameserver_policy.is_empty() {
        let legacy_domestic = [
            "https://dns.alidns.com/dns-query",
            "https://doh.pub/dns-query",
        ];
        if config
            .dns
            .nameserver
            .iter()
            .map(String::as_str)
            .eq(legacy_domestic.iter().copied())
        {
            config.dns.nameserver = default_dns_nameserver();
            config.dns.nameserver_policy = default_dns_nameserver_policy();
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_builtin_proxy_groups_restores_current_baseline() {
        let mut groups: Vec<serde_norway::Value> = serde_norway::from_str(
            r#"
- name: 扶梯出行
  type: select
  proxies: [人工优选, 自动优选]
- name: 自定义组
  type: select
  proxies: [节点A]
"#,
        )
        .expect("parse fixture");

        assert!(migrate_builtin_proxy_groups(&mut groups));

        let get = |name: &str| -> Vec<String> {
            groups
                .iter()
                .find(|g| g.get("name").and_then(|n| n.as_str()) == Some(name))
                .map(|g| {
                    g.get("proxies")
                        .and_then(|p| p.as_sequence())
                        .map(|s| {
                            s.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default()
        };

        assert_eq!(get("扶梯出行"), vec!["自动优选", "人工优选", "DIRECT"]);
        assert_eq!(get("人工智能"), vec!["人工优选", "自动优选", "DIRECT"]);
        assert_eq!(get("影音视听"), vec!["人工优选", "自动优选", "DIRECT"]);
        assert!(groups
            .iter()
            .any(|g| g.get("name").and_then(|n| n.as_str()) == Some("GLOBAL")));
        assert_eq!(get("自定义组"), vec!["节点A"]);
        assert!(!migrate_builtin_proxy_groups(&mut groups));
    }

    /// P0-2 探测盲区收敛：自动优选基线必须是 interval=120 + max-failed-times=2
    #[test]
    fn auto_group_baseline_shrinks_probe_blind_window() {
        let groups = default_proxy_groups();
        let auto = groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some("自动优选"))
            .expect("auto group exists");
        assert_eq!(auto.get("interval").and_then(|v| v.as_u64()), Some(120));
        assert_eq!(
            auto.get("max-failed-times").and_then(|v| v.as_u64()),
            Some(2)
        );
        assert_eq!(auto.get("tolerance").and_then(|v| v.as_u64()), Some(100));

        let mut old: Vec<serde_norway::Value> = serde_norway::from_str(
            r#"
- name: 自动优选
  type: url-test
  url: https://cp.cloudflare.com/generate_204
  interval: 300
  tolerance: 100
  proxies: []
"#,
        )
        .expect("parse legacy groups");
        assert!(migrate_builtin_proxy_groups(&mut old));
        let migrated = old
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some("自动优选"))
            .unwrap();
        assert_eq!(migrated.get("interval").and_then(|v| v.as_u64()), Some(120));
        assert_eq!(
            migrated.get("max-failed-times").and_then(|v| v.as_u64()),
            Some(2)
        );
    }

    /// 往返后必须保留原始值，且仍写回顶层（mihomo 可识别），
    /// 不得丢失、不得空串、不得错位嵌套到 proxy: 下。
    #[test]
    fn roundtrip_preserves_top_level_external_controller() {
        let legacy_yaml = r#"
mixed-port: 7890
allow-lan: false
external-controller: 127.0.0.1:50715
secret: b1616fdd-63a8-44e9-b196-c63b68307a9b
log-level: error
"#;

        let config: ApplicationConfig =
            serde_norway::from_str(legacy_yaml).expect("parse legacy yaml");
        assert_eq!(config.proxy.external_controller, "127.0.0.1:50715");
        assert_eq!(config.proxy.secret, "b1616fdd-63a8-44e9-b196-c63b68307a9b");

        let yaml = serde_norway::to_string(&config).expect("serialize");
        assert!(
            yaml.contains("external-controller: 127.0.0.1:50715"),
            "expected top-level external-controller in:\n{}",
            yaml
        );
        assert!(
            yaml.contains("secret: b1616fdd-63a8-44e9-b196-c63b68307a9b"),
            "expected top-level secret in:\n{}",
            yaml
        );
        // 不得出现嵌套 proxy 块：顶层一行恰好为 `proxy:`（注意 explicit-proxy 等
        // 字段名里也含 "proxy"，所以必须整行匹配而非子串匹配）
        assert!(
            !yaml.lines().any(|line| line == "proxy:"),
            "should not serialize a nested proxy block:\n{}",
            yaml
        );

        let again: ApplicationConfig =
            serde_norway::from_str(&yaml).expect("re-parse round-tripped yaml");
        assert_eq!(again.proxy.external_controller, "127.0.0.1:50715");
        assert_eq!(again.proxy.secret, "b1616fdd-63a8-44e9-b196-c63b68307a9b");
    }

    /// 必须经 `#[serde(flatten)] extra` 兜底，导入 → 保存 → 再解析 不丢失。
    #[test]
    fn unknown_top_level_keys_survive_roundtrip() {
        let yaml = r#"
mixed-port: 7890
mode: rule
proxies:
  - name: Node1
    type: ss
    server: 1.2.3.4
    port: 8388
    cipher: aes-128-gcm
    password: pwd
proxy-providers:
  myprovider:
    type: http
    url: https://example.com/x.yaml
    path: ./x.yaml
    interval: 86400
hosts:
  example.com: 1.2.3.4
"#;

        let config: ApplicationConfig = serde_norway::from_str(yaml).expect("parse");
        assert!(
            config.extra.contains_key("proxies"),
            "proxies must be caught by extra"
        );
        assert!(
            config.extra.contains_key("proxy-providers"),
            "proxy-providers must be caught by extra"
        );
        assert!(
            config.extra.contains_key("hosts"),
            "hosts must be caught by extra"
        );
        assert_eq!(
            config.general.proxy_mode, "rule",
            "mode key maps to proxy_mode"
        );

        let out = serde_norway::to_string(&config).expect("serialize");
        let again: ApplicationConfig = serde_norway::from_str(&out).expect("re-parse");
        let proxies = again.extra.get("proxies").unwrap().as_sequence().unwrap();
        assert_eq!(proxies.len(), 1);
        assert_eq!(
            proxies[0].get("name").and_then(|n| n.as_str()),
            Some("Node1")
        );
        assert!(again.extra.contains_key("hosts"));
    }

    /// 旧配置键 `proxy-mode` 必须仍可被解析（alias 兼容旧格式）。
    #[test]
    fn legacy_proxy_mode_alias_parses() {
        let yaml = "proxy-mode: global\nmixed-port: 7890\n";
        let config: ApplicationConfig = serde_norway::from_str(yaml).expect("parse alias");
        assert_eq!(config.general.proxy_mode, "global");
        let out = serde_norway::to_string(&config).expect("serialize");
        assert!(
            out.lines().any(|l| l == "mode: global"),
            "writes mode key:\n{}",
            out
        );
        assert!(
            !out.lines().any(|l| l == "proxy-mode: global"),
            "must not write legacy proxy-mode key:\n{}",
            out
        );
    }

    /// 订阅配置里的 `geodata-mode: true`（mihomo bool 语义）不得使整份解析失败，
    /// 且必须保真往返；应用级字符串值也应正常读取。
    #[test]
    fn geodata_mode_tolerates_mihomo_bool() {
        let yaml = "geodata-mode: true\nmixed-port: 7890\n";
        let config: ApplicationConfig =
            serde_norway::from_str(yaml).expect("parse bool geodata-mode");
        assert_eq!(config.general.geodata_mode.as_bool(), Some(true));

        let out = serde_norway::to_string(&config).expect("serialize");
        let again: ApplicationConfig = serde_norway::from_str(&out).expect("re-parse");
        assert_eq!(again.general.geodata_mode.as_bool(), Some(true));

        let yaml2 = "geodata-mode: manual\n";
        let config2: ApplicationConfig =
            serde_norway::from_str(yaml2).expect("parse string geodata-mode");
        assert_eq!(config2.general.geodata_mode.as_str(), Some("manual"));
    }

    #[test]
    fn kill_switch_defaults_on_and_legacy_config_inherits_it() {
        assert!(ApplicationConfig::default().general.kill_switch);

        let legacy = "mixed-port: 7890\nmode: rule\n";
        let config: ApplicationConfig =
            serde_norway::from_str(legacy).expect("parse legacy config without kill-switch");
        assert!(
            config.general.kill_switch,
            "legacy config missing kill-switch must default to enabled"
        );

        let out = serde_norway::to_string(&config).expect("serialize");
        assert!(
            out.lines().any(|line| line == "kill-switch: true"),
            "kill-switch must serialize as a top-level key:\n{}",
            out
        );
    }

    #[test]
    fn kill_switch_explicit_false_roundtrips() {
        let yaml = "kill-switch: false\nmixed-port: 7890\n";
        let config: ApplicationConfig = serde_norway::from_str(yaml).expect("parse");
        assert!(!config.general.kill_switch);
        let out = serde_norway::to_string(&config).expect("serialize");
        assert!(
            out.lines().any(|line| line == "kill-switch: false"),
            "explicit false must persist:\n{}",
            out
        );
        let again: ApplicationConfig = serde_norway::from_str(&out).expect("re-parse");
        assert!(!again.general.kill_switch);
    }

    #[test]
    fn default_proxy_has_controller_defaults() {
        let config = ApplicationConfig::default();
        assert_eq!(config.proxy.external_controller, "127.0.0.1:9090");
        assert_eq!(config.proxy.secret, "clash-edge-secret");
    }

    #[test]
    fn tun_default_stack_is_mixed() {
        let tun = ApplicationConfig::default().tun;
        assert_eq!(tun.stack, "mixed");
        assert!(tun.auto_route, "auto-route must default on");
        assert!(
            tun.auto_detect_interface,
            "auto-detect-interface must default on"
        );
        assert!(!tun.enable, "tun must default off");
        assert_eq!(tun.interface_name, None);
    }

    #[test]
    fn tun_default_dns_hijack() {
        assert_eq!(
            TunConfig::default().dns_hijack,
            vec!["any:53".to_string(), "tcp://any:53".to_string()]
        );
    }

    /// 保证 TUN runtime 生成非法；
    /// 已有合法 dns-hijack 的用户配置必须原样保留（不被默认覆盖）。
    #[test]
    fn tun_missing_dns_hijack_fills_default_but_preserves_existing() {
        let config: TunConfig = serde_norway::from_str("enable: true\nstack: mixed\n").unwrap();
        assert_eq!(
            config.dns_hijack,
            vec!["any:53".to_string(), "tcp://any:53".to_string()]
        );

        let config: TunConfig =
            serde_norway::from_str("enable: true\nstack: gvisor\ndns-hijack:\n  - 1.1.1.1:53\n")
                .unwrap();
        assert_eq!(config.dns_hijack, vec!["1.1.1.1:53".to_string()]);
    }

    #[test]
    fn tun_default_strict_route_and_endpoint_independent_nat() {
        let tun = ApplicationConfig::default().tun;
        assert!(tun.strict_route, "strict-route must default true");
        assert!(
            tun.endpoint_independent_nat,
            "endpoint-independent-nat must default true"
        );
    }

    #[test]
    fn migrate_tun_and_dns_fills_missing_ncsi_and_hijack() {
        let mut cfg = ApplicationConfig::default();
        cfg.tun.dns_hijack.clear();
        cfg.dns.fake_ip_filter = vec!["+.lan".to_string()];
        assert!(migrate_tun_and_dns(&mut cfg));
        assert_eq!(
            cfg.tun.dns_hijack,
            vec!["any:53".to_string(), "tcp://any:53".to_string()]
        );
        assert!(cfg
            .dns
            .fake_ip_filter
            .contains(&"+.msftconnecttest.com".to_string()));
        assert!(cfg
            .dns
            .fake_ip_filter
            .contains(&"+.msftncsi.com".to_string()));
    }

    #[test]
    fn migrate_dns_upgrades_legacy_domestic_default_to_split_policy() {
        let mut cfg = ApplicationConfig::default();
        cfg.dns.nameserver = vec![
            "https://dns.alidns.com/dns-query".to_string(),
            "https://doh.pub/dns-query".to_string(),
        ];
        cfg.dns.nameserver_policy.clear();
        assert!(migrate_tun_and_dns(&mut cfg));
        assert_eq!(cfg.dns.nameserver, default_dns_nameserver());
        assert_eq!(
            cfg.dns.nameserver_policy.get("geosite:cn,private"),
            Some(&NameserverPolicyValue::Servers(vec![
                "https://dns.alidns.com/dns-query".to_string(),
                "https://doh.pub/dns-query".to_string(),
            ]))
        );
        assert!(!migrate_tun_and_dns(&mut cfg));

        let mut custom = ApplicationConfig::default();
        custom.dns.nameserver = vec!["https://dns.example/dns-query".to_string()];
        custom.dns.nameserver_policy.clear();
        assert!(!migrate_tun_and_dns(&mut custom));
        assert_eq!(
            custom.dns.nameserver,
            vec!["https://dns.example/dns-query".to_string()]
        );
        assert!(
            custom.dns.nameserver_policy.is_empty(),
            "custom nameserver must keep its original routing behavior"
        );
    }

    #[test]
    fn dns_without_explicit_resolvers_uses_split_defaults() {
        for yaml in ["dns: {}\n", "dns:\n  enable: true\n"] {
            let app: ApplicationConfig = serde_norway::from_str(yaml).unwrap();
            assert_eq!(app.dns.nameserver, default_dns_nameserver());
            assert!(app.dns.nameserver_policy.contains_key("geosite:cn,private"));
        }
        let app: ApplicationConfig =
            serde_norway::from_str("dns:\n  nameserver-policy:\n    '+.internal': 10.0.0.1\n")
                .unwrap();
        assert_eq!(app.dns.nameserver, default_dns_nameserver());
        assert!(app.dns.nameserver_policy.contains_key("+.internal"));
    }

    #[test]
    fn dns_config_roundtrip_preserves_policy_and_doh_fields() {
        let mut dns = DnsConfig {
            disable_doh: true,
            doh_endpoints: vec!["https://doh.example/dns-query".to_string()],
            ..DnsConfig::default()
        };
        dns.nameserver_policy.insert(
            "+.scalar".to_string(),
            NameserverPolicyValue::Server("10.0.0.1".to_string()),
        );
        dns.nameserver_policy.insert(
            "+.list".to_string(),
            NameserverPolicyValue::Servers(vec!["10.0.0.2".to_string(), "10.0.0.3".to_string()]),
        );
        let yaml = serde_norway::to_string(&dns).unwrap();
        let back: DnsConfig = serde_norway::from_str(&yaml).unwrap();
        assert!(back.disable_doh);
        assert_eq!(
            back.doh_endpoints,
            vec!["https://doh.example/dns-query".to_string()]
        );
        assert_eq!(
            back.nameserver_policy.get("+.scalar"),
            Some(&NameserverPolicyValue::Server("10.0.0.1".to_string()))
        );
        assert_eq!(
            back.nameserver_policy.get("+.list"),
            Some(&NameserverPolicyValue::Servers(vec![
                "10.0.0.2".to_string(),
                "10.0.0.3".to_string()
            ]))
        );
    }

    #[test]
    fn nameserver_policy_validation_rejects_empty_entries() {
        let mut dns = DnsConfig::default();
        dns.nameserver_policy.insert(
            "+.empty".to_string(),
            NameserverPolicyValue::Servers(Vec::new()),
        );
        assert!(dns.validate_nameserver_policy().is_err());

        let mut dns = DnsConfig::default();
        dns.nameserver_policy.insert(
            "  ".to_string(),
            NameserverPolicyValue::Server("1.1.1.1".to_string()),
        );
        assert!(dns.validate_nameserver_policy().is_err());

        let mut dns = DnsConfig::default();
        dns.nameserver_policy.insert(
            "+.blank".to_string(),
            NameserverPolicyValue::Server("  ".to_string()),
        );
        assert!(dns.validate_nameserver_policy().is_err());

        let mut dns = DnsConfig::default();
        dns.nameserver_policy.insert(
            "geosite:cn".to_string(),
            NameserverPolicyValue::Server("https://doh.pub/dns-query".to_string()),
        );
        assert!(dns.validate_nameserver_policy().is_ok());
    }

    #[test]
    fn nameserver_policy_accepts_single_server_and_list() {
        let dns: DnsConfig = serde_norway::from_str(
            "nameserver-policy:\n  geosite:cn: https://doh.pub/dns-query\n  '+.internal':\n    - 10.0.0.1\n    - 10.0.0.2\n",
        )
        .unwrap();
        assert_eq!(
            dns.nameserver_policy.get("geosite:cn"),
            Some(&NameserverPolicyValue::Server(
                "https://doh.pub/dns-query".to_string()
            ))
        );
        assert_eq!(
            dns.nameserver_policy.get("+.internal"),
            Some(&NameserverPolicyValue::Servers(vec![
                "10.0.0.1".to_string(),
                "10.0.0.2".to_string(),
            ]))
        );
    }

    /// 内置规则必须随默认配置写盘：rules / proxy-groups / rule-providers
    #[test]
    fn default_config_has_builtin_rules() {
        let config = ApplicationConfig::default();

        assert!(!config.rules.is_empty(), "default rules should be built in");
        assert!(
            config.rules.iter().any(|r| r.starts_with("MATCH,")),
            "MATCH fallback rule must exist: {:?}",
            config.rules
        );
        assert_eq!(config.proxy_groups.len(), 6, "default proxy groups");
        assert_eq!(config.rule_providers.len(), 5, "default rule providers");
        let global = config
            .proxy_groups
            .iter()
            .find(|g| g.get("name").and_then(|n| n.as_str()) == Some("GLOBAL"))
            .expect("GLOBAL group must exist");
        let global_members: Vec<&str> = global
            .get("proxies")
            .and_then(|p| p.as_sequence())
            .map(|s| s.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(
            global_members,
            vec!["DIRECT", "REJECT", "人工优选", "自动优选"],
            "GLOBAL group members: {:?}",
            global
        );

        // 序列化到 config.yaml 的键必须是 mihomo 顶层键
        let yaml = serde_norway::to_string(&config).unwrap();
        for key in ["rules:", "proxy-groups:", "rule-providers:"] {
            assert!(
                yaml.lines().any(|l| l == key),
                "missing top-level {} in:\n{}",
                key,
                yaml
            );
        }
        // 内置分组名（扶梯出行等）不能被引号包裹——规则 RULE-SET 引用同名分组
        assert!(yaml.contains("扶梯出行"), "group name in yaml:\n{}", yaml);
        assert!(
            yaml.contains("RULE-SET,direct,DIRECT"),
            "builtin rule:\n{}",
            yaml
        );
        assert!(
            yaml.contains("RULE-SET,ad,REJECT"),
            "builtin ad rule:\n{}",
            yaml
        );
    }

    /// 默认值必须为 false（保持现网行为；B9 规则：开关必须有运行时可观察效果）。
    #[test]
    fn advanced_defaults_are_false() {
        let cfg = ApplicationConfig::default();
        assert!(!cfg.advanced.tcp_concurrent);
        assert!(!cfg.advanced.unified_delay);
    }

    /// 后重启必须保留（不能因 serde 键名错位而静默丢失）。
    #[test]
    fn advanced_switches_roundtrip_kebab_case() {
        let yaml = r#"
tcp-concurrent: true
unified-delay: true
advanced:
  tcp-concurrent: true
  unified-delay: true
"#;
        let cfg: ApplicationConfig = serde_norway::from_str(yaml).expect("parse advanced switches");
        assert!(cfg.advanced.tcp_concurrent);
        assert!(cfg.advanced.unified_delay);

        let out = serde_norway::to_string(&cfg).expect("serialize");
        assert!(
            out.contains("tcp-concurrent: true"),
            "must serialize tcp-concurrent:\n{}",
            out
        );
        assert!(
            out.contains("unified-delay: true"),
            "must serialize unified-delay:\n{}",
            out
        );
        // 再解析一次，保证幂等往返
        let again: ApplicationConfig = serde_norway::from_str(&out).expect("re-parse");
        assert!(again.advanced.tcp_concurrent);
        assert!(again.advanced.unified_delay);
    }

    /// （空 allow 列表在 VpnService 上意味着"全部应用"，绝不能透传）。
    #[test]
    fn per_app_normalization_filters_and_disables_empty() {
        let packages = vec![
            "com.example.app".to_string(),
            " com.example.app ".to_string(),
            "bad/name".to_string(),
            "1com.invalid".to_string(),
            "com.example.other".to_string(),
        ];
        let normalized = normalize_per_app(" ALLOW ", &packages);
        assert_eq!(normalized.mode, "allow");
        assert_eq!(
            normalized.packages,
            vec![
                "com.example.app".to_string(),
                "com.example.other".to_string()
            ]
        );

        assert_eq!(normalize_per_app("bogus", &packages).mode, "off");
        let empty = normalize_per_app("allow", &["bad/name".to_string()]);
        assert_eq!(empty.mode, "off");
        assert!(empty.packages.is_empty());

        let config = ApplicationConfig {
            per_app: normalize_per_app("disallow", &["com.example.app".to_string()]),
            ..ApplicationConfig::default()
        };
        let yaml = serde_norway::to_string(&config).unwrap();
        let again: ApplicationConfig = serde_norway::from_str(&yaml).unwrap();
        assert_eq!(again.per_app.mode, "disallow");
        assert_eq!(again.per_app.packages, vec!["com.example.app".to_string()]);

        // The Android builder gets exactly one list, and never an empty allow list.
        assert_eq!(
            normalize_per_app("allow", &["com.example.app".to_string()]).route(),
            AppRoute::Allow(vec!["com.example.app".to_string()])
        );
        assert_eq!(
            normalize_per_app("disallow", &["com.example.app".to_string()]).route(),
            AppRoute::Disallow(vec!["com.example.app".to_string()])
        );
        assert_eq!(normalize_per_app("allow", &[]).route(), AppRoute::All);
        assert_eq!(PerAppConfig::default().route(), AppRoute::All);
    }

    #[test]
    fn advanced_missing_switches_default_false() {
        let cfg: ApplicationConfig =
            serde_norway::from_str("mixed-port: 7890\n").expect("parse legacy");
        assert!(!cfg.advanced.tcp_concurrent);
        assert!(!cfg.advanced.unified_delay);
    }
}
