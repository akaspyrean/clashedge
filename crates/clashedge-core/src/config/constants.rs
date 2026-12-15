pub const VALID_PROXY_MODES: &[&str] = &["rule", "global", "direct"];

pub const VALID_FIND_PROCESS_MODES: &[&str] = &["off", "strict", "always"];

pub const VALID_TUN_STACKS: &[&str] = &["mixed", "system", "gvisor"];

pub const VALID_LOG_LEVELS: &[&str] = &["debug", "info", "warning", "error", "silent"];

pub const MAX_GROUP_HOPS: usize = 4;

pub const MANUAL_FALLBACK_GROUP: &str = "人工兜底";

pub const APP_GEODATA_MODES: &[&str] = &["manual", "use-external", "remote"];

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
