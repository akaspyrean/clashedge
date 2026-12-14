//! Windows platform primitives for the portable launcher.
//!
//! Only the launcher needs these: junctions, the package-root mutex, process
//! inspection and durable file replacement. They are deliberately kept out of
//! the shared core (which stays platform-independent).

#![cfg(windows)]

use anyhow::{bail, Context, Result};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, MoveFileExW, ReplaceFileW, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, OPEN_EXISTING,
    REPLACEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex, WaitForSingleObject,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONWARNING, MB_OK,
};

const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const SYNCHRONIZE: u32 = 0x0010_0000;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

/// RAII wrapper for a Win32 handle (`HANDLE` is a pointer in windows-sys 0.61).
pub(crate) struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    fn is_valid(&self) -> bool {
        !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn wide_str(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn last_error(context: &str) -> anyhow::Error {
    anyhow::Error::new(std::io::Error::last_os_error()).context(context.to_string())
}

/// Normalizes a junction target for comparison: drops the NT object-manager
/// prefixes and trailing separators, then makes the path absolute.
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\??\")
        .or_else(|| raw.strip_prefix(r"\\?\"))
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf());
    let absolute = std::path::absolute(&stripped).unwrap_or(stripped);
    let s = absolute.to_string_lossy();
    PathBuf::from(s.trim_end_matches(['\\', '/']).to_string())
}

/// Reads the target of a directory junction. Returns `None` when the path is
/// missing, not a reparse point, or not a mount-point junction.
pub(crate) fn junction_target(path: &Path) -> Option<PathBuf> {
    let name = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    let handle = OwnedHandle(handle);
    if !handle.is_valid() {
        return None;
    }
    let mut buffer = [0u8; 16 * 1024];
    let mut returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 || returned < 16 {
        return None;
    }
    let tag = u32::from_le_bytes(buffer[0..4].try_into().ok()?);
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return None;
    }
    let substitute_offset = u16::from_le_bytes(buffer[8..10].try_into().ok()?) as usize;
    let substitute_length = u16::from_le_bytes(buffer[10..12].try_into().ok()?) as usize;
    let start = 16 + substitute_offset;
    let end = start + substitute_length;
    if end > returned as usize || end > buffer.len() || !substitute_length.is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = buffer[start..end]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(PathBuf::from(OsString::from_wide(&units)))
}

/// Creates a directory junction (mount-point reparse tag) without `mklink`,
/// which would expand `%VAR%` inside the path. The link directory must exist
/// and be empty.
pub(crate) fn create_junction(link: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)
        .with_context(|| format!("create junction target {}", target.display()))?;
    std::fs::create_dir_all(link)
        .with_context(|| format!("create junction link {}", link.display()))?;

    let target = std::path::absolute(target)?;
    let target_text = target.to_string_lossy().into_owned();
    let target = target_text.trim_end_matches(['\\', '/']);
    let substitute: Vec<u16> = OsStr::new(&format!(r"\??\{target}"))
        .encode_wide()
        .collect();
    let print: Vec<u16> = OsStr::new(target).encode_wide().collect();

    let path_buffer_len = substitute.len() * 2 + 2 + print.len() * 2 + 2;
    let data_len = 8 + path_buffer_len;
    let mut buffer = vec![0u8; 8 + data_len];
    buffer[0..4].copy_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buffer[4..6].copy_from_slice(&(data_len as u16).to_le_bytes());
    buffer[8..10].copy_from_slice(&0u16.to_le_bytes());
    buffer[10..12].copy_from_slice(&((substitute.len() * 2) as u16).to_le_bytes());
    buffer[12..14].copy_from_slice(&(((substitute.len() + 1) * 2) as u16).to_le_bytes());
    buffer[14..16].copy_from_slice(&((print.len() * 2) as u16).to_le_bytes());
    for (i, unit) in substitute.iter().enumerate() {
        buffer[16 + i * 2..18 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let print_start = 16 + substitute.len() * 2 + 2;
    for (i, unit) in print.iter().enumerate() {
        buffer[print_start + i * 2..print_start + i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }

    let name = wide(link.as_os_str());
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    let handle = OwnedHandle(handle);
    if !handle.is_valid() {
        return Err(last_error("open junction directory for writing"));
    }
    let mut returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(last_error("set junction reparse point"));
    }
    if !link.is_dir() {
        bail!("junction was not created: {}", link.display());
    }
    Ok(())
}

/// Flushes directory entries (rename/create results) to disk. Best effort:
/// filesystems or permissions that refuse the handle are silently skipped.
pub(crate) fn flush_directory(directory: &Path) {
    let name = wide(directory.as_os_str());
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    let handle = OwnedHandle(handle);
    if handle.is_valid() {
        unsafe { FlushFileBuffers(handle.0) };
    }
}

/// Durable atomic replace: `ReplaceFileW` keeps the destination present at
/// every instant; falls back to delete+rename on filesystems without replace
/// support (the journal is content-flushed first either way).
pub(crate) fn replace_file(
    replacement: &Path,
    destination: &Path,
    backup: Option<&Path>,
) -> Result<()> {
    let replacement_w = wide(replacement.as_os_str());
    let destination_w = wide(destination.as_os_str());
    let backup_w = backup.map(|p| wide(p.as_os_str()));
    let ok = unsafe {
        ReplaceFileW(
            destination_w.as_ptr(),
            replacement_w.as_ptr(),
            backup_w.as_ref().map_or(ptr::null(), |b| b.as_ptr()),
            REPLACEFILE_WRITE_THROUGH,
            ptr::null(),
            ptr::null(),
        )
    };
    if ok != 0 {
        return Ok(());
    }
    // Non-NTFS or unsupported replace: fall back to a rename that overwrites.
    move_file(replacement, destination, true)
}

/// `MoveFileExW` with write-through; optionally overwrites an existing target.
pub(crate) fn move_file(source: &Path, destination: &Path, replace: bool) -> Result<()> {
    let source_w = wide(source.as_os_str());
    let destination_w = wide(destination.as_os_str());
    let flags = MOVEFILE_WRITE_THROUGH
        | if replace {
            MOVEFILE_REPLACE_EXISTING
        } else {
            0
        };
    let ok = unsafe { MoveFileExW(source_w.as_ptr(), destination_w.as_ptr(), flags) };
    if ok == 0 {
        return Err(last_error(&format!(
            "move {} -> {}",
            source.display(),
            destination.display()
        )));
    }
    Ok(())
}

/// Opens a file with read access only and `FILE_SHARE_READ` (no writers), so a
/// local attacker cannot swap the staged ZIP between hash check and extraction.
pub(crate) fn open_read_locked(path: &Path) -> Result<File> {
    let name = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    let handle = OwnedHandle(handle);
    if !handle.is_valid() {
        return Err(last_error(&format!("open {} for reading", path.display())));
    }
    let raw = handle.0 as RawHandle;
    std::mem::forget(handle);
    Ok(unsafe { File::from_raw_handle(raw) })
}

/// Package-root mutex: the same name derivation as the historical launcher so
/// an old and a new launcher never mutate one package at the same time.
pub(crate) struct LauncherGate {
    handle: Option<OwnedHandle>,
    held: bool,
}

impl LauncherGate {
    pub(crate) fn held(&self) -> bool {
        self.held
    }
}

impl Drop for LauncherGate {
    fn drop(&mut self) {
        if self.held {
            unsafe { ReleaseMutex(self.handle.as_ref().unwrap().0) };
        }
    }
}

pub(crate) fn acquire_launcher_gate(root: &Path, timeout_ms: u32) -> LauncherGate {
    use sha2::{Digest, Sha256};
    let full = std::path::absolute(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .to_lowercase();
    let digest = Sha256::digest(full.as_bytes());
    let key: String = digest[..8].iter().map(|b| format!("{b:02X}")).collect();
    let name = wide_str(&format!(r"Local\ClashEdge.Launcher.{key}"));
    let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return LauncherGate {
            handle: None,
            held: false,
        };
    }
    let handle = OwnedHandle(handle);
    let result = unsafe { WaitForSingleObject(handle.0, timeout_ms) };
    let held = result == WAIT_OBJECT_0 || result == WAIT_ABANDONED;
    LauncherGate {
        handle: Some(handle),
        held,
    }
}

/// Full image path of a process, readable even for elevated processes.
fn process_image_path(pid: u32) -> Option<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    let handle = OwnedHandle(handle);
    if !handle.is_valid() {
        return None;
    }
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle.0, 0, buffer.as_mut_ptr(), &mut size) };
    if ok == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..size as usize])))
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    let normalize = |p: &Path| {
        std::path::absolute(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_lowercase()
    };
    normalize(a) == normalize(b)
}

