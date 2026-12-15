//! Network route identity & fingerprint for wake/resume detection.
//!
//! mihomo 的 fake-IP 缓存和 url-test 分组在网络切换/休眠唤醒后需要重新探测。
//! 本模块提供轻量级指纹采集，仅读取系统路由表 + DNS 可达性，不发起外部请求。

#[cfg(windows)]
mod windows {
    use std::net::Ipv4Addr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetBestRoute, GetIpForwardTable, MIB_IPFORWARDROW, MIB_IPFORWARDTABLE,
    };

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    pub(super) fn ipv4_route_identity() -> Option<String> {
        let mut route: MIB_IPFORWARDROW = unsafe { std::mem::zeroed() };
        // 1.1.1.1 in network byte order; source 0 asks Windows to select the route.
        let status = unsafe { GetBestRoute(u32::from_ne_bytes([1, 1, 1, 1]), 0, &mut route) };
        if status != 0 {
            return None;
        }
        let gateway = Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes());
        let source = (|| {
            let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
            socket.connect("1.1.1.1:53").ok()?;
            Some(socket.local_addr().ok()?.ip().to_string())
        })();
        Some(format!(
            "if{}:gw{}:src{:?}",
            route.dwForwardIfIndex, gateway, source
        ))
    }

    pub(super) fn ipv4_default_routes_identity() -> Option<String> {
        let mut size = 0u32;
        let status = unsafe { GetIpForwardTable(std::ptr::null_mut(), &mut size, 0) };
        if status != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }

        let buffer_bytes = (size as usize).checked_add(7)? / 8 * 8;
        let mut storage = vec![0u64; buffer_bytes / 8];
        let table = storage.as_mut_ptr().cast::<MIB_IPFORWARDTABLE>();
        let status = unsafe { GetIpForwardTable(table, &mut size, 0) };
        if status != 0 {
            return None;
        }

        let count = unsafe { (*table).dwNumEntries as usize };
        let row_size = std::mem::size_of::<MIB_IPFORWARDROW>();
        let max_rows = buffer_bytes.saturating_sub(std::mem::size_of::<u32>()) / row_size.max(1);
        if count == 0 || count > max_rows {
            return None;
        }

        let first_row = unsafe { std::ptr::addr_of!((*table).table).cast::<MIB_IPFORWARDROW>() };
        let rows = unsafe { std::slice::from_raw_parts(first_row, count) };
        let mut defaults: Vec<String> = rows
            .iter()
            .filter(|row| row.dwForwardDest == 0 && row.dwForwardMask == 0)
            .map(|row| {
                let gateway = Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes());
                format!(
                    "if{}:gw{}:metric{}",
                    row.dwForwardIfIndex, gateway, row.dwForwardMetric1
                )
            })
            .collect();
        if defaults.is_empty() {
            return None;
        }
        defaults.sort();
        Some(defaults.join(","))
    }
}

fn ipv6_route_source() -> Option<String> {
    let socket = std::net::UdpSocket::bind("[::]:0").ok()?;
    socket.connect("[2606:4700:4700::1111]:53").ok()?;
    let addr = socket.local_addr().ok()?;
    Some(addr.ip().to_string())
}

/// Whether the host currently has an IPv6 source address / route.
///
/// A UDP connect sends no packets; it only asks the route table, so this is
/// safe to call while building the runtime config. Offline hosts report false,
/// which only disables IPv6 for the config generated in that moment.
pub fn ipv6_available() -> bool {
    ipv6_route_source().is_some()
}

/// Cheap route-only identity: no DNS lookup, no external traffic.
fn route_identity() -> (Option<String>, Option<String>, Option<String>) {
    #[cfg(windows)]
    let (ipv4_route, ipv4_defaults) = {
        // TUN can make GetBestRoute report the virtual adapter, so also track the
        // IPv4 default route table (physical interface + gateway), which stays
        // stable across ordinary CDN DNS rotation.
        (
            windows::ipv4_route_identity(),
            windows::ipv4_default_routes_identity(),
        )
    };
    #[cfg(not(windows))]
    let (ipv4_route, ipv4_defaults): (Option<String>, Option<String>) = (None, None);
    (ipv4_route, ipv4_defaults, ipv6_route_source())
}

/// Route-only fingerprint for per-network memory keys.
///
/// Returns None while offline so callers never record a "network" that is
/// really just the absence of one.
pub fn network_fingerprint_fast() -> Option<String> {
    let (ipv4_route, ipv4_defaults, ipv6_source) = route_identity();
    if ipv4_route.is_none() && ipv4_defaults.is_none() && ipv6_source.is_none() {
        None
    } else {
        Some(format!(
            "v4={:?};v4def={:?};v6={:?}",
            ipv4_route, ipv4_defaults, ipv6_source
        ))
    }
}

/// 网络指纹：IPv4 路由身份 + IPv4 默认路由表 + IPv6 源地址 + DNS 可达性。
/// 任一维度存在即返回 Some；全部缺失返回 None（离线时不触发恢复）。
pub async fn network_fingerprint() -> Option<String> {
    let (ipv4_route, ipv4_defaults, ipv6_source) = route_identity();
    // DNS is used only as a reachability bit. Its load-balanced answer set is
    // intentionally excluded so ordinary CDN rotation cannot trigger recovery.
    let dns_reachable = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        tokio::net::lookup_host(("www.msftconnecttest.com", 443)),
    )
    .await
    .is_ok_and(|result| result.is_ok());
    if ipv4_route.is_none() && ipv4_defaults.is_none() && ipv6_source.is_none() && !dns_reachable {
        None
    } else {
        Some(format!(
            "v4={:?};v4def={:?};v6={:?};dns={}",
            ipv4_route, ipv4_defaults, ipv6_source, dns_reachable
        ))
    }
}
