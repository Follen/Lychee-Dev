#![cfg(feature = "publish")]

mod common;

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use common::{cli, data, fixture};
use lychee_publish::platforms::modus::{ZipMember, pack_zip};
use serde_json::{Value, json};

const READBACK: &str = "/api/system/user/backup/detail/81";
const DELETE: &str = "/api/system/user/backup/delete/81";

#[derive(Default)]
struct Remote {
    calls: AtomicUsize,
    delete_sent: AtomicBool,
    delete_verified: AtomicBool,
    writes: AtomicUsize,
}

struct Server {
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    endpoint: String,
    remote: Arc<Remote>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let remote = Arc::new(Remote::default());
        let worker_remote = Arc::clone(&remote);
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => handle(stream, &worker_remote),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        Self {
            stop,
            worker: Some(worker),
            endpoint,
            remote,
        }
    }

    fn config(&self, root: &Path) {
        let config = json!({
            "platform": "modus", "account": "fixture", "device": "fixture",
            "endpoint": self.endpoint, "token": {"value": "fictional-loopback-token"},
        });
        fs::write(root.join("config.json"), config.to_string()).unwrap();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

fn handle(mut stream: TcpStream, remote: &Remote) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let (method, url) = {
        let mut words = line.split_whitespace();
        (
            words.next().unwrap().to_owned(),
            words.next().unwrap().to_owned(),
        )
    };
    let mut len = 0;
    loop {
        line.clear();
        let size = reader.read_line(&mut line).unwrap();
        if size == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            len = value.trim().parse().unwrap();
        }
    }
    assert!(len < 65536);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    remote.calls.fetch_add(1, Ordering::SeqCst);
    let path = url.split('?').next().unwrap();
    let (status, payload) = match (method.as_str(), path) {
        ("GET", READBACK) if remote.delete_verified.load(Ordering::SeqCst) => {
            ("404 Not Found", json!({}))
        }
        ("GET", READBACK) if remote.delete_sent.load(Ordering::SeqCst) => {
            ("503 Service Unavailable", json!({}))
        }
        ("GET", READBACK) => success(json!({"id":81,"serverType":0,"backupName":"same"})),
        ("GET", "/api/system/user/backup/list") if remote.delete_sent.load(Ordering::SeqCst) => {
            success(json!([]))
        }
        ("GET", "/api/system/user/backup/list") => success(json!([{"id":81}])),
        ("POST", "/api/system/user/share/list") => success(json!({"list":[],"total":0})),
        ("POST", "/api/system/user/backup/update") => {
            remote.writes.fetch_add(1, Ordering::SeqCst);
            let body: Value = serde_json::from_slice(&body).unwrap();
            if body["backupName"] == "awaiting" {
                ("503 Service Unavailable", json!({}))
            } else {
                ("400 Bad Request", json!({}))
            }
        }
        ("DELETE", DELETE) => {
            remote.writes.fetch_add(1, Ordering::SeqCst);
            assert!(
                !remote.delete_sent.swap(true, Ordering::SeqCst),
                "duplicate deletion"
            );
            success(json!({}))
        }
        other => panic!("unexpected loopback request {other:?}"),
    };
    let payload = payload.to_string();
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len()).unwrap();
}

fn success(data: Value) -> (&'static str, Value) {
    ("200 OK", json!({"code":200,"data":data}))
}