/// Whether the inner application at `inner_exe` is currently running.
/// Excludes this launcher process and compares the real image path, so another
/// ClashEdge in a different directory does not block this package.
pub(crate) fn is_inner_app_running(inner_exe: &Path) -> bool {
    let self_pid = std::process::id();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let snapshot = OwnedHandle(snapshot);
    if !snapshot.is_valid() {
        return false;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while ok != 0 {
        let pid = entry.th32ProcessID;
        if pid != self_pid {
            if let Some(path) = process_image_path(pid) {
                if paths_equal(&path, inner_exe) {
                    return true;
                }
            }
        }
        ok = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    false
}

/// Waits (bounded) for a process to exit; `--wait-pid` uses this so an in-app
/// "restart and install" never swaps files under a live process.
pub(crate) fn wait_for_pid(pid: u32, timeout_ms: u32) {
    let handle = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
    let handle = OwnedHandle(handle);
    if !handle.is_valid() {
        return; // already exited
    }
    unsafe { WaitForSingleObject(handle.0, timeout_ms) };
}

/// Blocking message box for user-visible errors in interactive launches.
pub(crate) fn message_box(text: &str, caption: &str, warning: bool) {
    let text = wide_str(text);
    let caption = wide_str(caption);
    let flags = MB_OK
        | if warning {
            MB_ICONWARNING
        } else {
            MB_ICONERROR
        };
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), caption.as_ptr(), flags) };
}

/// Last Win32 error as a readable string (used in test diagnostics).
#[allow(dead_code)]
pub(crate) fn last_error_message() -> String {
    std::io::Error::from_raw_os_error(unsafe { GetLastError() } as i32).to_string()
}
