pub mod constants;
pub mod runtime_config;

pub use runtime_config::{
    adapt_ipv6, build_runtime_config, build_runtime_config_with_providers,
    build_runtime_config_with_proxies, builtin_rule_sets, is_ipv6_dns_server, merge_rules,
    Ipv6Support, RuleSetProvider,
};
