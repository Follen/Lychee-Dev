use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static READ_ONLY_MODE: AtomicBool = AtomicBool::new(false);

/// Enable or disable process-wide read-only mode (used by the resident local daemon).
///
/// While active, network fetches (`is_offline()`) and atomic file writes (`replace_output()`)
/// are unconditionally refused.
pub fn set_read_only_mode(enabled: bool) {
    READ_ONLY_MODE.store(enabled, Ordering::Release);
}

/// Whether process-wide read-only mode is active.
pub fn is_read_only_mode() -> bool {
    READ_ONLY_MODE.load(Ordering::Acquire)
}

/// Whether network access is explicitly disabled by `LYCHEEDEV_OFFLINE`.
pub fn is_env_offline() -> bool {
    env::var("LYCHEEDEV_OFFLINE").is_ok_and(|value| offline_value(&value))
}

/// Whether network access is disabled by read-only mode or the process environment.
pub fn is_offline() -> bool {
    is_read_only_mode() || is_env_offline()
}

fn offline_value(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
}

/// Read entry metadata without following links or Windows reparse points.
pub fn reject_symlink_or_reparse(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    let linked = metadata.file_type().is_symlink();
    #[cfg(windows)]
    let linked =
        linked || std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0;
    if linked {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("linked cache entry: {}", display_path(path)),
        ));
    }
    Ok(metadata)
}

/// Read at most the specified number of bytes, including when the file grows during the read.
pub fn read_bounded(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let size_error = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes} bytes: {}", display_path(path)),
        )
    };
    let len = file.metadata()?.len();
    if len > max_bytes as u64 {
        return Err(size_error());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(size_error());
    }
    Ok(bytes)
}

fn env_path(name: &str) -> io::Result<Option<PathBuf>> {
    env::var_os(name)
        .as_deref()
        .map(|value| value.to_str().map_or(value, |text| OsStr::new(text.trim())))
        .filter(|value| !value.is_empty())
        .map(std::path::absolute)
        .transpose()
}

/// Root for per-user Lychee Dev data.
pub fn lycheedev_home() -> io::Result<PathBuf> {
    if let Some(path) = env_path("LYCHEEDEV_HOME")? {
        return Ok(path);
    }
    #[cfg(windows)]
    let (variable, suffix) = ("LOCALAPPDATA", "AppData/Local");
    #[cfg(not(windows))]
    let (variable, suffix) = ("XDG_DATA_HOME", ".local/share");
    let data = match env_path(variable)? {
        Some(data) => data,
        None => env::home_dir()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "user home directory unavailable")
            })?
            .join(suffix),
    };
    Ok(data.join("lycheedev"))
}

/// Directory for rebuildable caches.
pub fn lycheedev_cache_root() -> io::Result<PathBuf> {
    match env_path("LYCHEEDEV_CACHE_DIR")? {
        Some(path) => Ok(path),
        None => Ok(lycheedev_home()?.join("cache")),
    }
}

pub fn lycheedev_state_root() -> io::Result<PathBuf> {
    Ok(lycheedev_home()?.join("state"))
}

fn canonical_root(path: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "installation path is empty",
        ));
    }
    let absolute = std::path::absolute(path)?;
    let mut ancestor = absolute.as_path();
    loop {
        match fs::canonicalize(ancestor) {
            Ok(existing) => {
                let mut resolved = existing;
                for part in absolute.components().skip(ancestor.components().count()) {
                    match part {
                        Component::ParentDir => {
                            resolved.pop();
                        }
                        Component::Normal(name) => resolved.push(name),
                        _ => {}
                    }
                }
                return Ok(resolved);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or(e)?
            }
            Err(e) => return Err(e),
        }
    }
}

/// Stable 128-bit digest of an absolute installation path.
pub fn canonical_install_hash(path: &Path) -> io::Result<String> {
    Ok(install_hash(&canonical_root(path)?))
}

fn install_hash(resolved: &Path) -> String {
    #[cfg(not(windows))]
    let bytes = resolved.as_os_str().as_encoded_bytes();
    #[cfg(windows)]
    let key = {
        let mut key = display_path(resolved).replace('\\', "/").to_lowercase();
        if !key.ends_with(":/") {
            key.truncate(key.trim_end_matches('/').len());
        }
        key
    };
    #[cfg(windows)]
    let bytes = key.as_bytes();
    blake3::hash(bytes).to_hex()[..32].to_owned()
}

