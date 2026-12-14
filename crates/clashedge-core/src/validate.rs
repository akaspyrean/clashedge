// T08: 统一订阅/节点/服务器校验逻辑到共享业务核。
// 这些纯函数在 Windows / Android / iOS 间必须字节兼容，禁止在平台壳层复制实现。

#![forbid(unsafe_code)]

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde_norway::Value;

use crate::normalize::{is_reserved_node_name, MAX_NODE_COUNT};

/// 校验失败类型（仅本地语义错误，不含网络/权限错误）。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("Subscription content exceeds {limit} bytes limit")]
    ContentTooLarge { limit: u64 },
    #[error("YAML nesting depth exceeds limit")]
    NestingDepth,
    #[error("YAML anchor count exceeds limit")]
    AnchorCount,
    #[error("YAML alias count exceeds limit")]
    AliasCount,
    #[error("Node count {actual} exceeds limit of {limit}")]
    TooManyNodes { actual: usize, limit: usize },
    #[error("Node #{index} name length {actual} exceeds limit of {limit}")]
    NodeNameTooLong {
        index: usize,
        actual: usize,
        limit: usize,
    },
    #[error("Node #{index} contains a field value exceeding {limit} bytes")]
    FieldValueTooLong { index: usize, limit: usize },
    #[error("Profile must contain a non-empty 'proxies' list")]
    EmptyProxies,
    #[error("Node #{index} ({protocol}) is missing required non-empty field 'name'")]
    MissingName { index: usize, protocol: String },
    #[error("Node #{index} is missing required field 'type'")]
    MissingType { index: usize },
    #[error("Node #{index} ('{name}', {protocol}) is missing required field 'server'")]
    MissingServer {
        index: usize,
        name: String,
        protocol: String,
    },
    #[error("Node #{index} ('{name}', {protocol}) has an unsafe server '{server}': {reason}")]
    UnsafeServer {
        index: usize,
        name: String,
        protocol: String,
        server: String,
        reason: String,
    },
    #[error("Node #{index} ({protocol}) requires {fields}")]
    MissingProtocolFields {
        index: usize,
        protocol: String,
        fields: String,
    },
    #[error("Node #{index} name '{name}' conflicts with a built-in group / reserved policy name")]
    ReservedNameConflict { index: usize, name: String },
    #[error("Duplicate node name '{name}' (nodes #{first} and #{second})")]
    DuplicateName {
        name: String,
        first: usize,
        second: usize,
    },
    #[error("Node #{index} ('{name}', {protocol}) 'name' must be a string")]
    NameMustBeString {
        index: usize,
        name: String,
        protocol: String,
    },
}

/// 订阅资源限制（与 Windows shell、Android 保持一致）。
pub const MAX_YAML_CONTENT_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_NODE_NAME_LENGTH: usize = 100;
pub const MAX_FIELD_VALUE_LENGTH: usize = 5000;
pub const MAX_YAML_NESTING_DEPTH: usize = 32;
pub const MAX_YAML_ANCHORS: usize = 32;
pub const MAX_YAML_ALIAS_REFERENCES: usize = 32;

