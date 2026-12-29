use std::path::Path;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HANDLE, NO_ERROR};
use windows_sys::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows_sys::Win32::System::Rpc::RPC_C_AUTHN_WINNT;

use crate::util::error::{Error, Result};

const PROVIDER_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee01);
const SUBLAYER_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee02);
const BLOCK_V4_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee10);
const BLOCK_V6_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee11);
const TUN_V4_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee12);
const TUN_V6_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee13);
const DNS_V4_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee14);
const DNS_V6_KEY: GUID = GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee15);
const DNS_PORT: u16 = 53;
const FWP_E_ALREADY_EXISTS: u32 = 0x8032_0009;
const FWP_E_FILTER_NOT_FOUND: u32 = 0x8032_0003;

const V4_LAN: [(u32, u32); 7] = [
    (0x0a00_0000, 0xff00_0000),
    (0xac10_0000, 0xfff0_0000),
    (0xc0a8_0000, 0xffff_0000),
    (0xa9fe_0000, 0xffff_0000),
    (0x7f00_0000, 0xff00_0000),
    (0xe000_0000, 0xf000_0000),
    (0xffff_ffff, 0xffff_ffff),
];

const V6_LAN: [([u8; 16], u8); 4] = [
    ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 128),
    ([0xfc, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 7),
    ([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 10),
    ([0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8),
];

struct Engine(HANDLE);

impl Engine {
    fn open() -> Result<Self> {
        let mut handle: HANDLE = std::ptr::null_mut();
        let status = unsafe {
            FwpmEngineOpen0(
                std::ptr::null(),
                RPC_C_AUTHN_WINNT,
                std::ptr::null(),
                std::ptr::null(),
                &mut handle,
            )
        };
        check(status)?;
        Ok(Self(handle))
    }

    fn transaction<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        check(unsafe { FwpmTransactionBegin0(self.0, 0) })?;
        match operation() {
            Ok(value) => match check(unsafe { FwpmTransactionCommit0(self.0) }) {
                Ok(()) => Ok(value),
                Err(error) => {
                    unsafe { FwpmTransactionAbort0(self.0) };
                    Err(error)
                }
            },
            Err(error) => {
                unsafe { FwpmTransactionAbort0(self.0) };
                Err(error)
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            FwpmEngineClose0(self.0);
        }
    }
}

fn check(status: u32) -> Result<()> {
    if status == NO_ERROR {
        Ok(())
    } else {
        Err(Error::Other(format!(
            "Windows Filtering Platform operation failed (0x{status:08x})"
        )))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn wide_equals(value: *const u16, expected: &str) -> bool {
    if value.is_null() {
        return false;
    }
    let mut length = 0usize;
    while length < 256 && *value.add(length) != 0 {
        length += 1;
    }
    length < 256 && String::from_utf16_lossy(std::slice::from_raw_parts(value, length)) == expected
}

fn ensure_provider(engine: HANDLE) -> Result<()> {
    let name = wide("ClashEdge Privacy Protection");
    let provider = FWPM_PROVIDER0 {
        providerKey: PROVIDER_KEY,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_ptr() as *mut u16,
            description: std::ptr::null_mut(),
        },
        flags: FWPM_PROVIDER_FLAG_PERSISTENT,
        ..Default::default()
    };
    let status = unsafe { FwpmProviderAdd0(engine, &provider, std::ptr::null_mut()) };
    if status == NO_ERROR {
        return Ok(());
    }
    if status != FWP_E_ALREADY_EXISTS {
        return check(status);
    }
    let mut existing = std::ptr::null_mut();
    check(unsafe { FwpmProviderGetByKey0(engine, &PROVIDER_KEY, &mut existing) })?;
    let matches = unsafe {
        !existing.is_null()
            && guid_eq((*existing).providerKey, PROVIDER_KEY)
            && wide_equals((*existing).displayData.name, "ClashEdge Privacy Protection")
            && (*existing).flags & FWPM_PROVIDER_FLAG_PERSISTENT != 0
    };
    let mut allocation = existing.cast();
    unsafe { FwpmFreeMemory0(&mut allocation) };
    if matches {
        Ok(())
    } else {
        Err(Error::Other(
            "The ClashEdge WFP provider key is owned by an unexpected object".to_string(),
        ))
    }
}

fn ensure_sublayer(engine: HANDLE) -> Result<()> {
    let name = wide("ClashEdge Kill Switch");
    let mut provider_key = PROVIDER_KEY;
    let sublayer = FWPM_SUBLAYER0 {
        subLayerKey: SUBLAYER_KEY,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_ptr() as *mut u16,
            description: std::ptr::null_mut(),
        },
        flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
        providerKey: &mut provider_key,
        weight: u16::MAX,
        ..Default::default()
    };
    let status = unsafe { FwpmSubLayerAdd0(engine, &sublayer, std::ptr::null_mut()) };
    if status == NO_ERROR {
        return Ok(());
    }
    if status != FWP_E_ALREADY_EXISTS {
        return check(status);
    }
    let mut existing = std::ptr::null_mut();
    check(unsafe { FwpmSubLayerGetByKey0(engine, &SUBLAYER_KEY, &mut existing) })?;
    let matches = unsafe {
        !existing.is_null()
            && guid_eq((*existing).subLayerKey, SUBLAYER_KEY)
            && !(*existing).providerKey.is_null()
            && guid_eq(*(*existing).providerKey, PROVIDER_KEY)
            && wide_equals((*existing).displayData.name, "ClashEdge Kill Switch")
            && (*existing).flags & FWPM_SUBLAYER_FLAG_PERSISTENT != 0
    };
    let mut allocation = existing.cast();
    unsafe { FwpmFreeMemory0(&mut allocation) };
    if matches {
        Ok(())
    } else {
        Err(Error::Other(
            "The ClashEdge WFP sublayer key is owned by an unexpected object".to_string(),
        ))
    }
}

fn filter_keys() -> Vec<GUID> {
    let mut keys = vec![BLOCK_V4_KEY, BLOCK_V6_KEY, DNS_V4_KEY, DNS_V6_KEY];
    for index in 0..V4_LAN.len() {
        keys.push(GUID::from_u128(
            0xa16ce6bd_d74b_46a6_9f6f_42c84244ee20 + index as u128,
        ));
    }
    for index in 0..V6_LAN.len() {
        keys.push(GUID::from_u128(
            0xa16ce6bd_d74b_46a6_9f6f_42c84244ee30 + index as u128,
        ));
    }
    keys
}

fn all_filter_keys() -> Vec<GUID> {
    let mut keys = filter_keys();
    keys.extend([TUN_V4_KEY, TUN_V6_KEY]);
    keys
}

unsafe fn existing_filter_is_owned(engine: HANDLE, key: &GUID) -> Result<bool> {
    let mut filter = std::ptr::null_mut();
    let status = FwpmFilterGetByKey0(engine, key, &mut filter);
    if status == FWP_E_FILTER_NOT_FOUND {
        return Ok(false);
    }
    check(status)?;
    let owned = !filter.is_null()
        && !(*filter).providerKey.is_null()
        && guid_eq(*(*filter).providerKey, PROVIDER_KEY);
    let mut allocation = filter.cast();
    FwpmFreeMemory0(&mut allocation);
    Ok(owned)
}

fn guid_eq(left: GUID, right: GUID) -> bool {
    left.data1 == right.data1
        && left.data2 == right.data2
        && left.data3 == right.data3
        && left.data4 == right.data4
}

unsafe fn remove_owned_filters(engine: HANDLE) -> Result<()> {
    for key in all_filter_keys() {
        if existing_filter_is_owned(engine, &key)? {
            check(FwpmFilterDeleteByKey0(engine, &key))?;
        }
    }
    Ok(())
}

pub fn has_owned_filters() -> Result<bool> {
    let engine = Engine::open()?;
    for key in all_filter_keys() {
        if unsafe { existing_filter_is_owned(engine.0, &key)? } {
            return Ok(true);
        }
    }
    Ok(false)
}

unsafe fn add_filter(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    conditions: &mut [FWPM_FILTER_CONDITION0],
    action_type: FWP_ACTION_TYPE,
    weight_value: u64,
    name_text: &str,
) -> Result<()> {
    let name = wide(name_text);
    let mut provider_key = PROVIDER_KEY;
    let mut weight = weight_value;
    let filter = FWPM_FILTER0 {
        filterKey: key,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_ptr() as *mut u16,
            description: std::ptr::null_mut(),
        },
        flags: FWPM_FILTER_FLAG_PERSISTENT,
        providerKey: &mut provider_key,
        layerKey: layer,
        subLayerKey: SUBLAYER_KEY,
        weight: FWP_VALUE0 {
            r#type: FWP_UINT64,
            Anonymous: FWP_VALUE0_0 {
                uint64: &mut weight,
            },
        },
        numFilterConditions: conditions.len() as u32,
        filterCondition: conditions.as_mut_ptr(),
        action: FWPM_ACTION0 {
            r#type: action_type,
            ..Default::default()
        },
        ..Default::default()
    };
    check(FwpmFilterAdd0(
        engine,
        &filter,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    ))
}

unsafe fn app_id(path: &Path) -> Result<*mut FWP_BYTE_BLOB> {
    let path = wide(&path.to_string_lossy());
    let mut blob = std::ptr::null_mut();
    check(FwpmGetAppIdFromFileName0(path.as_ptr(), &mut blob))?;
    if blob.is_null() {
        return Err(Error::Other(
            "Windows did not return an application identity for Mihomo".to_string(),
        ));
    }
    Ok(blob)
}

unsafe fn free_app_id(blob: *mut FWP_BYTE_BLOB) {
    let mut allocation = blob.cast();
    FwpmFreeMemory0(&mut allocation);
}

unsafe fn add_block_filter(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    app: *mut FWP_BYTE_BLOB,
    name: &str,
) -> Result<()> {
    let mut conditions = [FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_ALE_APP_ID,
        matchType: FWP_MATCH_NOT_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_BYTE_BLOB_TYPE,
            Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app },
        },
    }];
    add_filter(
        engine,
        key,
        layer,
        &mut conditions,
        FWP_ACTION_BLOCK,
        1,
        name,
    )
}

