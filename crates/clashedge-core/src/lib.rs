//! ClashEdge platform-independent business core.
//!
//! Everything in this crate must stay free of Tauri, OS and UI dependencies:
//! subscription decoding, node normalization and profile-header handling are
//! identical on every platform, so they live here exactly once. Platform shells
//! (Tauri desktop, Android/iOS) only supply I/O, permissions and lifecycle.

#![forbid(unsafe_code)]

pub mod backup;
pub mod capabilities;
pub mod config;
pub mod contracts;
pub mod node_pool;
pub mod normalize;
pub mod quota;
pub mod subscription;
pub mod subscription_payload;
pub mod uri_list;
pub mod validate;

pub use capabilities::{
    ApplicationEventSink, ConfigurationStore, MihomoRuntime, NetworkAccess, NetworkChangeMonitor,
    NotificationService, PlatformPaths, ProfileStore, UnsupportedPlatform,
};
pub use config::{
    build_runtime_config, build_runtime_config_with_proxies, builtin_rule_sets, merge_rules,
};

/// Current Unix time in milliseconds, clamped to `u64`.
///
/// Single authoritative implementation shared by platform shells (node health
/// timestamps, profile-failover state). Shells must not reimplement it.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}