/// 校验 YAML 复杂度（锚点/别名/嵌套深度），防止 YAML bomb / 别名炸弹。
pub fn validate_yaml_complexity(text: &str) -> Result<(), ValidationError> {
    let mut anchors = 0usize;
    let mut aliases = 0usize;
    let mut flow_depth = 0usize;
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut escaped = false;
    let mut in_comment = false;
    let mut token_boundary = true;
    let mut previous_char = None::<char>;

    for ch in text.chars() {
        let previous = previous_char;
        previous_char = Some(ch);
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                token_boundary = true;
            }
            continue;
        }
        if in_single_quote {
            if ch == '\'' {
                in_single_quote = false;
            }
            token_boundary = false;
            continue;
        }
        if in_double_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double_quote = false;
            }
            token_boundary = false;
            continue;
        }
        match ch {
            '\'' => {
                in_single_quote = true;
                token_boundary = false;
            }
            '"' => {
                in_double_quote = true;
                token_boundary = false;
            }
            '#' if token_boundary && previous.is_none_or(char::is_whitespace) => in_comment = true,
            '[' | '{' => {
                flow_depth += 1;
                if flow_depth > MAX_YAML_NESTING_DEPTH {
                    return Err(ValidationError::NestingDepth);
                }
                token_boundary = true;
            }
            ']' | '}' => {
                flow_depth = flow_depth.saturating_sub(1);
                token_boundary = true;
            }
            '&' if token_boundary => {
                anchors += 1;
                if anchors > MAX_YAML_ANCHORS {
                    return Err(ValidationError::AnchorCount);
                }
                token_boundary = false;
            }
            '*' if token_boundary => {
                aliases += 1;
                if aliases > MAX_YAML_ALIAS_REFERENCES {
                    return Err(ValidationError::AliasCount);
                }
                token_boundary = false;
            }
            _ => {
                token_boundary =
                    ch.is_whitespace() || matches!(ch, ':' | ',' | '[' | '{' | ']' | '}' | '-');
            }
        }
    }

    let mut indents = Vec::new();
    for line in text.lines() {
        let content = line.trim_start();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let indent = line.len() - content.len();
        while indents.last().is_some_and(|current| *current >= indent) {
            indents.pop();
        }
        indents.push(indent);
        if indents.len().saturating_add(flow_depth) > MAX_YAML_NESTING_DEPTH {
            return Err(ValidationError::NestingDepth);
        }
    }
    Ok(())
}