unsafe fn add_tun_permit_filter(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    tun_luid: u64,
    name: &str,
) -> Result<()> {
    let mut interface_value = tun_luid;
    let mut conditions = [FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_IP_LOCAL_INTERFACE,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_UINT64,
            Anonymous: FWP_CONDITION_VALUE0_0 {
                uint64: &mut interface_value,
            },
        },
    }];
    add_filter(
        engine,
        key,
        layer,
        &mut conditions,
        FWP_ACTION_PERMIT,
        u64::MAX,
        name,
    )
}

unsafe fn add_dns_block_filter(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    app: *mut FWP_BYTE_BLOB,
    name: &str,
) -> Result<()> {
    let mut conditions = [
        FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_APP_ID,
            matchType: FWP_MATCH_NOT_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_BYTE_BLOB_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: app },
            },
        },
        FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_IP_REMOTE_PORT,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT16,
                Anonymous: FWP_CONDITION_VALUE0_0 { uint16: DNS_PORT },
            },
        },
    ];
    add_filter(
        engine,
        key,
        layer,
        &mut conditions,
        FWP_ACTION_BLOCK,
        u64::MAX - 1,
        name,
    )
}

unsafe fn add_lan_filter(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    prefix: &FWP_V4_ADDR_AND_MASK,
    name: &str,
) -> Result<()> {
    let mut conditions = [FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_V4_ADDR_MASK,
            Anonymous: FWP_CONDITION_VALUE0_0 {
                v4AddrMask: prefix as *const _ as *mut _,
            },
        },
    }];
    add_filter(
        engine,
        key,
        layer,
        &mut conditions,
        FWP_ACTION_PERMIT,
        u64::MAX - 2,
        name,
    )
}

