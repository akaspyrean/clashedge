//! Authenticode publisher verification for staged Windows binaries.
//!
//! Replaces `Get-AuthenticodeSignature` from the old PowerShell asset script:
//! the signature must be intact and the signer's certificate readable. The
//! SHA256 pin in `assets.lock.json` is the primary trust anchor; this is
//! defense in depth against a compromised upstream URL/hash pair.

#![cfg(windows)]

use anyhow::{bail, Result};
use std::path::Path;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Security::Cryptography::CERT_NAME_SIMPLE_DISPLAY_TYPE;
use windows_sys::Win32::Security::WinTrust::{
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};

/// `CERT_E_UNTRUSTEDROOT`: the signature is intact but the chain ends at a
/// self-signed release certificate, which stock runners do not trust.
const CERT_E_UNTRUSTEDROOT: u32 = 0x800B_0109;

fn wide(value: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Runs WinVerifyTrust on `path` and returns `(status, signer subject)`.
/// The verification state is always released.
fn verify(path: &Path) -> (i32, Option<String>) {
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

        // Readable for a fully valid signature and for an intact signature whose
        // chain ends at an untrusted (self-signed) release certificate.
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
        let subject = if cert.is_null() || (*cert).pCert.is_null() {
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
        };

        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            hwnd,
            &mut action,
            &mut data as *mut _ as *mut core::ffi::c_void,
        );
        (status, subject)
    }
}

/// Strict check: the signature must verify with no error.
pub fn signer_subject(path: &Path) -> Result<String> {
    match verify(path) {
        (0, Some(subject)) => Ok(subject),
        (0, None) => bail!("Authenticode signature verified but signer name is unavailable"),
        (code, _) => bail!("Authenticode verification failed (WinVerifyTrust 0x{code:08x})"),
    }
}

/// Same, but tolerates a self-signed certificate that the runner does not
/// trust (the historical launcher accepted this for local release certs).
pub fn signer_subject_allow_untrusted(path: &Path) -> Result<String> {
    match verify(path) {
        (0, Some(subject)) => Ok(subject),
        (status, Some(subject)) if status as u32 == CERT_E_UNTRUSTEDROOT => Ok(subject),
        (status, None) if status as u32 == CERT_E_UNTRUSTEDROOT => {
            bail!("Authenticode signature is intact but the signer certificate is unavailable")
        }
        (0, None) => bail!("Authenticode signature verified but signer name is unavailable"),
        (code, _) => bail!("Authenticode verification failed (WinVerifyTrust 0x{code:08x})"),
    }
}
