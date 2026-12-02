use super::{InputDriver, KeyPressGuard, KeyboardGuard};
use crate::{
    invalid, pending,
    protocol::{AllowedKeyAction, Binding, WindowIdentity},
};
use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
    sync::{
        Mutex, TryLockError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, ERROR_SUCCESS, FILETIME, HANDLE, HWND, LPARAM,
        LRESULT, SetLastError, WPARAM,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetTickCount64,
        Threading::{
            GetCurrentThreadId, GetExitCodeProcess, GetProcessTimes, OpenProcess,
            PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, MAPVK_VK_TO_VSC, MapVirtualKeyW},
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, EnumWindows, GetMessageW, GetWindowThreadProcessId,
            HHOOK, IsWindow, IsWindowVisible, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,
            PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN,
            WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
        },
    },
};

/// Host Windows uptime used by the existing WoW mailbox clock.
pub fn windows_uptime() -> u64 {
    // SAFETY: No arguments or external memory.
    unsafe { GetTickCount64() }
}

/// A process handle pinned to one creation identity.
pub struct WindowsProcess(HANDLE);

impl WindowsProcess {
    pub(crate) fn open(pid: u32, access: u32) -> io::Result<Self> {
        if pid == 0 {
            return Err(invalid("invalid PID"));
        }
        // SAFETY: Requests the specified handle rights without inheriting the handle.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.0
    }

