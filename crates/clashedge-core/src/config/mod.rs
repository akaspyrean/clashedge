//! 平台无关的运行时配置（MihomoConfig）生成与合并归一。

pub mod constants;
pub mod runtime_config;

pub use runtime_config::{
    build_runtime_config, build_runtime_config_with_proxies, builtin_rule_sets, merge_rules,
};