/// 校验订阅内容是否符合资源限制（不含严格名字约束）。
/// 在写入磁盘前调用，防止恶意超大/超长订阅导致资源耗尽或 UI 异常。
pub fn validate_subscription_content(text: &str) -> Result<(), ValidationError> {
    if text.len() > MAX_YAML_CONTENT_BYTES as usize {
        return Err(ValidationError::ContentTooLarge {
            limit: MAX_YAML_CONTENT_BYTES,
        });
    }
    validate_yaml_complexity(text)?;

    let is_uri_list = crate::uri_list::looks_like_uri_list(text);
    let value: Value = match serde_norway::from_str(text) {
        Ok(v) => v,
        Err(_e) => {
            if is_uri_list {
                return Ok(());
            }
            return Err(ValidationError::ContentTooLarge {
                limit: MAX_YAML_CONTENT_BYTES,
            }); // 复用错误类型避免过度细分
        }
    };

    if let Some(proxies) = value.get("proxies").and_then(|v| v.as_sequence()) {
        if proxies.len() > MAX_NODE_COUNT {
            return Err(ValidationError::TooManyNodes {
                actual: proxies.len(),
                limit: MAX_NODE_COUNT,
            });
        }
        for (i, node) in proxies.iter().enumerate() {
            if let Some(name) = node.get("name").and_then(|n| n.as_str()) {
                if name.len() > MAX_NODE_NAME_LENGTH {
                    return Err(ValidationError::NodeNameTooLong {
                        index: i + 1,
                        actual: name.len(),
                        limit: MAX_NODE_NAME_LENGTH,
                    });
                }
            }
            validate_node_protocol(node, i + 1)?;
            if let Some(map) = node.as_mapping() {
                for (_, v) in map {
                    if let Some(s) = v.as_str() {
                        if s.len() > MAX_FIELD_VALUE_LENGTH {
                            return Err(ValidationError::FieldValueTooLong {
                                index: i + 1,
                                limit: MAX_FIELD_VALUE_LENGTH,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// 严格校验（用于手动创建 / 编辑 profile，以及归一化后的最终文本）：
/// 在 `validate_subscription_content` 之上增加节点名约束——
/// 必须是字符串、不得重复、不得与内置分组 / mihomo 保留策略重名。
/// 这些冲突若放行，会在 mihomo 启动时才以晦涩错误暴露并触发回滚。
/// 此外必须包含非空 `proxies` 序列；纯 URI-list / 无 proxies 的 YAML 直接拒绝。
pub fn validate_profile_strict(text: &str) -> Result<(), ValidationError> {
    validate_subscription_content(text)?;
    validate_yaml_complexity(text)?;
    let value =
        serde_norway::from_str::<Value>(text).map_err(|_| ValidationError::ContentTooLarge {
            limit: MAX_YAML_CONTENT_BYTES,
        })?;
    let proxies = value
        .get("proxies")
        .and_then(|v| v.as_sequence())
        .ok_or(ValidationError::EmptyProxies)?;
    if proxies.is_empty() {
        return Err(ValidationError::EmptyProxies);
    }
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, node) in proxies.iter().enumerate() {
        let Some(name) = node.get("name").and_then(|n| n.as_str()) else {
            continue;
        };
        if is_reserved_node_name(name, RESERVED_NODE_NAMES) {
            return Err(ValidationError::ReservedNameConflict {
                index: i + 1,
                name: name.to_string(),
            });
        }
        if let Some(first) = seen.insert(name.to_string(), i + 1) {
            return Err(ValidationError::DuplicateName {
                name: name.to_string(),
                first,
                second: i + 1,
            });
        }
    }
    Ok(())
}

/// 内置分组 / mihomo 保留策略名（与 product.json 组名同源，见 build.rs）。
pub const RESERVED_NODE_NAMES: &[&str] = &[
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "PASS",
    "COMPATIBLE",
    "GLOBAL",
    "扶梯出行",
    "人工智能",
    "影音视听",
    "人工优选",
    "自动优选",
    "美国优选",
];

/// 按协议校验代理节点必要字段。
/// 每种协议有各自的必需字段，统一校验可防止字段缺失导致 mihomo 启动失败。
/// 不使用统一的极小字段白名单——保证 VLESS/Reality/Trojan/Hysteria2/TUIC
/// 等现有协议能力不被破坏。
pub fn validate_node_protocol(node: &Value, index: usize) -> Result<(), ValidationError> {
    let Some(map) = node.as_mapping() else {
        return Err(ValidationError::MissingProtocolFields {
            index,
            protocol: "unknown".to_string(),
            fields: "node must be a mapping".to_string(),
        });
    };
    let get_str = |key: &str| {
        map.get(Value::String(key.to_string()))
            .and_then(|v| v.as_str())
    };
    let has = |key: &str| map.contains_key(Value::String(key.to_string()));
    let protocol = get_str("type").unwrap_or("unknown");
    let name_raw = get_str("name").unwrap_or("");

    // 通用字段：所有节点都必须有非空的 name / type / server。
    if has("name") && get_str("name").is_none() {
        return Err(ValidationError::NameMustBeString {
            index,
            name: name_raw.to_string(),
            protocol: protocol.to_string(),
        });
    }
    if !has("name") || name_raw.trim().is_empty() {
        return Err(ValidationError::MissingName {
            index,
            protocol: protocol.to_string(),
        });
    }
    if !has("type") || protocol.trim().is_empty() {
        return Err(ValidationError::MissingType { index });
    }
    if !has("server") || get_str("server").unwrap_or("").trim().is_empty() {
        return Err(ValidationError::MissingServer {
            index,
            name: name_raw.to_string(),
            protocol: protocol.to_string(),
        });
    }
    let server = get_str("server").unwrap_or_default().trim();
    validate_node_server(server)?;

    // 按协议校验
    match protocol {
        "ss" | "shadowsocks" => {
            if !has("port") || !has("cipher") || !has("password") {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, cipher, password".to_string(),
                });
            }
        }
        "ssr" => {
            if !has("port")
                || !has("cipher")
                || !has("password")
                || !has("protocol")
                || !has("obfs")
            {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, cipher, password, protocol, obfs".to_string(),
                });
            }
        }
        "vmess" => {
            if !has("port") || !has("uuid") || !has("cipher") {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, uuid, cipher (alterId optional)".to_string(),
                });
            }
        }
        "trojan" => {
            if !has("port") || !has("password") {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, password".to_string(),
                });
            }
        }
        "vless" => {
            if !has("port") || !has("uuid") {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, uuid".to_string(),
                });
            }
        }
        "hysteria2" | "hy2" => {
            if !has("port") || !has("password") {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, password".to_string(),
                });
            }
        }
        "hysteria" => {
            if !has("port") || !(has("auth_str") || has("auth-str") || has("auth")) {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port, auth_str".to_string(),
                });
            }
        }
        "tuic" => {
            let v5 = has("uuid") && has("password");
            if !has("port") || !(v5 || has("token")) {
                return Err(ValidationError::MissingProtocolFields {
                    index,
                    protocol: protocol.to_string(),
                    fields: "port and (uuid + password) or token".to_string(),
                });
            }
        }
        "http" | "https" | "socks5" if !has("port") => {
            return Err(ValidationError::MissingProtocolFields {
                index,
                protocol: protocol.to_string(),
                fields: "port".to_string(),
            });
        }
        _ => {
            // 未知协议：仅要求 name 和 server（已校验），不阻断导入
            // 以便支持未来 mihomo 新增协议
        }
    }
    Ok(())
}

