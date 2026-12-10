use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{IO::*, Threading::*},
};

pub const DEBOUNCE: Duration = Duration::from_millis(150);
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReloadKind {
    AssetOnly,
    CodeReload,
}
#[derive(Debug)]
pub struct ChangeBatch {
    pub kind: ReloadKind,
    pub paths: Vec<PathBuf>,
}

pub struct DirectoryWatcher {
    dir: File,
    root: PathBuf,
    event: OwnedHandle,
    op: Box<OVERLAPPED>,
    buffer: Box<[u32; 8192]>,
    armed: bool,
    pending: Option<(Instant, ChangeBatch)>,
}
impl DirectoryWatcher {
    pub fn new(path: &Path) -> io::Result<Self> {
        let dir = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_DELETE | FILE_SHARE_WRITE | FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OVERLAPPED | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        unsafe {
            let h = CreateEventW(null(), 1, 0, null());
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let event = OwnedHandle::from_raw_handle(h);
            let mut op: Box<OVERLAPPED> = Box::new(std::mem::zeroed());
            op.hEvent = h;
            let mut watcher = Self {
                dir,
                root: path.canonicalize()?,
                event,
                op,
                buffer: Box::new([0; 8192]),
                armed: false,
                pending: None,
            };
            watcher.arm()?;
            Ok(watcher)
        }
    }
    fn arm(&mut self) -> io::Result<()> {
        unsafe {
            *self.op = std::mem::zeroed();
            self.op.hEvent = self.event.as_raw_handle();
            if ResetEvent(self.op.hEvent) == 0 {
                return Err(io::Error::last_os_error());
            }
            let ok = ReadDirectoryChangesW(
                self.dir.as_raw_handle(),
                self.buffer.as_mut_ptr().cast(),
                size_of_val(&*self.buffer) as u32,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE,
                null_mut(),
                &mut *self.op,
                None,
            );
            if ok == 0 && GetLastError() != ERROR_IO_PENDING {
                return Err(io::Error::last_os_error());
            }
            self.armed = true;
            Ok(())
        }
    }
    fn collect(&mut self) -> io::Result<()> {
        let mut n = 0;
        let ok = unsafe { GetOverlappedResult(self.dir.as_raw_handle(), &*self.op, &mut n, 0) };
        self.armed = false;
        if ok == 0 && unsafe { GetLastError() } != ERROR_NOTIFY_ENUM_DIR {
            return Err(io::Error::last_os_error());
        }
        let now = Instant::now();
        let (last, batch) = self.pending.get_or_insert_with(|| {
            (
                now,
                ChangeBatch {
                    kind: ReloadKind::AssetOnly,
                    paths: Vec::new(),
                },
            )
        });
        *last = now;
        if n == 0 {
            batch.kind = ReloadKind::CodeReload;
        }
        let mut offset = 0;
        while offset < n as usize {
            let tail = &self.buffer[offset / 4..];
            let left = n as usize - offset;
            if left < 12 {
                return Err(io::Error::other("truncated directory notification"));
            }
            let next = tail[0] as usize;
            let bytes = tail[2] as usize;
            if !bytes.is_multiple_of(2) || bytes > left - 12 {
                return Err(io::Error::other("invalid directory notification length"));
            }
            let units = unsafe { std::slice::from_raw_parts(tail[3..].as_ptr().cast(), bytes / 2) };
            let path = PathBuf::from(OsString::from_wide(units));
            // NTFS reports the parent directory's timestamp alongside a changed child.
            let directory_timestamp =
                tail[1] == FILE_ACTION_MODIFIED && self.root.join(&path).is_dir();
            if !directory_timestamp {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !matches!(
                    ext.as_str(),
                    "blp"
                        | "tga"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "dds"
                        | "ttf"
                        | "otf"
                        | "ogg"
                        | "mp3"
                        | "wav"
                ) {
                    batch.kind = ReloadKind::CodeReload;
                }
                if !batch.paths.contains(&path) {
                    batch.paths.push(path);
                }
            }
            if next == 0 {
                break;
            }
            if next < 12 + bytes || next > left || !next.is_multiple_of(4) {
                return Err(io::Error::other("invalid directory notification offset"));
            }
            offset += next;
        }
        self.arm()
    }
    pub fn poll(&mut self, timeout: Duration) -> io::Result<Option<ChangeBatch>> {
        let start = Instant::now();
        loop {
            let quiet = self
                .pending
                .as_ref()
                .map(|(last, _)| DEBOUNCE.saturating_sub(last.elapsed()));
            let budget = timeout.saturating_sub(start.elapsed());
            let wait = quiet.map_or(budget, |q| q.min(budget));
            let ms = wait
                .as_nanos()
                .div_ceil(1_000_000)
                .min((u32::MAX - 1) as u128) as u32;
            match unsafe { WaitForSingleObject(self.event.as_raw_handle(), ms) } {
                WAIT_OBJECT_0 => self.collect()?,
                WAIT_TIMEOUT => {
                    if self
                        .pending
                        .as_ref()
                        .is_some_and(|(last, _)| last.elapsed() >= DEBOUNCE)
                    {
                        return Ok(self.pending.take().map(|(_, b)| b));
                    }
                }
                _ => return Err(io::Error::last_os_error()),
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }
}
impl Drop for DirectoryWatcher {
    fn drop(&mut self) {
        if self.armed {
            unsafe {
                CancelIoEx(self.dir.as_raw_handle(), &*self.op);
                let mut n = 0;
                GetOverlappedResult(self.dir.as_raw_handle(), &*self.op, &mut n, 1);
            }
        }
    }
}
