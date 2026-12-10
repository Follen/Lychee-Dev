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
const QR_URL: &str = "heybox://scan?qr=private-qr-challenge";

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
        ("GET", "/account/get_qrcode_url/") => {
            ("200 OK", json!({"status":"ok","result":{"qr_url":QR_URL}}))
        }
        ("GET", "/account/qr_state/") => (
            "200 OK",
            json!({"status":"ok","result":{"error":"expired"}}),
        ),
        ("POST", "/api/system/user/wechat/qrcode/generate") => success(json!({
            "scene":"private-challenge","qrCodeImage":"data:image/png;base64,iVBORw0KGgo="
        })),
        ("GET", "/api/system/user/wechat/qrcode/status/private-challenge") => success(json!({
            "status":"CONFIRMED","token":"private-login-token"
        })),
        ("GET", "/api/system/user/getInfo") => {
            success(json!({"user":{"userId":42,"isAddonAuthor":true}}))
        }
        ("GET", "/account/restore_login") => {
            remote.writes.fetch_add(1, Ordering::SeqCst);
            (
                "200 OK",
                json!({"status":"ok","result":{"profile":{"heybox_id":42},"pkey":"private-renewed","expire_at":4102444800_u64}}),
            )
        }
        ("GET", "/account/logout") => {
            remote.writes.fetch_add(1, Ordering::SeqCst);
            ("200 OK", json!({"status":"ok","result":{}}))
        }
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

#[test]
fn plan_ignores_session_storage_native_signer_and_credentials() {
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    // Opening sessions/<platform> must fail if the CLI touches session storage.
    fs::create_dir(root.join("journal")).unwrap();
    fs::write(root.join("journal/sessions"), "sentinel").unwrap();
    let credential = json!({"env":"LYCHEEDEV_NONEXISTENT_FIXTURE_CREDENTIAL"});
    for (platform, project, metadata, config) in [
        (
            "dd",
            "1",
            json!({"title":"Raid UI"}),
            json!({"dd_root":"missing-dd"}),
        ),
        (
            "blackbox",
            "wowretail",
            json!({"name":"New name"}),
            json!({"api_endpoint":server.endpoint}),
        ),
        ("modus", "5", json!({"backupName":"New name"}), json!({})),
    ] {
        let resource = if platform == "dd" { "share" } else { "backup" };
        fs::write(root.join("request.json"),json!({"op_id":"plan","platform":platform,"action":"update","target":{"resource":resource,"project":project,"id":"81"},"metadata":metadata}).to_string()).unwrap();
        let mut config = config;
        config["platform"] = json!(platform);
        config["endpoint"] = json!(server.endpoint);
        for source in [
            None,
            Some(credential.clone()),
            Some(json!({"value":{"invalid":"inline-credential-marker"}})),
        ] {
            if let Some(source) = source {
                config[match platform {
                    "dd" => "cookie",
                    "blackbox" => "session",
                    _ => "token",
                }] = source;
            }
            fs::write(root.join("config.json"), config.to_string()).unwrap();
            let result = cli(
                root,
                &[
                    "publish",
                    "plan",
                    "--config",
                    "config.json",
                    "--request",
                    "request.json",
                    "--journal",
                    "journal",
                ],
                0,
            );
            assert_eq!(result["data"]["operation"]["state"], "planned");
            assert!(!result.to_string().contains("LYCHEEDEV_NONEXISTENT"));
            assert!(!result.to_string().contains("inline-credential-marker"));
        }
    }
    assert_eq!(server.remote.calls.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read_dir(root.join("journal")).unwrap().count(), 1);
    assert_eq!(
        fs::read(root.join("journal/sessions")).unwrap(),
        b"sentinel"
    );
}

#[test]
fn auth_status_and_local_logout_are_idempotent_for_missing_accounts() {
    let dir = fixture();
    assert_eq!(
        data(
            dir.path(),
            &["publish", "auth-list", "--journal", "journal"]
        ),
        json!({"sessions":[], "unindexed_count":0})
    );
    for platform in ["dd", "blackbox", "modus"] {
        for action in ["auth-status", "auth-logout", "auth-logout"] {
            let response = data(
                dir.path(),
                &[
                    "publish",
                    action,
                    "--platform",
                    platform,
                    "--account",
                    "42",
                    "--journal",
                    "journal",
                ],
            );
            assert_eq!(response["platform"], platform);
            assert_eq!(response["account"], "42");
            assert_eq!(response["authenticated"], false);
        }
    }
    assert!(!dir.path().join("journal").exists());
}