/// 校验节点 server 是否允许：禁止 localhost / private / CGNAT / multicast 等
/// 非全球可路由地址（防 SSRF / DNS rebinding）。
pub fn validate_node_server(server: &str) -> Result<(), ValidationError> {
    let host = server.trim();
    if host.is_empty() {
        return Err(ValidationError::UnsafeServer {
            index: 0,
            name: "".to_string(),
            protocol: "".to_string(),
            server: server.to_string(),
            reason: "Node server host cannot be empty".to_string(),
        });
    }
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    if normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized.ends_with(".local")
    {
        return Err(ValidationError::UnsafeServer {
            index: 0,
            name: "".to_string(),
            protocol: "".to_string(),
            server: server.to_string(),
            reason: format!("Node server host '{}' is not allowed", host),
        });
    }
    if let Some(ip) = parse_host_ip(&normalized) {
        if !is_globally_routable(ip) {
            return Err(ValidationError::UnsafeServer {
                index: 0,
                name: "".to_string(),
                protocol: "".to_string(),
                server: server.to_string(),
                reason: format!(
                    "Node server host '{}' is not a globally routable public address",
                    ip
                ),
            });
        }
    }
    Ok(())
}

/// 从主机名字面量解析 IP（仅 IPv4/IPv6 字面量）。
/// `Url::host_str()` 对 IPv6 字面量保留方括号（`[::1]`），先剥离再解析；
/// 这条规则由所有平台共用，避免某个 shell 因漏剥括号而绕过 SSRF 判定。
pub fn parse_host_ip(host: &str) -> Option<IpAddr> {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
        .parse()
        .ok()
}

/// 全球可路由公网地址白名单：只有"全球可路由公网地址"才允许。
///
/// 这是全平台唯一的 SSRF 地址判定实现（Windows shell、Android FFI 共用）。
/// 语义与 IANA IPv4/IPv6 Special-Purpose Address Registry 中
/// "Globally Reachable = False" 的段一致，并按 std `is_global` 同款逻辑
/// 手写实现——stable 工具链上 `is_global()` 仍属 nightly-only 的 `ip` feature。
///
/// 关键点：IPv4-mapped（::ffff:a.b.c.d）必须解包按内嵌 V4 判定，否则可用
/// `http://[::ffff:127.0.0.1]:9090/` 绕过。
pub fn is_globally_routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_globally_routable_v4(v4),
        IpAddr::V6(v6) => is_globally_routable_v6(v6),
    }
}

/// IPv4 白名单判定（含 192.0.0.0/24 的 std 同款例外）。
fn is_globally_routable_v4(v4: Ipv4Addr) -> bool {
    let [o0, o1, o2, o3] = v4.octets();
    if o0 == 192 && o1 == 0 && o2 == 0 {
        // 192.0.0.9（PCP）/ 192.0.0.10（NAT64 well-known）全球可达。
        return o3 == 9 || o3 == 10;
    }
    o0 != 0
        && !v4.is_private()
        && !v4.is_loopback()
        && !v4.is_link_local()
        && !v4.is_broadcast()
        && !v4.is_documentation()
        && !(o0 == 100 && (o1 & 0b1100_0000) == 0b0100_0000) // CGNAT 100.64.0.0/10
        && !(o0 == 192 && o1 == 88 && o2 == 99) // 已弃用 6to4 中继任播
        && !(o0 == 198 && (o1 & 0b1111_1110) == 18) // 198.18.0.0/15 基准测试
        && !((o0 & 0b1111_0000) == 0b1110_0000) // 224.0.0.0/4 多播
        && !((o0 & 0b1111_0000) == 0b1111_0000) // 240.0.0.0/4 保留段
}

