use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use maxminddb::{path, Reader};
use once_cell::sync::Lazy;
use parking_lot::Mutex;

/// 单次系统 DNS 解析上限：节点格加载不能因为某个坏域名卡住。
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(1);
const HIT_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const MISS_TTL: Duration = Duration::from_secs(5 * 60);
pub const MAX_CONCURRENT_LOOKUPS: usize = 8;

struct DbCache {
    path: PathBuf,
    modified: SystemTime,
    reader: Reader<Vec<u8>>,
}

type CountryCache = HashMap<String, (Option<String>, Instant)>;

static DB: Lazy<Mutex<Option<DbCache>>> = Lazy::new(|| Mutex::new(None));
static COUNTRY_CACHE: Lazy<Mutex<CountryCache>> = Lazy::new(|| Mutex::new(HashMap::new()));

pub fn country_code_for_ip(db: &Path, ip: IpAddr) -> Option<String> {
    let mut guard = DB.lock();
    let modified = std::fs::metadata(db).ok()?.modified().ok()?;
    let reload = guard
        .as_ref()
        .map(|c| c.path != db || c.modified != modified)
        .unwrap_or(true);
    if reload {
        let reader = Reader::open_readfile(db).ok()?;
        *guard = Some(DbCache {
            path: db.to_path_buf(),
            modified,
            reader,
        });
    }

    let reader = &guard.as_ref()?.reader;
    let result = reader.lookup(ip).ok()?;
    let primary: Option<String> = result
        .decode_path(&path!["country", "iso_code"])
        .ok()
        .flatten();
    let registered: Option<String> = result
        .decode_path(&path!["registered_country", "iso_code"])
        .ok()
        .flatten();
    primary
        .into_iter()
        .chain(registered)
        .find(|code| is_country_code(code))
}

fn is_country_code(code: &str) -> bool {
    code.len() == 2
        && code.chars().all(|c| c.is_ascii_alphabetic())
        && !matches!(code.to_ascii_uppercase().as_str(), "EU" | "AP")
}

/// 节点 `server`（域名或 IP 字面量）→ 国家代码。
///
/// 域名先做一次解析，再查本地库；结果按主机名缓存。
///
/// `fake_ip_range` 来自当前配置（TUN + fake-ip 时非空）：系统解析若落入该段，
/// 说明拿到的是 mihomo 的假地址，必须改用 DoH 取真实 IP 再查库。
pub async fn country_code_for_server(
    db: &Path,
    server: &str,
    fake_ip_range: Option<&ipnet::IpNet>,
) -> Option<String> {
    let host = normalize_host(server)?;

    // Cache IP literals too: most subscription servers are raw addresses and
    // the tray/UI reads group regions repeatedly.
    if let Some(cached) = cached_country(&host) {
        return cached;
    }

    if let Ok(ip) = host.parse::<IpAddr>() {
        let code = country_code_for_ip(db, ip);
        cache_country(host, code.clone());
        return code;
    }

    let mut chosen = None;
    if let Ok(Ok(addrs)) =
        tokio::time::timeout(RESOLVE_TIMEOUT, tokio::net::lookup_host((host.as_str(), 0))).await
    {
        let real = addrs
            .map(|addr| addr.ip())
            .filter(|ip| fake_ip_range.map(|net| !net.contains(ip)).unwrap_or(true));
        chosen = prefer_ipv4(real);
    }

    if chosen.is_none() {
        if let Ok(addrs) = crate::util::fetch::resolve_real_addrs(&host).await {
            chosen = prefer_ipv4(addrs.into_iter());
        }
    }

    let code = country_code_for_ip(db, chosen?);
    cache_country(host, code.clone());
    code
}

fn normalize_host(server: &str) -> Option<String> {
    let trimmed = server.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.parse::<IpAddr>().is_ok() {
        return Some(trimmed.to_string());
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        return (!host.is_empty()).then(|| host.to_string());
    }
    let host = trimmed.split(':').next().unwrap_or(trimmed);
    (!host.is_empty()).then(|| host.to_string())
}

