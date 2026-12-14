//! Platform capability availability (T05.1 / T05.4).
//!
//! `PlatformCapabilities` mirrors the eight capability interfaces defined in
//! `clashedge-application`; a platform that cannot implement one must report
//! `Unsupported` (never a fake success). `ApplicationCapabilities` describes
//! the business features the composed application exposes.
//!
//! Security invariant: there is no Mihomo core update capability. Independent
//! kernel updates were removed in T01 and stay removed (see
//! `MIHOMO_CORE_UPDATE_CAPABILITY`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 能力可用性：支持 / 不支持 / 受限支持（均附带 i18n 原因键）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "availability", rename_all = "kebab-case")]
#[ts(export)]
pub enum CapabilityAvailability {
    Supported,
    Unsupported { reason_key: String },
    Degraded { reason_key: String },
}

impl CapabilityAvailability {
    pub fn supported() -> Self {
        Self::Supported
    }

    pub fn is_supported(&self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// 平台能力矩阵：八个能力接口的可用性。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct PlatformCapabilities {
    pub configuration_store: CapabilityAvailability,
    pub profile_store: CapabilityAvailability,
    pub mihomo_runtime: CapabilityAvailability,
    pub network_access: CapabilityAvailability,
    pub application_event_sink: CapabilityAvailability,
    pub network_change_monitor: CapabilityAvailability,
    pub notification_service: CapabilityAvailability,
    pub platform_paths: CapabilityAvailability,
}

impl PlatformCapabilities {
    /// 平台能力矩阵的键顺序即八个能力接口的规范顺序（快照测试依赖）。
    pub fn keys() -> &'static [&'static str; 8] {
        &[
            "configuration-store",
            "profile-store",
            "mihomo-runtime",
            "network-access",
            "application-event-sink",
            "network-change-monitor",
            "notification-service",
            "platform-paths",
        ]
    }
}

/// 应用组合后的业务能力集合。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct ApplicationCapabilities {
    pub subscription_management: bool,
    pub profile_management: bool,
    pub core_runtime_control: bool,
    pub system_proxy_control: bool,
    pub tun_control: bool,
    pub latency_testing: bool,
    pub connection_inspection: bool,
    pub rule_inspection: bool,
    pub log_streaming: bool,
    pub geodata_management: bool,
    pub autostart: bool,
    pub locale_switching: bool,
    /// 应用自身更新检查（Tauri 更新链）；与内核更新无关。
    pub application_update_check: bool,
}

impl Default for ApplicationCapabilities {
    fn default() -> Self {
        Self {
            subscription_management: true,
            profile_management: true,
            core_runtime_control: true,
            system_proxy_control: true,
            tun_control: false,
            latency_testing: true,
            connection_inspection: true,
            rule_inspection: true,
            log_streaming: true,
            geodata_management: true,
            autostart: false,
            locale_switching: true,
            application_update_check: true,
        }
    }
}

/// 永久缺失的能力名：Mihomo 内核独立更新（T01 移除后不得恢复）。
/// 能力矩阵中任何位置出现该名称即视为契约违例（见守卫测试）。
pub const MIHOMO_CORE_UPDATE_CAPABILITY: &str = "mihomo_core_update";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_capability_keys_match_interface_set() {
        assert_eq!(
            PlatformCapabilities::keys(),
            &[
                "configuration-store",
                "profile-store",
                "mihomo-runtime",
                "network-access",
                "application-event-sink",
                "network-change-monitor",
                "notification-service",
                "platform-paths",
            ]
        );
    }

    #[test]
    fn capabilities_serialization_roundtrip() {
        let caps = ApplicationCapabilities::default();
        let json = serde_json::to_string(&caps).unwrap();
        assert!(!json.contains("mihomo_core_update"));
        let caps_json = serde_json::to_string(&PlatformCapabilities {
            configuration_store: CapabilityAvailability::supported(),
            profile_store: CapabilityAvailability::Unsupported {
                reason_key: "errors.android_no_profile_store".into(),
            },
            mihomo_runtime: CapabilityAvailability::supported(),
            network_access: CapabilityAvailability::Degraded {
                reason_key: "errors.vpn_permission_missing".into(),
            },
            application_event_sink: CapabilityAvailability::supported(),
            network_change_monitor: CapabilityAvailability::supported(),
            notification_service: CapabilityAvailability::supported(),
            platform_paths: CapabilityAvailability::supported(),
        })
        .unwrap();
        let again: PlatformCapabilities = serde_json::from_str(&caps_json).unwrap();
        assert!(!again.profile_store.is_supported());
        assert!(matches!(
            again.network_access,
            CapabilityAvailability::Degraded { .. }
        ));
    }
}