fn request(root: &Path, id: &str, name: &str, backup: Option<&str>) {
    fs::write(
        root.join("request.json"),
        json!({
            "op_id": id, "platform": "modus", "action": "update",
            "target": {"project": "0", "resource": "backup", "id": "81"},
            "artifact": null, "backup_output": backup, "metadata": {"backupName": name},
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn plan_never_calls_transport_or_creates_a_journal() {
    let temp = fixture();
    let root = temp.path();
    let server = Server::start();
    server.config(root);
    request(root, "planned", "same", None);
    let args = [
        "publish",
        "plan",
        "--request",
        "request.json",
        "--journal",
        "journal",
        "--config",
        "config.json",
    ];
    let plan = data(root, &args);
    assert_eq!(plan["operation"]["state"], "planned");
    assert!(!plan["remote_prerequisites"].as_array().unwrap().is_empty());
    cli(root, &["publish", "plan", "--request", "request.json"], 0);
    assert!(!root.join(".test-home").exists());
    assert!(!root.join("outside").exists());

    request(root, "planned", "same", Some("outside/backup.zip"));
    for action in ["plan", "run"] {
        let mut args = args;
        args[1] = action;
        let response = cli(root, &args, 2);
        assert!(
            response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("backup_output is unsupported"),
            "{response}"
        );
    }
    assert!(!root.join("outside").exists());
    fs::create_dir(root.join("game")).unwrap();
    fs::write(root.join("game/.build.info"), "").unwrap();
    request(root, "planned", "same", Some("game/backup.zip"));
    let denied = cli(root, &args, 2);
    assert!(
        denied["error"]["message"]
            .as_str()
            .unwrap()
            .contains("game root")
    );
    assert!(!root.join("game/backup.zip").exists());
    assert!(!root.join("journal").exists());
    assert_eq!(server.remote.calls.load(Ordering::SeqCst), 0);

    // Unknown field in request JSON surfaces exact serde_json error + schema hint.
    fs::write(
        root.join("bad_request.json"),
        r#"{"op_id":"bad","platform":"modus","action":"update","target":{"project":"0","resource":"backup","id":"1"},"bogus_field":true}"#,
    )
    .unwrap();
    let bad = cli(
        root,
        &["publish", "plan", "--request", "bad_request.json"],
        4,
    );
    assert!(
        bad["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown field `bogus_field`"),
        "{bad}"
    );
    assert!(
        bad["hints"].to_string().contains("describe publish plan"),
        "{bad}"
    );
}

#[test]
fn publish_run_status_and_delete_preserve_terminal_and_uncertain_outcomes() {
    let temp = fixture();
    let root = temp.path();
    let server = Server::start();
    server.config(root);
    let args = [
        "publish",
        "run",
        "--request",
        "request.json",
        "--journal",
        "journal",
        "--config",
        "config.json",
    ];
    request(root, "rejected", "renamed", None);
    let rejected = cli(root, &args, 5);
    assert_eq!(rejected["data"]["operation"]["state"], "rejected");
    assert_eq!(server.remote.writes.load(Ordering::SeqCst), 1);

    request(root, "uncertain", "awaiting", None);
    for _ in 0..2 {
        assert_eq!(cli(root, &args, 6)["data"]["operation"]["state"], "unknown");
    }
    let pending = cli(
        root,
        &[
            "publish",
            "status",
            "--op-id",
            "uncertain",
            "--journal",
            "journal",
            "--config",
            "config.json",
        ],
        6,
    );
    assert_eq!(pending["data"]["operation"]["state"], "unknown");
    assert_eq!(server.remote.writes.load(Ordering::SeqCst), 2);

    request(root, "verified", "same", None);
    let outcome = data(root, &args);
    assert_eq!(outcome["operation"]["state"], "verified");
    assert_eq!(fs::read_dir(root.join("journal")).unwrap().count(), 3);
    let check = |action, code| {
        cli(
            root,
            &[
                "publish",
                action,
                "--op-id",
                "verified",
                "--journal",
                "journal",
                "--config",
                "config.json",
            ],
            code,
        )
    };
    assert_eq!(check("status", 0)["data"]["operation"]["state"], "verified");
    assert_eq!(check("delete", 6)["data"]["operation"]["state"], "unknown");
    assert_eq!(check("status", 6)["data"]["delete_submitted"], true);
    server.remote.delete_verified.store(true, Ordering::SeqCst);
    assert_eq!(check("status", 0)["data"]["operation"]["state"], "deleted");
    assert_eq!(check("delete", 0)["data"]["operation"]["state"], "deleted");
    assert_eq!(server.remote.writes.load(Ordering::SeqCst), 3);
}

#[test]
fn default_journal_tracks_the_operation_in_the_user_home() {
    let temp = fixture();
    let root = temp.path();
    let server = Server::start();
    server.config(root);
    request(root, "default-journal", "same", None);
    let run = cli(
        root,
        &[
            "publish",
            "run",
            "--request",
            "request.json",
            "--config",
            "config.json",
        ],
        0,
    );
    assert_eq!(run["data"]["operation"]["state"], "verified");
    let journal = root.join(".test-home/state/publish");
    let operation = fs::read_dir(journal)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(operation.join("persisted.json").is_file());
    let status = cli(
        root,
        &[
            "publish",
            "status",
            "--op-id",
            "default-journal",
            "--config",
            "config.json",
        ],
        0,
    );
    assert_eq!(status["data"]["operation"], run["data"]["operation"]);
}

#[test]
fn modus_zip_and_metadata_errors_include_both_fix_hints() {
    let temp = fixture();
    let root = temp.path();
    let server = Server::start();
    server.config(root);
    let lua = root.join("Main.lua");
    fs::write(&lua, "local addon = ...").unwrap();
    let zip = pack_zip(&[ZipMember {
        path: lua,
        name: "Addon/Main.lua".into(),
    }])
    .unwrap();
    fs::write(root.join("addon.zip"), zip).unwrap();
    fs::write(
        root.join("request.json"),
        json!({
            "op_id": "bad-zip", "platform": "modus", "action": "upload",
            "target": {"project": "200000081", "resource": "plugin"},
            "artifact": "addon.zip", "metadata": {},
        })
        .to_string(),
    )
    .unwrap();
    for action in ["plan", "run"] {
        let response = cli(
            root,
            &[
                "publish",
                action,
                "--request",
                "request.json",
                "--config",
                "config.json",
            ],
            4,
        );
        let message = response["error"]["message"].as_str().unwrap();
        for problem in [
            "missing a .toc file",
            "ModUs release metadata",
            "version",
            "type",
            "supportedGameVersionsReqs",
        ] {
            assert!(message.contains(problem), "{message}");
        }
        let hints = response["hints"].as_array().unwrap();
        for hint in [
            "<Addon>/<Addon>.toc with a numeric '## Interface:' line",
            "describe publish plan",
        ] {
            assert!(
                hints
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|text| text.contains(hint)),
                "{response}"
            );
        }
    }
    let plan = ["publish", "plan", "--request", "request.json"];
    let toc = root.join("Addon.toc");
    fs::write(&toc, "## Title: Addon").unwrap();
    fs::write(
        root.join("addon.zip"),
        pack_zip(&[ZipMember {
            path: toc,
            name: "Addon/Addon.toc".into(),
        }])
        .unwrap(),
    )
    .unwrap();
    let missing_interface = cli(root, &plan, 4);
    assert!(
        missing_interface["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing a valid numeric")
    );
    assert!(
        missing_interface["hints"]
            .to_string()
            .contains("## Interface:")
    );

    fs::write(root.join("addon.zip"), b"not a ZIP archive").unwrap();
    let corrupt = cli(root, &plan, 4);
    assert!(
        corrupt["error"]["message"]
            .as_str()
            .unwrap()
            .contains("invalid ModUs ZIP archive")
    );
    assert!(!corrupt["hints"].to_string().contains("## Interface:"));

    fs::File::create(root.join("addon.zip"))
        .unwrap()
        .set_len(200 * 1024 * 1024 + 1)
        .unwrap();
    let oversized = cli(root, &plan, 4);
    assert!(
        oversized["error"]["message"]
            .as_str()
            .unwrap()
            .contains("200 MiB")
    );
    assert!(!oversized["hints"].to_string().contains("## Interface:"));
    assert_eq!(server.remote.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn missing_publish_artifact_is_environment_failure() {
    let dir = fixture();
    let root = dir.path();
    request(root, "missing", "same", None);
    let path = root.join("request.json");
    let mut request: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    request["artifact"] = json!("missing.zip");
    fs::write(path, request.to_string()).unwrap();
    cli(root, &["publish", "plan", "--request", "request.json"], 3);
}

#[test]
fn journal_corruption_and_io_failures_have_distinct_exit_codes() {
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    server.config(root);
    request(root, "io-check", "same", None);
    cli(
        root,
        &[
            "publish",
            "run",
            "--request",
            "request.json",
            "--journal",
            "journal",
            "--config",
            "config.json",
        ],
        0,
    );
    let op_dir = fs::read_dir(root.join("journal"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let stage = op_dir.join("persisted.json");
    fs::remove_file(&stage).unwrap();
    fs::create_dir(&stage).unwrap();
    let status = [
        "publish",
        "status",
        "--op-id",
        "io-check",
        "--journal",
        "journal",
        "--config",
        "config.json",
    ];
    cli(root, &status, 8);
    fs::remove_dir(&stage).unwrap();
    fs::write(&stage, b"{broken").unwrap();
    cli(root, &status, 4);
}