/// Require independent cache and durable state directory trees.
pub fn ensure_disjoint_roots(cache_root: &Path, state_root: &Path) -> io::Result<()> {
    let cache = canonical_root(cache_root)?;
    let state = canonical_root(state_root)?;
    if cache
        .components()
        .zip(state.components())
        .all(|(a, b)| same_component(a.as_os_str(), b.as_os_str()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cache and state directories overlap",
        ));
    }
    Ok(())
}

pub fn default_live_state_dir(installation: &Path) -> io::Result<PathBuf> {
    Ok(lycheedev_state_root()?
        .join("live")
        .join(canonical_install_hash(installation)?))
}

pub fn default_publish_journal_dir() -> io::Result<PathBuf> {
    Ok(lycheedev_state_root()?.join("publish"))
}

/// Directory for rebuildable emulate caches (projections, compiled indices).
pub fn default_emulate_cache_dir() -> io::Result<PathBuf> {
    Ok(lycheedev_cache_root()?.join("emulate"))
}

/// Directory for durable emulate session state, journals, and SavedVariables.
pub fn default_emulate_state_dir() -> io::Result<PathBuf> {
    Ok(lycheedev_state_root()?.join("emulate"))
}

#[derive(Debug)]
pub enum PathSafetyError {
    InvalidPath(PathBuf),
    Forbidden(PathBuf),
    Resolve { path: PathBuf, source: io::Error },
}

/// Format a filesystem path for user/JSON output without Windows verbatim `\\?\` prefixes.
pub fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

