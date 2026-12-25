//! 安全（SSRF 防护）：所有拉取目标 URL 必须通过 `validate_url` 校验——
//! 主机名，且字面 IP 与 DNS 解析结果必须**全部**是"全球可路由公网地址"
//! TOCTOU 收敛：`validate_url` 解析 DNS 后返回已校验的地址列表，
//! 已校验的 IP，避免"校验一次 DNS、连接时重新解析"的窗口。重定向

mod client;
mod doh;
pub(crate) mod guards;

pub use client::{
    fake_ip_range_from_config, get_direct_first, get_direct_first_streaming,
    get_direct_first_with_validators, validate_url_app,
};
pub use doh::{resolve_real_addrs, set_doh_endpoints};
pub use guards::{redact_url_for_log, validate_url_sync, validate_url_with};
