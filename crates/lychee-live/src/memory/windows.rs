use super::MemoryReader;
use crate::{desktop::WindowsProcess, invalid, protocol::WindowIdentity};
use std::{ffi::c_void, io, mem::size_of, ptr};
use windows_sys::Win32::{
    Foundation::ERROR_PARTIAL_COPY,
    System::{
        Diagnostics::Debug::ReadProcessMemory,
        Memory::{
            MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
            PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY,
            VirtualQueryEx,
        },
        ProcessStatus::{K32EnumProcessModules, K32GetModuleInformation, MODULEINFO},
        Threading::{PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
    },
};

/// Read-only handle to the original process identity. It exposes no write operation.
pub struct WindowsProcessMemory {
    process: WindowsProcess,
}

impl WindowsProcessMemory {
    pub fn open(target: &WindowIdentity) -> io::Result<Self> {
        let process =
            WindowsProcess::open(target.pid, PROCESS_VM_READ | PROCESS_QUERY_INFORMATION)?;
        process.verify(target)?;
        Ok(Self { process })
    }

    pub fn main_image(&self) -> io::Result<(u64, u64)> {
        let mut module = ptr::null_mut();
        let mut needed = 0;
        let mut info = MODULEINFO::default();
        // SAFETY: Open process handle and correctly sized buffers. Only the first module is needed.
        unsafe {
            if K32EnumProcessModules(
                self.process.handle(),
                &mut module,
                size_of::<usize>() as u32,
                &mut needed,
            ) == 0
                || module.is_null()
                || K32GetModuleInformation(
                    self.process.handle(),
                    module,
                    &mut info,
                    size_of::<MODULEINFO>() as u32,
                ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        if info.lpBaseOfDll != module || info.SizeOfImage == 0 {
            return Err(invalid("main image metadata mismatch"));
        }
        Ok((module as usize as u64, u64::from(info.SizeOfImage)))
    }
}

impl MemoryReader for WindowsProcessMemory {
    fn read(&self, address: u64, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let address =
            usize::try_from(address).map_err(|_| invalid("address outside process range"))?;
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: Remote addresses are opaque, with writable local buffers for both APIs.
        unsafe {
            if VirtualQueryEx(
                self.process.handle(),
                address as *const c_void,
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if info.State != MEM_COMMIT
                || info.Protect & PAGE_GUARD != 0
                || !matches!(
                    info.Protect & 0xff,
                    PAGE_READONLY
                        | PAGE_READWRITE
                        | PAGE_WRITECOPY
                        | PAGE_EXECUTE_READ
                        | PAGE_EXECUTE_READWRITE
                        | PAGE_EXECUTE_WRITECOPY
                )
            {
                return Ok(0);
            }
            let end = (info.BaseAddress as usize)
                .checked_add(info.RegionSize)
                .ok_or_else(|| invalid("virtual region overflow"))?;
            let limit = output.len().min(
                end.checked_sub(address)
                    .ok_or_else(|| invalid("virtual region changed"))?,
            );
            if limit == 0 {
                return Ok(0);
            }
            let mut read = 0;
            let result = ReadProcessMemory(
                self.process.handle(),
                address as *const c_void,
                output.as_mut_ptr().cast(),
                limit,
                &mut read,
            );
            if read > limit {
                return Err(invalid("invalid read length"));
            }
            if result == 0 && read == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_PARTIAL_COPY as i32) {
                    return Ok(0);
                }
                return Err(error);
            }
            Ok(read)
        }
    }
}
