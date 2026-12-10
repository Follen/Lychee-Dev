//! Resident local background daemon and thin loopback client for `lycheedev`.
//!
//! Keeps verified snapshots, local CASC indices, parsed DBDs, listfile indices,
//! EmmyLua environments, and verified live read-only handles hot in memory across
//! consecutive CLI invocations. Falls back transparently to in-process execution
//! on `--no-daemon`, `LYCHEEDEV_NO_DAEMON=1`, or any transport error.

use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

use lychee_core::{ExitCode, replace_output};
use serde::{Deserialize, Serialize};

const PROTOCOL_VERSION: u32 = 1;
const DEFAULT_IDLE_SECS: u64 = 120;
const MAX_FRAME_BYTES: usize = 64 << 20;
const ENV_KEYS: &[&str] = &[
    "LYCHEEDEV_HOME",
    "LYCHEEDEV_CACHE_DIR",
    "LYCHEEDEV_WOW_ROOT",
    "LYCHEEDEV_SOURCE_MIRROR",
    "LYCHEEDEV_LISTFILE",
    "LYCHEEDEV_TACT_KEYS",
    "LYCHEEDEV_DBD_DIR",
    "LYCHEEDEV_OFFLINE",
    "LYCHEEDEV_PUBLISH_CONFIG",
    "LYCHEEDEV_NO_CASC_CACHE",
    "LOCALAPPDATA",
    "APPDATA",
    "XDG_DATA_HOME",
    "HOME",
    "USERPROFILE",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DaemonDescriptor {
    version: u32,
    pid: u32,
    port: u16,
    token: String,
    fingerprint: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct DaemonRequest {
    token: String,
    cwd: PathBuf,
    args: Vec<String>,
}

fn binary_and_env_fingerprint() -> io::Result<String> {
    let exe = env::current_exe()?.canonicalize()?;
    let meta = fs::metadata(&exe)?;
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let mut hash = blake3::Hasher::new();
    hash.update(&PROTOCOL_VERSION.to_le_bytes());
    hash.update(&meta.len().to_le_bytes());
    hash.update(&mtime.to_le_bytes());
    hash.update(exe.as_os_str().as_encoded_bytes());
    hash.update(&[0]);
    for key in ENV_KEYS {
        hash.update(key.as_bytes());
        hash.update(b"=");
        if let Some(val) = env::var_os(key) {
            hash.update(&[1]);
            hash.update(val.as_encoded_bytes());
        }
        hash.update(&[0]);
    }
    Ok(hash.finalize().to_hex().to_string())
}

fn daemon_runtime_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA unavailable"))?;
    #[cfg(not(windows))]
    let base = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "user runtime dir unavailable"))?;
    let dir = base.join("lycheedev-runtime");
    if dir.exists() {
        lychee_core::reject_symlink_or_reparse(&dir)?;
    } else {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        lychee_core::reject_symlink_or_reparse(&dir)?;
    }
    Ok(dir)
}

fn descriptor_path(key: &str) -> io::Result<PathBuf> {
    Ok(daemon_runtime_dir()?.join(format!("daemon-{key}.json")))
}

fn lock_path(key: &str) -> io::Result<PathBuf> {
    Ok(daemon_runtime_dir()?.join(format!("daemon-{key}.lock")))
}

