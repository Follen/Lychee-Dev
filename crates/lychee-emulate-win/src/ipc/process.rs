use super::*;
use std::{ffi::OsString, os::windows::process::ExitStatusExt, path::Path, process::ExitStatus};
use windows_sys::Win32::System::JobObjects::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub creation_time: u64,
}
impl ProcessIdentity {
    pub fn get(pid: u32) -> io::Result<Self> {
        unsafe {
            let process = owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
            Self::from_handle(pid, process.as_raw_handle())
        }
    }
    fn from_handle(pid: u32, h: HANDLE) -> io::Result<Self> {
        unsafe {
            let mut times: [FILETIME; 4] = std::mem::zeroed();
            let [birth, exit, kernel, user] = &mut times;
            check(GetProcessTimes(h, birth, exit, kernel, user))?;
            Ok(Self {
                pid,
                creation_time: (u64::from(birth.dwHighDateTime) << 32)
                    | u64::from(birth.dwLowDateTime),
            })
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnMode {
    Foreground,
    Detached,
}
pub struct SpawnedHost {
    pub identity: ProcessIdentity,
    process: OwnedHandle,
    _job: Option<OwnedHandle>,
}
impl SpawnedHost {
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        unsafe {
            if WaitForSingleObject(self.process.as_raw_handle(), 0)
                == windows_sys::Win32::Foundation::WAIT_TIMEOUT
            {
                return Ok(None);
            }
        }
        self.wait().map(Some)
    }
    pub fn terminate(&self) -> io::Result<()> {
        unsafe { check(TerminateProcess(self.process.as_raw_handle(), 1)) }
    }
    pub fn wait(&self) -> io::Result<ExitStatus> {
        unsafe {
            if WaitForSingleObject(self.process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0 {
                return Err(io::Error::last_os_error());
            }
            let mut code = 0;
            check(GetExitCodeProcess(self.process.as_raw_handle(), &mut code))?;
            Ok(ExitStatus::from_raw(code))
        }
    }
}
fn quote(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut out = vec![34];
    let mut slashes = 0;
    for unit in value.encode_wide() {
        if unit == 0 {
            return Err(bad("NUL in command line"));
        }
        if unit == 92 {
            slashes += 1;
            continue;
        }
        let n = if unit == 34 { slashes * 2 + 1 } else { slashes };
        out.extend(std::iter::repeat_n(92, n));
        slashes = 0;
        out.push(unit);
    }
    out.extend(std::iter::repeat_n(92, 2 * slashes));
    out.push(34);
    Ok(out)
}
pub fn spawn_host(
    executable: &Path,
    args: &[OsString],
    mode: SpawnMode,
) -> io::Result<SpawnedHost> {
    let executable = executable.canonicalize()?;
    let app = wide(executable.as_os_str());
    let mut cmd = quote(executable.as_os_str())?;
    for arg in args {
        cmd.push(32);
        cmd.extend(quote(arg)?);
    }
    cmd.push(0);
    unsafe {
        let job = if mode == SpawnMode::Foreground {
            let h = owned(CreateJobObjectW(null(), null()))?;
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            check(SetInformationJobObject(
                h.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ))?;
            Some(h)
        } else {
            None
        };
        let mut info: PROCESS_INFORMATION = std::mem::zeroed();
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        startup.cb = size_of::<STARTUPINFOW>() as u32;
        let flags = CREATE_SUSPENDED
            | if mode == SpawnMode::Detached {
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
            } else {
                0
            };
        check(CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            null(),
            null(),
            &startup,
            &mut info,
        ))?;
        let process = owned(info.hProcess)?;
        let thread = owned(info.hThread)?;
        let start = || {
            if let Some(job) = &job {
                check(AssignProcessToJobObject(
                    job.as_raw_handle(),
                    process.as_raw_handle(),
                ))?;
            }
            let id = ProcessIdentity::from_handle(info.dwProcessId, process.as_raw_handle())?;
            if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(id)
        };
        match start() {
            Ok(identity) => Ok(SpawnedHost {
                identity,
                process,
                _job: job,
            }),
            Err(e) => {
                TerminateProcess(process.as_raw_handle(), 1);
                Err(e)
            }
        }
    }
}