    fn creation_time(&self) -> io::Result<u64> {
        let (mut made, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: The handle is open and all four writable FILETIME buffers live through the call.
        if unsafe { GetProcessTimes(self.0, &mut made, &mut exited, &mut kernel, &mut user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((u64::from(made.dwHighDateTime) << 32) | u64::from(made.dwLowDateTime))
    }

    fn executable(&self) -> io::Result<PathBuf> {
        let mut path = vec![0_u16; 32768];
        let mut length = path.len() as u32;
        // SAFETY: Process handle and bounded UTF-16 output storage remain valid.
        if unsafe { QueryFullProcessImageNameW(self.0, 0, path.as_mut_ptr(), &mut length) } == 0 {
            return Err(io::Error::last_os_error());
        }
        PathBuf::from(OsString::from_wide(&path[..length as usize])).canonicalize()
    }

    fn active(&self) -> io::Result<bool> {
        let mut code = 0;
        // SAFETY: Open query handle and writable status storage.
        if unsafe { GetExitCodeProcess(self.0, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(code == 259)
    }

    pub(crate) fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
        let executable = target.executable.canonicalize()?;
        if !wow_executable(&executable)
            || !self.active()?
            || self.creation_time()? != target.creation_time
            || self.executable()? != executable
            || executable.parent() != Some(target.installation.canonicalize()?.as_path())
            || window_pid(hwnd(target)?)? != target.pid
        {
            return Err(invalid("process or window identity changed"));
        }
        Ok(())
    }
}
impl Drop for WindowsProcess {
    fn drop(&mut self) {
        // SAFETY: Owns this handle and closes it once.
        unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn process_liveness(target: &WindowIdentity) -> io::Result<bool> {
    match WindowsProcess::open(target.pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(process) => Ok(process.creation_time()? == target.creation_time && process.active()?),
        Err(error)
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) && target.pid != 0 =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn hwnd(target: &WindowIdentity) -> io::Result<HWND> {
    if target.hwnd == 0 || target.hwnd == 0xffff {
        return Err(invalid("missing or broadcast window handle"));
    }
    Ok(target.hwnd as usize as HWND)
}
fn window_pid(hwnd: HWND) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: HWND is an opaque handle and pid is writable.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if thread == 0 || pid == 0 {
        return Err(invalid("window unavailable"));
    }
    Ok(pid)
}

pub(crate) const WOW_EXECUTABLES: &[&str] = &[
    "Wow.exe",
    "WowClassic.exe",
    "WowB.exe",
    "WowT.exe",
    "WowClassicT.exe",
];

fn wow_executable(path: &Path) -> bool {
    path.file_name()
        .and_then(|part| part.to_str())
        .is_some_and(|name| {
            WOW_EXECUTABLES
                .iter()
                .any(|wow| name.eq_ignore_ascii_case(wow))
        })
}

pub(crate) fn discover_windows() -> io::Result<Vec<WindowIdentity>> {
    unsafe extern "system" fn collect(hwnd: HWND, state: LPARAM) -> i32 {
        // SAFETY: EnumWindows calls synchronously with the original vector pointer.
        let windows = unsafe { &mut *(state as *mut Vec<WindowIdentity>) };
        // SAFETY: EnumWindows supplied this opaque window handle.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let identity = (|| {
            let pid = window_pid(hwnd)?;
            let process = WindowsProcess::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            let executable = process.executable()?;
            if !wow_executable(&executable) {
                return Err(invalid("different executable"));
            }
            let installation = executable
                .parent()
                .ok_or_else(|| invalid("missing installation"))?
                .to_path_buf();
            Ok(WindowIdentity {
                installation,
                executable,
                pid,
                creation_time: process.creation_time()?,
                hwnd: hwnd as usize as u64,
            })
        })();
        if let Ok(identity) = identity {
            windows.push(identity);
        }
        // SAFETY: Clears any per-window OpenProcess/QueryFullProcessImageNameW error so a
        // subsequent zero return from EnumWindows is not misattributed to a skipped window.
        unsafe { SetLastError(ERROR_SUCCESS) };
        1
    }
    let mut windows = Vec::new();
    // SAFETY: Clears the thread last-error slot before EnumWindows and passes a live vector
    // pointer accessed only during the synchronous enumeration.
    let enumerated = unsafe {
        SetLastError(ERROR_SUCCESS);
        EnumWindows(
            Some(collect),
            &mut windows as *mut Vec<WindowIdentity> as LPARAM,
        )
    };
    let last_error = if enumerated == 0 {
        io::Error::last_os_error()
    } else {
        io::Error::from_raw_os_error(ERROR_SUCCESS as i32)
    };
    finish_enum_windows(enumerated, last_error, windows)
}

fn finish_enum_windows(
    enumerated: i32,
    last_error: io::Error,
    windows: Vec<WindowIdentity>,
) -> io::Result<Vec<WindowIdentity>> {
    if enumerated == 0 {
        // On Windows, EnumWindows can return 0 with ERROR_SUCCESS (0) in
        // headless/non-interactive desktops or when no top-level windows exist.
        // Because our callback always returns 1 and clears last error, a zero
        // Win32 error code means no failure occurred; any non-zero OS error
        // still propagates.
        if last_error.raw_os_error() == Some(ERROR_SUCCESS as i32) {
            return Ok(windows);
        }
        return Err(last_error);
    }
    Ok(windows)
}

static LAST_KEY: AtomicU64 = AtomicU64::new(0);
static HOOK_GATE: Mutex<()> = Mutex::new(());

unsafe extern "system" fn keyboard_callback(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == 0 {
        LAST_KEY.store(windows_uptime(), Ordering::Relaxed)
    }
    // SAFETY: Forwards the untouched hook event through the Windows hook chain.
    unsafe { CallNextHookEx(ptr::null_mut(), code, w, l) }
}

struct HookHandle(HHOOK);
impl Drop for HookHandle {
    fn drop(&mut self) {
        // SAFETY: Owns the hook and runs on its message-pump thread.
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

pub struct Win32KeyboardGuard {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    _exclusive: std::sync::MutexGuard<'static, ()>,
}

impl Win32KeyboardGuard {
    fn install() -> io::Result<Self> {
        let exclusive = HOOK_GATE.try_lock().map_err(|err| match err {
            TryLockError::WouldBlock => pending("keyboard observer already running"),
            TryLockError::Poisoned(_) => io::Error::other("keyboard observer unavailable"),
        })?;
        let (ready, handshake) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("lychee-keyboard".into())
            .spawn(move || {
                let mut message = MSG::default();
                // SAFETY: Initializes this thread's queue, then installs the executable callback.
                let (id, hook) = unsafe {
                    PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE);
                    (
                        GetCurrentThreadId(),
                        SetWindowsHookExW(
                            WH_KEYBOARD_LL,
                            Some(keyboard_callback),
                            GetModuleHandleW(ptr::null()),
                            0,
                        ),
                    )
                };
                if hook.is_null() {
                    let _ = ready.send(Err(io::Error::last_os_error()));
                    return;
                }
                let _hook = HookHandle(hook);
                LAST_KEY.store(windows_uptime(), Ordering::Relaxed);
                if ready.send(Ok(id)).is_err() {
                    return;
                }
                // SAFETY: The dedicated thread owns its message queue and message storage.
                unsafe {
                    while GetMessageW(&mut message, ptr::null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&message);
                    }
                }
            })?;
        match handshake.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                thread: Some(thread),
                _exclusive: exclusive,
            }),
            result => {
                let _ = thread.join();
                Err(result
                    .ok()
                    .and_then(Result::err)
                    .unwrap_or_else(|| io::Error::other("keyboard observer failed to start")))
            }
        }
    }
}

impl KeyboardGuard for Win32KeyboardGuard {
    fn quiet(&self) -> io::Result<bool> {
        if self
            .thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
        {
            return Err(io::Error::other("keyboard observer stopped"));
        }
        // SAFETY: Reads current high-bit state for keyboard virtual keys, excluding mouse buttons.
        let held = (8..=254).any(|vk| unsafe { GetAsyncKeyState(vk) < 0 });
        Ok(!held && windows_uptime().saturating_sub(LAST_KEY.load(Ordering::Relaxed)) >= 500)
    }
}

impl Drop for Win32KeyboardGuard {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // SAFETY: Initialization handshake guaranteed this thread's message queue exists.
            while !thread.is_finished()
                && unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) } == 0
            {
                thread::yield_now();
            }
            let _ = thread.join();
        }
    }
}

