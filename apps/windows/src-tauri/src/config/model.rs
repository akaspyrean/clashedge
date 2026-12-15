use clashedge_core::contracts::configuration;

#[allow(unused_imports)]
pub use configuration::model::{
    default_geodata_mode, default_locale, default_proxy_groups, default_rule_providers,
    default_rules, default_secret_placeholder, default_tun_endpoint_independent_nat,
    default_tun_stack, default_tun_strict_route, migrate_builtin_proxy_groups,
    migrate_builtin_rule_providers, migrate_tun_and_dns, ApplicationConfig, BUILTIN_RULE_SETS,
    SECRET_REDACTED,
};

pub type Config = ApplicationConfig;

#[allow(dead_code)]
pub(crate) mod product_data {
    include!(concat!(env!("OUT_DIR"), "/product_data.rs"));
}

pub fn generate_random_secret() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn needs_secret_rotation(secret: &str) -> bool {
    secret.is_empty() || secret == default_secret_placeholder() || secret == "clash-f-win-secret"
}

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

    #[test]
    fn shell_config_alias_is_contracts_model() {
        let config = Config::default();
        assert_eq!(config.proxy.external_controller, "127.0.0.1:9090");
        assert_eq!(config.general.mixed_port, 7890);
        assert_eq!(config.proxy_groups.len(), 6, "default proxy groups");
    }
}
