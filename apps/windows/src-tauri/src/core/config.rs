// src-tauri/src/core/config.rs
//! 运行时语义校验与归一（merge_rules）。
//!
//! 运行时配置合成 `build_runtime_config` 已下沉到平台无关的
//! `clashedge-application::config`（Windows shell 仅在 spawn/导出路径薄封装），
//! 本文件只保留加载路径的语义归一逻辑。

use tracing::{info, warn};

use crate::config::model::Config;

/// mihomo 顶层 `mode` 合法值。
/// 官方 config.yaml 模板仅 rule / global / direct 三值；
/// `script` 是 Clash Premium 的遗留，mihomo 不接受。
const VALID_PROXY_MODES: &[&str] = &["rule", "global", "direct"];

/// mihomo `find-process-mode` 合法值。
/// 官方模板注释：`# find-process-mode has 3 values: always, strict, off`。
const VALID_FIND_PROCESS_MODES: &[&str] = &["off", "strict", "always"];

/// mihomo `tun.stack` 合法值（仅这三值；不得增加其他 stack 类型）。
/// 非法值归一为 `mixed`（对普通 Windows 用户优先原生驱动、复杂场景回退用户态栈）。
const VALID_TUN_STACKS: &[&str] = &["mixed", "system", "gvisor"];


/// 代理组嵌套解析上限：扶梯出行 / 自动优选 → 子组 → 节点最多四层，防止
/// 恶意订阅构造深层嵌套导致解析盲区或递归开销。
pub const MAX_GROUP_HOPS: usize = 4;

/// 合并配置规则 - 运行时语义校验与归一：
/// - 校验并修正代理模式（rule / global / direct）
/// - 校验 geodata_mode（应用级值，仅空串回退 manual，不覆盖 mihomo 语义值）
/// - 校验 find_process_mode（off / strict / always）
/// - 确保默认配置文件存在
///
/// 在 `ConfigManager::init`（加载）与测试中调用，保证运行时配置永远合法。
pub(crate) fn merge_rules(config: Config) -> Config {
    let mut config = config;

    // 确保 proxy 模式有效：mihomo 只接受 rule / global / direct。
    if config.general.proxy_mode.is_empty()
        || !VALID_PROXY_MODES.contains(&config.general.proxy_mode.as_str())
    {
        config.general.proxy_mode = "rule".to_string();
        warn!("Invalid proxy mode, defaulting to 'rule'");
    }

    // 确保 geodata_mode 有效：仅处理应用级值。mihomo 语义值
    // （bool / "metax" / "v2ray"）保持原样，避免覆盖导入配置里的真实设置。
    if let Some(s) = config.general.geodata_mode.as_str() {
        if s.is_empty() {
            config.general.geodata_mode = crate::config::model::default_geodata_mode();
            warn!("Invalid geodata_mode, defaulting to 'manual'");
        }
    }

    // 确保 find_process_mode 有效：mihomo 只接受 off / strict / always。
    if config.general.find_process_mode.is_empty()
        || !VALID_FIND_PROCESS_MODES.contains(&config.general.find_process_mode.as_str())
    {
        config.general.find_process_mode = "off".to_string();
        warn!("Invalid find_process_mode, defaulting to 'off'");
    }

    // TUN stack 校验：mihomo 只接受 mixed / system / gvisor。
    // 非法值（空、未知、旧值）一律回退到默认 mixed，保证 TUN runtime 永不非法。
    if config.tun.stack.is_empty() || !VALID_TUN_STACKS.contains(&config.tun.stack.as_str()) {
        config.tun.stack = crate::config::model::default_tun_stack();
        warn!("Invalid tun stack, defaulting to 'mixed'");
    }

    // 规则提供者：旧版持久化的内置 http provider（浮动拉取 main 分支）迁移为本地 file
    if crate::config::model::migrate_builtin_rule_providers(&mut config.rule_providers) {
        info!("Builtin rule-providers migrated to local files (signed updater)");
    }

    // 内置代理组：旧版持久化骨架迁移为当前基线（成员序按规格，扶梯出行默认自动优选）
    if crate::config::model::migrate_builtin_proxy_groups(&mut config.proxy_groups) {
        info!("Builtin proxy-groups migrated to current baseline");
    }

    // TUN & DNS 网络兼容性条目自愈（保全 dns-hijack 与 NCSI 探测域名）
    if crate::config::model::migrate_tun_and_dns(&mut config) {
        info!("TUN and DNS compatibility entries migrated");
    }

    // 确保默认配置文件存在
    if config.general.profile.is_empty() {
        config.general.profile = "DIRECT".to_string();
    }

    config
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A4：旧配置里的内置 http provider 迁移为本地 file；自定义 provider 不动。
    #[test]
    fn merge_rules_migrates_builtin_http_rule_providers() {
        let mut app = Config::default();
        let old: serde_norway::Value = serde_norway::from_str(
            "type: http\nbehavior: classical\nurl: https://raw.githubusercontent.com/akaspyrean/external/main/rules/ai.yaml\npath: ./rules/ai.yaml\ninterval: 86400\n",
        )
        .unwrap();
        app.rule_providers.insert("ai".into(), old);
        let custom: serde_norway::Value = serde_norway::from_str(
            "type: http\nbehavior: domain\nurl: https://example.com/mine.yaml\npath: ./rules/mine.yaml\n",
        )
        .unwrap();
        app.rule_providers.insert("mine".into(), custom.clone());
        let merged = merge_rules(app);
        assert_eq!(merged.rule_providers["ai"]["type"].as_str(), Some("file"));
        assert_eq!(
            merged.rule_providers["ai"]["path"].as_str(),
            Some("./rules/ai.yaml")
        );
        assert_eq!(merged.rule_providers["mine"], custom);
        // 缺失的内置项被补齐
        for n in crate::config::model::BUILTIN_RULE_SETS {
            assert_eq!(
                merged.rule_providers[*n]["type"].as_str(),
                Some("file"),
                "{}",
                n
            );
        }
    }

    #[test]
    fn merge_rules_accepts_mihomo_values() {
        let mut app = Config::default();
        app.general.proxy_mode = "script".to_string();
        app.general.find_process_mode = "always".to_string();
        let merged = merge_rules(app);

        // script 非法 → rule；always 合法 → 保留
        assert_eq!(merged.general.proxy_mode, "rule");
        assert_eq!(merged.general.find_process_mode, "always");
    }

    /// G：非法 TUN stack（空 / 未知 / 旧值）在 merge_rules 归一为 mixed。
    #[test]
    fn merge_rules_normalizes_invalid_tun_stack() {
        for bad in ["", "unknown", "wintun", "mixed-old"] {
            let mut app = Config::default();
            app.tun.stack = bad.to_string();
            let merged = merge_rules(app);
            assert_eq!(
                merged.tun.stack, "mixed",
                "invalid stack {:?} must normalize to mixed",
                bad
            );
        }
    }

    /// 合法 TUN stack（mixed / system / gvisor）在 merge_rules 保持不变。
    #[test]
    fn merge_rules_preserves_valid_tun_stack() {
        for good in ["mixed", "system", "gvisor"] {
            let mut app = Config::default();
            app.tun.stack = good.to_string();
            let merged = merge_rules(app);
            assert_eq!(merged.tun.stack, good);
        }
    }
}