#[test]
fn url_login_writes_the_requested_qr_format_and_keeps_the_challenge_off_the_console() {
    let dir = fixture();
    let server = Server::start();
    for file in ["qr.PNG", "qr.SvG", "qr.TxT", "qr.other"] {
        let output = common::command(dir.path())
            .args([
                "publish",
                "auth-login",
                "--platform",
                "blackbox",
                "--endpoint",
                &server.endpoint,
                "--journal",
                "journal",
                "--qr-out",
                file,
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(5));
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains("private-qr-challenge"));
        }
        let bytes = fs::read(dir.path().join(file)).unwrap();
        match file {
            "qr.PNG" => {
                assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                let pixels = image::load_from_memory(&bytes).unwrap().to_luma8();
                let qr = qrcode::QrCode::new(QR_URL).unwrap();
                let width = (qr.width() as u32 + 8) * 8;
                assert_eq!(pixels.dimensions(), (width, width));
                for (x, y, pixel) in pixels.enumerate_pixels() {
                    let in_symbol = (32..width - 32).contains(&x) && (32..width - 32).contains(&y);
                    let dark = in_symbol
                        && qr[((x / 8 - 4) as usize, (y / 8 - 4) as usize)] == qrcode::Color::Dark;
                    assert_eq!(pixel.0[0], if dark { 0 } else { 255 });
                }
            }
            "qr.TxT" => assert_eq!(bytes, QR_URL.as_bytes()),
            _ => assert!(String::from_utf8(bytes).unwrap().contains("<svg")),
        }
    }
}

#[test]
fn inline_credentials_require_an_explicit_account_before_any_platform_access() {
    let dir = fixture();
    for config in [
        json!({"platform":"dd","cookie":{"value":"private-inline"}}),
        json!({"platform":"blackbox","session":{"env":"private-inline"}}),
        json!({"platform":"modus","token":{"value":"private-inline"}}),
    ] {
        fs::write(dir.path().join("config.json"), config.to_string()).unwrap();
        let out = cli(
            dir.path(),
            &[
                "publish",
                "status",
                "--op-id",
                "absent",
                "--config",
                "config.json",
                "--journal",
                "journal",
            ],
            2,
        );
        let field = if config["platform"] == "dd" {
            "author"
        } else {
            "account"
        };
        assert!(out["error"]["message"].as_str().unwrap().contains(field));
        assert!(!out.to_string().contains("private-inline"));
        assert!(!dir.path().join("journal").exists());
    }
}

