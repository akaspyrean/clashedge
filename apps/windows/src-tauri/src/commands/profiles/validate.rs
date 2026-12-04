// src-tauri/src/commands/profiles/validate.rs
//! 订阅内容校验：资源限制（大小/节点数/名称长度/字段长度）与
//! 按协议的必要字段校验（防止字段缺失导致 mihomo 启动失败）。

use crate::util::error::{Error, Result};
// 节点上限由共享业务核定义：校验与归一化必须使用同一个数字，避免两处漂移。
use clashedge_core::normalize::MAX_NODE_COUNT;

// 订阅资源限制
/// 最大 YAML 内容大小（10 MB 文本）
const MAX_YAML_CONTENT_BYTES: u64 = 10 * 1024 * 1024;
/// 最大节点名称长度
const MAX_NODE_NAME_LENGTH: usize = 100;
/// 任意字段值的最大长度（防止异常超长字段）
const MAX_FIELD_VALUE_LENGTH: usize = 5000;
const MAX_YAML_NESTING_DEPTH: usize = 32;
const MAX_YAML_ANCHORS: usize = 32;
const MAX_YAML_ALIAS_REFERENCES: usize = 32;

fn validate_yaml_complexity(text: &str) -> Result<()> {
    let mut anchors = 0usize;
    let mut aliases = 0usize;
    let mut flow_depth = 0usize;
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut escaped = false;
    let mut in_comment = false;
    let mut token_boundary = true;
    let mut previous_char = None;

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
                    return Err(Error::Subscription(
                        "YAML nesting depth exceeds limit".to_string(),
                    ));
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
                    return Err(Error::Subscription(
                        "YAML anchor count exceeds limit".to_string(),
                    ));
                }
                token_boundary = false;
            }
            '*' if token_boundary => {
                aliases += 1;
                if aliases > MAX_YAML_ALIAS_REFERENCES {
                    return Err(Error::Subscription(
                        "YAML alias count exceeds limit".to_string(),
                    ));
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
            return Err(Error::Subscription(
                "YAML nesting depth exceeds limit".to_string(),
            ));
        }
    }
    Ok(())
}

