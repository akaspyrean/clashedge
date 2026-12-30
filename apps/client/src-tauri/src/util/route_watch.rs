#[cfg(windows)]
mod windows {
    use std::net::Ipv4Addr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceAliasToLuid, GetBestRoute, GetIpForwardTable, MIB_IPFORWARDROW,
        MIB_IPFORWARDTABLE,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    pub(super) fn ipv4_route_identity() -> Option<String> {
        let mut route: MIB_IPFORWARDROW = unsafe { std::mem::zeroed() };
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

    pub(super) fn interface_luid(interface_name: &str) -> Option<u64> {
        let interface_name: Vec<u16> = interface_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
        if unsafe { ConvertInterfaceAliasToLuid(interface_name.as_ptr(), &mut luid) } != 0 {
            return None;
        }
        Some(unsafe { luid.Value })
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

#[cfg(windows)]
pub fn active_tun_interface_luid(interface_name: &str) -> Option<u64> {
    windows::interface_luid(interface_name)
}

#[cfg(not(windows))]
pub fn active_tun_interface_luid(_interface_name: &str) -> Option<u64> {
    None
}

fn ipv6_route_source() -> Option<String> {
    let socket = std::net::UdpSocket::bind("[::]:0").ok()?;
    socket.connect("[2606:4700:4700::1111]:53").ok()?;
    let addr = socket.local_addr().ok()?;
    Some(addr.ip().to_string())
}

pub fn ipv6_available() -> bool {
    ipv6_route_source().is_some()
}

fn route_identity() -> (Option<String>, Option<String>, Option<String>) {
    #[cfg(windows)]
    let (ipv4_route, ipv4_defaults) = {
        (
            windows::ipv4_route_identity(),
            windows::ipv4_default_routes_identity(),
        )
    };
    #[cfg(not(windows))]
    let (ipv4_route, ipv4_defaults): (Option<String>, Option<String>) = (None, None);
    (ipv4_route, ipv4_defaults, ipv6_route_source())
}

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

pub async fn network_fingerprint() -> Option<String> {
    let (ipv4_route, ipv4_defaults, ipv6_source) = route_identity();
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

pub fn next_watch_delay(stable_ticks: u32) -> std::time::Duration {
    const BASE_SECS: u64 = 30;
    const MAX_SECS: u64 = 300;
    let factor = 1u64 << stable_ticks.min(4);
    std::time::Duration::from_secs(BASE_SECS.saturating_mul(factor).min(MAX_SECS))
}

pub fn is_suspend_gap(elapsed: std::time::Duration, requested: std::time::Duration) -> bool {
    elapsed > requested + std::time::Duration::from_secs(60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn watchdog_backoff_is_bounded() {
        assert_eq!(next_watch_delay(0), Duration::from_secs(30));
        assert_eq!(next_watch_delay(1), Duration::from_secs(60));
        assert_eq!(next_watch_delay(2), Duration::from_secs(120));
        assert_eq!(next_watch_delay(3), Duration::from_secs(240));
        assert_eq!(next_watch_delay(4), Duration::from_secs(300));
        assert_eq!(next_watch_delay(u32::MAX), Duration::from_secs(300));
    }

    #[test]
    fn suspend_gap_detects_oversleep() {
        assert!(!is_suspend_gap(
            Duration::from_secs(31),
            Duration::from_secs(30)
        ));
        assert!(!is_suspend_gap(
            Duration::from_secs(90),
            Duration::from_secs(30)
        ));
        assert!(is_suspend_gap(
            Duration::from_secs(600),
            Duration::from_secs(30)
        ));
    }
}
