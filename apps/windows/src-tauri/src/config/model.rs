// src-tauri/src/config/model.rs — shell shim (T05).
//
//! 配置数据模型：真实模型已迁移至 `clashedge-contracts::configuration`（T05）。
//! 本文件只保留：
//! 1. 历史路径兼容：`crate::config::model::Config` 等类型与常量继续可用；
//! 2. shell 专属逻辑：控制器密钥生成/轮换判定、外部控制器地址校验
//!    （依赖 shell 的 `util::error` 与 `rand`，T06.2 时随业务校验迁入应用层）。
//!
//! `product_data` 模块仍由本 crate 的 build.rs 生成（Windows 专用消费者：
//! `core::app_controller`、`core::config`），生成器实现与契约包共享
//! （见 `crates/clashedge-contracts/build/product_data_gen.rs`），
//! 数据源同为 product/product.json，单一事实来源不变。

use clashedge_core::contracts::configuration;

// 历史路径兼容：以下 re-export 保持 `crate::config::model::*` 的旧 API 面
// 完整（T05 迁移前它们由本文件本地定义）。二进制 crate 无外部消费者，
// 未被 shell 内部使用的 re-export 由 allow 静音，而不是从 API 面删除。
#[allow(unused_imports)]
pub use configuration::model::{
    default_geodata_mode, default_locale, default_proxy_groups, default_rule_providers,
    default_rules, default_secret_placeholder, default_tun_endpoint_independent_nat,
    default_tun_stack, default_tun_strict_route, migrate_builtin_proxy_groups,
    migrate_builtin_rule_providers, migrate_tun_and_dns, ApplicationConfig, BUILTIN_RULE_SETS,
    SECRET_REDACTED,
};

/// 历史类型名：`Config` 即契约层的 `ApplicationConfig`（同一真实模型，非平行类型）。
pub type Config = ApplicationConfig;

/// 供 Windows shell 内部（core::config / app_controller）使用的
/// 产品契约常量；由本 crate build.rs 生成，内容与契约包一致。
/// 生成的 `BUILTIN_RULE_SETS_SHARED` / `RULES_CHAIN_TEMPLATES` 在契约包内消费，
/// shell 端未用到的常量由 allow 静音（生成器输出对所有消费者保持一致）。
#[allow(dead_code)]
pub(crate) mod product_data {
    include!(concat!(env!("OUT_DIR"), "/product_data.rs"));
}

/// 生成随机控制器密钥（32 位十六进制，128 位熵）。
/// `default_secret_placeholder` 是占位值；真实安装首次初始化 / 旧版固定默认值会被
/// `ConfigManager::init` 轮换为随机值，避免控制器被已知默认密钥接管。
pub fn generate_random_secret() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

/// 是否需要轮换控制器密钥：空 / 固定占位 / 旧版（Clash.F.Win）遗留固定密钥。
/// `ConfigManager::ensure_secure_secret`（落盘前统一轮换）
/// 与系统代理开启前兜底复用同一判定，避免两处判定逻辑漂移。
pub fn needs_secret_rotation(secret: &str) -> bool {
    secret.is_empty() || secret == default_secret_placeholder() || secret == "clash-f-win-secret"
}

/// 校验外部控制器地址：仅允许回环地址（`127.0.0.1:<port>` / `localhost:<port>` /
/// `[::1]:<port>`，port 1-65535）。
///
/// 导入 / 更新配置是用户可控输入，落盘前校验可防止把控制器指到局域网/公网地址
/// （可被第三方接管）或 `0.0.0.0`（任意接口监听）。
pub fn validate_external_controller(addr: &str) -> crate::util::error::Result<()> {
    use crate::util::error::Error;

    let trimmed = addr.trim();
    if trimmed.contains("://") {
        return Err(Error::InvalidArgument(format!(
            "external-controller must be host:port, got '{}'",
            addr
        )));
    }
    let (host, port_str) = if let Some(rest) = trimmed.strip_prefix('[') {
        // IPv6 字面量：[::1]:9090
        let Some((ipv6, port)) = rest.split_once("]:") else {
            return Err(Error::InvalidArgument(format!(
                "invalid external-controller: '{}'",
                addr
            )));
        };
        (ipv6, port)
    } else {
        let Some((h, p)) = trimmed.rsplit_once(':') else {
            return Err(Error::InvalidArgument(format!(
                "invalid external-controller (missing port): '{}'",
                addr
            )));
        };
        (h, p)
    };

    let port: u16 = port_str.parse().map_err(|_| {
        Error::InvalidArgument(format!("invalid port in external-controller: '{}'", addr))
    })?;
    if port == 0 {
        return Err(Error::InvalidArgument(format!(
            "external-controller port must be 1-65535: '{}'",
            addr
        )));
    }
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return Err(Error::InvalidArgument(format!(
            "external-controller must be loopback (127.0.0.1 / localhost / [::1]): '{}'",
            addr
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C7 合法回环控制器地址应全部通过。
    #[test]
    fn validate_external_controller_allows_loopback() {
        for addr in [
            "127.0.0.1:9090",
            "localhost:9090",
            "[::1]:9090",
            "127.0.0.1:1",
            "127.0.0.1:65535",
        ] {
            assert!(
                validate_external_controller(addr).is_ok(),
                "should allow loopback: {}",
                addr
            );
        }
    }

    /// C7 非回环 / 非法地址应被拒绝（http 前缀、0.0.0.0、私网、缺端口、端口 0）。
    #[test]
    fn validate_external_controller_rejects_non_loopback() {
        for addr in [
            "http://evil.com",
            "0.0.0.0:9090",
            "192.168.1.1:9090",
            "10.0.0.1:9090",
            "[::2]:9090",
            "127.0.0.1:0",
            "no-port",
        ] {
            assert!(
                validate_external_controller(addr).is_err(),
                "should reject non-loopback: {}",
                addr
            );
        }
    }

    /// 迁移后的真实模型与 shell 历史类型保持同一性（别名，不是平行类型），
    /// 且默认控制器值不变（T05 迁移回归）。
    #[test]
    fn shell_config_alias_is_contracts_model() {
        let config = Config::default();
        assert_eq!(config.proxy.external_controller, "127.0.0.1:9090");
        assert_eq!(config.general.mixed_port, 7890);
        assert_eq!(config.proxy_groups.len(), 6, "default proxy groups");
    }
}