/// 校验订阅内容是否符合资源限制。
/// 在写入磁盘前调用，防止恶意超大/超长订阅导致资源耗尽或 UI 异常。
pub(super) fn validate_subscription_content(text: &str) -> Result<()> {
    if text.len() > MAX_YAML_CONTENT_BYTES as usize {
        return Err(Error::Subscription(format!(
            "Subscription content exceeds {} bytes limit",
            MAX_YAML_CONTENT_BYTES
        )));
    }
    validate_yaml_complexity(text)?;
    let is_uri_list = crate::util::uri_list::looks_like_uri_list(text);
    let value: serde_norway::Value = match serde_norway::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            if is_uri_list {
                return Ok(());
            }
            return Err(Error::Subscription(format!("Invalid YAML: {}", e)));
        }
    };
    // 校验节点
    if let Some(proxies) = value.get("proxies").and_then(|v| v.as_sequence()) {
        if proxies.len() > MAX_NODE_COUNT {
            return Err(Error::Subscription(format!(
                "Node count {} exceeds limit of {}",
                proxies.len(),
                MAX_NODE_COUNT
            )));
        }
        for (i, node) in proxies.iter().enumerate() {
            if let Some(name) = node.get("name").and_then(|n| n.as_str()) {
                if name.len() > MAX_NODE_NAME_LENGTH {
                    return Err(Error::Subscription(format!(
                        "Node #{} name length {} exceeds limit of {}",
                        i + 1,
                        name.len(),
                        MAX_NODE_NAME_LENGTH
                    )));
                }
            }
            // 按协议校验必要字段，不使用统一极小字段白名单。
            // 保证 VLESS/Reality/Trojan/Hysteria2/TUIC 等协议不被破坏。
            validate_node_protocol(node, i + 1)?;
            // 校验所有字段值长度
            if let Some(map) = node.as_mapping() {
                for (_, v) in map {
                    if let Some(s) = v.as_str() {
                        if s.len() > MAX_FIELD_VALUE_LENGTH {
                            return Err(Error::Subscription(format!(
                                "Node #{} contains a field value exceeding {} bytes",
                                i + 1,
                                MAX_FIELD_VALUE_LENGTH
                            )));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// 严格校验（用于手动创建 / 编辑 profile，以及归一化后的最终文本）：
/// 在 [`validate_subscription_content`] 之上增加节点名约束——
/// 必须是字符串、不得重复、不得与内置分组 / mihomo 保留策略重名。
/// 这些冲突若放行，会在 mihomo 启动时才以晦涩错误暴露并触发回滚。
/// 此外必须包含非空 `proxies` 序列；纯 URI-list / 无 proxies 的 YAML 直接拒绝，
/// 防止写入后运行时启动失败。
pub(super) fn validate_profile_strict(text: &str) -> Result<()> {
    validate_subscription_content(text)?;
    validate_yaml_complexity(text)?;
    let value = serde_norway::from_str::<serde_norway::Value>(text)
        .map_err(|e| Error::Subscription(format!("Invalid YAML: {}", e)))?;
    let proxies = value
        .get("proxies")
        .and_then(|v| v.as_sequence())
        .ok_or_else(|| {
            Error::Subscription("Profile must contain a non-empty 'proxies' list".to_string())
        })?;
    if proxies.is_empty() {
        return Err(Error::Subscription(
            "Profile 'proxies' list must not be empty".to_string(),
        ));
    }
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, node) in proxies.iter().enumerate() {
        let Some(name) = node.get("name").and_then(|n| n.as_str()) else {
            continue; // 缺失 / 非字符串 name 已由 validate_node_protocol 报错
        };
        if crate::util::normalizer::is_reserved_node_name(name) {
            return Err(Error::Subscription(format!(
                "Node #{} name '{}' conflicts with a built-in group / reserved policy name",
                i + 1,
                name
            )));
        }
        if let Some(first) = seen.insert(name.to_string(), i + 1) {
            return Err(Error::Subscription(format!(
                "Duplicate node name '{}' (nodes #{} and #{})",
                name,
                first,
                i + 1
            )));
        }
    }
    Ok(())
}

/// 按协议校验代理节点必要字段。
/// 每种协议有各自的必需字段，统一校验可防止字段缺失导致 mihomo 启动失败。
/// 不使用统一的极小字段白名单——保证 VLESS/Reality/Trojan/Hysteria2/TUIC
/// 等现有协议能力不被破坏。
fn validate_node_protocol(node: &serde_norway::Value, index: usize) -> Result<()> {
    let Some(map) = node.as_mapping() else {
        return Err(Error::Subscription(format!(
            "Node #{} is not a mapping",
            index
        )));
    };
    let get_str = |key: &str| {
        map.get(serde_norway::Value::String(key.to_string()))
            .and_then(|v| v.as_str())
    };
    let has = |key: &str| map.contains_key(serde_norway::Value::String(key.to_string()));
    let protocol = get_str("type").unwrap_or("unknown");
    let name_raw = get_str("name").unwrap_or("");
    // 通用字段：所有节点都必须有非空的 name / type / server。
    // 缺失 name 会让 Normalizer 的 dedupe_by_name 把多个无名单节点折叠成一个
    // （name="" 全部去重只剩一个），且运行时靠 name 注入内置叶子组——必须显式
    // 拒绝，不做静默修复。
    if has("name") && get_str("name").is_none() {
        return Err(Error::Subscription(format!(
            "Node #{} ({}) 'name' must be a string (quote numeric names, e.g. name: \"123\")",
            index, protocol
        )));
    }
    if !has("name") || name_raw.trim().is_empty() {
        return Err(Error::Subscription(format!(
            "Node #{} ({}) is missing required non-empty field 'name'",
            index, protocol
        )));
    }
    let name = name_raw;
    if !has("type") || protocol.trim().is_empty() {
        return Err(Error::Subscription(format!(
            "Node #{} is missing required field 'type'",
            index
        )));
    }
    if !has("server") || get_str("server").unwrap_or("").trim().is_empty() {
        return Err(Error::Subscription(format!(
            "Node #{} ('{}', {}) is missing required field 'server'",
            index, name, protocol
        )));
    }
    let server = get_str("server").unwrap_or_default().trim();
    crate::util::fetch::guards::validate_node_server(server).map_err(|e| {
        Error::Subscription(format!(
            "Node #{} ('{}', {}) has an unsafe server '{}': {}",
            index, name, protocol, server, e
        ))
    })?;
    // 按协议校验
    match protocol {
        "ss" | "shadowsocks" => {
            if !has("port") || !has("cipher") || !has("password") {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, cipher, password",
                    index, name, protocol
                )));
            }
        }
        "ssr" => {
            if !has("port")
                || !has("cipher")
                || !has("password")
                || !has("protocol")
                || !has("obfs")
            {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, cipher, password, protocol, obfs",
                    index, name, protocol
                )));
            }
        }
        "vmess" => {
            if !has("port") || !has("uuid") || !has("cipher") {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, uuid, cipher (alterId optional)",
                    index, name, protocol
                )));
            }
        }
        "trojan" => {
            if !has("port") || !has("password") {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, password",
                    index, name, protocol
                )));
            }
        }
        "vless" => {
            // VLESS 需要 port、uuid；flow、reality-opts 等为可选（Reality 场景）
            if !has("port") || !has("uuid") {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, uuid",
                    index, name, protocol
                )));
            }
        }
        "hysteria2" | "hy2" => {
            if !has("port") || !has("password") {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, password",
                    index, name, protocol
                )));
            }
        }
        "hysteria" => {
            if !has("port") || !(has("auth_str") || has("auth-str") || has("auth")) {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port, auth_str",
                    index, name, protocol
                )));
            }
        }
        "tuic" => {
            // TUIC v5：uuid + password；TUIC v4：token。congestion-controller 可选。
            let v5 = has("uuid") && has("password");
            if !has("port") || !(v5 || has("token")) {
                return Err(Error::Subscription(format!(
                    "Node #{} ('{}', {}) requires port and (uuid + password) or token",
                    index, name, protocol
                )));
            }
        }
        "http" | "https" | "socks5" if !has("port") => {
            return Err(Error::Subscription(format!(
                "Node #{} ('{}', {}) requires port",
                index, name, protocol
            )));
        }
        _ => {
            // 未知协议：仅要求 name 和 server（已校验），不阻断导入
            // 以便支持未来 mihomo 新增协议
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_requires_non_empty_name_type_server() {
        // 缺失 name：运行时靠 name 注入内置叶子组，且 Normalizer 的 dedupe_by_name
        // 会把多个无名单节点折叠成一个——必须显式拒绝，不做静默修复。
        let no_name: serde_norway::Value = serde_norway::from_str(
            "type: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_name, 1).is_err(),
            "missing name rejected"
        );

        // 缺失 type
        let no_type: serde_norway::Value = serde_norway::from_str(
            "name: n\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_type, 2).is_err(),
            "missing type rejected"
        );

        // 缺失 server
        let no_server: serde_norway::Value = serde_norway::from_str(
            "name: n\ntype: ss\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_server, 3).is_err(),
            "missing server rejected"
        );

        // 合法节点通过
        let ok: serde_norway::Value = serde_norway::from_str(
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
            let node: serde_norway::Value = serde_norway::from_str(&format!(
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
        let v5: serde_norway::Value = serde_norway::from_str(
            "name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\nuuid: u\npassword: p\ncongestion-controller: bbr\n",
        )
        .unwrap();
        assert!(validate_node_protocol(&v5, 1).is_ok());
        let v4: serde_norway::Value =
            serde_norway::from_str("name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\ntoken: x\n")
                .unwrap();
        assert!(validate_node_protocol(&v4, 1).is_ok());
        let bad: serde_norway::Value =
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
        // 宽松校验（导入前的原始文本）不拒绝重名——归一化会去重
        assert!(validate_subscription_content(&dup).is_ok());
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

    /// 订阅兼容性 fixtures：合法 top-level proxies 通过。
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

    /// 订阅兼容性 fixtures：非法 YAML 被拒绝。
    #[test]
    fn subscription_fixture_bad_yaml_rejected() {
        assert!(validate_subscription_content(
            "proxies:\n  - name: x\n    type: ss\n   server: [unclosed"
        )
        .is_err());
    }

    /// 订阅兼容性 fixtures：节点数超限被拒绝（资源预算防滥用）。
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

    /// 订阅兼容性 fixtures：空 proxies 允许（应用零节点兜底 DIRECT），非空注入验证。
    #[test]
    fn subscription_fixture_empty_proxies_ok_but_nonempty_provider_shaped() {
        // 空 proxies 是合法输入（应用兜底 DIRECT），不应被拒绝
        assert!(validate_subscription_content("proxies: []\n").is_ok());
        // 缺失字段的节点即使带 proxies 也被拒
        assert!(
            validate_subscription_content(
                "proxies:\n  - type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: x\n"
            )
            .is_err(),
            "node missing name rejected"
        );
    }
}
