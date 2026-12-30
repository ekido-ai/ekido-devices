//! Starts and stops kit PowerShell processes inside a Windows Job Object.
//! Only processes spawned by this app are ever stopped — never by program name.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Owns the currently running kit process and its kernel Job Object (if on Windows).
pub struct ProcessHandle {
    child: Child,
    #[cfg(windows)]
    job: JobObject,
}

impl ProcessHandle {
    /// Terminates this spawned process and all of its descendants, then reaps the child.
    pub fn stop_tree(&mut self) {
        #[cfg(windows)]
        {
            self.job.terminate();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn try_wait(&mut self) -> Option<std::process::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }
}

#[cfg(windows)]
pub(crate) struct JobObject {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
unsafe impl Send for JobObject {}
#[cfg(windows)]
unsafe impl Sync for JobObject {}

#[cfg(windows)]
impl JobObject {
    pub(crate) fn new() -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const _) as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                windows_sys::Win32::Foundation::CloseHandle(handle);
                return None;
            }
            Some(Self { handle })
        }
    }

    pub(crate) fn assign(&self, child: &Child) -> bool {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        unsafe {
            let raw = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
            AssignProcessToJobObject(self.handle, raw) != 0
        }
    }

    pub(crate) fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            let _ = TerminateJobObject(self.handle, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for JobObject {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub fn powershell_path() -> PathBuf {
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let candidate = PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            if candidate.is_file() {
                return candidate;
            }
        }
        PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
    } else {
        PathBuf::from("pwsh")
    }
}

/// Spawns a kit `.ps1` script without a console window and streams stdout/stderr lines.
pub fn spawn_ps1<F>(
    script: &Path,
    working_dir: &Path,
    extra_args: &[String],
    on_line: F,
) -> Result<ProcessHandle, String>
where
    F: Fn(&str) + Send + Sync + 'static,
{
    let mut cmd = Command::new(powershell_path());
    cmd.arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-ExecutionPolicy")
        .arg("Bypass")
        .arg("-File")
        .arg(script)
        .args(extra_args)
        .current_dir(working_dir)
        // The kit's Python writes to a pipe here: send each line at once, as UTF-8.
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    // Create the Job Object before starting PowerShell so no failure before job setup can orphan it.
    #[cfg(windows)]
    let job = JobObject::new().ok_or_else(|| "Could not create Windows Job Object.".to_string())?;

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {}: {e}", script.display()))?;

    // Without the job, stopping would leave Python running on the GPU.
    #[cfg(windows)]
    if !job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Could not take control of the kit process.".to_string());
    }

    let cb = Arc::new(on_line);
    if let Some(stdout) = child.stdout.take() {
        let cb = Arc::clone(&cb);
        thread::spawn(move || for_each_line(stdout, |line| cb(line)));
    }
    if let Some(stderr) = child.stderr.take() {
        let cb = Arc::clone(&cb);
        thread::spawn(move || for_each_line(stderr, |line| cb(line)));
    }

    Ok(ProcessHandle {
        child,
        #[cfg(windows)]
        job,
    })
}

/// Reads to the end of the pipe. A line that isn't UTF-8 is kept with replacement marks: giving up
/// on it would close the pipe and break the script that is writing to it.
fn for_each_line(pipe: impl Read, mut on_line: impl FnMut(&str)) {
    for chunk in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
        on_line(String::from_utf8_lossy(&chunk).trim_end_matches('\r'));
    }
}

/// Shared holder for at most one active spawned kit process (setup or join).
#[derive(Clone, Default)]
pub struct ActiveProcess {
    inner: Arc<Mutex<Option<ProcessHandle>>>,
}

impl ActiveProcess {
    pub fn set(&self, handle: ProcessHandle) {
        let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut old) = slot.take() {
            old.stop_tree();
        }
        *slot = Some(handle);
    }

    pub fn stop(&self) {
        let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut handle) = slot.take() {
            handle.stop_tree();
        }
    }

    pub fn is_running(&self) -> bool {
        let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handle) = slot.as_mut() {
            if handle.try_wait().is_some() {
                *slot = None;
                return false;
            }
            return true;
        }
        false
    }

    /// Returns the exit code if the process has exited, clearing the slot.
    pub fn take_if_exited(&self) -> Option<Option<i32>> {
        let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let exited = slot.as_mut()?.try_wait()?;
        *slot = None;
        Some(exited.code())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_reading_after_bytes_that_are_not_utf8() {
        let mut lines = Vec::new();
        for_each_line(&b"one\r\nbad \xff byte\nlast"[..], |line| {
            lines.push(line.to_string())
        });
        assert_eq!(lines, ["one", "bad \u{fffd} byte", "last"]);
    }
}
