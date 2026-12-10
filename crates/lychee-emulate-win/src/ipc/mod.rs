//! One local session owns one pipe instance throughout its lifetime.
mod process;
pub use process::{ProcessIdentity, SpawnMode, SpawnedHost, spawn_host};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

pub const MAX_FRAME: usize = 1024 * 1024;
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
pub(super) fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
pub(super) fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
pub(super) fn owned(h: HANDLE) -> io::Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    }
}
fn name(sid: &str) -> io::Result<String> {
    if sid.is_empty()
        || sid.len() > 128
        || !sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(bad("invalid session identifier"));
    }
    Ok(format!(r"\\.\pipe\lycheedev-emulate-{sid}"))
}
pub fn write_frame<W: Write, T: Serialize>(mut out: W, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME {
        return Err(bad("outgoing frame exceeds 1 MiB"));
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(&bytes)
}
pub fn read_frame<R: Read, T: DeserializeOwned>(mut input: R) -> io::Result<T> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if !(1..=MAX_FRAME).contains(&n) {
        return Err(bad("invalid frame length"));
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub request_id: String,
    pub if_revision: Option<u64>,
    pub payload: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub request_id: String,
    pub revision: u64,
    pub result: Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Reply {
    Applied(Receipt),
    Conflict { revision: u64 },
}
#[derive(Default, Serialize, Deserialize)]
pub struct SessionJournal {
    revision: u64,
    receipts: HashMap<String, (Request, Receipt)>,
}
impl SessionJournal {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn apply(
        &mut self,
        req: Request,
        apply: impl FnOnce(&Value) -> io::Result<Value>,
    ) -> io::Result<Reply> {
        if req.request_id.is_empty() {
            return Err(bad("empty request_id"));
        }
        let conflict = Reply::Conflict {
            revision: self.revision,
        };
        if let Some((prior, receipt)) = self.receipts.get(&req.request_id) {
            return Ok(if prior == &req {
                Reply::Applied(receipt.clone())
            } else {
                conflict
            });
        }
        if req.if_revision.is_some_and(|r| r != self.revision) {
            return Ok(conflict);
        }
        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| bad("session revision overflow"))?;
        let receipt = Receipt {
            request_id: req.request_id.clone(),
            revision,
            result: apply(&req.payload)?,
        };
        self.receipts
            .insert(req.request_id.clone(), (req, receipt.clone()));
        self.revision = revision;
        Ok(Reply::Applied(receipt))
    }
}

struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn owner_sid() -> io::Result<String> {
    unsafe {
        let mut token = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let token = owned(token)?;
        let mut needed = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut needed);
        if needed < size_of::<TOKEN_USER>() as u32 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        ))?;
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut str_sid = null_mut();
        check(ConvertSidToStringSidW(user.User.Sid, &mut str_sid))?;
        let _owner = Local(str_sid.cast());
        let mut n = 0;
        while *str_sid.add(n) != 0 {
            n += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(str_sid, n)).map_err(io::Error::other)
    }
}

pub struct PipeServer(File);
pub struct Connection<'a>(&'a mut File);
impl Connection<'_> {
    pub fn stream(&mut self) -> &mut File {
        self.0
    }
    /// Wait until the peer has read the final response before disconnecting.
    pub fn finish(self) -> io::Result<()> {
        unsafe { check(FlushFileBuffers(self.0.as_raw_handle())) }
    }
}
impl Drop for Connection<'_> {
    fn drop(&mut self) {
        unsafe {
            DisconnectNamedPipe(self.0.as_raw_handle());
        }
    }
}
impl PipeServer {
    pub fn bind(sid: &str) -> io::Result<Self> {
        let path = wide(name(sid)?.as_ref());
        let owner = owner_sid()?;
        let dacl = wide(format!("O:{owner}D:P(A;;GA;;;{owner})(A;;GA;;;SY)").as_ref());
        unsafe {
            let mut descriptor = null_mut();
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                dacl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ))?;
            let descriptor = Local(descriptor);
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: 0,
            };
            let handle = CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                &sa,
            );
            Ok(Self(File::from(owned(handle)?)))
        }
    }
    pub fn accept(&mut self) -> io::Result<Connection<'_>> {
        unsafe {
            if ConnectNamedPipe(self.0.as_raw_handle(), null_mut()) == 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error().map(|n| n as u32) {
                    Some(ERROR_PIPE_CONNECTED) => {}
                    Some(ERROR_NO_DATA) => {
                        DisconnectNamedPipe(self.0.as_raw_handle());
                        return Err(error);
                    }
                    _ => return Err(error),
                }
            }
        }
        Ok(Connection(&mut self.0))
    }
}
pub fn connect(sid: &str, expected: ProcessIdentity) -> io::Result<File> {
    let path = name(sid)?;
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&path)
    };
    let file = match open() {
        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
            unsafe {
                check(WaitNamedPipeW(wide(path.as_ref()).as_ptr(), 2000))?;
            }
            open()?
        }
        result => result?,
    };
    let mut pid = 0;
    unsafe {
        check(GetNamedPipeServerProcessId(file.as_raw_handle(), &mut pid))?;
    }
    if expected.pid != pid || expected != ProcessIdentity::get(pid)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "pipe owner process identity mismatch",
        ));
    }
    Ok(file)
}
