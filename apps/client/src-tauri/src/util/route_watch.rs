#[cfg(windows)]
mod windows {
    use std::net::Ipv4Addr;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex, GetBestRoute, GetIpForwardTable,
        MIB_IPFORWARDROW, MIB_IPFORWARDTABLE,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_NOT_FOUND: u32 = 1168;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum InterfaceIndex {
        Found(u32),
        Absent,
        Error,
    }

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

    pub(super) fn interface_index(interface_name: &str) -> InterfaceIndex {
        let interface_name: Vec<u16> = interface_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
        let status = unsafe { ConvertInterfaceAliasToLuid(interface_name.as_ptr(), &mut luid) };
        if status != 0 {
            return if matches!(
                status,
                ERROR_INVALID_PARAMETER | ERROR_FILE_NOT_FOUND | ERROR_NOT_FOUND
            ) {
                InterfaceIndex::Absent
            } else {
                InterfaceIndex::Error
            };
        }
        let mut index = 0u32;
        if unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) } != 0 {
            return InterfaceIndex::Error;
        }
        InterfaceIndex::Found(index)
    }

    fn ipv4_default_route_rows() -> Option<Vec<(u32, Ipv4Addr, u32)>> {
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
        if count > max_rows {
            return None;
        }

        let first_row = unsafe { std::ptr::addr_of!((*table).table).cast::<MIB_IPFORWARDROW>() };
        let rows = unsafe { std::slice::from_raw_parts(first_row, count) };
        let defaults: Vec<(u32, Ipv4Addr, u32)> = rows
            .iter()
            .filter(|row| row.dwForwardDest == 0 && row.dwForwardMask == 0)
            .map(|row| {
                (
                    row.dwForwardIfIndex,
                    Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes()),
                    row.dwForwardMetric1,
                )
            })
            .collect();
        Some(defaults)
    }

    pub(super) fn ipv4_default_routes_identity() -> Option<String> {
        let rows = ipv4_default_route_rows()?;
        if rows.is_empty() {
            return None;
        }
        let mut defaults: Vec<String> = rows
            .into_iter()
            .map(|(if_index, gateway, metric)| format!("if{if_index}:gw{gateway}:metric{metric}"))
            .collect();
        defaults.sort();
        Some(defaults.join(","))
    }

    pub(super) fn resolve_network_availability(
        rows: Option<Vec<(u32, Ipv4Addr, u32)>>,
        excluded: InterfaceIndex,
        ipv6_available: bool,
    ) -> Option<bool> {
        let excluded_index = match excluded {
            InterfaceIndex::Found(index) => Some(index),
            InterfaceIndex::Absent => None,
            InterfaceIndex::Error => return None,
        };
        let Some(rows) = rows else {
            return if ipv6_available { Some(true) } else { None };
        };
        let physical_ipv4 = rows
            .iter()
            .any(|(if_index, _, _)| Some(*if_index) != excluded_index);
        Some(physical_ipv4 || ipv6_available)
    }

    pub(super) fn physical_network_available(interface_name: &str) -> Option<bool> {
        resolve_network_availability(
            ipv4_default_route_rows(),
            interface_index(interface_name),
            super::ipv6_route_source().is_some(),
        )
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

pub fn physical_network_available(tun_interface_name: &str) -> Option<bool> {
    #[cfg(windows)]
    {
        windows::physical_network_available(tun_interface_name)
    }
    #[cfg(not(windows))]
    {
        let _ = tun_interface_name;
        Some(true)
    }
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

pub fn next_watch_delay(stable_ticks: u32) -> std::time::Duration {
    const BASE_SECS: u64 = 30;
    const MAX_SECS: u64 = 300;
    let factor = 1u64 << stable_ticks.min(4);
    std::time::Duration::from_secs(BASE_SECS.saturating_mul(factor).min(MAX_SECS))
}

pub fn next_recovery_retry_delay(failures: u32) -> std::time::Duration {
    const RETRY_STEPS_SECS: [u64; 6] = [5, 10, 15, 20, 25, 30];
    let index = (failures as usize).min(RETRY_STEPS_SECS.len() - 1);
    std::time::Duration::from_secs(RETRY_STEPS_SECS[index])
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
    fn recovery_retry_backoff_is_bounded() {
        assert_eq!(next_recovery_retry_delay(0), Duration::from_secs(5));
        assert_eq!(next_recovery_retry_delay(1), Duration::from_secs(10));
        assert_eq!(next_recovery_retry_delay(2), Duration::from_secs(15));
        assert_eq!(next_recovery_retry_delay(5), Duration::from_secs(30));
        assert_eq!(next_recovery_retry_delay(u32::MAX), Duration::from_secs(30));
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

    #[cfg(windows)]
    #[test]
    fn missing_interface_alias_is_classified_as_absent() {
        assert_eq!(
            windows::interface_index("__clash_edge_no_such_interface__"),
            windows::InterfaceIndex::Absent
        );
    }

    #[cfg(windows)]
    #[test]
    fn physical_route_detection_ignores_tun_default_route() {
        use std::net::Ipv4Addr;
        use windows::InterfaceIndex;
        let tun = (38, Ipv4Addr::new(198, 18, 0, 2), 0);
        let physical = (11, Ipv4Addr::new(172, 20, 10, 1), 35);
        assert_eq!(
            windows::resolve_network_availability(
                Some(vec![tun]),
                InterfaceIndex::Found(38),
                false
            ),
            Some(false)
        );
        assert_eq!(
            windows::resolve_network_availability(
                Some(vec![tun, physical]),
                InterfaceIndex::Found(38),
                false
            ),
            Some(true)
        );
        assert_eq!(
            windows::resolve_network_availability(
                Some(vec![tun, physical]),
                InterfaceIndex::Error,
                true
            ),
            None
        );
        assert_eq!(
            windows::resolve_network_availability(Some(vec![tun]), InterfaceIndex::Error, false),
            None
        );
        assert_eq!(
            windows::resolve_network_availability(None, InterfaceIndex::Found(38), false),
            None
        );
        assert_eq!(
            windows::resolve_network_availability(
                Some(vec![(11, Ipv4Addr::UNSPECIFIED, 35)]),
                InterfaceIndex::Found(38),
                false
            ),
            Some(true)
        );
        assert_eq!(
            windows::resolve_network_availability(Some(vec![tun]), InterfaceIndex::Found(38), true),
            Some(true)
        );
    }
}