#[cfg(windows)]
#[test]
fn auth_list_and_config_hints_discover_only_accounts_on_the_selected_platform() {
    use lychee_publish::session::{SessionStore, StoredSession};
    let dir = fixture();
    let root = dir.path();
    let store = SessionStore::new(root.join("journal"));
    let save_dd = |account: &str| {
        store
            .save(
                account,
                &StoredSession::Dd {
                    uid: account.into(),
                    ntes_yd_sess: "private-dd-cookie".into(),
                    cookie_name: lychee_publish::session::DdSessionCookieName::NtesYdSess,
                    token: None,
                    token_updated_at: None,
                    dd_root: None,
                },
            )
            .unwrap()
    };
    save_dd("alice");
    store
        .save(
            "bob",
            &StoredSession::Modus {
                user_id: "bob".into(),
                token: "private-modus-token".into(),
                device_id: None,
                expire_at: None,
                author_name: None,
            },
        )
        .unwrap();
    let all = data(root, &["publish", "auth-list", "--journal", "journal"]);
    let sessions = all["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0]["account"], "alice");
    assert_eq!(sessions[1]["account"], "bob");
    assert!(!all.to_string().contains("private-"));
    let check = |config: Value, exit| {
        fs::write(root.join("config.json"), config.to_string()).unwrap();
        let out = cli(
            root,
            &[
                "publish",
                "status",
                "--op-id",
                "absent",
                "--config",
                "config.json",
                "--journal",
                "journal",
            ],
            exit,
        );
        assert!(!out.to_string().contains("private-"));
        out["hints"].to_string()
    };
    let wrong = check(json!({"platform":"dd","author":"wrong"}), 3);
    assert!(wrong.contains("alice") && wrong.contains("author") && !wrong.contains("bob"));
    let legacy = root.join("journal/sessions/dd/old.session");
    fs::write(&legacy, b"private-legacy").unwrap();
    let dd = data(
        root,
        &[
            "publish",
            "auth-list",
            "--platform",
            "dd",
            "--journal",
            "journal",
        ],
    );
    assert_eq!(dd, json!({"sessions":[sessions[0]], "unindexed_count":1}));
    let ambiguous = check(json!({"platform":"dd"}), 2);
    assert!(ambiguous.contains("alice") && ambiguous.contains("unindexed"));
    store
        .delete(lychee_publish::PlatformId::Dd, "alice")
        .unwrap();
    assert!(check(json!({"platform":"dd"}), 3).contains("unindexed"));
    fs::remove_file(legacy).unwrap();
    assert!(check(json!({"platform":"dd"}), 3).contains("auth-login"));
    save_dd("alice");
    save_dd("charlie");
    let multiple = check(json!({"platform":"dd"}), 2);
    assert!(
        multiple.contains("alice") && multiple.contains("charlie") && multiple.contains("author")
    );
}

#[test]
#[cfg(windows)]
fn qr_login_persists_only_the_confirmed_account_and_logout_removes_it() {
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    for (account, code, path) in [("43", 2, "wrong.png"), ("42", 0, "login.png")] {
        let result = common::command(root)
            .args([
                "publish",
                "auth-login",
                "--platform",
                "modus",
                "--endpoint",
                &server.endpoint,
                "--account",
                account,
                "--journal",
                "journal",
                "--qr-out",
                path,
            ])
            .output()
            .unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert_eq!(result.status.code(), Some(code), "{stdout} {stderr}");
        for private in ["private-login-token", "private-challenge", "iVBORw0KGgo="] {
            assert!(!stdout.contains(private) && !stderr.contains(private));
        }
        assert_eq!(fs::read(root.join(path)).unwrap(), b"\x89PNG\r\n\x1a\n");
        if code != 0 {
            assert!(!root.join("journal").exists());
        } else {
            assert_eq!(
                serde_json::from_str::<Value>(&stdout).unwrap()["data"]["authenticated"],
                true
            );
        }
    }
    let args = |action| {
        data(
            root,
            &[
                "publish",
                action,
                "--platform",
                "modus",
                "--account",
                "42",
                "--journal",
                "journal",
            ],
        )
    };
    assert_eq!(args("auth-status")["authenticated"], true);
    fs::write(
        root.join("config.json"),
        json!({"platform":"modus","endpoint":server.endpoint}).to_string(),
    )
    .unwrap();
    request(root, "stored-login", "same", None);
    let outcome = cli(
        root,
        &[
            "publish",
            "run",
            "--request",
            "request.json",
            "--config",
            "config.json",
            "--journal",
            "journal",
        ],
        0,
    );
    assert_eq!(outcome["data"]["operation"]["state"], "verified");
    assert!(!outcome.to_string().contains("private-login-token"));
    assert_eq!(args("auth-logout")["authenticated"], false);
    assert_eq!(args("auth-status")["authenticated"], false);
}

#[test]
#[cfg(windows)]
fn blackbox_renews_the_bound_account_before_a_job_and_can_revoke_it_remotely() {
    use lychee_publish::PlatformId;
    use lychee_publish::session::{SessionStore, StoredSession};
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    let store = SessionStore::new(root.join("journal"));
    let session = StoredSession::Blackbox {
        heybox_id: "42".into(),
        pkey: "private-expiring".into(),
        device_id: "device".into(),
        web_version: "1".into(),
        expire_at: Some(1),
        cookies: vec![],
    };
    store.save("42", &session).unwrap();
    fs::write(root.join("config.json"),json!({"platform":"blackbox","account":"42","endpoint":server.endpoint,"api_endpoint":server.endpoint}).to_string()).unwrap();
    let result = cli(
        root,
        &[
            "publish",
            "status",
            "--op-id",
            "absent",
            "--config",
            "config.json",
            "--journal",
            "journal",
        ],
        2,
    );
    assert!(!result.to_string().contains("private-"));
    let Some(StoredSession::Blackbox { pkey, .. }) =
        store.load(PlatformId::Blackbox, "42").unwrap()
    else {
        panic!("missing session")
    };
    assert_eq!(pkey, "private-renewed");
    let revoked = data(
        root,
        &[
            "publish",
            "auth-logout",
            "--platform",
            "blackbox",
            "--account",
            "42",
            "--remote",
            "--api-endpoint",
            &server.endpoint,
            "--journal",
            "journal",
        ],
    );
    assert_eq!(revoked["authenticated"], false);
    assert_eq!(server.remote.writes.load(Ordering::SeqCst), 2);
    assert!(store.load(PlatformId::Blackbox, "42").unwrap().is_none());
}

#[test]
fn dd_metadata_only_updates_match_the_described_request_schema() {
    let dir = fixture();
    let contract = cli(dir.path(), &["describe", "--full", "publish", "plan"], 0);
    let validator =
        jsonschema::validator_for(&contract["data"]["file_schemas"]["request"]).unwrap();
    for (resource, fields) in [
        ("plugin", json!({"name":"Renamed"})),
        ("weak_aura", json!({"version":"2"})),
    ] {
        let mut req = json!({"op_id":"edit","platform":"dd","action":"update",
            "target":{"project":"10001","resource":resource,"id":"81"},"metadata":fields});
        assert!(validator.is_valid(&req), "{req}");
        fs::write(dir.path().join("edit.json"), req.to_string()).unwrap();
        assert_eq!(
            data(dir.path(), &["publish", "plan", "--request", "edit.json"])["operation"]["state"],
            "planned"
        );
        req["metadata"]["sn"] = json!("other");
        assert!(!validator.is_valid(&req));
        req["metadata"] = fields;
        for action in ["create", "upload"] {
            req["action"] = json!(action);
            assert!(!validator.is_valid(&req));
        }
    }
}

#[test]
fn inline_blackbox_renewal_is_ephemeral_and_invalid_auth_never_persists_an_operation() {
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    let mut config = json!({"platform":"blackbox","account":"42","endpoint":server.endpoint,
        "api_endpoint":server.endpoint,"session":{"value":{"platform":"blackbox","heybox_id":"42",
        "pkey":"private-inline","device_id":"device","web_version":"1","expire_at":1,"cookies":[]}}});
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    let args = ["--config", "config.json", "--journal", "journal"];
    let cmd = |command: &[&str], code| cli(root, &[command, &args].concat(), code);
    cmd(&["publish", "status", "--op-id", "missing"], 2);
    assert_eq!(server.remote.calls.load(Ordering::SeqCst), 1);
    assert!(!root.join("journal/sessions").exists());
    config["session"]["value"]["expire_at"] = Value::Null;
    config["session"]["value"]["pkey"] = json!("");
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    fs::write(root.join("request.json"), json!({"op_id":"no-auth","platform":"blackbox","action":"update",
        "target":{"resource":"backup","project":"wowretail","id":"81"},"metadata":{"name":"Renamed"}}).to_string()).unwrap();
    cmd(&["publish", "run", "--request", "request.json"], 3);
    cmd(&["publish", "status", "--op-id", "no-auth"], 2);
    assert_eq!(server.remote.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn invalid_credential_tags_are_redacted_from_cli_errors() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("config.json"),r#"{"platform":"blackbox","account":"42","session":{"value":{"platform":"sensitive-enum-value"}}}"#).unwrap();
    let error = cli(
        root,
        &[
            "publish",
            "status",
            "--op-id",
            "any",
            "--config",
            "config.json",
        ],
        4,
    );
    assert!(!error.to_string().contains("sensitive-enum-value"));
    assert!(error["error"]["message"].as_str().unwrap().contains("line"));
}

#[test]
fn decoupled_sessions_and_sweep_prefix_guard_work_without_polluting_session_dir() {
    let dir = fixture();
    let root = dir.path();
    let server = Server::start();
    let sessions_dir = root.join("saved-sessions");
    let journal_dir = root.join("ephemeral-journal");
    let store = lychee_publish::session::SessionStore::new(&sessions_dir);
    store
        .save(
            "42",
            &lychee_publish::session::StoredSession::Modus {
                user_id: "42".into(),
                token: "valid-modus-token".into(),
                device_id: Some("dev".into()),
                expire_at: None,
                author_name: Some("Fixture".into()),
            },
        )
        .unwrap();
    fs::write(
        root.join("config.json"),
        json!({"platform": "modus", "endpoint": server.endpoint}).to_string(),
    )
    .unwrap();
    // auth-list with --sessions discovers the saved session.
    let listed = data(
        root,
        &[
            "publish",
            "auth-list",
            "--platform",
            "modus",
            "--sessions",
            sessions_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["account"], "42");

    // sweep refuses any prefix that does not start with lychee-e2e-.
    let rejected = cli(
        root,
        &[
            "publish",
            "sweep",
            "--prefix",
            "LycheeGroup",
            "--dry-run",
            "--config",
            "config.json",
            "--journal",
            journal_dir.to_str().unwrap(),
            "--sessions",
            sessions_dir.to_str().unwrap(),
        ],
        2,
    );
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("lychee-e2e-")
    );
    // Ephemeral journal directory was never created under saved-sessions.
    assert!(!sessions_dir.join("delete.lock").exists());
}

#[test]
fn publish_catalog_rejects_conflicting_platform_and_config_flags_without_creating_journal() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("config.json"), r#"{"platform":"modus"}"#).unwrap();
    let out = cli(
        root,
        &[
            "publish",
            "catalog",
            "--platform",
            "modus",
            "--config",
            "config.json",
            "--journal",
            "journal",
        ],
        2,
    );
    assert!(
        out["error"]["message"]
            .as_str()
            .unwrap()
            .contains("either --platform or --config"),
        "{out}"
    );
    assert!(!root.join("journal").exists());
}
#[test]
fn dd_backup_pack_scans_selected_product_and_packs_for_offline_publish_plan() {
    let tmp = fixture();
    let dir = tmp.path();
    let flavor = dir.join("WoW/_forever_");
    for file in [
        "Interface/AddOns/Alpha/main.lua",
        "Interface/Icons/raid.tga",
        "Fonts/Raid.ttf",
        "WTF/Account/Test/Realm/Role/macros.txt",
    ] {
        let path = flavor.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"synthetic").unwrap();
    }
    let scan = data(
        dir,
        &[
            "publish",
            "backup-pack",
            "--platform",
            "dd",
            "--client",
            "WoW",
            "--product",
            "无限服",
            "--scan-only",
        ],
    );
    assert_eq!(scan["kind"], "scan");
    assert_eq!(scan["addons"], json!(["Alpha"]));
    assert_eq!(
        scan["wtf_accounts"][0]["roles"][0]["selector"],
        "Test/Realm/Role"
    );
    let packed = data(
        dir,
        &[
            "publish",
            "backup-pack",
            "--root",
            "WoW/_forever_",
            "--known-addon",
            "Alpha",
            "--font",
            "Raid.ttf",
            "--wtf-role",
            "Test/Realm/Role",
            "--output",
            "pack.zip",
            "--name",
            "测试",
        ],
    );
    assert_eq!(packed["kind"], "packed");
    assert_eq!(packed["manifest"]["game_type"], 7);
    assert_eq!(
        packed["manifest"]["known_addon"]["items"][0]["dirs"],
        json!(["Alpha"])
    );
    assert_eq!(packed["manifest"]["material"]["size"], 0);
    assert_eq!(
        packed["manifest"]["wtf"]["accounts"][0]["servers"][0]["items"],
        json!(["Role"])
    );
    fs::write(dir.join("request.json"),json!({"platform":"dd","action":"upload","op_id":"dd-offline","target":{"resource":"backup","project":"7"},"artifact":"pack.zip","metadata":{}}).to_string()).unwrap();
    fs::write(dir.join("dd.json"), r#"{"platform":"dd","author":"1"}"#).unwrap();
    let plan = data(
        dir,
        &[
            "publish",
            "plan",
            "--request",
            "request.json",
            "--config",
            "dd.json",
            "--journal",
            "never-write",
        ],
    );
    assert_eq!(plan["operation"]["state"], "planned");
    assert_eq!(
        plan["operation"]["artifact"]["blake3"],
        packed["archive_blake3"]
    );
    assert!(!dir.join("never-write").exists());
    let contract = cli(dir, &["describe", "publish", "backup-pack"], 0);
    assert!(contract["data"]["file_schemas"]["spec"]["properties"]["wtf_accounts"].is_object());
    let spec =
        json!({"root":"WoW/_forever_","output":"spec.zip","name":"测试","game_type":7,"all":true});
    fs::write(dir.join("spec.json"), spec.to_string()).unwrap();
    let from_file = data(dir, &["publish", "backup-pack", "--spec", "spec.json"]);
    assert_eq!(
        from_file["manifest"]["unknown_addon"]["items"],
        json!(["Alpha"])
    );
    cli(
        dir,
        &["publish", "backup-pack", "--spec", "spec.json", "--all"],
        2,
    );
    assert!(!dir.join("WoW/inside.zip").exists());
    let invalid = cli(
        dir,
        &[
            "publish",
            "backup-pack",
            "--root",
            "WoW/_forever_",
            "--all",
            "--output",
            "WoW/inside.zip",
        ],
        4,
    );
    assert!(
        invalid["error"]["message"]
            .as_str()
            .unwrap()
            .contains("game")
    );
    assert!(!dir.join("WoW/inside.zip").exists());
}