/// 优先取 IPv4（GeoIP Country 库对 IPv4 覆盖更稳定），否则退回任意地址。
fn prefer_ipv4(addrs: impl Iterator<Item = IpAddr>) -> Option<IpAddr> {
    let mut fallback = None;
    for ip in addrs {
        if ip.is_ipv4() {
            return Some(ip);
        }
        fallback.get_or_insert(ip);
    }
    fallback
}

fn cached_country(host: &str) -> Option<Option<String>> {
    let guard = COUNTRY_CACHE.lock();
    let (code, at) = guard.get(host)?;
    let ttl = if code.is_some() { HIT_TTL } else { MISS_TTL };
    if at.elapsed() < ttl {
        Some(code.clone())
    } else {
        None
    }
}

fn cache_country(host: String, code: Option<String>) {
    let mut guard = COUNTRY_CACHE.lock();
    if guard.len() >= 4096 {
        guard.clear();
    }
    guard.insert(host, (code, Instant::now()));
}

#[cfg(test)]
mod tests {
    use super::{country_code_for_ip, country_code_for_server, normalize_host, prefer_ipv4};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::path::Path;

    #[test]
    fn normalizes_hosts_and_strips_ports() {
        assert_eq!(normalize_host(" example.com "), Some("example.com".into()));
        assert_eq!(
            normalize_host("example.com:443"),
            Some("example.com".into())
        );
        assert_eq!(normalize_host("1.2.3.4:8388"), Some("1.2.3.4".into()));
        assert_eq!(normalize_host("[2001:db8::1]"), Some("2001:db8::1".into()));
        assert_eq!(
            normalize_host("[2001:db8::1]:443"),
            Some("2001:db8::1".into())
        );
        assert_eq!(normalize_host("2001:db8::1"), Some("2001:db8::1".into()));
        assert_eq!(normalize_host("   "), None);
    }

    #[test]
    fn prefers_ipv4_but_falls_back_to_ipv6() {
        let v4: IpAddr = Ipv4Addr::new(203, 0, 113, 1).into();
        let v6: IpAddr = Ipv6Addr::LOCALHOST.into();
        assert_eq!(prefer_ipv4(vec![v6, v4].into_iter()), Some(v4));
        assert_eq!(prefer_ipv4(vec![v6].into_iter()), Some(v6));
        assert_eq!(prefer_ipv4(std::iter::empty()), None);
    }

    #[test]
    fn only_accepts_two_letter_country_codes() {
        assert!(super::is_country_code("US"));
        assert!(super::is_country_code("hk"));
        assert!(!super::is_country_code("GOOGLE"));
        assert!(!super::is_country_code("CLOUDFLARE"));
        assert!(!super::is_country_code("A1"));
        assert!(!super::is_country_code("EU"));
        assert!(!super::is_country_code(""));
    }

    #[test]
    fn real_database_lookup_when_available() {
        let Ok(path) = std::env::var("COUNTRY_MMDB") else {
            return;
        };
        let ip: IpAddr = "5.9.0.1".parse().unwrap();
        assert_eq!(
            country_code_for_ip(Path::new(&path), ip).as_deref(),
            Some("DE")
        );
    }

    #[tokio::test]
    async fn server_ip_literal_uses_local_database_when_available() {
        let Ok(path) = std::env::var("COUNTRY_MMDB") else {
            return;
        };
        assert_eq!(
            country_code_for_server(Path::new(&path), "5.9.0.1:443", None)
                .await
                .as_deref(),
            Some("DE")
        );
    }

    #[tokio::test]
    async fn domain_uses_doh_when_system_dns_is_fake() {
        let Ok(path) = std::env::var("COUNTRY_MMDB") else {
            return;
        };
        let all: ipnet::IpNet = "0.0.0.0/0".parse().unwrap();
        assert_eq!(
            country_code_for_server(Path::new(&path), "www.hetzner.com", Some(&all))
                .await
                .as_deref(),
            Some("DE")
        );
    }
}
