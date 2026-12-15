use serde::{Deserialize, Serialize};
use serde_json::Map;
use ts_rs::TS;

use crate::contracts::state::NetworkChannel;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "command", rename_all = "snake_case")]
#[ts(export)]
pub enum ApplicationCommand {
    GetApplicationState,
    GetPlatformCapabilities,
    GetApplicationConfiguration,
    UpdateApplicationConfiguration {
        patch: Map<String, serde_json::Value>,
    },
    StartMihomo,
    StopMihomo,
    RestartMihomo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason_key: Option<String>,
    },
    EnableNetworkAccess {
        channel: NetworkChannel,
    },
    DisableNetworkAccess {
        channel: NetworkChannel,
    },
    ImportSubscription {
        url: String,
    },
    RefreshSubscription,
    ActivateProfile {
        name: String,
    },
    DeleteProfile {
        name: String,
    },
    SelectProxy {
        group: String,
        proxy: String,
    },
    TestProxyLatency {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy: Option<String>,
    },
    GetConnections,
    GetRules,
    GetLogs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
    },
    CheckApplicationUpdate,

    UpdateApplicationConfigurationFields {
        fields: Map<String, serde_json::Value>,
    },
    ResetApplicationConfiguration,
    ExportConfiguration,
    ImportConfiguration,
    PickImportFile,
    ConfirmDegradedRecovery,
    CloseAllConnections,
    RelaunchForNetworkAccess,
    SetProxyMode {
        mode: String,
    },
    GetNodeHealth,
    GetProxyGroups,
    SetLogStreamEnabled {
        enabled: bool,
    },
    UpdateGeoData,
    GetGeoDataStatus,
    SetGeoDataUrls {
        geoip_url: String,
        geosite_url: String,
    },
    ListProfiles,
    CreateProfile {
        name: String,
        content: String,
    },
    RenameProfile {
        old_name: String,
        new_name: String,
    },
    GetProfileContent {
        name: String,
    },
    UpdateProfileContent {
        name: String,
        content: String,
    },
    SetProfileUserAgent {
        name: String,
        user_agent: String,
    },
    ExportProfile {
        name: String,
    },
    UpdateTrayMenu,
    OpenDataDirectory,
    OpenLogsDirectory,
    GetAutostart,
    SetAutostart {
        enabled: bool,
    },
    GetSupportedLocales,
    SetLocale {
        locale: String,
    },
    GetI18nMessages,
    GetUpdateChainStatus,
    DownloadApplicationUpdate,
    GetStagedUpdate,
    DiscardStagedUpdate,
    RestartAndApplyUpdate,
    TriggerAutoRecovery,
}