impl fmt::Display for PathSafetyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(path) => {
                write!(formatter, "invalid output path {}", display_path(path))
            }
            Self::Forbidden(path) => write!(
                formatter,
                "output is inside a game root: {}",
                display_path(path)
            ),
            Self::Resolve { path, source } => {
                write!(
                    formatter,
                    "could not resolve {}: {source}",
                    display_path(path)
                )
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

const GAME_ROOT_MARKERS: [&str; 6] = [
    ".build.info",
    "Wow.exe",
    "WowClassic.exe",
    "WowClassicT.exe",
    "WowT.exe",
    "WowB.exe",
];

/// Return resolved ancestors of `candidate` that carry a WoW installation marker.
pub fn detected_game_roots(candidate: &Path) -> Result<Vec<PathBuf>, PathSafetyError> {
    let resolved = safe_output_path(candidate, &[])?;
    Ok(resolved
        .ancestors()
        .filter(|ancestor| {
            GAME_ROOT_MARKERS
                .iter()
                .any(|marker| ancestor.join(marker).is_file())
        })
        .map(Path::to_path_buf)
        .collect())
}

/// Resolve a cache destination outside every detected game root and the state root.
pub fn safe_cache_output_path(candidate: &Path) -> Result<PathBuf, PathSafetyError> {
    let roots = detected_game_roots(candidate)?;
    let resolved = safe_output_path(candidate, &roots)?;
    let state = lycheedev_state_root().map_err(|source| PathSafetyError::Resolve {
        path: candidate.to_owned(),
        source,
    })?;
    ensure_disjoint_roots(&resolved, &state)
        .map_err(|_| PathSafetyError::Forbidden(resolved.clone()))?;
    Ok(resolved)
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
    let stem = bytes.split(|&b| b == b'.').next().unwrap_or_default();
    let stem = stem.trim_ascii_end();
    let device = [b"CON", b"PRN", b"AUX", b"NUL"]
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(*name))
        || stem.split_at_checked(3).is_some_and(|(prefix, suffix)| {
            (prefix.eq_ignore_ascii_case(b"COM") || prefix.eq_ignore_ascii_case(b"LPT"))
                && (matches!(suffix, [b'1'..=b'9'])
                    || matches!(std::str::from_utf8(suffix), Ok("¹" | "²" | "³")))
        });
    !bytes.is_empty()
        && !device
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
    if is_read_only_mode() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file writes are disabled in read-only daemon mode",
        )
        .into());
    }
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
    fn offline_values_are_trimmed_and_case_insensitive() {
        for value in ["", "  ", " 0 ", " FaLsE "] {
            assert!(!offline_value(value));
        }
        for value in ["1", " true ", "yes"] {
            assert!(offline_value(value));
        }
        assert_eq!(
            is_offline(),
            env::var("LYCHEEDEV_OFFLINE").is_ok_and(|v| offline_value(&v))
        );
    }

    #[test]
    fn bounded_files_and_link_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data");
        fs::write(&path, b"abc").unwrap();
        assert!(reject_symlink_or_reparse(&path).unwrap().is_file());
        assert_eq!(read_bounded(&path, 3).unwrap(), b"abc");
        assert_eq!(
            read_bounded(&path, 2).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::create_dir(dir.path().join("target")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("target"), dir.path().join("link")).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J", "link", "target"])
                .current_dir(dir.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            reject_symlink_or_reparse(&dir.path().join("link"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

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

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn relative_and_blank_storage_overrides() {
        const CHILD: &str = "LYCHEE_TEST_STORAGE_OVERRIDES";
        if let Ok(case) = env::var(CHILD) {
            let home = env::current_dir().unwrap().join("user");
            let cache = if case == "blank" {
                home.join("cache")
            } else {
                env::current_dir().unwrap().join("files")
            };
            assert_eq!(lycheedev_home().unwrap(), home);
            assert_eq!(lycheedev_cache_root().unwrap(), cache);
            return;
        }
        let cwd = tempfile::tempdir().unwrap();
        for (case, value) in [("blank", "  "), ("relative", "  files  ")] {
            let result = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "path::storage_tests::relative_and_blank_storage_overrides",
                ])
                .current_dir(cwd.path())
                .env(CHILD, case)
                .env("LYCHEEDEV_HOME", "  user  ")
                .env("LYCHEEDEV_CACHE_DIR", value)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
        }
    }

    #[test]
    fn equivalent_installations_share_live_state() {
        let base = tempfile::tempdir().unwrap();
        let paths = [
            base.path().join("future"),
            base.path().join("other/../future/."),
        ];
        assert_eq!(
            default_live_state_dir(&paths[0]).unwrap(),
            default_live_state_dir(&paths[1]).unwrap()
        );
        assert_ne!(
            default_live_state_dir(base.path()).unwrap(),
            default_live_state_dir(&paths[0]).unwrap()
        );
        assert_eq!(
            default_publish_journal_dir().unwrap(),
            lycheedev_home().unwrap().join("state/publish")
        );
    }

    #[test]
    fn missing_tail_and_storage_overlaps() {
        let base = tempfile::tempdir().unwrap();
        let child = base.path().join("future");
        let hash = canonical_install_hash(&child).unwrap();
        fs::create_dir(&child).unwrap();
        assert_eq!(canonical_install_hash(&child).unwrap(), hash);
        assert_eq!(
            canonical_install_hash(Path::new("")).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        for (a, b) in [
            (base.path(), base.path()),
            (base.path(), child.as_path()),
            (child.as_path(), base.path()),
        ] {
            assert_eq!(
                ensure_disjoint_roots(a, b).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
        ensure_disjoint_roots(&child, &base.path().join("future2")).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_unc_and_parent() {
        let expected = blake3::hash(b"//server/share/wow").to_hex();
        assert_eq!(
            install_hash(Path::new(r"\\?\UNC\server\share\WoW")),
            expected[..32]
        );
        let dir = tempfile::tempdir().unwrap();
        let verbatim = dir.path().canonicalize().unwrap();
        let path = format!(r"{}\missing\..\WoW", verbatim.display());
        assert_eq!(
            canonical_install_hash(Path::new(&path)).unwrap(),
            canonical_install_hash(&dir.path().join("WoW")).unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_verbatim_case_and_slashes_hash_identically() {
        let expected = blake3::hash(b"d:/game/world of warcraft/_retail_").to_hex();
        for path in [
            r"D:\Game\World of Warcraft\_retail_",
            r"\\?\D:\Game\World of Warcraft\_retail_\",
            "d:/game/world of warcraft/_retail_",
        ] {
            assert_eq!(
                canonical_install_hash(Path::new(path)).unwrap(),
                expected[..32]
            );
        }
    }
}
