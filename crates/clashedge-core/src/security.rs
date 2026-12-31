use serde::{Deserialize, Serialize};

use crate::contracts::ApplicationConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtectionState {
    Enforced,
    Disabled,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionStatus {
    pub desired: bool,
    pub enforced: bool,
    pub state: ProtectionState,
    pub mechanism: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ProtectionStatus {
    pub fn enforced(mechanism: impl Into<String>) -> Self {
        Self {
            desired: true,
            enforced: true,
            state: ProtectionState::Enforced,
            mechanism: mechanism.into(),
            reason: None,
        }
    }

    pub fn disabled(mechanism: impl Into<String>) -> Self {
        Self {
            desired: false,
            enforced: false,
            state: ProtectionState::Disabled,
            mechanism: mechanism.into(),
            reason: None,
        }
    }

    pub fn unavailable(mechanism: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            desired: true,
            enforced: false,
            state: ProtectionState::Unavailable,
            mechanism: mechanism.into(),
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KillSwitchBackendStatus {
    pub enforced: bool,
    pub mechanism: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl KillSwitchBackendStatus {
    pub fn not_installed(reason: impl Into<String>) -> Self {
        Self {
            enforced: false,
            mechanism: "none".to_string(),
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityRuntimeFacts {
    pub kill_switch: KillSwitchBackendStatus,
    pub tun_active: bool,
    /// IPv6 cannot bypass the enforcement layer: a firewall blocks v6
    /// outbound (Windows WFP) or the tunnel captures ::/0 (mobile
    /// VpnService). Without this, `ipv6: false` only disables mihomo's
    /// v6 handling and v6 traffic still follows host routing.
    #[serde(default)]
    pub ipv6_captured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityStatus {
    pub kill_switch: ProtectionStatus,
    pub dns_leak_prevention: ProtectionStatus,
    pub ipv6_protection: ProtectionStatus,
}

pub fn is_encrypted_dns(entry: &str) -> bool {
    let trimmed = entry.trim();
    ["https://", "tls://", "quic://", "h3://"]
        .iter()
        .any(|scheme| trimmed.starts_with(scheme))
}

fn dns_hijack_configured(config: &ApplicationConfig) -> bool {
    config.tun.dns_hijack.iter().any(|entry| {
        let entry = entry.trim();
        entry == "any:53" || entry == "udp://any:53"
    })
}

pub fn kill_switch_status(desired: bool, backend: KillSwitchBackendStatus) -> ProtectionStatus {
    let state = if backend.enforced {
        ProtectionState::Enforced
    } else if desired {
        ProtectionState::Unavailable
    } else {
        ProtectionState::Disabled
    };
    ProtectionStatus {
        desired,
        enforced: backend.enforced,
        state,
        mechanism: backend.mechanism,
        reason: backend.reason,
    }
}

pub fn dns_leak_status(config: &ApplicationConfig, tun_active: bool) -> ProtectionStatus {
    let mechanism = "mihomo-dns";
    if !config.dns.enable {
        return ProtectionStatus::disabled(mechanism);
    }
    if config.dns.disable_doh {
        return ProtectionStatus::unavailable(
            mechanism,
            "plaintext DNS fallback is enabled (disable-doh=true)",
        );
    }
    if config.dns.nameserver.is_empty() {
        return ProtectionStatus::unavailable(mechanism, "no DNS nameserver is configured");
    }
    if !config
        .dns
        .nameserver
        .iter()
        .all(|entry| is_encrypted_dns(entry))
    {
        return ProtectionStatus::unavailable(
            mechanism,
            "a plaintext DNS nameserver is configured",
        );
    }
    if !config.dns.nameserver_policy.values().all(|policy| {
        !policy.servers().is_empty() && policy.servers().iter().all(|entry| is_encrypted_dns(entry))
    }) {
        return ProtectionStatus::unavailable(
            mechanism,
            "a plaintext DNS nameserver-policy is configured",
        );
    }
    if !dns_hijack_configured(config) {
        return ProtectionStatus::unavailable(
            mechanism,
            "TUN DNS hijack is not configured; DNS queries can bypass Mihomo",
        );
    }
    if !tun_active {
        return ProtectionStatus::unavailable(
            mechanism,
            "TUN full-tunnel is not active; system DNS can bypass the proxy",
        );
    }
    ProtectionStatus::enforced("mihomo-dns-tun-doh")
}

pub fn ipv6_protection_status(
    config: &ApplicationConfig,
    tun_active: bool,
    ipv6_captured: bool,
) -> ProtectionStatus {
    // With `ipv6: false` mihomo's TUN gets no v6 address (the v6 TUN setup
    // requires the top-level ipv6 flag), so "blocked" is only real when an
    // enforcement layer captures or blocks v6 outside mihomo.
    let mechanism = if config.general.ipv6 {
        "mihomo-ipv6-proxied-tun"
    } else {
        "ipv6-captured-tunnel"
    };
    if !tun_active {
        return ProtectionStatus::unavailable(
            mechanism,
            "TUN full-tunnel is not active; IPv6 traffic can bypass the proxy",
        );
    }
    if config.general.ipv6 {
        return ProtectionStatus::enforced(mechanism);
    }
    if ipv6_captured {
        return ProtectionStatus::enforced(mechanism);
    }
    ProtectionStatus::unavailable(
        mechanism,
        "IPv6 traffic can bypass the TUN interface; no firewall or VPN captures it while ipv6 is disabled",
    )
}

pub fn build_security_status(
    config: &ApplicationConfig,
    facts: SecurityRuntimeFacts,
) -> SecurityStatus {
    SecurityStatus {
        kill_switch: kill_switch_status(config.general.kill_switch, facts.kill_switch),
        dns_leak_prevention: dns_leak_status(config, facts.tun_active),
        ipv6_protection: ipv6_protection_status(config, facts.tun_active, facts.ipv6_captured),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> ApplicationConfig {
        ApplicationConfig::default()
    }

    fn fact(enforced: bool, tun_active: bool) -> SecurityRuntimeFacts {
        SecurityRuntimeFacts {
            kill_switch: if enforced {
                KillSwitchBackendStatus {
                    enforced: true,
                    mechanism: "test-backend".to_string(),
                    reason: None,
                }
            } else {
                KillSwitchBackendStatus::not_installed("test backend unavailable")
            },
            tun_active,
            ipv6_captured: enforced,
        }
    }

    #[test]
    fn kill_switch_defaults_desired_true_and_reports_unavailable_backend() {
        let cfg = config();
        assert!(cfg.general.kill_switch);
        let status = build_security_status(&cfg, fact(false, false));
        assert!(status.kill_switch.desired);
        assert!(!status.kill_switch.enforced);
        assert_eq!(status.kill_switch.state, ProtectionState::Unavailable);
        assert_eq!(
            status.kill_switch.reason.as_deref(),
            Some("test backend unavailable")
        );
    }

    #[test]
    fn kill_switch_reports_enforced_only_when_backend_confirms() {
        let status = build_security_status(&config(), fact(true, false));
        assert!(status.kill_switch.desired);
        assert!(status.kill_switch.enforced);
        assert_eq!(status.kill_switch.state, ProtectionState::Enforced);
        assert_eq!(status.kill_switch.mechanism, "test-backend");
    }

    #[test]
    fn kill_switch_disabled_is_explicit() {
        let mut cfg = config();
        cfg.general.kill_switch = false;
        let status = build_security_status(&cfg, fact(false, false));
        assert!(!status.kill_switch.desired);
        assert!(!status.kill_switch.enforced);
        assert_eq!(status.kill_switch.state, ProtectionState::Disabled);
    }

    #[test]
    fn stale_backend_enforcement_is_not_hidden_when_desired_off() {
        let mut cfg = config();
        cfg.general.kill_switch = false;
        let status = build_security_status(&cfg, fact(true, false));
        assert!(!status.kill_switch.desired);
        assert!(status.kill_switch.enforced);
        assert_eq!(status.kill_switch.state, ProtectionState::Enforced);
    }

    #[test]
    fn dns_defaults_are_encrypted_but_require_active_tun() {
        let cfg = config();
        assert!(dns_leak_status(&cfg, false).state == ProtectionState::Unavailable);
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Enforced);
        assert!(status.enforced);
    }

    #[test]
    fn dns_reports_plaintext_or_disabled_fallback() {
        let mut cfg = config();
        cfg.dns.nameserver = vec!["223.5.5.5".to_string()];
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Unavailable);
        assert!(status
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("plaintext")));

        let mut cfg = config();
        cfg.dns.disable_doh = true;
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Unavailable);
        assert!(status
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("disable-doh")));

        let mut cfg = config();
        cfg.dns.enable = false;
        assert_eq!(dns_leak_status(&cfg, true).state, ProtectionState::Disabled);
    }

    #[test]
    fn dns_reports_plaintext_nameserver_policy() {
        use crate::contracts::configuration::model::NameserverPolicyValue;
        let mut cfg = config();
        cfg.dns.nameserver_policy.insert(
            "geosite:cn".to_string(),
            NameserverPolicyValue::Server("223.5.5.5".to_string()),
        );
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Unavailable);
        assert!(status
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("nameserver-policy")));
    }

    #[test]
    fn dns_reports_empty_nameserver_policy() {
        use crate::contracts::configuration::model::NameserverPolicyValue;
        let mut cfg = config();
        cfg.dns.nameserver_policy.insert(
            "geosite:cn".to_string(),
            NameserverPolicyValue::Servers(Vec::new()),
        );
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Unavailable);
    }

    #[test]
    fn dns_requires_tun_hijack() {
        let mut cfg = config();
        cfg.tun.dns_hijack.clear();
        let status = dns_leak_status(&cfg, true);
        assert_eq!(status.state, ProtectionState::Unavailable);
        assert!(status
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("hijack")));
    }

    #[test]
    fn encrypted_dns_detection_covers_all_supported_schemes() {
        for entry in [
            "https://dns.alidns.com/dns-query",
            "tls://1.1.1.1:853",
            "quic://dns.adguard-dns.com",
            "h3://dns.google/dns-query",
        ] {
            assert!(is_encrypted_dns(entry), "{entry}");
        }
        for entry in ["223.5.5.5", "udp://1.1.1.1", "system://", "dhcp://en0"] {
            assert!(!is_encrypted_dns(entry), "{entry}");
        }
    }

    #[test]
    fn ipv6_policy_requires_tun_and_reflects_proxy_vs_block() {
        let mut cfg = config();
        cfg.general.ipv6 = false;
        let blocked = ipv6_protection_status(&cfg, true, true);
        assert_eq!(blocked.state, ProtectionState::Enforced);
        assert!(blocked.mechanism.contains("captured"));

        cfg.general.ipv6 = true;
        let proxied = ipv6_protection_status(&cfg, true, false);
        assert_eq!(proxied.state, ProtectionState::Enforced);
        assert!(proxied.mechanism.contains("proxied"));

        assert_eq!(
            ipv6_protection_status(&cfg, false, true).state,
            ProtectionState::Unavailable
        );
    }

    #[test]
    fn ipv6_disabled_without_capture_is_not_enforced() {
        let mut cfg = config();
        cfg.general.ipv6 = false;
        let status = ipv6_protection_status(&cfg, true, false);
        assert_eq!(status.state, ProtectionState::Unavailable);
        assert!(status
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("bypass")));
    }
}
