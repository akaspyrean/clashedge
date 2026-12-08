// src-tauri/src/commands/profiles/validate.rs
//! 订阅内容校验：资源限制（大小/节点数/名称长度/字段长度）与
//! 按协议的必要字段校验（防止字段缺失导致 mihomo 启动失败）。
//
//! T08：纯校验逻辑已下沉至 `clashedge-core::validate`（平台无关、跨端字节兼容），
//! 此文件仅做错误类型映射：ValidationError → crate::util::error::Error。

use crate::util::error::{Error, Result};
#[cfg(test)]
use clashedge_core::validate::validate_node_protocol as core_node_protocol;
use clashedge_core::validate::{
    validate_profile_strict as core_strict, validate_subscription_content as core_content,
    ValidationError,
};

/// 校验订阅内容是否符合资源限制。
/// 在写入磁盘前调用，防止恶意超大/超长订阅导致资源耗尽或 UI 异常。
pub(super) fn validate_subscription_content(text: &str) -> Result<()> {
    core_content(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}

/// 严格校验（用于手动创建 / 编辑 profile，以及归一化后的最终文本）：
/// 在 `validate_subscription_content` 之上增加节点名约束——
/// 必须是字符串、不得重复、不得与内置分组 / mihomo 保留策略重名。
/// 这些冲突若放行，会在 mihomo 启动时才以晦涩错误暴露并触发回滚。
/// 此外必须包含非空 `proxies` 序列；纯 URI-list / 无 proxies 的 YAML 直接拒绝。
pub(super) fn validate_profile_strict(text: &str) -> Result<()> {
    core_strict(text).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}

/// 单节点协议字段校验（供旧测试复用，逻辑完全等价于核心实现）。
#[cfg(test)]
pub(super) fn validate_node_protocol(node: &serde_norway::Value, index: usize) -> Result<()> {
    core_node_protocol(node, index).map_err(|e: ValidationError| Error::Subscription(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_requires_non_empty_name_type_server() {
        let no_name: serde_norway::Value = serde_norway::from_str(
            "type: ss\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_name, 1).is_err(),
            "missing name rejected"
        );

        let no_type: serde_norway::Value = serde_norway::from_str(
            "name: n\nserver: 1.1.1.1\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_type, 2).is_err(),
            "missing type rejected"
        );

        let no_server: serde_norway::Value = serde_norway::from_str(
            "name: n\ntype: ss\nport: 8388\ncipher: aes-128-gcm\npassword: x\n",
        )
        .unwrap();
        assert!(
            validate_node_protocol(&no_server, 3).is_err(),
            "missing server rejected"
        );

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
                "internal server rejected: {server}"
            );
        }
    }

    #[test]
    fn tuic_v5_nodes_are_accepted() {
        let v5: serde_norway::Value = serde_norway::from_str(
            "name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\nuuid: u\npassword: p\ncongestion-controller: bbr\n",
        )
        .unwrap();
        assert!(core_node_protocol(&v5, 1).is_ok());
        let v4: serde_norway::Value =
            serde_norway::from_str("name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\ntoken: x\n")
                .unwrap();
        assert!(core_node_protocol(&v4, 1).is_ok());
        let bad: serde_norway::Value =
            serde_norway::from_str("name: t\ntype: tuic\nserver: 1.1.1.1\nport: 443\n").unwrap();
        assert!(core_node_protocol(&bad, 1).is_err());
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
        assert!(core_content("trojan://p@a.example:443#a: b\nss://x@h:1#c\n").is_ok());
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
        assert!(core_content(content).is_ok());
    }

    #[test]
    fn subscription_fixture_bad_yaml_rejected() {
        assert!(core_content("proxies:\n  - name: x\n    type: ss\n   server: [unclosed").is_err());
    }

    #[test]
    fn subscription_fixture_empty_proxies_ok_but_nonempty_provider_shaped() {
        assert!(core_content("proxies: []\n").is_ok());
        assert!(
            core_content(
                "proxies:\n  - type: ss\n    server: 1.1.1.1\n    port: 8388\n    cipher: aes-128-gcm\n    password: x\n"
            )
            .is_err(),
            "node missing name rejected"
        );
    }
}
