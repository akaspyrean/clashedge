//! Application state model (T05.2).
//!
//! Key invariants:
//! - `ApplicationState.revision` is monotonically increasing.
//! - An event or state carry with an older/equal revision MUST NOT replace
//!   newer state ("旧状态不覆盖新状态").
//! - Mihomo lifecycle, system proxy, TUN and VPN are modeled as separate
//!   channel states — there is no single `connected: bool`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Mihomo 生命周期状态。
///
/// 与旧 `CoreStatus::Error(String)` 的合并态不同：错误信息由
/// [`ApplicationError`] 独立承载，状态本身只表达进程/服务级状态。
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

/// 流量可达性：区分“尚未验证”“已验证可用”“已损坏（附带原因键）”。
/// 原因键为 i18n key，不携带任何原始错误文本或凭据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum TrafficFlow {
    Unknown,
    Verified,
    Broken { reason_key: String },
}

/// 平台网络接入的三个独立通道。系统代理、TUN、VPN 各自表达
/// 授权、开启状态与实际流量可达性；绝不将其中任何一项折叠为单一 bool。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct AccessChannelState {
    /// 本平台上是否被允许管理该通道（Windows 上受注册表/驱动权限制约）。
    pub authorized: bool,
    /// 通道当前是否已开启。
    pub enabled: bool,
    /// 最近一次观测到的流量可达性。
    pub traffic: TrafficFlow,
}

/// 系统代理 / TUN / VPN 三个通道的实际接入状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub struct NetworkAccessState {
    pub system_proxy: AccessChannelState,
    pub tun: AccessChannelState,
    pub vpn: AccessChannelState,
}

/// 降级信息：应用在安全回退模式下运行时的原因与时间戳。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct DegradedInfo {
    pub reason_key: String,
    pub started_at_ms: u64,
}

/// Mihomo 运行时附带详情（版本、控制器端口等，非凭据）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub struct MihomoRuntimeDetail {
    pub version: Option<String>,
    pub controller_port: Option<u16>,
}

/// 网络接入通道名称（用于网络访问能力的限定）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NetworkChannel {
    SystemProxy,
    Tun,
    Vpn,
}

/// 统一应用状态：单调递增的修订号 + 各分量状态。
///
/// `revision` 由发布方每次状态变更递增；消费方仅在
/// `incoming.revision > self.revision` 时替换本地状态（见
/// [`ApplicationState::apply`]），从而保证旧事件不覆盖新状态。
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

    /// 应用一份新状态：仅当其修订号严大于当前修订号时替换，并返回
    /// 是否生效。相同或更旧的修订号一律忽略（旧状态不覆盖新状态）。
    pub fn apply(&mut self, incoming: ApplicationState) -> bool {
        if incoming.revision <= self.revision {
            return false;
        }
        *self = incoming;
        true
    }

    /// 构造初始（未启动）状态：revision 从 0 开始。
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

        // 旧/等量修订号不覆盖。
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
        // 串行化形式为 kebab-case，前端契约与此对齐。
        assert!(json.contains("mihomo_state"));
        assert!(json.contains("network_access"));
    }
}
