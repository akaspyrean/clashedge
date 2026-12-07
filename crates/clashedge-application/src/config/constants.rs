//! 平台无关的配置常量（与平台无关，供 Windows shell 及跨平台适配器复用）。

/// mihomo 顶层 `mode` 合法值。
pub const VALID_PROXY_MODES: &[&str] = &["rule", "global", "direct"];

/// mihomo `find-process-mode` 合法值。
pub const VALID_FIND_PROCESS_MODES: &[&str] = &["off", "strict", "always"];

/// mihomo `tun.stack` 合法值。
pub const VALID_TUN_STACKS: &[&str] = &["mixed", "system", "gvisor"];

/// mihomo `log-level` 合法值。
pub const VALID_LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "silent"];

/// 代理组嵌套解析上限：防止恶意订阅构造深层嵌套导致解析盲区或递归开销。
pub const MAX_GROUP_HOPS: usize = 4;

/// 不属于任何内置组的节点兜底组名（P0-1 选择持久化）。
pub const MANUAL_FALLBACK_GROUP: &str = "人工兜底";

/// 应用级 geodata-mode 值（描述 GeoData 更新来源，与 mihomo 的 geodata-mode
/// 语义不同，这些值不会写给 mihomo）。
pub const APP_GEODATA_MODES: &[&str] = &["manual", "use-external", "remote"];

/// 内置域名嗅探配置（`general.sniffer` 开启时写入运行时配置）。
pub const SNIFFER_YAML: &str = r#"
enable: true
force-dns-mapping: true
parse-pure-ip: true
override-destination: false
sniff:
  TLS:
    ports: [443, 8443]
  HTTP:
    ports: [80, 8080-8880]
  QUIC:
    ports: [443, 8443]
"#;

/// mihomo `profile` 段：选择状态持久化（P0-1）。
pub const PROFILE_SECTION_YAML: &str = r#"
store-selected: true
store-fake-ip: true
"#;
