use std::net::{IpAddr, SocketAddr};

use clashedge_core::validate::{is_globally_routable, parse_host_ip};
use reqwest::Url;

use crate::util::error::{Error, Result};

pub fn redact_url_for_log(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => {
            let mut out = String::new();
            out.push_str(parsed.scheme());
            out.push_str("://");
            if let Some(host) = parsed.host_str() {
                out.push_str(host);
            }
            if let Some(port) = parsed.port() {
                out.push(':');
                out.push_str(&port.to_string());
            }
            if !parsed.path().is_empty() && parsed.path() != "/" {
                out.push_str("/…");
            }
            out
        }
        Err(_) => "***".to_string(),
    }
}

/// SSRF 防护：校验目标 URL 是否允许被拉取（异步，含非 IP 主机名 DNS 检查），
/// 并感知 TUN + fake-ip 场景（审计 A3）。
///
/// 拒绝：非 http/https scheme、`localhost` / `*.localhost` / `*.local`、非全球可路由的
/// 字面 IP、解析结果中**任一**非全球地址（防 DNS rebinding / 混合解析）、DNS 失败
/// （fail-closed）。返回已校验的解析地址列表（供调用方钉定连接，关闭 TOCTOU）。
///
/// 开启 TUN 且 `dns.enhanced-mode: fake-ip` 时，本机系统解析会被 mihomo 劫持，
/// 非字面 IP 的主机名一律解析到 `fake_ip` 段（默认 198.18.0.0/16，属于
/// "非全球可路由"）。此时**解析结果全部落在 fake-ip 段**被视为"尚未解析的域名"：
/// 返回**空列表**（不可钉定），调用方必须改走本地代理并把域名交给 mihomo 解析
/// （`socks5h`），而不是把假地址当作真实目标。scheme / 主机名黑名单与字面 IP
/// 白名单不受影响；解析结果混入非 fake-ip 的内网地址仍然整体拒绝。
pub async fn validate_url_with(
    url: &str,
    fake_ip: Option<&ipnet::IpNet>,
) -> Result<Vec<SocketAddr>> {
    validate_url_sync(url)?;
    let parsed =
        Url::parse(url).map_err(|e| Error::InvalidArgument(format!("Invalid URL: {}", e)))?;
    let Some(host) = parsed.host_str() else {
        return Err(Error::InvalidArgument("URL has no host".to_string()));
    };
    let port = parsed
        .port()
        .unwrap_or(if parsed.scheme() == "https" { 443 } else { 80 });

    if let Some(ip) = parse_host_ip(host) {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let addrs = tokio::net::lookup_host((host, port)).await.map_err(|e| {
        Error::InvalidArgument(format!(
            "URL host '{}' DNS lookup failed ({}); rejected (fail-closed)",
            host, e
        ))
    })?;
    let mut addrs: Vec<SocketAddr> = addrs.collect();
    if addrs.is_empty() {
        return Err(Error::InvalidArgument(format!(
            "URL host '{}' resolved to no addresses; rejected",
            host
        )));
    }
    if all_in_fake_ip_range(&addrs, fake_ip) {
        // fake-ip：本地解析结果是假的，不能据此判断目标是否在内网。改用 DoH 取真实
        // 地址并做同样的"全部为全球可路由"校验；取不到答案 fail-closed。
        let real = super::doh::resolve_real_addrs(host).await.map_err(|e| {
            Error::InvalidArgument(format!(
                "URL host '{}' cannot be verified while TUN fake-ip DNS is active ({}); rejected (fail-closed). \
                 Turn TUN off for this operation, or check that DoH (223.5.5.5 / 1.1.1.1) is reachable",
                host, e
            ))
        })?;
        verify_real_addrs(host, &real, port)?;
        return Ok(Vec::new());
    }
    ensure_all_globally_routable(host, &addrs)?;
    addrs.sort_by_key(|addr| addr.is_ipv6());
    addrs.dedup();
    Ok(addrs)
}

/// DoH 取回的真实地址必须非空且**全部**为全球可路由公网地址（纯函数，便于测试）。
fn verify_real_addrs(host: &str, real: &[IpAddr], port: u16) -> Result<()> {
    if real.is_empty() {
        return Err(Error::InvalidArgument(format!(
            "URL host '{}' has no real DNS records (DoH); rejected",
            host
        )));
    }
    let socks: Vec<SocketAddr> = real.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
    ensure_all_globally_routable(host, &socks)
}

fn all_in_fake_ip_range(addrs: &[SocketAddr], fake_ip: Option<&ipnet::IpNet>) -> bool {
    match fake_ip {
        Some(net) => !addrs.is_empty() && addrs.iter().all(|a| net.contains(&a.ip())),
        None => false,
    }
}

pub(crate) fn ensure_all_globally_routable(host: &str, addrs: &[SocketAddr]) -> Result<()> {
    for a in addrs {
        if !is_globally_routable(a.ip()) {
            return Err(Error::InvalidArgument(format!(
                "URL host '{}' resolves to a non-globally-routable address ({}); rejected",
                host,
                a.ip()
            )));
        }
    }
    Ok(())
}

pub fn validate_url_sync(url: &str) -> Result<()> {
    let parsed =
        Url::parse(url).map_err(|e| Error::InvalidArgument(format!("Invalid URL: {}", e)))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(Error::InvalidArgument(format!(
            "URL scheme '{}' must be http or https",
            scheme
        )));
    }
    let Some(host) = parsed.host_str() else {
        return Err(Error::InvalidArgument("URL has no host".to_string()));
    };
    let host_lower = host.trim_end_matches('.').to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host_lower.ends_with(".local")
    {
        return Err(Error::InvalidArgument(format!(
            "URL host '{}' is not allowed",
            host
        )));
    }
    if let Some(ip) = parse_host_ip(&host_lower) {
        if !is_globally_routable(ip) {
            return Err(Error::InvalidArgument(format!(
                "URL host '{}' is not a globally routable public address",
                ip
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_node_server(server: &str) -> Result<()> {
    clashedge_core::validate::validate_node_server(server)
        .map_err(|e| Error::InvalidArgument(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn validate_url_rejects_blocked_literal_ips() {
        for url in [
            "http://127.0.0.1:8080/evil",
            "http://10.0.0.5/x",
            "http://172.16.0.1/x",
            "http://192.168.1.1/x",
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0/x",
            "http://[::1]:9090/x",
            "http://[fc00::1]/x",
            "http://[fe80::1]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject blocked literal IP: {}",
                url
            );
        }
    }

    #[test]
    fn validate_url_rejects_non_globally_routable_literals() {
        for url in [
            "http://0.1.2.3/x",
            "http://0.0.0.0/x",
            "http://198.18.0.1/x",
            "http://198.19.255.255/x",
            "http://240.0.0.1/x",
            "http://255.255.255.255/x",
            "http://192.0.2.1/x",
            "http://198.51.100.7/x",
            "http://203.0.113.9/x",
            "http://192.0.0.1/x",
            "http://[::ffff:0.1.2.3]/x",
            "http://[::ffff:198.18.0.1]/x",
            "http://[::ffff:240.0.0.1]/x",
            "http://[::ffff:203.0.113.9]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject non-globally-routable literal: {}",
                url
            );
        }
    }

    /// SSRF: a trailing-dot (absolute-FQDN) spelling must not bypass the host /
    /// IP blocklist. `localhost.` / `printer.local.` / `127.0.0.1.` are the same
    /// targets; before this fix the sync check passed and rule-provider imports
    /// handed the URL to mihomo.
    #[test]
    fn validate_url_rejects_trailing_dot_bypass() {
        for url in [
            "http://localhost./x",
            "http://LOCALHOST./x",
            "http://foo.localhost./x",
            "http://printer.local./x",
            "http://127.0.0.1./x",
            "http://10.0.0.5./x",
            "http://169.254.169.254./x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "trailing-dot host must not bypass the blocklist: {}",
                url
            );
        }
        assert!(
            validate_url_sync("http://example.com./x").is_ok(),
            "public FQDN with a trailing dot must remain valid"
        );
    }

    /// SSRF 白名单防误伤：典型公网地址（含 CGNAT 边界外、多播上界外）
    /// 必须放行；192.0.0.9（PCP）/192.0.0.10（NAT64 well-known）在 IANA
    /// 注册表标记全球可达，按 std is_global 同款例外语义放行（见
    /// `is_globally_routable_v4` 注释）。
    #[test]
    fn validate_url_allows_public_literals() {
        for url in [
            "http://8.8.8.8/x",
            "http://100.63.255.255/x",
            "http://100.128.0.0/x",
            "http://223.255.255.255/x",
            "http://[2606:4700:4700::1111]/x",
            "http://[::ffff:8.8.8.8]/x",
        ] {
            assert!(
                validate_url_sync(url).is_ok(),
                "must allow public literal: {}",
                url
            );
        }
        for url in ["http://192.0.0.9/x", "http://192.0.0.10/x"] {
            assert!(
                validate_url_sync(url).is_ok(),
                "must allow IANA globally-reachable protocol address: {}",
                url
            );
        }
    }

    /// SSRF：IPv4-mapped 地址（::ffff:a.b.c.d）必须按内嵌 V4 判定，防止绕过
    /// 回环/私网封锁（如 `http://[::ffff:127.0.0.1]:9090/` 直达本地控制器）。
    #[test]
    fn validate_url_rejects_ipv4_mapped_loopback_and_private() {
        for url in [
            "http://[::ffff:127.0.0.1]:9090/x",
            "http://[::ffff:127.0.0.2]/x",
            "http://[::ffff:10.0.0.5]/x",
            "http://[::ffff:192.168.1.1]/x",
            "http://[::ffff:169.254.169.254]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject IPv4-mapped blocked address: {}",
                url
            );
        }
        assert!(
            validate_url_sync("http://[::ffff:8.8.8.8]/x").is_ok(),
            "IPv4-mapped public address must be allowed"
        );
    }

    /// SSRF：::/96 内已废弃的 IPv4-compatible 形式（::a.b.c.d，非 :: 与 ::1
    /// 的 <32 位前缀形式）必须拒绝，防止绕过 IPv4 检查。
    #[test]
    fn validate_url_rejects_ipv4_compatible_ipv6() {
        for url in [
            "http://[::10.0.0.5]/x",
            "http://[::127.0.0.1]/x",
            "http://[::0a00:5]/x",
            "http://[::7f00:1]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject IPv4-compatible IPv6: {}",
                url
            );
        }
    }

    /// SSRF：CGNAT 100.64.0.0/10、广播 255.255.255.255、IPv4 多播 224.0.0.0/4
    /// 一律拒绝；段边界外的相邻地址必须放行（防误伤公网）。
    #[test]
    fn validate_url_rejects_cgnat_broadcast_and_multicast() {
        for url in [
            "http://100.64.0.0/x",
            "http://100.64.0.1/x",
            "http://100.127.255.254/x",
            "http://100.127.255.255/x",
            "http://255.255.255.255/x",
            "http://224.0.0.0/x",
            "http://224.0.0.1/x",
            "http://239.255.255.255/x",
            "http://[::ffff:224.0.0.1]/x",
            "http://[::ffff:100.64.0.1]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject blocked address: {}",
                url
            );
        }
        for url in [
            // CGNAT 下界前一个 / 上界后一个：属公网，必须放行
            "http://100.63.255.255/x",
            "http://100.128.0.0/x",
            "http://223.255.255.255/x",
            "http://8.8.8.8/x",
        ] {
            assert!(
                validate_url_sync(url).is_ok(),
                "must allow public address: {}",
                url
            );
        }
    }

    #[test]
    fn validate_url_rejects_ipv6_multicast() {
        for url in [
            "http://[ff00::1]/x",
            "http://[ff01::1]/x",
            "http://[ff02::1]/x",
            "http://[ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]/x",
        ] {
            assert!(
                validate_url_sync(url).is_err(),
                "must reject IPv6 multicast: {}",
                url
            );
        }
        assert!(
            validate_url_sync("http://[fe80::1]/x").is_err(),
            "link-local must still be rejected"
        );
        assert!(
            validate_url_sync("http://[2606:4700:4700::1111]/x").is_ok(),
            "public IPv6 unicast must be allowed"
        );
    }

    #[test]
    fn ensure_all_globally_routable_rejects_mixed_dns_answers() {
        let host = "mixed.example.test";
        let public_1 = SocketAddr::new(Ipv4Addr::new(8, 8, 8, 8).into(), 80);
        let public_2 = SocketAddr::new(Ipv4Addr::new(1, 1, 1, 1).into(), 80);
        let benchmark = SocketAddr::new(Ipv4Addr::new(198, 18, 0, 1).into(), 80);

        assert!(
            ensure_all_globally_routable(host, &[public_1, public_2]).is_ok(),
            "pure public answers must pass"
        );
        let err = ensure_all_globally_routable(host, &[public_1, benchmark])
            .expect_err("mixed list with a non-globally-routable address must be rejected");
        assert!(
            format!("{}", err).contains("198.18.0.1"),
            "error must name the offending address: {}",
            err
        );
    }

    #[test]
    fn fake_ip_range_detection() {
        let net: ipnet::IpNet = "198.18.0.1/16".parse().unwrap();
        let fake = SocketAddr::new(Ipv4Addr::new(198, 18, 3, 4).into(), 443);
        let real = SocketAddr::new(Ipv4Addr::new(8, 8, 8, 8).into(), 443);
        let private = SocketAddr::new(Ipv4Addr::new(10, 0, 0, 5).into(), 443);
        assert!(all_in_fake_ip_range(&[fake], Some(&net)));
        assert!(!all_in_fake_ip_range(&[fake], None));
        assert!(ensure_all_globally_routable("h", &[fake]).is_err());
        assert!(!all_in_fake_ip_range(&[fake, real], Some(&net)));
        assert!(!all_in_fake_ip_range(&[private], Some(&net)));
        assert!(ensure_all_globally_routable("h", &[fake, private]).is_err());
        assert!(!all_in_fake_ip_range(&[], Some(&net)));
    }

    #[test]
    fn real_addr_verification_rejects_private_mixed_and_empty() {
        let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
        assert!(verify_real_addrs("h", &[ip("93.184.216.34")], 443).is_ok());
        assert!(verify_real_addrs("h", &[ip("192.168.1.10")], 443).is_err());
        assert!(verify_real_addrs("h", &[ip("93.184.216.34"), ip("10.0.0.5")], 443).is_err());
        assert!(verify_real_addrs("h", &[ip("::1")], 443).is_err());
        assert!(verify_real_addrs("h", &[], 443).is_err());
    }

    /// DNS 失败 fail-closed：不存在的域名必须拒绝（不能保守放行）。
    /// 依赖 `.invalid` TLD（RFC 2606 保留、不会分配）本地解析失败；若 CI
    /// 环境存在 DNS 劫持/通配解析导致解析"成功"，请给本测试加 `#[ignore]`。
    #[tokio::test]
    async fn validate_url_rejects_unresolvable_host() {
        let result =
            validate_url_with("http://nonexistent-host-clashedge-test.invalid/", None).await;
        assert!(
            result.is_err(),
            "unresolvable host must be rejected (fail-closed), got {:?}",
            result
        );
    }
}
