//! Everything in this crate must stay free of Tauri, OS and UI dependencies:

#![forbid(unsafe_code)]

pub mod backup;
pub mod config;
pub mod contracts;
pub mod node_pool;
pub mod normalize;
pub mod profile_name;
pub mod quota;
pub mod security;
pub mod subscription;
pub mod subscription_payload;
pub mod uri_list;
pub mod validate;

pub use config::{
    build_runtime_config, build_runtime_config_with_providers, build_runtime_config_with_proxies,
    builtin_rule_sets, merge_rules, RuleSetProvider,
};

/// timestamps, update status). Shells must not reimplement it.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}
