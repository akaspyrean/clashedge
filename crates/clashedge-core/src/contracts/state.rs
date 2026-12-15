use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum MihomoState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Recovering,
    Degraded,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum TrafficFlow {
    Unknown,
    Verified,
    Broken { reason_key: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct AccessChannelState {
    pub authorized: bool,
    pub enabled: bool,
    pub traffic: TrafficFlow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub struct NetworkAccessState {
    pub system_proxy: AccessChannelState,
    pub tun: AccessChannelState,
    pub vpn: AccessChannelState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct DegradedInfo {
    pub reason_key: String,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct MihomoRuntimeDetail {
    pub version: Option<String>,
    pub controller_port: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NetworkChannel {
    SystemProxy,
    Tun,
    Vpn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub struct ApplicationState {
    pub revision: u64,
    pub mihomo_state: MihomoState,
    pub mihomo_detail: MihomoRuntimeDetail,
    pub network_access: NetworkAccessState,
    pub active_profile: Option<String>,
    pub degraded: Option<DegradedInfo>,
    pub app_version: String,
}

impl ApplicationState {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn apply(&mut self, incoming: ApplicationState) -> bool {
        if incoming.revision <= self.revision {
            return false;
        }
        *self = incoming;
        true
    }

    pub fn initial(app_version: impl Into<String>) -> Self {
        Self {
            revision: 0,
            mihomo_state: MihomoState::Stopped,
            mihomo_detail: MihomoRuntimeDetail {
                version: None,
                controller_port: None,
            },
            network_access: NetworkAccessState {
                system_proxy: AccessChannelState {
                    authorized: false,
                    enabled: false,
                    traffic: TrafficFlow::Unknown,
                },
                tun: AccessChannelState {
                    authorized: false,
                    enabled: false,
                    traffic: TrafficFlow::Unknown,
                },
                vpn: AccessChannelState {
                    authorized: false,
                    enabled: false,
                    traffic: TrafficFlow::Unknown,
                },
            },
            active_profile: None,
            degraded: None,
            app_version: app_version.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_has_zero_revision() {
        let state = ApplicationState::initial("1.0.0");
        assert_eq!(state.revision(), 0);
        assert_eq!(state.mihomo_state, MihomoState::Stopped);
    }

    #[test]
    fn apply_advances_revision_only_when_newer() {
        let mut state = ApplicationState::initial("1.0.0");
        let newer = ApplicationState {
            revision: 1,
            mihomo_state: MihomoState::Running,
            ..state.clone()
        };
        assert!(state.apply(newer.clone()));
        assert_eq!(state.revision, 1);
        assert_eq!(state.mihomo_state, MihomoState::Running);

        assert!(!state.apply(newer.clone()));
        assert!(!state.apply(ApplicationState {
            revision: 0,
            ..state.clone()
        }));
        assert_eq!(state.revision, 1);
    }

    #[test]
    fn state_serialization_roundtrips() {
        let state = ApplicationState {
            revision: 3,
            mihomo_state: MihomoState::Recovering,
            mihomo_detail: MihomoRuntimeDetail {
                version: Some("1.19.32".into()),
                controller_port: Some(9090),
            },
            network_access: NetworkAccessState {
                system_proxy: AccessChannelState {
                    authorized: true,
                    enabled: true,
                    traffic: TrafficFlow::Verified,
                },
                tun: AccessChannelState {
                    authorized: false,
                    enabled: false,
                    traffic: TrafficFlow::Broken {
                        reason_key: "errors.tun_not_authorized".into(),
                    },
                },
                vpn: AccessChannelState {
                    authorized: false,
                    enabled: false,
                    traffic: TrafficFlow::Unknown,
                },
            },
            active_profile: Some("profile-a".into()),
            degraded: None,
            app_version: "1.1.0".into(),
        };
        let json = serde_json::to_string(&state).unwrap();
        let again: ApplicationState = serde_json::from_str(&json).unwrap();
        assert_eq!(state, again);
        assert!(json.contains("mihomo_state"));
        assert!(json.contains("network_access"));
    }
}
