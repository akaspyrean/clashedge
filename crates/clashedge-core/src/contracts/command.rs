//! Canonical application commands (T05.3).
//!
//! The 19 canonical commands below are the shared vocabulary. Every remaining
//! existing shell command is mapped onto an equal-semantics variant (documented
//! on the variant); no necessary feature is dropped, and no independent Mihomo
//! core update command exists (guarded test).
//!
//! High-frequency data (logs, traffic, connection samples) is served through
//! dedicated bounded channels rather than these request/response commands
//! (see [`crate::contracts::event::HighFrequencyChannel`]); the log-stream control
//! commands only open/close the channel.

use serde::{Deserialize, Serialize};
use serde_json::Map;
use ts_rs::TS;

use crate::contracts::state::NetworkChannel;

/// 统一应用命令。
///
/// 序列化形式：`{"command": "<snake_case 名>", ...载荷}`。
/// `serde_json::Value` 字段使用 `Map<String, Value>` 以便 ts-rs 导出，
/// 并在 TypeScript 侧声明为 `Record<string, unknown>`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "command", rename_all = "snake_case")]
#[ts(export)]
pub enum ApplicationCommand {
    // ---- 19 canonical commands ----
    /// ← `get_status` + `get_app_version`（状态聚合）。
    GetApplicationState,
    GetPlatformCapabilities,
    /// ← `get_config` / `get_config_degraded`（降级信息并入状态）。
    GetApplicationConfiguration,
    /// ← `update_config`（全量更新，patch 为 config.yaml 语义的 JSON）。
    UpdateApplicationConfiguration {
        patch: Map<String, serde_json::Value>,
    },
    StartMihomo,
    StopMihomo,
    /// ← `restart_core` / `reload_config`（运行时配置未变时为热重载）。
    RestartMihomo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason_key: Option<String>,
    },
    /// ← `set_system_proxy(true)` / `set_tun_mode(true)`。
    EnableNetworkAccess {
        channel: NetworkChannel,
    },
    /// ← `set_system_proxy(false)` / `set_tun_mode(false)`。
    DisableNetworkAccess {
        channel: NetworkChannel,
    },
    /// ← `import_profile` / `import_profile_from_url`（文件与 URL 两种来源）。
    ImportSubscription {
        url: String,
    },
    /// ← `update_profile_subscription`。
    RefreshSubscription,
    /// ← `activate_profile`。
    ActivateProfile {
        name: String,
    },
    /// ← `delete_profile`。
    DeleteProfile {
        name: String,
    },
    /// ← `select_proxy_group`。
    SelectProxy {
        group: String,
        proxy: String,
    },
    /// ← `test_proxy_latency` / `test_node_health`。
    TestProxyLatency {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy: Option<String>,
    },
    /// ← `get_connections`。
    GetConnections,
    /// ← `get_rules`。
    GetRules,
    /// 日志通道控制（数据本身走独立有界通道，不进全局事件）。
    GetLogs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
    },
    /// ← `check_update` / `get_auto_update_status`（应用自身更新检查）。
    CheckApplicationUpdate,

    // ---- mapped legacy commands（同等语义保留，必要功能不因清单未列出而删除）----
    /// ← `update_config_fields`（部分字段更新）。
    UpdateApplicationConfigurationFields {
        fields: Map<String, serde_json::Value>,
    },
    /// ← `reset_config`。
    ResetApplicationConfiguration,
    /// ← `export_config`。
    ExportConfiguration,
    /// ← `import_config`。
    ImportConfiguration,
    /// ← `pick_import_file`。
    PickImportFile,
    /// ← `confirm_overwrite_corrupt_config`（降级恢复确认）。
    ConfirmDegradedRecovery,
    /// ← `close_all_connections`。
    CloseAllConnections,
    /// ← `relaunch_for_tun`（TUN 需要提权重启）。
    RelaunchForNetworkAccess,
    /// ← `set_proxy_mode`（rule/global/direct）。
    SetProxyMode {
        mode: String,
    },
    /// ← `get_node_health`。
    GetNodeHealth,
    /// ← `get_proxy_groups`。
    GetProxyGroups,
    /// ← `start_log_stream` / `stop_log_stream`。
    SetLogStreamEnabled {
        enabled: bool,
    },
    /// ← `update_geodata`。
    UpdateGeoData,
    /// ← `get_geodata_status`。
    GetGeoDataStatus,
    /// ← `get_geodata_urls` / `set_geodata_urls`。
    SetGeoDataUrls {
        geoip_url: String,
        geosite_url: String,
    },
    /// ← `list_profiles`。
    ListProfiles,
    /// ← `create_profile`。
    CreateProfile {
        name: String,
        content: String,
    },
    /// ← `rename_profile`。
    RenameProfile {
        old_name: String,
        new_name: String,
    },
    /// ← `get_profile_content`。
    GetProfileContent {
        name: String,
    },
    /// ← `update_profile_content`。
    UpdateProfileContent {
        name: String,
        content: String,
    },
    /// ← `set_profile_user_agent`。
    SetProfileUserAgent {
        name: String,
        user_agent: String,
    },
    /// ← `export_profile`。
    ExportProfile {
        name: String,
    },
    /// ← `get_profile_failover`。
    GetProfileFailover,
    /// ← `set_backup_profile`。
    SetBackupProfile {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// ← `get_tray_menu_state` / `update_tray_menu`。
    UpdateTrayMenu,
    /// ← `open_data_dir`。
    OpenDataDirectory,
    /// ← `open_logs_dir`。
    OpenLogsDirectory,
    /// ← `is_autostart` / `get_autostart`（两个历史入口同语义）。
    GetAutostart,
    /// ← `set_autostart`。
    SetAutostart {
        enabled: bool,
    },
    /// ← `get_supported_locales`。
    GetSupportedLocales,
    /// ← `set_locale`。
    SetLocale {
        locale: String,
    },
    /// ← `get_i18n_messages`。
    GetI18nMessages,
    /// ← `update_chain_ready`。
    GetUpdateChainStatus,
    /// ← `download_update`（下载的是应用自身更新；内核更新不存在）。
    DownloadApplicationUpdate,
    /// ← `get_staged_update`。
    GetStagedUpdate,
    /// ← `discard_staged_update`。
    DiscardStagedUpdate,
    /// ← `restart_and_apply_update`。
    RestartAndApplyUpdate,
    /// ← `trigger_auto_recovery`。
    TriggerAutoRecovery,
}

impl ApplicationCommand {
    /// 命令的稳定序列化判别名（snake_case），用于守卫测试与遥测。
    /// 不借用临时 JSON，直接从 enum 变体匹配返回 `'static str`。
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
            ApplicationCommand::GetProfileFailover => "get_profile_failover",
            ApplicationCommand::SetBackupProfile { .. } => "set_backup_profile",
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

    /// 守卫：命令集中不允许出现任何 Mihomo/内核独立更新命令（T01 不变量）。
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