#[cfg(windows)]
fn os_random_bytes(out: &mut [u8]) -> io::Result<()> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    // SAFETY: `out` is a valid writable buffer for `out.len()` bytes.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            out.as_mut_ptr(),
            u32::try_from(out.len()).map_err(|_| io::Error::other("length overflow"))?,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(io::Error::other(format!(
            "BCryptGenRandom failed: {status:#x}"
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn os_random_bytes(out: &mut [u8]) -> io::Result<()> {
    let mut f = fs::File::open("/dev/urandom")?;
    f.read_exact(out)
}

fn generate_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    os_random_bytes(&mut bytes)?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Strict command allowlist enforced identically on both thin client and daemon server.
/// Only pure read-only local commands may execute in the resident daemon; any command or flag
/// that writes files, performs network/CDN I/O, or touches Live input runs directly in the caller.
fn is_daemon_allowed_command(args: &[OsString]) -> bool {
    if args.len() < 2 {
        return false;
    }
    let mut words = Vec::with_capacity(3);
    for raw in &args[1..] {
        let Some(s) = raw.to_str() else {
            return false;
        };
        if matches!(s, "--no-daemon" | "--help" | "-h" | "--version" | "-V") {
            return false;
        }
        // Any file-writing or network/CDN/refresh flag keeps execution direct in the caller.
        let flag = s.split('=').next().unwrap_or(s);
        if matches!(
            flag,
            "--output"
                | "-o"
                | "--out"
                | "--cdn"
                | "--cdn-product"
                | "--refresh"
                | "--refresh-dbd"
                | "--fix"
        ) {
            return false;
        }
        if !s.starts_with('-') && words.len() < 2 {
            words.push(s);
        }
    }
    matches!(
        words.as_slice(),
        ["describe"]
            | ["describe", _]
            | ["products"]
            | ["cache", "status"]
            | [
                "source",
                "query" | "inspect" | "refs" | "context" | "diff" | "validate" | "export-defs"
            ]
            | ["data", "build-info" | "listfile" | "db2" | "graph" | "sql"]
            | ["live", "doctor" | "status" | "recover"]
            | ["publish", "plan" | "auth-status"]
    )
}

fn daemon_eligible(args: &[OsString]) -> bool {
    if env::var("LYCHEEDEV_NO_DAEMON")
        .ok()
        .is_some_and(|v| v.trim() == "1")
    {
        return false;
    }
    if env::var_os("LYCHEEDEV_DAEMON_SERVE").is_some() {
        return false;
    }
    if !is_daemon_allowed_command(args) {
        return false;
    }
    // Preserve zero-creation and isolation contracts when callers point LYCHEEDEV_HOME/CACHE_DIR
    // at a nonexistent or temporary directory (unless LYCHEEDEV_DAEMON=1 opts in explicitly).
    let explicit_daemon = env::var("LYCHEEDEV_DAEMON")
        .ok()
        .is_some_and(|v| v.trim() == "1");
    if !explicit_daemon {
        let tmp = env::temp_dir();
        let tmp_canon = tmp.canonicalize().ok();
        for key in ["LYCHEEDEV_HOME", "LYCHEEDEV_CACHE_DIR"] {
            if let Ok(val) = env::var(key) {
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let p = Path::new(trimmed);
                if !p.exists() || p.starts_with(&tmp) {
                    return false;
                }
                if let (Some(tc), Ok(pc)) = (tmp_canon.as_deref(), p.canonicalize())
                    && pc.starts_with(tc)
                {
                    return false;
                }
            }
        }
        // The daemon runs strictly read-only (no network fetches or cache writes).
        // If a managed data command needs first-run cache hydration, keep execution direct
        // in the caller so initial downloads/index builds succeed transparently.
        if !data_command_cache_ready(args) {
            return false;
        }
    }
    true
}

fn data_command_cache_ready(args: &[OsString]) -> bool {
    let mut words = Vec::with_capacity(2);
    let mut has_explicit_file = false;
    for raw in &args[1..] {
        let Some(s) = raw.to_str() else {
            return false;
        };
        let flag = s.split('=').next().unwrap_or(s);
        if matches!(flag, "--file" | "--db2") {
            has_explicit_file = true;
        }
        if !s.starts_with('-') && words.len() < 2 {
            words.push(s);
        }
    }
    let Ok(cache_dir) = lychee_core::lycheedev_cache_root() else {
        return false;
    };
    let has_listfile = env::var("LYCHEEDEV_LISTFILE")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
        || cache_dir.join("listfile/community-listfile.csv").is_file();
    let has_tact_keys = env::var("LYCHEEDEV_TACT_KEYS").is_ok()
        || cache_dir.join("tact/WoW.txt").is_file()
        || lychee_core::is_offline();
    match words.as_slice() {
        ["data", "listfile"] => has_explicit_file || has_listfile || lychee_core::is_offline(),
        ["data", "db2" | "graph" | "sql"] => {
            has_explicit_file || (has_listfile && has_tact_keys) || lychee_core::is_offline()
        }
        _ => true,
    }
}

fn reject_if_existing(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => lychee_core::reject_symlink_or_reparse(path).map(|_| ()),
    }
}

fn read_descriptor(path: &Path, expected_fp: &str) -> Option<DaemonDescriptor> {
    if !lychee_core::reject_symlink_or_reparse(path).ok()?.is_file() {
        return None;
    }
    let bytes = lychee_core::read_bounded(path, 4096).ok()?;
    let desc: DaemonDescriptor = serde_json::from_slice(&bytes).ok()?;
    if desc.version != PROTOCOL_VERSION
        || desc.fingerprint != expected_fp
        || desc.token.len() != 64
        || !desc.token.bytes().all(|b| b.is_ascii_hexdigit())
        || desc.pid == 0
        || desc.port == 0
    {
        return None;
    }
    Some(desc)
}

#[cfg(windows)]
fn spawn_daemon() -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DETACHED_PROCESS, PROCESS_INFORMATION, STARTUPINFOW,
        },
    };

    let exe = env::current_exe()?;
    let mut app_wide: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut cmd_wide: Vec<u16> = format!("\"{}\"", exe.display())
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let cwd = env::temp_dir();
    let cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();

    let mut env_pairs: Vec<(OsString, OsString)> = env::vars_os()
        .filter(|(k, _)| {
            !k.eq_ignore_ascii_case("LYCHEEDEV_DAEMON_SERVE")
                && !k.eq_ignore_ascii_case("LYCHEEDEV_DAEMON_DESC")
        })
        .collect();
    env_pairs.push((
        OsString::from("LYCHEEDEV_DAEMON_SERVE"),
        OsString::from("1"),
    ));
    env_pairs.sort_by_key(|(a, _)| a.to_ascii_uppercase());
    let mut env_block: Vec<u16> = Vec::new();
    for (k, v) in env_pairs {
        env_block.extend(k.encode_wide());
        env_block.push(b'=' as u16);
        env_block.extend(v.encode_wide());
        env_block.push(0);
    }
    env_block.push(0);

    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut proc_info = PROCESS_INFORMATION::default();
    let flags =
        CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_UNICODE_ENVIRONMENT;
    // SAFETY: All wide buffers are NUL-terminated and live through CreateProcessW.
    // Setting bInheritHandles = 0 ensures the detached daemon never inherits parent stdout/stderr pipes.
    let ok = unsafe {
        CreateProcessW(
            app_wide.as_mut_ptr(),
            cmd_wide.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            flags,
            env_block.as_ptr().cast(),
            cwd_wide.as_ptr(),
            &startup,
            &mut proc_info,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateProcessW succeeded and populated valid thread/process handles.
    unsafe {
        if !proc_info.hThread.is_null() {
            CloseHandle(proc_info.hThread);
        }
        if !proc_info.hProcess.is_null() {
            CloseHandle(proc_info.hProcess);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn spawn_daemon() -> io::Result<()> {
    use std::process::{Command, Stdio};
    let exe = env::current_exe()?;
    let _child = Command::new(exe)
        .env("LYCHEEDEV_DAEMON_SERVE", "1")
        .env_remove("LYCHEEDEV_DAEMON_DESC")
        .current_dir(env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

enum SendError {
    BeforeSend,
    AfterSend(io::Error),
}

fn send_request(
    desc: &DaemonDescriptor,
    cwd: &Path,
    args: &[String],
) -> Result<(u8, Vec<u8>, Vec<u8>), SendError> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), desc.port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(150))
        .map_err(|_| SendError::BeforeSend)?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = DaemonRequest {
        token: desc.token.clone(),
        cwd: cwd.to_path_buf(),
        args: args.to_vec(),
    };
    let payload = serde_json::to_vec(&req).map_err(|_| SendError::BeforeSend)?;
    stream
        .write_all(&(payload.len() as u32).to_le_bytes())
        .map_err(|_| SendError::BeforeSend)?;
    stream.write_all(&payload).map_err(SendError::AfterSend)?;
    stream.flush().map_err(SendError::AfterSend)?;

    let mut header = [0u8; 5];
    stream
        .read_exact(&mut header)
        .map_err(SendError::AfterSend)?;
    let exit_code = header[0];
    let stdout_len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if stdout_len > MAX_FRAME_BYTES {
        return Err(SendError::AfterSend(io::Error::new(
            io::ErrorKind::InvalidData,
            "daemon stdout exceeds limit",
        )));
    }
    let mut stdout = vec![0u8; stdout_len];
    stream
        .read_exact(&mut stdout)
        .map_err(SendError::AfterSend)?;

    let mut err_len_buf = [0u8; 4];
    stream
        .read_exact(&mut err_len_buf)
        .map_err(SendError::AfterSend)?;
    let stderr_len = u32::from_le_bytes(err_len_buf) as usize;
    if stderr_len > MAX_FRAME_BYTES {
        return Err(SendError::AfterSend(io::Error::new(
            io::ErrorKind::InvalidData,
            "daemon stderr exceeds limit",
        )));
    }
    let mut stderr = vec![0u8; stderr_len];
    stream
        .read_exact(&mut stderr)
        .map_err(SendError::AfterSend)?;
    Ok((exit_code, stdout, stderr))
}

fn post_send_failure(err: &io::Error) -> ExitCode {
    let env = lychee_core::Envelope::<()>::failure(
        "daemon",
        ExitCode::Pending,
        format!("daemon response lost after request submission: {err}"),
        vec!["Retry with --no-daemon to bypass the local background daemon.".into()],
    );
    let mut out = serde_json::to_vec(&env).unwrap_or_default();
    out.push(b'\n');
    flush_proxy_output(ExitCode::Pending.as_u8(), &out, &[])
}

/// When the read-only daemon reports an offline cache miss (zero side effects) while
/// the caller itself is online and did not force daemon-only execution, fall back cleanly
/// to direct in-process execution so missing DBDs, listfiles, or keys can be fetched.
fn should_fallback_on_readonly_miss(code: u8, stdout: &[u8]) -> bool {
    if lychee_core::is_offline()
        || env::var("LYCHEEDEV_DAEMON")
            .ok()
            .is_some_and(|v| v.trim() == "1")
    {
        return false;
    }
    code == ExitCode::CapabilityOrEnv.as_u8()
        && std::str::from_utf8(stdout)
            .is_ok_and(|s| s.contains("offline cache entry (LYCHEEDEV_OFFLINE)"))
}

/// Attempt to proxy this CLI invocation through the resident daemon.
/// Returns `None` to fall back cleanly to direct in-process execution (only before send,
/// or after a side-effect-free read-only cache miss while the caller is online).
pub(crate) fn try_proxy(args: &[OsString]) -> Option<ExitCode> {
    if !daemon_eligible(args) {
        return None;
    }
    let str_args: Vec<String> = args
        .iter()
        .map(|s| s.to_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    let cwd = env::current_dir().ok()?;
    let fp = binary_and_env_fingerprint().ok()?;
    let desc_path = descriptor_path(&fp[..16]).ok()?;

    if let Some(desc) = read_descriptor(&desc_path, &fp) {
        match send_request(&desc, &cwd, &str_args) {
            Ok((code, stdout, stderr)) => {
                if should_fallback_on_readonly_miss(code, &stdout) {
                    return None;
                }
                return Some(flush_proxy_output(code, &stdout, &stderr));
            }
            Err(SendError::AfterSend(err)) => return Some(post_send_failure(&err)),
            Err(SendError::BeforeSend) => {}
        }
    }

    // Spawn a fresh resident daemon in the background, then execute this first command directly
    // (or wait briefly if LYCHEEDEV_DAEMON_WAIT=1) so cold latency never regresses waiting for startup.
    let _ = spawn_daemon();
    if env::var("LYCHEEDEV_DAEMON_WAIT")
        .ok()
        .is_some_and(|v| v.trim() == "1")
    {
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if let Some(desc) = read_descriptor(&desc_path, &fp) {
                match send_request(&desc, &cwd, &str_args) {
                    Ok((code, stdout, stderr)) => {
                        if should_fallback_on_readonly_miss(code, &stdout) {
                            return None;
                        }
                        return Some(flush_proxy_output(code, &stdout, &stderr));
                    }
                    Err(SendError::AfterSend(err)) => return Some(post_send_failure(&err)),
                    Err(SendError::BeforeSend) => {}
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    None
}

fn flush_proxy_output(code: u8, stdout: &[u8], stderr: &[u8]) -> ExitCode {
    if !stdout.is_empty() {
        let mut out = io::stdout().lock();
        if out.write_all(stdout).is_err() || out.flush().is_err() {
            return ExitCode::Internal;
        }
    }
    if !stderr.is_empty() {
        let mut err = io::stderr().lock();
        let _ = err.write_all(stderr);
        let _ = err.flush();
    }
    ExitCode::ALL
        .into_iter()
        .find(|c| c.as_u8() == code)
        .unwrap_or(ExitCode::Internal)
}

static EXEC_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

enum Activity {
    IdleSince(Instant),
    Serving,
    Stopping,
}

/// Serve resident daemon requests until the idle timeout expires.
pub(crate) fn serve_forever() -> ExitCode {
    let Ok(fp) = binary_and_env_fingerprint() else {
        return ExitCode::Internal;
    };
    let Ok(desc_path) = descriptor_path(&fp[..16]) else {
        return ExitCode::Internal;
    };
    let Ok(lock_file_path) = lock_path(&fp[..16]) else {
        return ExitCode::Internal;
    };
    if reject_if_existing(&lock_file_path).is_err() || reject_if_existing(&desc_path).is_err() {
        return ExitCode::Internal;
    }
    let Ok(lock_file) = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_file_path)
    else {
        return ExitCode::Internal;
    };
    // Serialize daemon startup and descriptor ownership per (binary, env) fingerprint.
    if lock_file.try_lock().is_err() {
        return ExitCode::Complete;
    }
    let Ok(listener) = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
    else {
        return ExitCode::Internal;
    };
    let Ok(local_addr) = listener.local_addr() else {
        return ExitCode::Internal;
    };
    let Ok(token) = generate_token() else {
        return ExitCode::Internal;
    };
    let desc = DaemonDescriptor {
        version: PROTOCOL_VERSION,
        pid: std::process::id(),
        port: local_addr.port(),
        token: token.clone(),
        fingerprint: fp,
    };
    let Ok(bytes) = serde_json::to_vec(&desc) else {
        return ExitCode::Internal;
    };
    if replace_output(&desc_path, |w| w.write_all(&bytes)).is_err() {
        return ExitCode::Internal;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&desc_path, fs::Permissions::from_mode(0o600));
    }
    // Enforce the strict read-only contract for all dispatched daemon commands:
    // zero network fetches and zero file writes for the lifetime of request handling.
    lychee_core::set_read_only_mode(true);

    let idle_secs = env::var("LYCHEEDEV_DAEMON_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&s| (1..=3600).contains(&s))
        .unwrap_or(DEFAULT_IDLE_SECS);
    let activity = Arc::new(Mutex::new(Activity::IdleSince(Instant::now())));
    let _ = env::set_current_dir(env::temp_dir());

    // Blocking accept() gives sub-millisecond wakeup latency instead of Windows' 15.6 ms sleep tick.
    // A lightweight watchdog thread nudges the listener via a loopback connect once idle_secs elapses.
    let watchdog_activity = Arc::clone(&activity);
    let wake_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), local_addr.port());
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            let mut state = watchdog_activity.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(*state, Activity::IdleSince(idle) if idle.elapsed() >= Duration::from_secs(idle_secs))
            {
                *state = Activity::Stopping;
                drop(state);
                let _ = TcpStream::connect_timeout(&wake_addr, Duration::from_millis(100));
                break;
            }
        }
    });

    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut state = activity.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(*state, Activity::Stopping) {
                    break;
                }
                *state = Activity::Serving;
                drop(state);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                handle_connection(&mut stream, &token);
                *activity.lock().unwrap_or_else(|e| e.into_inner()) =
                    Activity::IdleSince(Instant::now());
            }
            Err(_) => {
                if matches!(
                    *activity.lock().unwrap_or_else(|e| e.into_inner()),
                    Activity::Stopping
                ) {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
    // Remove our descriptor only while still holding lock_file and matching our exact token.
    if let Some(current) = read_descriptor(&desc_path, &desc.fingerprint)
        && current.pid == std::process::id()
        && constant_time_eq(current.token.as_bytes(), token.as_bytes())
    {
        let _ = fs::remove_file(&desc_path);
    }
    drop(lock_file);
    ExitCode::Complete
}

fn handle_connection(stream: &mut TcpStream, expected_token: &str) {
    let mut len_buf = [0u8; 4];
    while stream.read_exact(&mut len_buf).is_ok() {
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > MAX_FRAME_BYTES {
            break;
        }
        let mut payload = vec![0u8; len];
        if stream.read_exact(&mut payload).is_err() {
            break;
        }
        let Ok(req) = serde_json::from_slice::<DaemonRequest>(&payload) else {
            break;
        };
        if !constant_time_eq(req.token.as_bytes(), expected_token.as_bytes()) {
            break;
        }
        let os_args: Vec<OsString> = req.args.into_iter().map(OsString::from).collect();
        if !is_daemon_allowed_command(&os_args) {
            let err = lychee_core::Envelope::<()>::failure(
                "daemon",
                ExitCode::InvalidInputOrProtocol,
                "command is not permitted over the local daemon transport".into(),
                vec!["Run this command directly with --no-daemon.".into()],
            );
            let mut out = serde_json::to_vec(&err).unwrap_or_default();
            out.push(b'\n');
            let mut header = [0u8; 5];
            header[0] = ExitCode::InvalidInputOrProtocol.as_u8();
            header[1..5].copy_from_slice(&(out.len() as u32).to_le_bytes());
            let _ = stream.write_all(&header);
            let _ = stream.write_all(&out);
            let _ = stream.write_all(&0u32.to_le_bytes());
            let _ = stream.flush();
            break;
        }
        let (code, stdout, stderr) = {
            let _guard = EXEC_LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let cwd_ok = env::set_current_dir(&req.cwd).is_ok();
            let result = if cwd_ok {
                crate::dispatch_captured(&os_args)
            } else {
                let err = lychee_core::Envelope::<()>::failure(
                    "",
                    ExitCode::CapabilityOrEnv,
                    format!("working directory unavailable: {}", req.cwd.display()),
                    Vec::new(),
                );
                let mut out = serde_json::to_vec(&err).unwrap_or_default();
                out.push(b'\n');
                (ExitCode::CapabilityOrEnv, out, Vec::new())
            };
            let _ = env::set_current_dir(env::temp_dir());
            result
        };
        let mut header = [0u8; 5];
        header[0] = code.as_u8();
        header[1..5].copy_from_slice(&(stdout.len() as u32).to_le_bytes());
        if stream.write_all(&header).is_err()
            || stream.write_all(&stdout).is_err()
            || stream
                .write_all(&(stderr.len() as u32).to_le_bytes())
                .is_err()
            || stream.write_all(&stderr).is_err()
            || stream.flush().is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn online_hotfix_runs_in_the_caller() {
        let args =
            ["lycheedev", "data", "online-hotfix", "SpellName"].map(std::ffi::OsString::from);
        assert!(!super::is_daemon_allowed_command(&args));
    }

    use super::*;

    #[test]
    fn descriptor_requires_a_complete_loopback_endpoint_and_hex_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("descriptor.json");
        let token = "a".repeat(64);
        let desc = DaemonDescriptor {
            version: PROTOCOL_VERSION,
            pid: 1,
            port: 4321,
            token: token.clone(),
            fingerprint: "fingerprint".into(),
        };
        for variant in [
            DaemonDescriptor {
                token: "g".repeat(64),
                ..desc.clone()
            },
            DaemonDescriptor {
                port: 0,
                ..desc.clone()
            },
            DaemonDescriptor {
                pid: 0,
                ..desc.clone()
            },
        ] {
            fs::write(&path, serde_json::to_vec(&variant).unwrap()).unwrap();
            assert!(read_descriptor(&path, &desc.fingerprint).is_none());
        }
        fs::write(&path, serde_json::to_vec(&desc).unwrap()).unwrap();
        assert!(read_descriptor(&path, "other").is_none());
        assert_eq!(
            read_descriptor(&path, &desc.fingerprint).unwrap().token,
            token
        );
    }

    #[test]
    fn daemon_admission_keeps_mutations_and_unlisted_groups_local() {
        for words in [
            &["cache", "clean"][..],
            &["source", "sync"],
            &["live", "run"],
            &["publish", "execute"],
            &["other", "run"],
            &["other", "status"],
            &["live", "doctor", "--fix"],
            &["data", "db2", "--refresh-dbd"],
            &["source", "export-defs", "--output=defs.lua"],
        ] {
            let args: Vec<_> = std::iter::once("lycheedev")
                .chain(words.iter().copied())
                .map(OsString::from)
                .collect();
            assert!(!is_daemon_allowed_command(&args), "{words:?}");
        }
        for words in [["cache", "status"], ["live", "doctor"], ["source", "query"]] {
            let args: Vec<_> = std::iter::once("lycheedev")
                .chain(words)
                .map(OsString::from)
                .collect();
            assert!(is_daemon_allowed_command(&args), "{words:?}");
        }
    }

    #[test]
    fn online_readonly_cache_miss_triggers_direct_fallback() {
        let offline_msg = br#"{"ok":false,"exit_code":3,"error":{"message":"missing offline cache entry (LYCHEEDEV_OFFLINE)"}}"#;
        let other_msg = br#"{"ok":false,"exit_code":3,"error":{"message":"missing client"}}"#;
        if !lychee_core::is_offline()
            && env::var("LYCHEEDEV_DAEMON")
                .ok()
                .is_none_or(|v| v.trim() != "1")
        {
            assert!(should_fallback_on_readonly_miss(
                ExitCode::CapabilityOrEnv.as_u8(),
                offline_msg
            ));
            assert!(!should_fallback_on_readonly_miss(
                ExitCode::CapabilityOrEnv.as_u8(),
                other_msg
            ));
            assert!(!should_fallback_on_readonly_miss(
                ExitCode::Complete.as_u8(),
                offline_msg
            ));
        }
    }
}
