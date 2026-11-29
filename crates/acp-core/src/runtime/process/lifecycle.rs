//! Backend-neutral child process ownership and termination.

use crate::runtime::ShutdownSignal;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

/// Compatibility helper retained for ACP transport modules that still report
/// protocol errors as `std::io::Error`.
pub(crate) fn io_other(message: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(message.to_string())
}

/// Shared child handle used by process monitors and [`ShutdownSignal`].
pub type SharedChild = Arc<Mutex<Option<Child>>>;

/// Give a managed child its own process group on Unix.
///
/// Termination can then reap shell wrappers and their descendants rather than
/// only the direct child PID. This is a no-op on non-Unix platforms; Windows
/// descendant cleanup is provided by [`ChildGuard`]'s Job Object.
#[cfg(unix)]
pub fn configure_process_group(command: &mut Command) {
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                let pid = libc::getpid();
                if libc::setpgid(pid, pid) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Configure platform-specific process grouping for a managed child.
#[cfg(not(unix))]
pub fn configure_process_group(_command: &mut Command) {}

/// Owns a child process and terminates it on shutdown or drop.
///
/// On Windows the child is assigned to a kill-on-close Job Object so its
/// descendants are cleaned up with it. The shutdown registration is weak: the
/// guard remains the sole owner of the child handle.
pub struct ChildGuard {
    child: SharedChild,
    #[cfg(windows)]
    _job: Option<WindowsKillOnDropJob>,
}

impl ChildGuard {
    pub fn new(child: Child, shutdown_signal: ShutdownSignal) -> Self {
        #[cfg(windows)]
        let job = WindowsKillOnDropJob::for_child(&child).ok();
        let guard = Self {
            child: Arc::new(Mutex::new(Some(child))),
            #[cfg(windows)]
            _job: job,
        };
        shutdown_signal.register_agent_child(&guard.child);
        if shutdown_signal.is_requested() {
            let _ = kill_child_handle(&guard.child);
        }
        guard
    }

    /// Obtain the shared handle for an exit monitor.
    pub fn handle(&self) -> SharedChild {
        self.child.clone()
    }
}

#[cfg(windows)]
struct WindowsKillOnDropJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for WindowsKillOnDropJob {}

#[cfg(windows)]
impl WindowsKillOnDropJob {
    fn for_child(child: &Child) -> anyhow::Result<Self> {
        use std::mem::{size_of, zeroed};
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                anyhow::bail!("CreateJobObjectW failed");
            }

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set_ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &mut info as *mut _ as *mut _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if set_ok == 0 {
                CloseHandle(job);
                anyhow::bail!("SetInformationJobObject failed");
            }

            let process = child.as_raw_handle() as HANDLE;
            let assign_ok = AssignProcessToJobObject(job, process);
            if assign_ok == 0 {
                CloseHandle(job);
                anyhow::bail!("AssignProcessToJobObject failed");
            }

            Ok(Self(job))
        }
    }
}

#[cfg(windows)]
impl Drop for WindowsKillOnDropJob {
    fn drop(&mut self) {
        unsafe {
            let _ = windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = kill_child_handle(&self.child);
    }
}

/// Terminate a child and its owned process group, then reap the direct child.
///
/// Unix children receive TERM first and KILL after a short grace period. On
/// other platforms this kills the direct child; use [`ChildGuard`] on Windows
/// to include descendants through a Job Object.
pub fn kill_child_handle(child: &SharedChild) -> anyhow::Result<()> {
    let Ok(mut guard) = child.lock() else {
        return Ok(());
    };
    let Some(mut child) = guard.take() else {
        return Ok(());
    };

    match child.try_wait() {
        Ok(Some(_)) => {}
        Ok(None) => {
            terminate_child(&mut child);
            let _ = child.wait();
        }
        Err(_) => {
            terminate_child(&mut child);
            let _ = child.wait();
        }
    }
    Ok(())
}

#[cfg(unix)]
fn terminate_child(child: &mut Child) {
    let pid = child.id();
    signal_process_group_and_child(pid, "-TERM");
    for _ in 0..10 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    signal_process_group_and_child(pid, "-KILL");
    let _ = child.kill();
}

#[cfg(unix)]
fn signal_process_group_and_child(pid: u32, signal: &str) {
    let pid = pid.to_string();
    let process_group = format!("-{pid}");
    let _ = std::process::Command::new("kill")
        .args([signal, process_group.as_str()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let _ = std::process::Command::new("kill")
        .args([signal, pid.as_str()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn terminate_child(child: &mut Child) {
    let _ = child.kill();
}