/// The native input adapter targets only the supplied, verified HWND.
pub struct WindowsInputDriver;

impl InputDriver for WindowsInputDriver {
    type Guard<'a> = Win32KeyboardGuard;

    fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
        WindowsProcess::open(target.pid, PROCESS_QUERY_LIMITED_INFORMATION)?.verify(target)
    }
    fn hook(&self) -> io::Result<Self::Guard<'_>> {
        Win32KeyboardGuard::install()
    }
    fn now_millis(&self) -> u64 {
        windows_uptime()
    }
    fn wait(&self, duration: Duration) {
        thread::sleep(duration)
    }

    fn send(
        &self,
        target: &WindowIdentity,
        _action: AllowedKeyAction,
        binding: Binding,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let process = WindowsProcess::open(target.pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        process.verify(target)?;
        let hwnd = hwnd(target)?;
        KeyPressGuard::send(
            |key, down, alt| {
                // SAFETY: Only identity-verified keyboard messages go to the original HWND.
                unsafe {
                    if IsWindow(hwnd) == 0
                        || window_pid(hwnd)? != target.pid
                        || !process.active()?
                    {
                        return Err(invalid("window changed during input"));
                    }
                    let code = MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC);
                    let mut bits = 1 | (code << 16);
                    if alt {
                        bits |= 1 << 29;
                    }
                    if !down {
                        bits |= (1 << 30) | (1 << 31);
                    }
                    let message = match (down, alt) {
                        (true, true) => WM_SYSKEYDOWN,
                        (true, false) => WM_KEYDOWN,
                        (false, true) => WM_SYSKEYUP,
                        (false, false) => WM_KEYUP,
                    };
                    if PostMessageW(hwnd, message, usize::from(key), bits as i32 as isize) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            },
            binding,
            cancelled,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{discover_windows, finish_enum_windows};
    use std::io;
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS};

    #[test]
    fn enum_windows_zero_with_error_success_returns_collected_windows() {
        let windows = finish_enum_windows(
            0,
            io::Error::from_raw_os_error(ERROR_SUCCESS as i32),
            Vec::new(),
        )
        .unwrap();
        assert!(windows.is_empty());
        assert!(
            finish_enum_windows(1, io::Error::from_raw_os_error(0), Vec::new())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn enum_windows_zero_with_os_error_returns_err() {
        let error = finish_enum_windows(
            0,
            io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32),
            Vec::new(),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
    }

    #[test]
    fn discover_windows_never_fails_with_os_error_zero() {
        let windows = discover_windows().expect("discover_windows must succeed when no error");
        assert!(
            windows
                .iter()
                .all(|window| window.pid != 0 && window.hwnd != 0)
        );
    }
}
