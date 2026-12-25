//! (including a crash where no exit handler runs), so a killed app can never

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

pub fn prepare_core_job() {
    #[cfg(windows)]
    {
        let _ = core_job();
    }
}

/// abnormal-exit guarantee, not the only ownership mechanism, and refusing to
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
