//! # clashedge-application
//!
//! Capability interfaces (T05.4): the eight traits below express what the
//! business layer needs from a platform — without ever exposing registries,
//! Activities, windows or Tauri `AppHandle`s.
//!
//! Rules for implementors (enforced by the `unsupported` smoke test):
//! - Async methods are `#[async_trait]` and the traits require `Send + Sync`,
//!   so implementations must be safe to share across the runtime's threads.
//! - A platform that cannot provide a capability must return
//!   `OperationResult::Err` with
//!   `ErrorCategory::PlatformUnsupported` / code
//!   `platform.unsupported_capability`. Returning fake success is forbidden.
//! - High-frequency data uses dedicated bounded channels (see
//!   `HighFrequencyChannel`); `ApplicationEventSink::emit` is for the
//!   low-frequency `ApplicationEvent` set only.
//!
//! (T06.1 will merge the existing `clashedge-core` business modules into this
//! crate; the interfaces land first so the transaction layer in T07 can be
//! written against them.)

pub mod capabilities;
pub mod config;

pub use capabilities::{
    ApplicationEventSink, ConfigurationStore, MihomoRuntime, NetworkAccess, NetworkChangeMonitor,
    NotificationService, PlatformPaths, ProfileStore, UnsupportedPlatform,
};
pub use config::{build_runtime_config, merge_rules, builtin_rule_sets};

#[cfg(test)]
mod dependency_guards {
    /// 守卫：契约层与能力层不得依赖 Tauri / Tokio / Windows API / JNI /
    /// 任何平台运行时（T05.1 / T05.4 依赖规则）。
    #[test]
    fn no_platform_dependencies_in_contract_layers() {
        for manifest in [
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../clashedge-contracts/Cargo.toml"
            ),
            concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
        ] {
            let text = std::fs::read_to_string(manifest)
                .unwrap_or_else(|e| panic!("read {manifest}: {e}"));
            for forbidden in ["tauri", "tokio", "windows", "winapi", "jni", "reqwest"] {
                let dep_line = format!("{forbidden} =");
                let dep_ws = format!("{forbidden}.workspace");
                assert!(
                    !text.contains(&dep_line) && !text.contains(&dep_ws),
                    "{manifest} must not depend on platform runtime `{forbidden}`"
                );
            }
        }
    }
}
