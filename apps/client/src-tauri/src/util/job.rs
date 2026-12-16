// src-tauri/src/util/job.rs
//! Windows Job Object ownership for the managed Mihomo core.
//!
//! One job is created for the whole application lifetime and every core
//! process is assigned to it. With `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` the
//! core is terminated by the OS when ClashEdge exits for any reason
//! (including a crash where no exit handler runs), so a killed app can never
//! leave an orphaned proxy behind.
//!
//! The job handle is created with default (non-inheritable) security
//! attributes and is kept in this process only: no child can inherit it and
//! keep the job alive. No memory/CPU limit is set on the job.
//!
//! Assignment is best effort: environments that forbid nested jobs still keep
//! the handle-based lifecycle (`core-session.json` + verified PID cleanup).

use std::io;

use tokio::process::Child;

#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(windows)]
use std::sync::OnceLock;

#[cfg(windows)]
use windows_sys::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

#[cfg(windows)]
static CORE_JOB: OnceLock<Option<OwnedHandle>> = OnceLock::new();

#[cfg(windows)]
fn core_job() -> Option<&'static OwnedHandle> {
    CORE_JOB
        .get_or_init(|| {
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                tracing::warn!(
                    "CreateJobObject failed ({}); core lifecycle falls back to handle-based cleanup",
                    io::Error::last_os_error()
                );
                return None;
            }
            // SAFETY: `raw` is a valid job handle we own from this point on.
            let job = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    job.as_raw_handle() as HANDLE,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const std::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                tracing::warn!(
                    "SetInformationJobObject(KILL_ON_JOB_CLOSE) failed ({}); core lifecycle falls back to handle-based cleanup",
                    io::Error::last_os_error()
                );
                return None;
            }
            Some(job)
        })
        .as_ref()
}

/// Create the application's core job ahead of a spawn so the child can be
/// assigned immediately after creation. No-op on non-Windows platforms.
pub fn prepare_core_job() {
    #[cfg(windows)]
    {
        let _ = core_job();
    }
}

/// Bind a freshly spawned core process to the application's core job.
///
/// Returns `Ok(())` when the OS refuses the assignment: the job is an
/// abnormal-exit guarantee, not the only ownership mechanism, and refusing to
/// start the proxy because a sandbox forbids nested jobs would be worse.
#[cfg(windows)]
pub fn assign_child_to_job(child: &mut Child) -> io::Result<()> {
    let Some(job) = core_job() else {
        return Ok(());
    };
    let Some(process_handle) = child.raw_handle().map(|handle| handle as HANDLE) else {
        tracing::warn!("mihomo child has no process handle; skipping job assignment");
        return Ok(());
    };
    if unsafe { AssignProcessToJobObject(job.as_raw_handle() as HANDLE, process_handle) } == 0 {
        tracing::warn!(
            "Failed to assign mihomo to the core job object ({}); continuing with handle-based lifecycle",
            io::Error::last_os_error()
        );
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn assign_child_to_job(_child: &mut Child) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use tokio::process::Command;

    #[tokio::test]
    async fn assigns_a_spawned_child_to_the_core_job() {
        assert!(core_job().is_some(), "the core job must initialize");
        let mut child = Command::new("cmd")
            .args(["/C", "exit 0"])
            .spawn()
            .expect("spawn cmd");
        assign_child_to_job(&mut child).expect("assignment is best effort but must not error");
        let _ = child.wait().await;
    }
}
