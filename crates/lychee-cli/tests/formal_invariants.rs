use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn server(root: &Path, wow_root: Option<&str>, idle: u8) -> Server {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lycheedev"));
    command
        .env("LOCALAPPDATA", root)
        .env("XDG_RUNTIME_DIR", root)
        .env("LYCHEEDEV_DAEMON_SERVE", "1")
        .env("LYCHEEDEV_DAEMON_IDLE_SECS", idle.to_string())
        .env_remove("LYCHEEDEV_WOW_ROOT");
    if let Some(value) = wow_root {
        command.env("LYCHEEDEV_WOW_ROOT", value);
    }
    Server(command.spawn().unwrap())
}

fn descriptor(root: &Path, pid: u32) -> (PathBuf, Value) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Ok(files) = fs::read_dir(root.join("lycheedev-runtime")) {
            for file in files.flatten() {
                let path = file.path();
                if path.extension().is_some_and(|ext| ext == "json")
                    && let Ok(bytes) = fs::read(&path)
                    && let Ok(desc) = serde_json::from_slice::<Value>(&bytes)
                    && desc["pid"] == pid
                {
                    return (path, desc);
                }
            }
        }
        assert!(Instant::now() < deadline, "no descriptor for {pid}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn descriptor_binds_the_binary_and_effective_environment() {
    let dir = tempfile::tempdir().unwrap();
    let mut observations = Vec::new();
    for wow_root in [None, Some(""), Some("other-installation")] {
        let daemon = server(dir.path(), wow_root, 30);
        observations.push(descriptor(dir.path(), daemon.0.id()));
        drop(daemon);
    }
    for i in 0..observations.len() {
        for j in 0..i {
            assert_ne!(observations[i].0, observations[j].0);
            assert_ne!(
                observations[i].1["fingerprint"],
                observations[j].1["fingerprint"]
            );
        }
    }
}

#[test]
fn live_owner_survives_contention_and_crash_allows_takeover() {
    let dir = tempfile::tempdir().unwrap();
    let first = server(dir.path(), None, 30);
    let (path, initial) = descriptor(dir.path(), first.0.id());
    let mut contender = server(dir.path(), None, 30);
    assert!(contender.0.wait().unwrap().success());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        initial
    );
    drop(first);
    let successor = server(dir.path(), None, 30);
    let (new_path, next) = descriptor(dir.path(), successor.0.id());
    assert_eq!(new_path, path);
    assert_ne!(initial["token"], next["token"]);
}

fn products(stream: &mut TcpStream, root: &Path, desc: &Value) {
    let bytes = serde_json::to_vec(&json!({
        "cwd": root, "args": ["lycheedev", "products"], "token": desc["token"],
    }))
    .unwrap();
    stream
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .unwrap();
    stream.write_all(&bytes).unwrap();
    let mut header = [0; 5];
    stream.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 0);
    let size = u32::from_le_bytes(header[1..].try_into().unwrap()) as usize;
    let mut response = vec![0; size];
    stream.read_exact(&mut response).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&response).unwrap()["ok"],
        true
    );
    let mut stderr = [0; 4];
    stream.read_exact(&mut stderr).unwrap();
    assert_eq!(stderr, [0; 4]);
}

#[test]
fn active_connection_drains_before_idle_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let mut daemon = server(dir.path(), None, 2);
    let (path, desc) = descriptor(dir.path(), daemon.0.id());
    let addr = (Ipv4Addr::LOCALHOST, desc["port"].as_u64().unwrap() as u16);
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    products(&mut stream, dir.path(), &desc);
    thread::sleep(Duration::from_secs(3));
    products(&mut stream, dir.path(), &desc);
    drop(stream);
    let mut next = TcpStream::connect(addr).unwrap();
    next.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    products(&mut next, dir.path(), &desc);
    drop(next);
    let deadline = Instant::now() + Duration::from_secs(8);
    while daemon.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "daemon did not stop when idle");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!path.exists());
}

#[test]
fn unavailable_runtime_falls_back_to_the_same_local_result() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("unavailable");
    fs::write(&runtime, b"untouched").unwrap();
    let run = |direct| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lycheedev"));
        command
            .env_remove("LYCHEEDEV_NO_DAEMON")
            .env_remove("LYCHEEDEV_DAEMON_SERVE")
            .env("LOCALAPPDATA", &runtime)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("LYCHEEDEV_DAEMON", "1")
            .env("LYCHEEDEV_DAEMON_WAIT", "1");
        if direct {
            command.arg("--no-daemon");
        }
        command.arg("products").output().unwrap()
    };
    let local = run(true);
    let fallback = run(false);
    assert!(local.status.success() && fallback.status.success());
    assert_eq!(local.stdout, fallback.stdout);
    assert_eq!(local.stderr, fallback.stderr);
    assert_eq!(fs::read(runtime).unwrap(), b"untouched");
}

#[test]
#[cfg(any(unix, windows))]
fn linked_runtime_is_rejected_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    fs::create_dir(&target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, dir.path().join("lycheedev-runtime")).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .current_dir(dir.path())
            .args(["/D", "/C", "mklink", "/J", "lycheedev-runtime", "target"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut daemon = server(dir.path(), None, 1);
    assert!(!daemon.0.wait().unwrap().success());
    assert!(fs::read_dir(target).unwrap().next().is_none());
}