unsafe fn add_lan_filter_v6(
    engine: HANDLE,
    key: GUID,
    layer: GUID,
    prefix: &FWP_V6_ADDR_AND_MASK,
    name: &str,
) -> Result<()> {
    let mut conditions = [FWPM_FILTER_CONDITION0 {
        fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
        matchType: FWP_MATCH_EQUAL,
        conditionValue: FWP_CONDITION_VALUE0 {
            r#type: FWP_V6_ADDR_MASK,
            Anonymous: FWP_CONDITION_VALUE0_0 {
                v6AddrMask: prefix as *const _ as *mut _,
            },
        },
    }];
    add_filter(
        engine,
        key,
        layer,
        &mut conditions,
        FWP_ACTION_PERMIT,
        u64::MAX - 2,
        name,
    )
}

pub fn install(mihomo_path: &Path, tun_luid: Option<u64>) -> Result<()> {
    if !crate::util::elevation::is_elevated() {
        return Err(Error::Other(
            "Administrator permission is required to install Windows traffic protection"
                .to_string(),
        ));
    }
    let engine = Engine::open()?;
    engine.transaction(|| unsafe {
        ensure_provider(engine.0)?;
        ensure_sublayer(engine.0)?;
        remove_owned_filters(engine.0)?;
        let app = app_id(mihomo_path)?;
        let result = (|| {
            add_block_filter(
                engine.0,
                BLOCK_V4_KEY,
                FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                app,
                "Block unprotected IPv4 connections",
            )?;
            add_block_filter(
                engine.0,
                BLOCK_V6_KEY,
                FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                app,
                "Block unprotected IPv6 connections",
            )?;
            add_dns_block_filter(
                engine.0,
                DNS_V4_KEY,
                FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                app,
                "Block direct IPv4 DNS outside Mihomo TUN",
            )?;
            add_dns_block_filter(
                engine.0,
                DNS_V6_KEY,
                FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                app,
                "Block direct IPv6 DNS outside Mihomo TUN",
            )?;
            if let Some(tun_luid) = tun_luid {
                add_tun_permit_filter(
                    engine.0,
                    TUN_V4_KEY,
                    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                    tun_luid,
                    "Allow IPv4 traffic routed through Mihomo TUN",
                )?;
                add_tun_permit_filter(
                    engine.0,
                    TUN_V6_KEY,
                    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                    tun_luid,
                    "Allow IPv6 traffic routed through Mihomo TUN",
                )?;
            }
            for (index, (addr, mask)) in V4_LAN.iter().copied().enumerate() {
                let prefix = FWP_V4_ADDR_AND_MASK { addr, mask };
                add_lan_filter(
                    engine.0,
                    GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee20 + index as u128),
                    FWPM_LAYER_ALE_AUTH_CONNECT_V4,
                    &prefix,
                    "Allow local IPv4 network traffic",
                )?;
            }
            for (index, (addr, prefix_length)) in V6_LAN.iter().copied().enumerate() {
                let prefix = FWP_V6_ADDR_AND_MASK {
                    addr,
                    prefixLength: prefix_length,
                };
                add_lan_filter_v6(
                    engine.0,
                    GUID::from_u128(0xa16ce6bd_d74b_46a6_9f6f_42c84244ee30 + index as u128),
                    FWPM_LAYER_ALE_AUTH_CONNECT_V6,
                    &prefix,
                    "Allow local IPv6 network traffic",
                )?;
            }
            Ok(())
        })();
        free_app_id(app);
        result
    })
}

