use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub enum PathSafetyError {
    InvalidPath(PathBuf),
    Forbidden(PathBuf),
    Resolve { path: PathBuf, source: io::Error },
}

impl fmt::Display for PathSafetyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(path) => write!(formatter, "invalid output path {}", path.display()),
            Self::Forbidden(path) => write!(
                formatter,
                "output is inside a game root: {}",
                path.display()
            ),
            Self::Resolve { path, source } => {
                write!(formatter, "could not resolve {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for PathSafetyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Resolve { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Resolve existing ancestors and return an absolute destination outside the game roots.
///
/// Use the returned path for output. Run this check near the write. A path check
/// cannot reserve the destination against concurrent filesystem changes.
pub fn safe_output_path(
    candidate: &Path,
    forbidden_game_roots: &[PathBuf],
) -> Result<PathBuf, PathSafetyError> {
    let destination = resolve(candidate)?;
    let destination_ids: Vec<FileIdentity> =
        destination.ancestors().filter_map(file_identity).collect();
    for root in forbidden_game_roots {
        let root = resolve(root)?;
        let mut destination_parts = destination.components();
        let same_prefix = root.components().all(|part| {
            destination_parts
                .next()
                .is_some_and(|next| same_component(part.as_os_str(), next.as_os_str()))
        });
        let same_filesystem_ancestor =
            file_identity(&root).is_some_and(|root_id| destination_ids.contains(&root_id));
        if same_prefix || same_filesystem_ancestor {
            return Err(PathSafetyError::Forbidden(destination));
        }
    }
    Ok(destination)
}

fn resolve(path: &Path) -> Result<PathBuf, PathSafetyError> {
    if path.as_os_str().is_empty() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(PathSafetyError::InvalidPath(path.to_owned()));
    }

    #[cfg(windows)]
    validate_windows_path(path)?;

    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        env::current_dir()
            .map_err(|source| PathSafetyError::Resolve {
                path: path.to_owned(),
                source,
            })?
            .join(path)
    };

    // Win32 normalizes dot segments before following junctions.
    #[cfg(windows)]
    let absolute = {
        let mut normalized = PathBuf::new();
        for part in absolute.components() {
            match part {
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::CurDir => {}
                _ => normalized.push(part.as_os_str()),
            }
        }
        normalized
    };

    let volume = absolute.ancestors().last().unwrap_or(&absolute);
    let mut resolved = volume
        .canonicalize()
        .map_err(|source| PathSafetyError::Resolve {
            path: volume.to_owned(),
            source,
        })?;
    for part in absolute.components() {
        match part {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match fs::canonicalize(&resolved) {
                    Ok(canonical) => resolved = canonical,
                    // A dangling link is present, but its destination cannot be checked.
                    Err(source)
                        if source.kind() == io::ErrorKind::NotFound
                            && fs::symlink_metadata(&resolved)
                                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) => {}
                    Err(source) => {
                        return Err(PathSafetyError::Resolve {
                            path: resolved,
                            source,
                        });
                    }
                }
            }
        }
    }
    Ok(resolved)
}

#[cfg(windows)]
fn validate_windows_path(path: &Path) -> Result<(), PathSafetyError> {
    use std::path::Prefix;

    let valid_prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) if path.is_absolute() => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                valid_windows_name(host) && valid_windows_name(share)
            }
            _ => false,
        },
        Some(Component::Prefix(_)) => false,
        _ => !path.has_root(),
    };
    let valid_names = path.components().all(|part| match part {
        Component::Normal(name) => valid_windows_name(name),
        _ => true,
    });
    if valid_prefix && valid_names {
        Ok(())
    } else {
        Err(PathSafetyError::InvalidPath(path.to_owned()))
    }
}

#[cfg(windows)]
fn valid_windows_name(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    !bytes.is_empty()
        && !matches!(bytes.last(), Some(b'.' | b' '))
        && !bytes
            .iter()
            .any(|&byte| byte < 32 || b"<>:\"/\\|?*".contains(&byte))
}

#[cfg(windows)]
fn same_component(left: &OsStr, right: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

    let left: Vec<_> = left.encode_wide().collect();
    let right: Vec<_> = right.encode_wide().collect();
    let (Ok(left_len), Ok(right_len)) = (i32::try_from(left.len()), i32::try_from(right.len()))
    else {
        return false;
    };
    // Both buffers remain live for the call, which reads exactly the supplied lengths.
    unsafe {
        CompareStringOrdinal(left.as_ptr(), left_len, right.as_ptr(), right_len, 1) == CSTR_EQUAL
    }
}

#[cfg(not(windows))]
fn same_component(left: &OsStr, right: &OsStr) -> bool {
    left == right
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    volume: u64,
    index: u64,
}

#[cfg(windows)]
fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // Read-only metadata handle (dwDesiredAccess = 0) works on directories and files without locking.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some(FileIdentity {
        volume: u64::from(info.dwVolumeSerialNumber),
        index,
    })
}

#[cfg(not(windows))]
fn file_identity(path: &Path) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path).ok()?;
    Some(FileIdentity {
        volume: meta.dev(),
        index: meta.ino(),
    })
}

/// Write and sync a unique sibling before atomically replacing a validated destination.
///
/// # Errors
///
/// Returns a write or filesystem error if the output cannot be staged or published.
pub fn replace_output<E: From<io::Error>>(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&mut fs::File>) -> Result<(), E>,
) -> Result<(), E> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "output requires a parent directory",
        )
    })?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::new(staged.as_file_mut());
        write(&mut writer)?;
        writer.flush()?;
    }
    staged.as_file().sync_all()?;
    // persist replaces the directory entry on Windows and Unix, including hard links.
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_identity_matches_same_directory_under_alias() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Game");
        fs::create_dir(&dir).unwrap();
        let canonical = dir.canonicalize().unwrap();
        assert_eq!(file_identity(&dir), file_identity(&canonical));
        assert!(file_identity(&dir).is_some());

        #[cfg(windows)]
        {
            // Verify UNC loopback share (different canonical name, same NTFS directory) is blocked.
            let text = canonical.to_string_lossy();
            if let Some(rest) = text.strip_prefix(r"\\?\")
                && rest.len() >= 3
                && rest.as_bytes()[1] == b':'
            {
                let drive = rest.as_bytes()[0] as char;
                let tail = &rest[2..];
                let unc = PathBuf::from(format!(r"\\127.0.0.1\{drive}${tail}"));
                if file_identity(&unc).is_some() {
                    assert_eq!(file_identity(&unc), file_identity(&dir));
                    let nested = unc.join("new/out.json");
                    assert!(matches!(
                        safe_output_path(&nested, std::slice::from_ref(&dir)),
                        Err(PathSafetyError::Forbidden(_))
                    ));
                }
            }
        }
    }
}