impl ApplicationCommand {
    pub fn discriminant(&self) -> &'static str {
        match self {
            ApplicationCommand::GetApplicationState => "get_application_state",
            ApplicationCommand::GetPlatformCapabilities => "get_platform_capabilities",
            ApplicationCommand::GetApplicationConfiguration => "get_application_configuration",
            ApplicationCommand::UpdateApplicationConfiguration { .. } => {
                "update_application_configuration"
            }
            ApplicationCommand::StartMihomo => "start_mihomo",
            ApplicationCommand::StopMihomo => "stop_mihomo",
            ApplicationCommand::RestartMihomo { .. } => "restart_mihomo",
            ApplicationCommand::EnableNetworkAccess { .. } => "enable_network_access",
            ApplicationCommand::DisableNetworkAccess { .. } => "disable_network_access",
            ApplicationCommand::ImportSubscription { .. } => "import_subscription",
            ApplicationCommand::RefreshSubscription => "refresh_subscription",
            ApplicationCommand::ActivateProfile { .. } => "activate_profile",
            ApplicationCommand::DeleteProfile { .. } => "delete_profile",
            ApplicationCommand::SelectProxy { .. } => "select_proxy",
            ApplicationCommand::TestProxyLatency { .. } => "test_proxy_latency",
            ApplicationCommand::GetConnections => "get_connections",
            ApplicationCommand::GetRules => "get_rules",
            ApplicationCommand::GetLogs { .. } => "get_logs",
            ApplicationCommand::CheckApplicationUpdate => "check_application_update",
            ApplicationCommand::UpdateApplicationConfigurationFields { .. } => {
                "update_application_configuration_fields"
            }
            ApplicationCommand::ResetApplicationConfiguration => "reset_application_configuration",
            ApplicationCommand::ExportConfiguration => "export_configuration",
            ApplicationCommand::ImportConfiguration => "import_configuration",
            ApplicationCommand::PickImportFile => "pick_import_file",
            ApplicationCommand::ConfirmDegradedRecovery => "confirm_degraded_recovery",
            ApplicationCommand::CloseAllConnections => "close_all_connections",
            ApplicationCommand::RelaunchForNetworkAccess => "relaunch_for_network_access",
            ApplicationCommand::SetProxyMode { .. } => "set_proxy_mode",
            ApplicationCommand::GetNodeHealth => "get_node_health",
            ApplicationCommand::GetProxyGroups => "get_proxy_groups",
            ApplicationCommand::SetLogStreamEnabled { .. } => "set_log_stream_enabled",
            ApplicationCommand::UpdateGeoData => "update_geo_data",
            ApplicationCommand::GetGeoDataStatus => "get_geo_data_status",
            ApplicationCommand::SetGeoDataUrls { .. } => "set_geo_data_urls",
            ApplicationCommand::ListProfiles => "list_profiles",
            ApplicationCommand::CreateProfile { .. } => "create_profile",
            ApplicationCommand::RenameProfile { .. } => "rename_profile",
            ApplicationCommand::GetProfileContent { .. } => "get_profile_content",
            ApplicationCommand::UpdateProfileContent { .. } => "update_profile_content",
            ApplicationCommand::SetProfileUserAgent { .. } => "set_profile_user_agent",
            ApplicationCommand::ExportProfile { .. } => "export_profile",
            ApplicationCommand::UpdateTrayMenu => "update_tray_menu",
            ApplicationCommand::OpenDataDirectory => "open_data_directory",
            ApplicationCommand::OpenLogsDirectory => "open_logs_directory",
            ApplicationCommand::GetAutostart => "get_autostart",
            ApplicationCommand::SetAutostart { .. } => "set_autostart",
            ApplicationCommand::GetSupportedLocales => "get_supported_locales",
            ApplicationCommand::SetLocale { .. } => "set_locale",
            ApplicationCommand::GetI18nMessages => "get_i18n_messages",
            ApplicationCommand::GetUpdateChainStatus => "get_update_chain_status",
            ApplicationCommand::DownloadApplicationUpdate => "download_application_update",
            ApplicationCommand::GetStagedUpdate => "get_staged_update",
            ApplicationCommand::DiscardStagedUpdate => "discard_staged_update",
            ApplicationCommand::RestartAndApplyUpdate => "restart_and_apply_update",
            ApplicationCommand::TriggerAutoRecovery => "trigger_auto_recovery",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_independent_mihomo_update_command_exists() {
        let forbidden = [
            "update_mihomo",
            "update_core",
            "upgrade_mihomo",
            "upgrade_core",
        ];
        for cmd in [
            ApplicationCommand::StartMihomo,
            ApplicationCommand::StopMihomo,
            ApplicationCommand::RestartMihomo { reason_key: None },
            ApplicationCommand::CheckApplicationUpdate,
            ApplicationCommand::DownloadApplicationUpdate,
            ApplicationCommand::GetUpdateChainStatus,
            ApplicationCommand::RestartAndApplyUpdate,
        ] {
            let d = cmd.discriminant();
            for f in forbidden {
                assert_ne!(d, f, "independent core update command must not exist");
            }
        }
    }

    #[test]
    fn canonical_commands_serialize_with_snake_case_tag() {
        let cmd = ApplicationCommand::EnableNetworkAccess {
            channel: NetworkChannel::SystemProxy,
        };
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(json["command"], "enable_network_access");
        assert_eq!(json["channel"], "system_proxy");

        let cmd = ApplicationCommand::GetLogs { since: Some(42) };
        let json = serde_json::to_value(&cmd).unwrap();
        assert_eq!(json["command"], "get_logs");
        assert_eq!(json["since"], serde_json::json!(42));
    }

    #[test]
    fn commands_roundtrip() {
        let cmds: Vec<ApplicationCommand> = vec![
            ApplicationCommand::GetApplicationState,
            ApplicationCommand::GetPlatformCapabilities,
            ApplicationCommand::GetApplicationConfiguration,
            ApplicationCommand::UpdateApplicationConfiguration { patch: Map::new() },
            ApplicationCommand::StartMihomo,
            ApplicationCommand::StopMihomo,
            ApplicationCommand::RestartMihomo { reason_key: None },
            ApplicationCommand::EnableNetworkAccess {
                channel: NetworkChannel::Tun,
            },
            ApplicationCommand::DisableNetworkAccess {
                channel: NetworkChannel::Vpn,
            },
            ApplicationCommand::ImportSubscription {
                url: "https://example.com/sub".into(),
            },
            ApplicationCommand::RefreshSubscription,
            ApplicationCommand::ActivateProfile { name: "p".into() },
            ApplicationCommand::DeleteProfile { name: "p".into() },
            ApplicationCommand::SelectProxy {
                group: "g".into(),
                proxy: "n".into(),
            },
            ApplicationCommand::TestProxyLatency { proxy: None },
            ApplicationCommand::GetConnections,
            ApplicationCommand::GetRules,
            ApplicationCommand::GetLogs { since: None },
            ApplicationCommand::CheckApplicationUpdate,
            ApplicationCommand::TriggerAutoRecovery,
        ];
        for cmd in cmds {
            let json = serde_json::to_string(&cmd).unwrap();
            let again: ApplicationCommand = serde_json::from_str(&json).unwrap();
            assert_eq!(cmd, again);
        }
    }
}