pub fn remove() -> Result<()> {
    if !crate::util::elevation::is_elevated() {
        return Err(Error::Other(
            "Administrator permission is required to remove Windows traffic protection".to_string(),
        ));
    }
    let engine = Engine::open()?;
    engine.transaction(|| unsafe {
        remove_owned_filters(engine.0)?;
        Ok(())
    })
}

pub fn is_installed() -> Result<bool> {
    let engine = Engine::open()?;
    for key in filter_keys() {
        if !unsafe { existing_filter_is_owned(engine.0, &key)? } {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_keys_are_unique_and_cover_ipv4_ipv6_and_lan_exceptions() {
        let keys = all_filter_keys();
        let mut unique = keys.clone();
        unique.sort_by_key(|key| (key.data1, key.data2, key.data3, key.data4));
        unique.dedup_by(|left, right| guid_eq(*left, *right));

        assert_eq!(keys.len(), 6 + V4_LAN.len() + V6_LAN.len());
        assert_eq!(unique.len(), keys.len());
        assert_eq!(keys[0].data4[7], 0x10);
        assert_eq!(keys[1].data4[7], 0x11);
        assert_eq!(keys[2].data4[7], 0x14);
        assert_eq!(keys[3].data4[7], 0x15);
        assert_eq!(keys[4].data4[7], 0x20);
    }

    #[test]
    fn lan_exception_ranges_are_private_or_local_only() {
        assert!(V4_LAN.contains(&(0x0a00_0000, 0xff00_0000)));
        assert!(V4_LAN.contains(&(0xac10_0000, 0xfff0_0000)));
        assert!(V4_LAN.contains(&(0xc0a8_0000, 0xffff_0000)));
        assert!(V4_LAN.contains(&(0xa9fe_0000, 0xffff_0000)));
        assert!(V6_LAN
            .iter()
            .any(|(address, prefix)| address[0] == 0xfc && *prefix == 7));
        assert!(V6_LAN
            .iter()
            .any(|(address, prefix)| address[0] == 0xfe && *prefix == 10));
    }
}
