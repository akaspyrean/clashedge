// src-tauri/src/util/mod.rs
//! 工具模块

pub mod atomic;
pub mod autostart;
pub mod elevation;
pub mod error;
pub mod fetch;
pub mod geoip;
pub mod job;
pub mod logging;
pub mod node_servers;
pub mod normalizer;
pub mod notify;
pub mod paths;
pub mod process;
pub mod region;
pub mod route_watch;
pub mod temp;
pub mod update_status;
// 分享链接 / Base64 订阅解析已迁至平台无关核 clashedge-core；保留
// `crate::util::uri_list::*` 路径，调用方与测试无需感知物理位置。
pub use clashedge_core::uri_list;

pub use error::Error;
