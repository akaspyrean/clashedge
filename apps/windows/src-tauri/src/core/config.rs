// src-tauri/src/core/config.rs
//! 运行时语义校验与归一（merge_rules）。
//
//! 运行时配置合成 `build_runtime_config` 已下沉至平台无关的
//! `clashedge-application::config`；此处的 `merge_rules` 做薄转发，确保
//! Windows 壳层与产品所有平台共享同一份业务核语义。

/// Windows 壳层配置模型（与 `clashedge_contracts::configuration::ApplicationConfig` 同源）。
use crate::config::model::Config;

/// 代理组嵌套解析上限：防止恶意订阅构造深层嵌套导致解析盲区。
pub const MAX_GROUP_HOPS: usize = 4;

/// 统一调用平台无关业务核的 `merge_rules`；Windows 负责落盘、原子写入与进程下发。
pub(crate) fn merge_rules(config: Config) -> Config {
    clashedge_application::config::merge_rules(config)
}
