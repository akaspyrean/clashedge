//! Authenticode publisher verification for staged Windows binaries.
//!
//! Replaces `Get-AuthenticodeSignature` from the old PowerShell asset script:
//! the signature must be valid and the signer's certificate subject must match
//! the expected publisher. The SHA256 pin in `assets.lock.json` is the primary
//! trust anchor; this is defense in depth against a compromised upstream
//! URL/hash pair.

#![cfg(windows)]

use anyhow::{bail, Result};
use std::path::Path;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Security::Cryptography::CERT_NAME_SIMPLE_DISPLAY_TYPE;
use windows_sys::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

fn wide(value: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Subject (simple display name) of the certificate that signed `path`.
pub fn signer_subject(path: &Path) -> Result<String> {
    let path_w = wide(path);
    unsafe {
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: path_w.as_ptr(),
            hFile: std::ptr::null_mut(),
            pgKnownSubject: std::ptr::null_mut(),
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            dwStateAction: WTD_STATEACTION_VERIFY,
            ..Default::default()
        };
        data.Anonymous.pFile = &mut file_info;
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let hwnd = INVALID_HANDLE_VALUE;
        let status = WinVerifyTrust(
            hwnd,
            &mut action,
            &mut data as *mut _ as *mut core::ffi::c_void,
        );

        let subject = if status == 0 {
            let provider = windows_sys::Win32::Security::WinTrust::WTHelperProvDataFromStateData(
                data.hWVTStateData,
            );
            let signer = if provider.is_null() {
                std::ptr::null_mut()
            } else {
                windows_sys::Win32::Security::WinTrust::WTHelperGetProvSignerFromChain(
                    provider, 0, 0, 0,
                )
            };
            let cert = if signer.is_null() {
                std::ptr::null_mut()
            } else {
                windows_sys::Win32::Security::WinTrust::WTHelperGetProvCertFromChain(signer, 0)
            };
            if cert.is_null() || (*cert).pCert.is_null() {
                None
            } else {
                let mut buffer = [0u16; 512];
                let len = windows_sys::Win32::Security::Cryptography::CertGetNameStringW(
                    (*cert).pCert,
                    CERT_NAME_SIMPLE_DISPLAY_TYPE,
                    0,
                    std::ptr::null(),
                    buffer.as_mut_ptr(),
                    buffer.len() as u32,
                );
                if len > 1 {
                    Some(String::from_utf16_lossy(&buffer[..(len - 1) as usize]))
                } else {
                    None
                }
            }
        } else {
            None
        };

        // Always release the verification state.
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            hwnd,
            &mut action,
            &mut data as *mut _ as *mut core::ffi::c_void,
        );

        match (status, subject) {
            (0, Some(subject)) => Ok(subject),
            (0, None) => bail!("Authenticode signature verified but signer name is unavailable"),
            (code, _) => bail!("Authenticode verification failed (WinVerifyTrust 0x{code:08x})"),
        }
    }
}