/// IPv6 白名单判定：拒绝 ::/96（含 IPv4-compatible 形式）、解包 IPv4-mapped、
/// 拒绝 ULA / 链路本地 / 多播 / NAT64 / discard / 文档段 / Teredo / 6to4。
fn is_globally_routable_v6(v6: Ipv6Addr) -> bool {
    let seg = v6.segments();
    // ::/96：前 6 组为 0（含 :: 与 ::1，以及 ::a.b.c.d）；
    // IPv4-mapped 的第 6 组是 0xffff，不受影响。
    if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0 {
        return false;
    }
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_globally_routable_v4(v4);
    }
    !v6.is_multicast()
        && !v6.is_loopback()
        && !v6.is_unspecified()
        && !v6.is_unique_local()
        && !v6.is_unicast_link_local()
        && !(seg[0] == 0x0064 && seg[1] == 0xff9b) // 64:ff9b::/96 NAT64
        && seg[0] != 0x0100 // 100::/64 discard-only
        && !(seg[0] == 0x2001 && seg[1] == 0x0db8) // 2001:db8::/32 文档
        && !(seg[0] == 0x2001 && seg[1] == 0x0000) // 2001::/32 Teredo
        && seg[0] != 0x2002 // 2002::/16 6to4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_requires_non_empty_name_type_server() {
        let no_name: Value = serde_norway::from_str(
            "type: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_name, 1).is_err(),
            "missing name rejected"
        );

        let no_type: Value = serde_norway::from_str(
            "name: n\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_type, 2).is_err(),
            "missing type rejected"
        );

        let no_server: Value = serde_norway::from_str(
            "name: n\ntype: ss\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_server, 3).is_err(),
            "missing server rejected"
        );

        let ok: Value = serde_norway::from_str(
            "name: n\ntype: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&ok, 4).is_ok(),
            "valid node accepted"
        );
    }

    #[test]
    fn validate_node_protocol_rejects_internal_servers() {
        for server in ["127.0.0.1", "169.254.169.254", "localhost", "node.local"] {
            let node: Value = serde_norway::from_str(&format!(
                "name: n\ntype: ss\nserver: {server}\nport: 8388\ncipher: aes-128-gcm\npassword: x\n"
            ))
            .unwrap();
            assert!(
                validate_node_protocol(&node, 1).is_err(),
                "internal server must be rejected: {server}"
            );
        }
    }

    #[test]
    fn yaml_complexity_limits_reject_alias_and_depth_bombs() {
        let aliases = (0..=MAX_YAML_ALIAS_REFERENCES)
            .map(|index| format!("node{index}: *anchor"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(validate_yaml_complexity(&aliases).is_err());

        let mut nested = String::new();
        let mut indent = String::new();
        for _ in 0..=MAX_YAML_NESTING_DEPTH {
            indent.push_str("  ");
            nested.push_str(&indent);
            nested.push_str("value:\n");
        }
        assert!(validate_yaml_complexity(&nested).is_err());
    }

    #[test]
    fn tuic_v5_nodes_are_accepted() {
        let v5: Value = serde_norway::from_str(
            "name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\nuuid: u\npassword: p\ncongestion-controller: bbr\n",
        )
        .unwrap();
        assert!(validate_node_protocol(&v5, 1).is_ok());
        let v4: Value =
            serde_norway::from_str("name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\ntoken: x\n")
                .unwrap();
        assert!(validate_node_protocol(&v4, 1).is_ok());
        let bad: Value =
            serde_norway::from_str("name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\n").unwrap();
        assert!(validate_node_protocol(&bad, 1).is_err());
    }

    #[test]
    fn strict_rejects_duplicates_reserved_and_numeric_names() {
        let node = |n: &str| {
            format!(
                "  - name: \"{}\"\n    type: ss\n    server: 1.1.1.1\n    port: 1\n    cipher: a\n    password: p\n",
                n
            )
        };
        let dup = format!("proxies:\n{}{}", node("a"), node("a"));
        assert!(validate_profile_strict(&dup).is_err());
        let reserved = format!("proxies:\n{}", node("DIRECT"));
        assert!(validate_profile_strict(&reserved).is_err());
        let group = format!("proxies:\n{}", node("人工优选"));
        assert!(validate_profile_strict(&group).is_err());
        let ok = format!("proxies:\n{}{}", node("a"), node("b"));
        assert!(validate_profile_strict(&ok).is_ok());
        let numeric = "proxies:\n  - name: 123\n    type: ss\n    server: 1.1.1.1\n    port: 1\n    cipher: a\n    password: p\n";
        let err = validate_profile_strict(numeric).unwrap_err().to_string();
        assert!(err.contains("string"), "{}", err);
    }

    #[test]
    fn share_link_lists_pass_raw_validation() {
        assert!(
            validate_subscription_content("trojan://p@a.example:443#a: b\nss://x@h:1#c\n").is_ok()
        );
    }

    #[test]
    fn subscription_fixture_valid_top_level_proxies() {
        let content = r#"
proxies:
  - name: S1
    type: ss
    server: 1.1.1.1
    port: 8388
    cipher: aes-128-gcm
    password: a
  - name: S2
    type: vless
    server: 2.2.2.2
    port: 443
    uuid: xxx
"#;
        assert!(validate_subscription_content(content).is_ok());
    }

    #[test]
    fn subscription_fixture_bad_yaml_rejected() {
        assert!(validate_subscription_content(
            "proxies:\n  - name: x\n    type: ss\n   server: [unclosed"
        )
        .is_err());
    }

    #[test]
    fn subscription_fixture_too_many_nodes_rejected() {
        let mut s = String::from("proxies:\n");
        for i in 0..=MAX_NODE_COUNT {
            s.push_str(&format!(
                "  - name: N{}\n    type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: x\n",
                i
            ));
        }
        assert!(
            validate_subscription_content(&s).is_err(),
            "node count above limit rejected"
        );
    }

    #[test]
    fn subscription_fixture_empty_proxies_ok_but_nonempty_provider_shaped() {
        assert!(validate_subscription_content("proxies: []\n").is_ok());
        assert!(
            validate_subscription_content(
                "proxies:\n  - type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: x\n"
            )
            .is_err(),
            "node missing name rejected"
        );
    }

    #[test]
    fn validate_node_server_rejects_localhost_and_private() {
        assert!(validate_node_server("127.0.0.1").is_err());
        assert!(validate_node_server("192.168.1.1").is_err());
        assert!(validate_node_server("10.0.0.1").is_err());
        assert!(validate_node_server("172.16.0.1").is_err());
        assert!(validate_node_server("169.254.169.254").is_err());
        assert!(validate_node_server("localhost").is_err());
        assert!(validate_node_server("node.local").is_err());
        assert!(validate_node_server("1.1.1.1").is_ok());
        assert!(validate_node_server("example.com").is_ok()); // 非字面 IP，放行（DNS 由异步守卫判定）
    }

    /// 统一后的 SSRF 白名单必须覆盖旧 shell 实现能拒绝、而旧 core 实现漏掉的地址。
    #[test]
    fn routability_rejects_non_global_ranges_and_mapped_bypass() {
        for ip in [
            "0.1.2.3",    // 0.0.0.0/8
            "198.18.0.1", // 198.18.0.0/15 benchmark
            "198.19.255.255",
            "240.0.0.1", // 240.0.0.0/4 reserved
            "255.255.255.255",
            "192.0.2.1",        // RFC 5737 documentation
            "192.0.0.1",        // 192.0.0.0/24 except .9/.10
            "::10.0.0.5",       // IPv4-compatible bypass
            "::ffff:127.0.0.1", // IPv4-mapped loopback bypass
            "::ffff:198.18.0.1",
            "64:ff9b::1",  // NAT64
            "2001:db8::1", // documentation
            "2002::1",     // 6to4
        ] {
            assert!(
                !is_globally_routable(ip.parse().unwrap()),
                "must reject non-globally-routable address: {ip}"
            );
        }
        for ip in ["1.1.1.1", "8.8.8.8", "192.0.0.9", "2606:4700:4700::1111"] {
            assert!(
                is_globally_routable(ip.parse().unwrap()),
                "must allow: {ip}"
            );
        }
    }

    #[test]
    fn host_ip_parser_strips_ipv6_brackets() {
        assert_eq!(parse_host_ip("[::1]"), Some("::1".parse().unwrap()));
        assert_eq!(parse_host_ip("1.1.1.1"), Some("1.1.1.1".parse().unwrap()));
        assert_eq!(parse_host_ip("example.com"), None);
    }
}
