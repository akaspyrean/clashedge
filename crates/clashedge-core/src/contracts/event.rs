//! Application events (T05.3).
//!
//! `ApplicationEvent` covers the low-frequency state transitions. Old events
//! must not overwrite newer state: every state-carrying event embeds the
//! revision it belongs to, and consumers gate on
//! `incoming.revision > current.revision` (see
//! [`crate::contracts::state::ApplicationState::apply`]).
//!
//! High-frequency data (log lines, traffic samples, connection diffs) does
//! NOT travel through `ApplicationEvent`; it uses separate bounded channels
//! ([`HighFrequencyChannel`]) so a slow UI can never stall state publishing.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::contracts::error::ApplicationError;
use crate::contracts::state::{AccessChannelState, ApplicationState, MihomoState};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "event", rename_all = "snake_case")]
#[ts(export)]
pub enum ApplicationEvent {
    ApplicationStateChanged {
        state: ApplicationState,
    },
    MihomoStateChanged {
        from: MihomoState,
        to: MihomoState,
        revision: u64,
    },
    NetworkAccessChanged {
        channel: String,
        state: AccessChannelState,
    },
    ConfigurationChanged {
        revision: u64,
    },
    SubscriptionChanged {
        source: String,
    },
    ProxySelectionChanged {
        group: String,
        proxy: String,
    },
    ApplicationErrorOccurred {
        error: ApplicationError,
    },
}

/// 高频数据通道：独立于全局状态事件，实现方必须使用有界通道并定义
/// 慢消费者策略（丢弃/断流），避免高频采样阻塞状态发布。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum HighFrequencyChannel {
    Logs,
    Traffic,
    Connections,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::state::ApplicationState;

    #[test]
    fn events_roundtrip_and_tags() {
        let events = vec![
            ApplicationEvent::ApplicationStateChanged {
                state: ApplicationState::initial("1.0.0"),
            },
            ApplicationEvent::MihomoStateChanged {
                from: MihomoState::Stopped,
                to: MihomoState::Starting,
                revision: 1,
            },
            ApplicationEvent::NetworkAccessChanged {
                channel: "system-proxy".into(),
                state: AccessChannelState {
                    authorized: true,
                    enabled: true,
                    traffic: crate::contracts::state::TrafficFlow::Verified,
                },
            },
            ApplicationEvent::ConfigurationChanged { revision: 2 },
            ApplicationEvent::SubscriptionChanged {
                source: "https://example.com/sub".into(),
            },
            ApplicationEvent::ProxySelectionChanged {
                group: "g".into(),
                proxy: "n".into(),
            },
            ApplicationEvent::ApplicationErrorOccurred {
                error: ApplicationError::unsupported_capability("notification_service"),
            },
        ];
        for e in events {
            let json = serde_json::to_string(&e).unwrap();
            let again: ApplicationEvent = serde_json::from_str(&json).unwrap();
            assert_eq!(e, again);
        }
    }

    #[test]
    fn event_tag_is_snake_case() {
        let json =
            serde_json::to_value(ApplicationEvent::ConfigurationChanged { revision: 1 }).unwrap();
        assert_eq!(json["event"], "configuration_changed");
    }
}
