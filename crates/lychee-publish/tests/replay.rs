mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::{Response, Server, archive};
use lychee_publish::platforms::blackbox::Blackbox;
use lychee_publish::platforms::curseforge::CurseForge;
use lychee_publish::platforms::dd::{Dd, DdSigner, SignedRequest};
use lychee_publish::platforms::modus::Modus;
use lychee_publish::platforms::newbee::{NewBee, Options};
use lychee_publish::{
    Action, Outcome, PlanMode, PlatformId, PublishEngine, PublishError, PublishPlatform,
    PublishRequest, Readback, Receipt, Resource, Run, State, Target,
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use tempfile::tempdir;
use url::Url;

fn request(platform: PlatformId, resource: Resource, project: &str) -> PublishRequest {
    PublishRequest {
        op_id: "test-operation".into(),
        platform,
        action: Action::Upload,
        target: Target {
            project: project.into(),
            resource,
            id: None,
        },
        artifact: None,
        backup_output: None,
        metadata: json!({}),
    }
}

fn cf_request(root: &Path, archive: &[u8]) -> PublishRequest {
    let path = root.join("Fixture.zip");
    fs::write(&path, archive).unwrap();
    let mut request = request(PlatformId::Curseforge, Resource::Plugin, "23");
    request.artifact = Some(path);
    request.metadata =
        json!({"releaseType": "release", "changelog": "Fixture", "gameVersions": [123]});
    request
}

fn fixture_key() -> Result<String, PublishError> {
    Ok("fictional-fixture-only".into())
}

fn cf(server: &Server) -> CurseForge {
    CurseForge::with_endpoints(
        "fixture",
        &server.url,
        &server.url,
        fixture_key,
        fixture_key,
    )
    .unwrap()
}

async fn execute(
    engine: &PublishEngine<'_, impl PublishPlatform>,
    request: &PublishRequest,
) -> Outcome {
    let Run::Execute(outcome) = engine.run(PlanMode::Execute, request).await.unwrap() else {
        panic!("execute mode returned a plan");
    };
    outcome
}

fn file_row(bytes: &[u8]) -> Value {
    json!({"id": 81, "modId": 23, "fileLength": bytes.len(),
        "hashes": [{"algo": 1, "value": hex::encode(Sha1::digest(bytes))}]})
}

fn list(files: &[Value]) -> Response {
    Response::json(
        200,
        json!({"data": files, "pagination": {
            "index": 0, "resultCount": files.len(), "totalCount": files.len()
        }}),
    )
}

#[tokio::test]
async fn curseforge_checks_baseline_and_requested_display_name_even_with_a_receipt() {
    for (old, displayed) in [
        (true, Some("New release")),
        (false, Some("Other release")),
        (false, None),
        (false, Some("New release")),
    ] {
        let bytes = archive();
        let mut row = file_row(&bytes);
        if let Some(name) = displayed {
            row["displayName"] = json!(name);
        }
        let server = Server::start(move |r, _| {
            match (r.method.as_str(), r.path.split('?').next().unwrap()) {
                ("GET", "/v1/mods/23/files") if old => list(std::slice::from_ref(&row)),
                ("GET", "/v1/mods/23/files") => list(&[]),
                ("GET", "/v1/mods/23/files/81") => Response::json(200, json!({"data":row})),
                ("POST", "/api/projects/23/upload-file") => Response::json(200, json!({"id":81})),
                route => panic!("unexpected request {route:?}"),
            }
        })
        .await;
        let dir = tempdir().unwrap();
        let platform = cf(&server);
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let mut req = cf_request(dir.path(), &bytes);
        req.metadata["displayName"] = json!("New release");
        let expected = if !old && displayed == Some("New release") {
            State::Verified
        } else {
            State::Unknown
        };
        let out = execute(&engine, &req).await;
        assert_eq!(out.operation.state, expected);
        if old {
            assert!(out.receipt.is_none());
        }
        assert_eq!(
            engine.resume(&req.op_id).await.unwrap().operation.state,
            expected
        );
    }
}

async fn backup_server_with_uncertain_delete() -> Server {
    Server::start(|r, _| match r.path.as_str() {
        "/api/system/user/backup/detail/81" => Response::json(
            200,
            json!({"code":200,"data":{"id":81,"serverType":0,"backupName":"same"}}),
        ),
        "/api/system/user/backup/list" => {
            Response::json(200, json!({"code":200,"data":[{"id":81}]}))
        }
        "/api/system/user/share/list" => {
            Response::json(200, json!({"code":200,"data":{"list":[],"total":0}}))
        }
        "/api/system/user/backup/delete/81" => Response::bytes(503, vec![]),
        route => panic!("unexpected request {route}"),
    })
    .await
}

#[tokio::test]
async fn two_operations_cannot_delete_the_same_remote_backup_twice() {
    let server = backup_server_with_uncertain_delete().await;
    let platform = Modus::with_endpoint("fixture", None, &server.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let first = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let second = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let mut req = request(PlatformId::Modus, Resource::Backup, "0");
    req.target.id = Some("81".into());
    req.action = Action::Update;
    req.metadata = json!({"backupName":"same"});
    for id in ["one", "two"] {
        req.op_id = id.into();
        assert_eq!(execute(&first, &req).await.operation.state, State::Verified);
    }
    let (a, b) = tokio::join!(first.delete("one"), second.delete("two"));
    assert!(matches!(
        (&a, &b),
        (Ok(_), Err(PublishError::Pending(_))) | (Err(PublishError::Pending(_)), Ok(_))
    ));
    let blocked = if a.is_err() { "one" } else { "two" };
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    assert!(matches!(
        reopened.delete(blocked).await,
        Err(PublishError::Pending(_))
    ));
    assert_eq!(
        server.count("DELETE", "/api/system/user/backup/delete/81"),
        1
    );
}

#[tokio::test]
async fn independent_endpoints_can_each_delete_backup_81_in_one_journal() {
    let servers = [
        backup_server_with_uncertain_delete().await,
        backup_server_with_uncertain_delete().await,
    ];
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let mut req = request(PlatformId::Modus, Resource::Backup, "0");
    req.target.id = Some("81".into());
    req.action = Action::Update;
    req.metadata = json!({"backupName":"same"});
    for (server, id) in servers.iter().zip(["one", "two"]) {
        let platform = Modus::with_endpoint("fixture", None, &server.url, fixture_key).unwrap();
        let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
        req.op_id = id.into();
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Verified
        );
        assert!(engine.delete(id).await.unwrap().delete_submitted);
        assert_eq!(
            server.count("DELETE", "/api/system/user/backup/delete/81"),
            1
        );
    }
}

#[tokio::test]
async fn plan_has_zero_side_effects() {
    let mock = Server::start(|_, _| Response::json(500, json!({}))).await;
    let credential_reads = Arc::new(AtomicUsize::new(0));
    let reads = credential_reads.clone();
    let platform = CurseForge::with_endpoints(
        "fixture",
        &mock.url,
        &mock.url,
        move || {
            reads.fetch_add(1, Ordering::SeqCst);
            Err(PublishError::Capability(
                "missing fixture credential".into(),
            ))
        },
        fixture_key,
    )
    .unwrap();
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let game = dir.path().join("game");
    fs::create_dir(&game).unwrap();
    let mut request = cf_request(dir.path(), &archive());
    let engine = PublishEngine::new(&platform, &journal, std::slice::from_ref(&game)).unwrap();
    let Run::Plan(plan) = engine.run(PlanMode::Plan, &request).await.unwrap() else {
        panic!("plan mode executed");
    };
    assert!(plan.operation.artifact.is_some());
    assert!(!plan.remote_prerequisites.is_empty());
    request.backup_output = Some(dir.path().join("safe/new.backup"));
    for mode in [PlanMode::Plan, PlanMode::Execute] {
        let error = engine.run(mode, &request).await.unwrap_err();
        assert!(
            matches!(error, PublishError::Selection(ref message) if message.contains("backup_output"))
        );
        assert!(!request.backup_output.as_ref().unwrap().exists());
    }
    request.backup_output = Some(game.join("forbidden.backup"));
    assert_eq!(
        engine
            .run(PlanMode::Plan, &request)
            .await
            .unwrap_err()
            .exit_code(),
        4
    );
    assert_eq!(credential_reads.load(Ordering::SeqCst), 0);
    assert!(mock.calls().is_empty());
    assert!(!journal.exists());
}

#[tokio::test]
async fn server_error_after_commit_resumes_by_readback_only() {
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let bytes = archive();
    let request = cf_request(dir.path(), &bytes);
    let file = file_row(&bytes);
    let persisted = journal.join(blake3::hash(request.op_id.as_bytes()).to_hex().as_str());
    let submitted = Arc::new(AtomicBool::new(false));
    let remote = submitted.clone();
    let mock = Server::start(move |request, _| {
        if request.method == "POST" {
            let record: Value =
                serde_json::from_slice(&fs::read(persisted.join("persisted.json")).unwrap())
                    .unwrap();
            assert_eq!(record["state"], "persisted");
            let claim: Value =
                serde_json::from_slice(&fs::read(persisted.join("submitted.json")).unwrap())
                    .unwrap();
            assert_eq!(claim["baseline"], json!([]));
            let payload = String::from_utf8_lossy(&request.body);
            assert!(payload.contains("Fixture.zip") && payload.contains("releaseType"));
            remote.store(true, Ordering::SeqCst);
            Response::json(500, json!({}))
        } else if remote.load(Ordering::SeqCst) {
            list(std::slice::from_ref(&file))
        } else {
            list(&[])
        }
    })
    .await;
    let platform = cf(&mock);
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert_eq!(
        (result.operation.state, result.exit_code()),
        (State::Unknown, 6)
    );
    assert!(submitted.load(Ordering::SeqCst));
    let reloaded = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let verified = reloaded.resume(&request.op_id).await.unwrap();
    assert_eq!(
        (verified.operation.state, verified.exit_code()),
        (State::Verified, 0)
    );
    assert_eq!(execute(&reloaded, &request).await, verified);
    assert_eq!(mock.count("POST", "/api/projects/23/upload-file"), 1);
    assert_eq!(mock.count("GET", "/v1/mods/23/files"), 2);
}

#[tokio::test]
async fn cancelled_caller_after_submit_leaves_one_remote_write() {
    let dir = tempdir().unwrap();
    let bytes = archive();
    let request = cf_request(dir.path(), &bytes);
    let file = file_row(&bytes);
    let uploaded = AtomicBool::new(false);
    let mock = Server::start(move |request, _| {
        if request.method == "POST" {
            uploaded.store(true, Ordering::SeqCst);
            Response::json(200, json!({"id": 81})).delayed(Duration::from_secs(10))
        } else if uploaded.load(Ordering::SeqCst) {
            list(std::slice::from_ref(&file))
        } else {
            list(&[])
        }
    })
    .await;
    let platform = cf(&mock);
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    {
        let execute = engine.run(PlanMode::Execute, &request);
        tokio::pin!(execute);
        tokio::select! {
            _ = async {
                tokio::time::timeout(Duration::from_secs(3), async {
                    while mock.count("POST", "/api/projects/23/upload-file") == 0 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }).await.unwrap();
            } => {},
            result = &mut execute => panic!("upload returned before cancellation: {result:?}"),
        }
    }
    let fresh = PublishEngine::new(&platform, &journal, &[]).unwrap();
    assert_eq!(
        fresh.status(&request.op_id).await.unwrap().operation.state,
        State::Verified
    );
    assert_eq!(execute(&fresh, &request).await.exit_code(), 0);
    assert_eq!(mock.count("POST", "/api/projects/23/upload-file"), 1);
}

#[tokio::test]
async fn concurrent_callers_share_one_submission_claim() {
    let dir = tempdir().unwrap();
    let bytes = archive();
    let request = cf_request(dir.path(), &bytes);
    let file = file_row(&bytes);
    let mock = Server::start(move |request, _| {
        if request.method == "POST" {
            Response::json(200, json!({"id": 81})).delayed(Duration::from_millis(20))
        } else if request.path == "/v1/mods/23/files/81" {
            Response::json(200, json!({"data": file}))
        } else {
            list(&[])
        }
    })
    .await;
    let platform = cf(&mock);
    let journal = dir.path().join("journal");
    let first = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let second = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let (a, b) = tokio::join!(execute(&first, &request), execute(&second, &request));
    assert!(a.exit_code() == 0 || b.exit_code() == 0);
    assert_eq!(first.status(&request.op_id).await.unwrap().exit_code(), 0);
    assert_eq!(mock.count("POST", "/api/projects/23/upload-file"), 1);
}

#[tokio::test]
async fn rejected_never_resumes_or_deletes() {
    let dir = tempdir().unwrap();
    let request = cf_request(dir.path(), &archive());
    let mock = Server::start(|request, _| {
        if request.method == "POST" {
            Response::json(403, json!({}))
        } else {
            list(&[])
        }
    })
    .await;
    let platform = cf(&mock);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let rejected = execute(&engine, &request).await;
    assert_eq!(
        (rejected.operation.state, rejected.exit_code()),
        (State::Rejected, 5)
    );
    let calls = mock.calls().len();
    assert_eq!(engine.status(&request.op_id).await.unwrap(), rejected);
    assert_eq!(engine.resume(&request.op_id).await.unwrap(), rejected);
    assert_eq!(execute(&engine, &request).await, rejected);
    assert_eq!(
        engine.delete(&request.op_id).await.unwrap_err().exit_code(),
        5
    );
    assert_eq!(mock.calls().len(), calls);
}

#[tokio::test]
async fn curseforge_reads_official_game_versions() {
    let mock = Server::start(|request, _| {
        assert_eq!(request.path, "/api/game/versions");
        Response::json(200, json!([{"id": 11, "name": "fixture"}]))
    })
    .await;
    assert_eq!(cf(&mock).game_versions().await.unwrap()[0]["id"], 11);
}

fn blackbox(server: &Server) -> Blackbox {
    Blackbox::from_session_provider("fixture", &server.url, || {
        Ok(lychee_publish::session::StoredSession::Blackbox {
            heybox_id: "fixture".into(),
            pkey: "key-fixture".into(),
            device_id: "fixture-device".into(),
            web_version: "1".into(),
            expire_at: None,
            cookies: vec![],
        })
    })
    .unwrap()
}

fn blackbox_reply(value: Value) -> Response {
    Response::json(200, json!({"status": "ok", "result": value}))
}

fn query(request: &common::Request, field: &str) -> usize {
    let url = Url::parse(&format!("http://127.0.0.1{}", request.path)).unwrap();
    url.query_pairs()
        .find(|(key, _)| key == field)
        .unwrap()
        .1
        .parse()
        .unwrap()
}

#[tokio::test]
async fn blackbox_total_zero_inherits_first_page_for_133_173_205() {
    for total in [133, 173, 205] {
        let server = Server::start(move |request, _| {
            let offset = query(request, "offset");
            let rows: Vec<_> = (offset + 1..=(offset + 100).min(total))
                .map(|id| json!({"id": id, "moduleId": 23}))
                .collect();
            blackbox_reply(
                json!({"total": if offset == 0 { total } else { 0 }, "versionList": rows}),
            )
        })
        .await;
        let platform = blackbox(&server);
        let versions = platform.versions("23").await.unwrap();
        assert_eq!(versions.len(), total);
        assert_eq!(versions[total - 1]["id"], total);
    }
}

#[tokio::test]
async fn blackbox_rejects_invalid_continuation_pages() {
    for continuation in [
        json!({"total": 0, "versionList": []}),
        json!({"total": -1, "versionList": [{"id": 101}]}),
        json!({"total": "0", "versionList": [{"id": 101}]}),
        json!({"total": 104, "versionList": [{"id": 101}]}),
        json!({"count": 0, "versionList": [{"id": 101}]}),
        json!({"total": 0, "count": 0, "versionList": [{"id": 101}]}),
        json!({"total": 0, "count": 101, "versionList": [{"id": 101}]}),
        json!({"total": 0, "versionList": [{"id": 100}]}),
        json!({"total": 0, "versionList": [{"id": 101, "moduleId": 99}]}),
        json!({"total": 0, "versionList": [{"id": 0}]}),
        json!({"total": 0, "versionList": [{"id": 101}, {"id": 102}]}),
    ] {
        let server = Server::start(move |request, _| {
            if query(request, "offset") == 0 {
                blackbox_reply(json!({"total": 101, "versionList": (1..=100).map(|id| json!({"id": id})).collect::<Vec<_>>()}))
            } else {
                blackbox_reply(continuation.clone())
            }
        }).await;
        assert!(blackbox(&server).versions("23").await.is_err());
    }
}

#[tokio::test]
async fn blackbox_delete_readback_finds_target_on_continuation_page() {
    let server = Server::start(|request, _| {
        let offset = query(request, "offset");
        blackbox_reply(json!({"total": if offset == 0 { 101 } else { 0 },
            "versionList": (offset + 1..=(offset + 100).min(101)).map(|id| json!({"id": id})).collect::<Vec<_>>()}))
    }).await;
    let platform = blackbox(&server);
    let dir = tempdir().unwrap();
    let mut request = request(PlatformId::Blackbox, Resource::Plugin, "23");
    let file = dir.path().join("Fixture.zip");
    fs::write(&file, archive()).unwrap();
    request.artifact = Some(file);
    request.metadata = json!({"name": "fixture", "type": 1, "gameVersions": [23]});
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let Run::Plan(plan) = engine.run(PlanMode::Plan, &request).await.unwrap() else {
        panic!("expected plan");
    };
    assert_eq!(
        platform
            .readback_delete(
                &plan.operation,
                &Receipt {
                    remote_id: "101".into()
                }
            )
            .await
            .unwrap(),
        Readback::Pending
    );
    assert_eq!(
        platform
            .readback_delete(
                &plan.operation,
                &Receipt {
                    remote_id: "102".into()
                }
            )
            .await
            .unwrap(),
        Readback::Deleted
    );
}

#[derive(Clone, Copy)]
enum Reference {
    AmbiguousClassic,
    Active,
    Broken,
    Clear,
}

async fn check_blackbox_delete(reference: Reference) {
    let renamed = AtomicBool::new(false);
    let deleted = AtomicBool::new(false);
    let details = AtomicUsize::new(0);
    let server = Server::start(move |request, _| {
        let path = request.path.split('?').next().unwrap();
        match path {
            "/wow/get_user_configuration_backup_list/" => {
                let rows = if deleted.load(Ordering::SeqCst) {
                    json!([])
                } else {
                    let name = if renamed.load(Ordering::SeqCst) {
                        "After"
                    } else {
                        "Before"
                    };
                    json!([{"ID": "backup", "IsClassic": matches!(reference, Reference::AmbiguousClassic), "Name": name}])
                };
                blackbox_reply(json!({"backupList": rows}))
            }
            "/wow/rename_user_configuration_backup/" => {
                renamed.store(true, Ordering::SeqCst);
                blackbox_reply(json!({}))
            }
            "/wow/v2/share/list/" => match reference {
                Reference::Active => {
                    blackbox_reply(json!({"shares": [{"ShareID": "public", "BackupID": "backup"}]}))
                }
                Reference::Broken => blackbox_reply(
                    json!({"shares": [{"ShareID": "same", "BackupID": "unrelated"}]}),
                ),
                Reference::AmbiguousClassic => panic!("attempted to guess branch scope"),
                Reference::Clear => blackbox_reply(json!({"shares": []})),
            },
            "/wow/remove_user_configuration_backup/" => {
                deleted.store(true, Ordering::SeqCst);
                blackbox_reply(json!({}))
            }
            "/wow/download_user_configuration/" => {
                assert!(request.path.contains("backup_id=backup"));
                assert!(deleted.load(Ordering::SeqCst));
                match details.fetch_add(1, Ordering::SeqCst) {
                    0 => blackbox_reply(json!({"ID":"backup"})),
                    1 => Response::json(403, json!({})),
                    2 => Response::json(404, json!({"status":"failed","msg":"component not found"})),
                    _ => Response::json(404, json!({"status":"failed","msg":"backup not found"})),
                }
            }
            _ => Response::json(500, json!({})),
        }
    })
    .await;
    let platform = blackbox(&server);
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Blackbox, Resource::Backup, "wowretail");
    request.target.id = Some("backup".into());
    request.action = Action::Update;
    request.metadata = json!({"name": "After"});
    assert_eq!(execute(&engine, &request).await.exit_code(), 0);
    let result = engine.delete(&request.op_id).await;
    let deletes = server.count("POST", "/wow/remove_user_configuration_backup/");
    match reference {
        Reference::Clear => {
            assert_eq!(result.unwrap().operation.state, State::Unknown);
            for _ in 0..2 {
                assert_eq!(
                    engine.status(&request.op_id).await.unwrap().operation.state,
                    State::Unknown
                );
            }
            assert_eq!(
                engine.delete(&request.op_id).await.unwrap().operation.state,
                State::Deleted
            );
            assert_eq!(deletes, 1);
        }
        Reference::Active => {
            assert_eq!(result.unwrap_err().exit_code(), 5);
            assert_eq!(deletes, 0);
        }
        Reference::AmbiguousClassic => {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("branch is unknown")
            );
            assert_eq!(server.count("POST", "/wow/v2/share/list/"), 0);
            assert_eq!(deletes, 0);
        }
        Reference::Broken => {
            assert_eq!(result.unwrap_err().exit_code(), 4);
            assert_eq!(deletes, 0);
        }
    }
}

#[tokio::test]
async fn no_unverified_delete_with_active_reference() {
    check_blackbox_delete(Reference::Active).await;
}

#[tokio::test]
async fn no_unverified_delete_with_broken_pagination() {
    check_blackbox_delete(Reference::Broken).await;
}

#[tokio::test]
async fn ambiguous_classic_backup_cannot_be_deleted() {
    check_blackbox_delete(Reference::AmbiguousClassic).await;
}

#[tokio::test]
async fn verified_delete_is_submitted_once_and_read_back() {
    check_blackbox_delete(Reference::Clear).await;
}

struct MockDdSigner;

impl DdSigner for MockDdSigner {
    fn sign(&self, url: &Url, _body: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        Ok(SignedRequest {
            url: url.to_string(),
            headers: vec![("x-w163-token".into(), "fixture".into())],
        })
    }
}

#[tokio::test]
async fn dd_weakaura_author_submission_and_content_readback() {
    let code = "!WA:2!not-real-fixture";
    let server = Server::start(move |request, _| {
        assert_eq!(request.headers["x-w163-token"], "fixture");
        let result = if request.path.starts_with("/wa/list?") {
            json!({"wa_list":[]})
        } else if request.path == "/wa/create" {
            assert_eq!(serde_json::from_slice::<Value>(&request.body).unwrap()["content"], code);
            json!({"sn": "fixture"})
        } else {
            assert_eq!(request.path, "/wa/detail?sn=fixture");
            json!({"sn": "fixture", "game_type": 1, "name": "Fixture", "version": "1.0", "content": code})
        };
        Response::json(200, json!({"code": 0, "result": result}))
    }).await;
    let platform = Dd::with_endpoint("fixture", &server.url, MockDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Dd, Resource::WeakAura, "1");
    let path = dir.path().join("wa.txt");
    fs::write(&path, code).unwrap();
    request.artifact = Some(path);
    request.metadata = json!({"name": "Fixture", "version": "1.0"});
    assert_eq!(execute(&engine, &request).await.exit_code(), 0);
    assert_eq!(server.count("POST", "/wa/create"), 1);
    assert_eq!(server.count("GET", "/wa/detail"), 1);
}

#[tokio::test]
async fn modus_release_uses_reserved_identity_and_verified_archive() {
    let bytes = archive();
    let published = bytes.clone();
    let server = Server::start(move |request, base| {
        let games = json!([{"gameVersion": "12.1.5", "server": "wow_retail"}]);
        let value = match request.path.as_str() {
            "/api/game/data/author/project/fileId/200000023" => json!({"fileId": 81}),
            "/api/game/data/author/project/upload" => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                assert!(body.get("fileId").is_none());
                assert_eq!(body["tocVersion"], "fixture-1");
                assert_eq!(body["type"], "Release");
                json!({})
            }
            "/api/game/data/author/project/file/upload/signature/200000023/81" => {
                json!({"signedUrl": format!("{base}/object?s=fixture")})
            }
            "/object?s=fixture" => {
                assert_eq!(request.method, "PUT");
                assert_eq!(request.body, published);
                return Response::bytes(200, vec![]);
            }
            "/api/game/data/author/project/file/detail/81" => json!({
                "fileId": 81, "projectId": 200000023, "path": format!("{base}/object"),
                "version": "v1", "type": "Release", "supportedGameVersions": games
            }),
            "/object" => return Response::bytes(200, published.clone()),
            _ => panic!("unexpected fixture request {:?}", request.path),
        };
        Response::json(200, json!({"code": 200, "data": value}))
    })
    .await;
    let platform = Modus::with_endpoint("fixture", None, &server.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Modus, Resource::Plugin, "200000023");
    let file = dir.path().join("Fixture.zip");
    fs::write(&file, &bytes).unwrap();
    request.artifact = Some(file);
    request.metadata = json!({"version": "v1", "type": "Release", "supportedGameVersionsReqs": [{"gameVersion": "12.1.5", "server": "wow_retail"}]});
    assert_eq!(execute(&engine, &request).await.exit_code(), 0);
    assert_eq!(server.count("PUT", "/object"), 1);
    assert_eq!(
        server.count("POST", "/api/game/data/author/project/upload"),
        1
    );
}

#[tokio::test]
async fn modus_image_mutations_stay_pending_without_image_readback() {
    let server = Server::start(|request, _| {
        assert_eq!(request.path, "/api/game/data/author/project/update");
        Response::json(200, json!({"code": 200, "data": {}}))
    })
    .await;
    let platform = Modus::with_endpoint("fixture", None, &server.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Modus, Resource::Project, "200000023");
    request.target.id = Some("200000023".into());
    request.action = Action::Update;
    request.metadata = json!({"imagesOps": [{"op": "delete", "name": "fixture.webp"}]});
    assert_eq!(execute(&engine, &request).await.exit_code(), 6);
    assert_eq!(engine.status(&request.op_id).await.unwrap().exit_code(), 6);
    assert_eq!(server.calls().len(), 1);
}

#[tokio::test]
async fn newbee_mock_official_cli_verifies_original_receipt() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("ncc.json"), r#"{"id":23}"#).unwrap();
    fs::write(project.join("Fixture.toc"), "## Interface: 120105").unwrap();
    let cli = dir.path().join("ncc.cjs");
    fs::write(
        &cli,
        r#"
const fs = require("node:fs");
const path = require("node:path");
const args = process.argv.slice(2);
const root = process.env.USERPROFILE;
const state = path.join(root, "mock-remote.json");
let value;
if (args[0] === "whoami") {
  value = { id: 15 };
} else if (args[2] === "versions") {
  if (args[5] !== "23") process.exit(9);
  const list = fs.existsSync(state) ? [JSON.parse(fs.readFileSync(state))] : [];
  value = {total: list.length, list};
} else if (args[2] === "push") {
  if (args[5] !== "23" || args[7] !== "v1" || fs.existsSync(state)) process.exit(10);
  value = { uploaded: true, mod_id: 23, version: "v1", server_result: {file_id: 81} };
  fs.writeFileSync(state, JSON.stringify({file_id: 81, version_name: "v1"}));
} else {
  process.exit(11);
}
process.stdout.write(JSON.stringify(value));
"#,
    )
    .unwrap();
    let platform = NewBee::new(
        "15",
        Options {
            cli_path: Some(cli),
            profile: Some(dir.path().to_owned()),
        },
    )
    .unwrap();
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let mut request = request(PlatformId::Newbee, Resource::Plugin, "23");
    request.artifact = Some(project);
    request.metadata = json!({"version": "v1"});
    assert!(matches!(
        engine.run(PlanMode::Plan, &request).await.unwrap(),
        Run::Plan(_)
    ));
    assert!(!dir.path().join("mock-remote.json").exists());
    assert!(!journal.exists());
    let result = execute(&engine, &request).await;
    assert_eq!(result.exit_code(), 0, "{result:?}");
    assert_eq!(result.receipt.as_ref().unwrap().remote_id, "81");
    assert_eq!(engine.resume(&request.op_id).await.unwrap(), result);
}

fn newbee_push_fixture(root: &Path, reply: &Value, exit: i32) -> NewBee {
    fs::write(
        root.join("push.json"),
        json!({"reply": reply, "exit": exit}).to_string(),
    )
    .unwrap();
    let cli = root.join("ncc.cjs");
    fs::write(
        &cli,
        r#"
const fs = require("node:fs");
const args = process.argv.slice(2);
const pushed = "push.called";
let value;
if (args[0] === "whoami") {
  value = {id: 15};
} else if (args[2] === "push") {
  const {reply, exit} = JSON.parse(fs.readFileSync("push.json"));
  fs.writeFileSync(pushed, "once", {flag: "wx"});
  if (reply === null) process.exit(exit);
  value = reply;
  process.exitCode = exit;
} else if (args[0] === "wow" && args[1] === "wa" && args[2] === "pull") {
  if (args[3] !== "23" || args[4] !== "--out" || !args[5]) process.exit(11);
  if (fs.existsSync("remote-wa.json")) {
    value = JSON.parse(fs.readFileSync("remote-wa.json"));
  } else if (fs.existsSync(pushed)) {
    value = {wa_id: 23, version: "1.0.1", wa_str: "!WA:fixture", wa_log: "Fixture"};
    if (fs.existsSync("pull.json")) value = JSON.parse(fs.readFileSync("pull.json"));
  } else {
    value = {wa_id: 23, version: "1.0.0", wa_str: "!WA:old"};
  }
  fs.writeFileSync(args[5], value.wa_str);
} else if (args[2] === "versions") {
  let list = fs.existsSync(pushed) || fs.existsSync("existing-version") ? [{file_id: 81, version_name: "1.0.1"}] : [];
  if (list.length && fs.existsSync("version-row.json")) Object.assign(list[0],JSON.parse(fs.readFileSync("version-row.json")));
  const snapshot = fs.existsSync(pushed) ? "after.json" : "before.json";
  if (fs.existsSync(snapshot)) list = JSON.parse(fs.readFileSync(snapshot));
  value = {total: list.length, list};
} else {
  process.exit(11);
}
process.stdout.write(JSON.stringify(value));
"#,
    )
    .unwrap();
    NewBee::new(
        "15",
        Options {
            cli_path: Some(cli),
            profile: Some(root.to_owned()),
        },
    )
    .unwrap()
}

fn newbee_push_request(root: &Path, resource: Resource) -> PublishRequest {
    let mut request = request(PlatformId::Newbee, resource, "23");
    let artifact = if resource == Resource::Plugin {
        let dir = root.join("project");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("ncc.json"), r#"{"id":23}"#).unwrap();
        dir
    } else {
        let file = root.join("wa.txt");
        fs::write(&file, "!WA:fixture").unwrap();
        file
    };
    request.artifact = Some(artifact);
    request.metadata = json!({"version": "1.0.1", "changelog": "Fixture"});
    request
}

#[tokio::test]
async fn newbee_plugin_resolves_nested_top_level_and_absent_file_ids() {
    for location in ["nested", "top", "absent"] {
        let dir = tempdir().unwrap();
        let mut response = json!({"uploaded":true,"mod_id":23,"version":"1.0.1","server_result":{},"zip_bytes":125});
        match location {
            "nested" => response["server_result"]["data"] = json!({"file_id":81}),
            "top" => response["file_id"] = json!(81),
            _ => (),
        }
        let platform = newbee_push_fixture(dir.path(), &response, 0);
        let mut request = newbee_push_request(dir.path(), Resource::Plugin);
        request.metadata["changelog"] = json!("one\rtwo");
        fs::write(
            dir.path().join("before.json"),
            json!([{"file_id":80,"version_name":"older"}]).to_string(),
        )
        .unwrap();
        let row = |id, size| json!({"file_id":id, "version_name":"1.0.1","file_size":size,"changelog":"one\r\ntwo"});
        let other_size = if location == "absent" { 126 } else { 125 };
        fs::write(
            dir.path().join("after.json"),
            json!([row(80, 125), row(81, 125), row(82, other_size)]).to_string(),
        )
        .unwrap();
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let result = execute(&engine, &request).await;
        assert_eq!(result.operation.state, State::Verified, "{location}");
        assert_eq!(result.receipt.unwrap().remote_id, "81");
    }
}

#[tokio::test]
async fn newbee_receiptless_plugin_waits_for_one_matching_file_across_restart() {
    let dir = tempdir().unwrap();
    let digest = "0123456789abcdef0123456789abcdef";
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"uploaded":true,"mod_id":23,"version":"1.0.1",
        "server_result":{"data":{"md5":digest}}}),
        0,
    );
    let request = newbee_push_request(dir.path(), Resource::Plugin);
    let journal = dir.path().join("journal");
    let after = dir.path().join("after.json");
    let row = |id, md5| json!({"file_id":id,"version_name":"1.0.1","md5":md5});
    fs::write(
        &after,
        json!([row(81, digest), row(82, digest)]).to_string(),
    )
    .unwrap();
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert!(result.receipt.is_none());
    assert_eq!(result.operation.state, State::Unknown);
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    for (rows, expected) in [
        (json!([]), State::Unknown),
        (json!([row(81, "other")]), State::Unknown),
        (json!([row(82, digest)]), State::Verified),
    ] {
        fs::write(&after, rows.to_string()).unwrap();
        let result = reopened.status(&request.op_id).await.unwrap();
        assert_eq!(result.operation.state, expected);
        if expected == State::Verified {
            assert_eq!(result.receipt.unwrap().remote_id, "82");
        }
    }
}

#[tokio::test]
async fn newbee_verifies_official_pushed_weakaura_receipt_with_null_error() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"error":null, "pushed": true, "wa_id": 23, "version": "1.0.1"}),
        0,
    );
    let request = newbee_push_request(dir.path(), Resource::WeakAura);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert_eq!(result.operation.state, State::Verified);
    assert_eq!(result.receipt.unwrap().remote_id, "23");
}

#[tokio::test]
async fn newbee_requires_explicit_wa_version_on_readback_and_acknowledgement() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(dir.path(), &json!({"updated":true,"wa_id":23}), 0);
    let request = newbee_push_request(dir.path(), Resource::WeakAura);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    fs::write(
        dir.path().join("pull.json"),
        json!({"wa_id":23,"wa_str":"!WA:fixture"}).to_string(),
    )
    .unwrap();
    let initial = execute(&engine, &request).await;
    assert!(initial.receipt.is_none());
    assert_eq!(
        engine.status(&request.op_id).await.unwrap().operation.state,
        State::Unknown
    );
    fs::remove_file(dir.path().join("pull.json")).unwrap();
    assert_eq!(
        engine.status(&request.op_id).await.unwrap().operation.state,
        State::Verified
    );
}

#[tokio::test]
async fn newbee_checks_release_metadata_and_packed_file_evidence_after_restart() {
    let dir = tempdir().unwrap();
    let digest = "0123456789abcdef0123456789abcdef";
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"uploaded":true,"mod_id":23,"version":"1.0.1",
        "zip_bytes":125,"server_result":{"file_id":81,"file_size":125,"md5":digest}}),
        0,
    );
    let mut request = newbee_push_request(dir.path(), Resource::Plugin);
    request.metadata["game_versions"] = json!("1,2");
    request.metadata["changelog"] = json!("First\nSecond");
    let journal = dir.path().join("journal");
    let path = dir.path().join("version-row.json");
    fs::write(&path, json!({"changelog":"other"}).to_string()).unwrap();
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    assert_eq!(
        execute(&engine, &request).await.operation.state,
        State::Unknown
    );
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    for row in [
        json!({"game_versions":["1"]}),
        json!({"file_size":126}),
        json!({"md5":"ffffffffffffffffffffffffffffffff"}),
    ] {
        fs::write(&path, row.to_string()).unwrap();
        assert_eq!(
            reopened
                .status(&request.op_id)
                .await
                .unwrap()
                .operation
                .state,
            State::Unknown
        );
    }
    fs::write(
        path,
        json!({"file_size":125,"md5":digest,"game_versions":["2","1"],"changelog":"First\r\nSecond"})
            .to_string(),
    )
    .unwrap();
    assert_eq!(
        reopened
            .status(&request.op_id)
            .await
            .unwrap()
            .operation
            .state,
        State::Verified
    );
}

#[tokio::test]
async fn newbee_verifies_unique_version_when_server_repacks_zip_size() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({
            "uploaded": true,
            "mod_id": 23,
            "version": "1.0.1",
            "zip_bytes": 16_550_376,
            "server_result": {}
        }),
        0,
    );
    let mut request = newbee_push_request(dir.path(), Resource::Plugin);
    request.metadata["game_versions"] = json!("1.60.1");
    request.metadata["changelog"] = json!("Line 1\nLine 2");
    fs::write(
        dir.path().join("before.json"),
        json!([{"file_id": 844769, "version_name": "1.0.0"}]).to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("after.json"),
        json!([
            {"file_id": 844769, "version_name": "1.0.0", "file_size": 16_551_194},
            {
                "file_id": 844808,
                "version_name": "1.0.1",
                "file_size": 16_551_198,
                "game_versions": ["1.60.1"],
                "changelog": "Line 1\r\nLine 2"
            }
        ])
        .to_string(),
    )
    .unwrap();
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert_eq!(result.operation.state, State::Verified);
    assert_eq!(result.receipt.unwrap().remote_id, "844808");
}

#[tokio::test]
async fn newbee_does_not_verify_a_weakaura_receipt_for_another_version() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"updated": true, "wa_id": 23, "version": "1.0.2"}),
        0,
    );
    let request = newbee_push_request(dir.path(), Resource::WeakAura);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    assert_eq!(execute(&engine, &request).await.exit_code(), 6);
    assert_eq!(engine.resume(&request.op_id).await.unwrap().exit_code(), 6);
}

#[tokio::test]
async fn newbee_explicit_push_rejection_is_terminal() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"error": "version_conflict", "message": "Version already exists"}),
        1,
    );
    let request = newbee_push_request(dir.path(), Resource::Plugin);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert_eq!(
        (result.operation.state, result.exit_code()),
        (State::Rejected, 5)
    );
    assert_eq!(engine.resume(&request.op_id).await.unwrap(), result);
    assert_eq!(execute(&engine, &request).await, result);
}

#[tokio::test]
async fn newbee_recovers_transport_and_crash_responses_by_pulling_the_original_wa() {
    for reply in [
        json!({"error": "network_error", "message": "connection reset"}),
        json!({"error": "api_error", "message": "unconfirmed response"}),
        Value::Null,
    ] {
        let dir = tempdir().unwrap();
        let platform = newbee_push_fixture(dir.path(), &reply, 3);
        let request = newbee_push_request(dir.path(), Resource::WeakAura);
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let result = execute(&engine, &request).await;
        assert_eq!(
            (result.operation.state, result.exit_code()),
            (State::Unknown, 6)
        );
        assert_eq!(
            engine.resume(&request.op_id).await.unwrap().operation.state,
            State::Verified
        );
    }
}

#[tokio::test]
async fn newbee_receiptless_wa_requires_matching_changelog_even_when_version_and_content_changed() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(dir.path(), &Value::Null, 3);
    let mut request = newbee_push_request(dir.path(), Resource::WeakAura);
    request.metadata["changelog"] = json!("Requested\nchange");
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let initial = execute(&engine, &request).await;
    assert_eq!(
        (initial.operation.state, initial.exit_code()),
        (State::Unknown, 6)
    );
    assert!(initial.receipt.is_none());

    let pull = dir.path().join("pull.json");
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    for (row, expected) in [
        (
            json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture", "wa_log": "Other change"}),
            State::Unknown,
        ),
        (
            json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture"}),
            State::Unknown,
        ),
        (
            json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture", "wa_log": "Requested\r\nchange"}),
            State::Verified,
        ),
    ] {
        fs::write(&pull, row.to_string()).unwrap();
        let status = reopened.status(&request.op_id).await.unwrap();
        assert_eq!(status.operation.state, expected, "{row}");
        if expected == State::Unknown {
            assert!(status.receipt.is_none(), "{row}");
        } else {
            assert_eq!(status.receipt.unwrap().remote_id, "23");
        }
    }
}

#[tokio::test]
async fn newbee_failed_before_send_keeps_unchanged_wa_pending_after_restart() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(dir.path(), &Value::Null, 3);
    let request = newbee_push_request(dir.path(), Resource::WeakAura);
    let journal = dir.path().join("journal");
    let baseline =
        json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture", "wa_log": "Previous"});
    let pull = dir.path().join("remote-wa.json");
    fs::write(&pull, baseline.to_string()).unwrap();
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let initial = execute(&engine, &request).await;
    assert!(initial.receipt.is_none());
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    for (log, expected) in [
        (Some("Previous"), State::Unknown),
        (None, State::Unknown),
        (Some("Unrelated"), State::Unknown),
        (Some("Fixture"), State::Verified),
    ] {
        let mut row = baseline.clone();
        if let Some(log) = log {
            row["wa_log"] = json!(log);
        } else {
            row.as_object_mut().unwrap().remove("wa_log");
        }
        fs::write(&pull, row.to_string()).unwrap();
        assert_eq!(
            reopened
                .status(&request.op_id)
                .await
                .unwrap()
                .operation
                .state,
            expected,
            "{row}"
        );
    }
}

#[tokio::test]
async fn newbee_matching_wa_after_receipt_loss_needs_an_observed_change() {
    for baseline in [
        json!({"wa_id": 23, "wa_str": "!WA:fixture"}),
        json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture"}),
        json!({"wa_id": 23, "version": "1.0.1", "wa_str": "!WA:fixture", "changelog": "First\nSecond"}),
    ] {
        let dir = tempdir().unwrap();
        let platform = newbee_push_fixture(dir.path(), &Value::Null, 3);
        let mut request = newbee_push_request(dir.path(), Resource::WeakAura);
        request.metadata["changelog"] = json!("First\nSecond");
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let remote = dir.path().join("remote-wa.json");
        fs::write(&remote, baseline.to_string()).unwrap();
        assert!(execute(&engine, &request).await.receipt.is_none());
        let visible = json!({"wa_id":23, "version":"1.0.1", "wa_str":"!WA:fixture", "changelog":"First\r\nSecond"});
        fs::write(&remote, visible.to_string()).unwrap();
        let outcome = engine.resume(&request.op_id).await.unwrap();
        assert_eq!(outcome.operation.state, State::Unknown, "{baseline}");
        assert!(outcome.receipt.is_none());
    }
}

#[tokio::test]
async fn newbee_resumes_legacy_wa_journals_with_raw_changelog_hashes() {
    let hash = |value: &Value| {
        blake3::hash(value.to_string().as_bytes())
            .to_hex()
            .to_string()
    };
    for (old_log, readback_log, requested_log, expected) in [
        ("before", "one\r\ntwo", "one\ntwo", State::Verified),
        ("before", "one\r\ntwo", "one\r\ntwo", State::Verified),
        ("one\r\ntwo", "one\ntwo", "one\ntwo", State::Unknown),
    ] {
        let dir = tempdir().unwrap();
        let platform = newbee_push_fixture(dir.path(), &Value::Null, 3);
        let mut request = newbee_push_request(dir.path(), Resource::WeakAura);
        request.metadata["changelog"] = json!(requested_log);
        let journal = dir.path().join("journal");
        let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
        assert_eq!(
            execute(&engine, &request).await.operation.state,
            State::Unknown
        );
        let slot = journal.join(blake3::hash(request.op_id.as_bytes()).to_hex().as_str());
        let persisted = slot.join("persisted.json");
        let mut operation: Value = serde_json::from_slice(&fs::read(&persisted).unwrap()).unwrap();
        operation["evidence"] = json!(json!({"version":hash(&json!("1.0.1")), "changelog":hash(&json!(requested_log)), "game_versions":null}).to_string());
        fs::write(persisted, operation.to_string()).unwrap();
        fs::write(slot.join("submitted.json"), json!({"baseline":[hash(&json!("1.0.1")),hash(&json!("!WA:fixture")),hash(&json!(old_log))]}).to_string()).unwrap();
        fs::write(
            dir.path().join("pull.json"),
            json!({"wa_id":23,"version":"1.0.1","wa_str":"!WA:fixture","changelog":readback_log})
                .to_string(),
        )
        .unwrap();
        let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
        assert_eq!(
            reopened
                .status(&request.op_id)
                .await
                .unwrap()
                .operation
                .state,
            expected
        );
    }
}

#[tokio::test]
async fn newbee_wrong_project_receipt_blocks_version_name_recovery() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(
        dir.path(),
        &json!({"uploaded": true, "mod_id": 24, "version": "1.0.1", "server_result": {"file_id": 81}}),
        0,
    );
    let request = newbee_push_request(dir.path(), Resource::Plugin);
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let result = execute(&engine, &request).await;
    assert_eq!(result.exit_code(), 6);
    let reopened = PublishEngine::new(&platform, &journal, &[]).unwrap();
    assert_eq!(reopened.resume(&request.op_id).await.unwrap(), result);
    let operation = serde_json::to_value(&result.operation).unwrap();
    assert_eq!(operation["receipt_conflict"]["reported_project"], "24");
    assert_eq!(operation["receipt_conflict"]["reported_file"], "81");
}

#[tokio::test]
async fn status_cannot_settle_a_live_submission_before_its_explicit_rejection() {
    let mock = Server::start(|request, _| {
        if request.method == "POST" {
            Response::json(403, json!({})).delayed(Duration::from_millis(100))
        } else {
            Response::json(
                200,
                json!({"code": 200, "data": {"projectId": 200000023, "name": "existing"}}),
            )
        }
    })
    .await;
    let platform = Modus::with_endpoint("fixture", None, &mock.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Modus, Resource::Project, "200000023");
    request.target.id = Some("200000023".into());
    request.action = Action::Update;
    request.metadata = json!({"name": "existing"});
    let in_flight = execute(&engine, &request);
    tokio::pin!(in_flight);
    tokio::select! {
        _ = async {
            tokio::time::timeout(Duration::from_secs(3), async {
                while mock.count("POST", "/api/game/data/author/project/update") == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }).await.unwrap();
        } => {},
        result = &mut in_flight => panic!("fixture did not leave a pending request: {result:?}"),
    }
    assert_eq!(
        engine.status(&request.op_id).await.unwrap().operation.state,
        State::Submitted
    );
    assert_eq!(in_flight.await.operation.state, State::Rejected);
    assert_eq!(mock.calls().len(), 1);
}

#[tokio::test]
async fn blackbox_cos_upload_and_final_module_readback() {
    let uploaded = AtomicBool::new(false);
    let bytes = archive();
    let data = bytes.clone();
    let mock = Server::start(move |request, base| {
        let path = request.path.split('?').next().unwrap();
        if path == "/wow/open_platform/module_version/list/" && uploaded.load(Ordering::SeqCst) {
            return blackbox_reply(json!({"total": 1, "versionList": [{
                "id": 81, "moduleId": 23, "name": "fixture", "type": 1, "gameVersions": "23",
                "fileUrlHeybox": format!("{base}/wow/wow_module_file/wowretail/fixture.zip"),
                "fileUrl": format!("{base}/obsolete.zip"),
            }]}));
        }
        match path {
            "/wow/open_platform/module_version/list/" => blackbox_reply(json!({"total": 0, "versionList": []})),
            "/wow/cos/upload/token/" => blackbox_reply(json!({
                "info": {"bucket": "fixture-123", "region": "ap-shanghai", "host": "wow.max-c.com",
                    "Credentials": {"TmpSecretID": "fixture-id", "TmpSecretKey": "fixture-key", "Token": "fixture-token"}},
                "files": [{"key": "wow/module/fixture.zip"}]
            })),
            "/wow/module/fixture.zip" => {
                assert_eq!(request.method, "PUT");
                assert_eq!(request.body, data);
                assert_eq!(request.headers["host"], "fixture-123.cos.ap-shanghai.myqcloud.com");
                assert_eq!(request.headers["x-cos-security-token"], "fixture-token");
                assert!(request.headers["authorization"].starts_with("q-sign-algorithm=sha1&"));
                Response::bytes(200, vec![]).header("ETag", format!("\"{}\"", hex::encode(md5::Md5::digest(&data))))
            }
            "/wow/open_platform/plugin/package/inspect/" => blackbox_reply(json!({"isValid":true})),
            "/wow/open_platform/module_version/upsert/" => {
                assert!(String::from_utf8_lossy(&request.body).contains("moduleId=23"));
                uploaded.store(true, Ordering::SeqCst);
                blackbox_reply(json!({"versionId": 81}))
            }
            "/wow/wow_module_file/wowretail/fixture.zip" => Response::bytes(200, data.clone()),
            _ => panic!("unexpected fixture route {path}"),
        }
    }).await;
    let platform = blackbox(&mock);
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Blackbox, Resource::Plugin, "23");
    let file = dir.path().join("Fixture.zip");
    fs::write(&file, bytes).unwrap();
    request.artifact = Some(file);
    request.metadata = json!({"name": "fixture", "type": 1, "gameVersions": [23]});
    let outcome = execute(&engine, &request).await;
    assert_eq!(outcome.exit_code(), 0, "{outcome:?}");
    assert_eq!(mock.count("PUT", "/wow/module/fixture.zip"), 1);
    assert_eq!(
        mock.count("POST", "/wow/open_platform/module_version/upsert/"),
        1
    );
}

#[tokio::test]
async fn http_timeout_after_commit_does_not_replay() {
    let dir = tempdir().unwrap();
    let bytes = archive();
    let request = cf_request(dir.path(), &bytes);
    let file = file_row(&bytes);
    let committed = AtomicBool::new(false);
    let mock = Server::start(move |request, _| {
        if request.method == "POST" {
            committed.store(true, Ordering::SeqCst);
            Response::json(200, json!({"id": 81})).delayed(Duration::from_secs(5))
        } else if committed.load(Ordering::SeqCst) {
            list(std::slice::from_ref(&file))
        } else {
            list(&[])
        }
    })
    .await;
    let platform = cf(&mock).with_upload_timeout(Duration::from_millis(500));
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let first = execute(&engine, &request).await;
    assert_eq!(
        (first.operation.state, first.exit_code()),
        (State::Unknown, 6)
    );
    let readback = engine.status(&request.op_id).await.unwrap();
    assert_eq!(
        (readback.operation.state, readback.exit_code()),
        (State::Verified, 0)
    );
    assert_eq!(mock.count("POST", "/api/projects/23/upload-file"), 1);
}

#[tokio::test]
async fn dd_backup_reads_back_finalized_manifest_and_protects_public_shares() {
    let (result, deletion, writes) = dd_backup_replay(None, true).await;
    assert_eq!(result.exit_code(), 0);
    assert_eq!(deletion.unwrap_err().exit_code(), 5);
    assert_eq!(writes, 0);
}

#[tokio::test]
async fn dd_conflicting_total_aliases_block_delete() {
    let (result, deletion, writes) = dd_backup_replay(None, false).await;
    assert_eq!(result.exit_code(), 0);
    assert!(matches!(deletion, Err(PublishError::Protocol(_))));
    assert_eq!(writes, 0);
}

#[tokio::test]
async fn dd_backup_readback_rejects_conflicting_component_size() {
    let (result, _, writes) = dd_backup_replay(Some(("size", json!(1))), true).await;
    assert_eq!(result.exit_code(), 6);
    assert_eq!(writes, 0);
}

#[tokio::test]
async fn dd_backup_readback_rejects_conflicting_component_md5() {
    let (result, _, writes) = dd_backup_replay(Some(("md5", json!("0".repeat(32)))), true).await;
    assert_eq!(result.exit_code(), 6);
    assert_eq!(writes, 0);
}

fn dd_backup_zip(component: &[u8]) -> (Vec<u8>, Value) {
    let manifest = json!({
        "name": "Fixture", "game_type": 1,
        "known_addon": {"items": ["Fixture"], "size": component.len(), "md5": hex::encode(md5::Md5::digest(component))},
        "unknown_addon": {"items": [], "size": 0, "md5": ""},
        "wtf": {"accounts": [], "size": 0, "md5": ""},
        "material": {"items": [], "size": 0, "md5": ""},
        "font": {"items": [], "size": 0, "md5": ""},
    });
    let bytes = zip_members(&[
        ("manifest.json", manifest.to_string().as_bytes()),
        ("known_addon.zip", component),
    ]);
    (bytes, manifest)
}

#[tokio::test]
async fn dd_backup_plan_rejects_non_zip_component_with_matching_digest() {
    let (bytes, _) = dd_backup_zip(b"release notes only");
    let mock =
        Server::start(|request, _| panic!("plan made a request to {:?}", request.path)).await;
    let platform = Dd::with_endpoint("fixture", &mock.url, MockDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Dd, Resource::Backup, "1");
    let artifact = dir.path().join("backup.zip");
    fs::write(&artifact, bytes).unwrap();
    request.artifact = Some(artifact);
    assert!(matches!(
        engine.run(PlanMode::Plan, &request).await,
        Err(PublishError::Input(_))
    ));
}

async fn dd_backup_replay(
    detail_override: Option<(&'static str, Value)>,
    has_public_share: bool,
) -> (Outcome, Result<Outcome, PublishError>, usize) {
    let expected_component = archive();
    let (bytes, manifest) = dd_backup_zip(&expected_component);
    let finalized = AtomicBool::new(false);
    let deleted = AtomicBool::new(false);
    let mock = Server::start(move |request, base| {
        let path = request.path.split('?').next().unwrap();
        let result = match path {
            "/backup/pre_create" => {
                json!({"sn": "81", "known_addon": {"u_url": format!("{base}/object?mock=1")}})
            }
            "/object" => {
                assert_eq!(request.method, "PUT");
                assert_eq!(request.body, expected_component);
                return Response::bytes(200, vec![]);
            }
            "/backup/finish_create" => {
                finalized.store(true, Ordering::SeqCst);
                json!({})
            }
            "/backup/modify_name" => json!({}),
            "/backup/detail" => {
                assert!(finalized.load(Ordering::SeqCst));
                let mut detail = manifest.clone();
                detail["sn"] = json!("81");
                if let Some((field, value)) = &detail_override {
                    detail["known_addon"][*field] = value.clone();
                }
                detail
            }
            "/backup/list" if deleted.load(Ordering::SeqCst) => json!({"list": [], "total": 0}),
            "/backup/list" => json!({"list": [{"sn": "81", "game_type": 1}], "total": 1}),
            "/game_type/list" => json!([{"game_type": 1}]),
            "/share/list" if has_public_share => {
                json!({"list": [{"sn": "public", "backup_sn": "81"}], "total": 1})
            }
            "/share/list" => json!({"list": [], "total": 0, "total_count": 1}),
            "/backup/delete" => {
                deleted.store(true, Ordering::SeqCst);
                json!({})
            }
            _ => panic!("unexpected route {path}"),
        };
        Response::json(200, json!({"code": 0, "result": result}))
    })
    .await;
    let platform = Dd::with_endpoint("fixture", &mock.url, MockDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Dd, Resource::Backup, "1");
    let artifact = dir.path().join("backup.zip");
    fs::write(&artifact, bytes).unwrap();
    request.artifact = Some(artifact);
    let result = execute(&engine, &request).await;
    let deletion = engine.delete(&request.op_id).await;
    assert_eq!(mock.count("POST", "/backup/pre_create"), 1);
    assert_eq!(mock.count("POST", "/backup/finish_create"), 1);
    (result, deletion, mock.count("POST", "/backup/delete"))
}

#[tokio::test]
async fn modus_backup_rename_skips_equal_name_and_references_still_block_delete() {
    let server = Server::start(|request, _| {
        let value = match request.path.as_str() {
            "/api/system/user/backup/detail/81" => {
                json!({"id": 81, "serverType": 0, "backupName": "same"})
            }
            "/api/system/user/backup/list" => json!([{"id": 81}]),
            "/api/system/user/share/list" => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                if body["server"] == 4 {
                    json!({"list": [{"shareId": 20}], "total": 1})
                } else {
                    json!({"list": [], "total": 0})
                }
            }
            "/api/system/user/share/detail" => json!([{"shareId": 20, "backupId": 81}]),
            _ => panic!("unexpected request {:?}", request.path),
        };
        Response::json(200, json!({"code": 200, "data": value}))
    })
    .await;
    let platform =
        Modus::with_endpoint("fixture", Some("mock-device"), &server.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Modus, Resource::Backup, "0");
    request.target.id = Some("81".into());
    request.action = Action::Update;
    request.metadata = json!({"backupName": "same"});
    assert_eq!(execute(&engine, &request).await.exit_code(), 0);
    assert_eq!(
        engine.delete(&request.op_id).await.unwrap_err().exit_code(),
        5
    );
    assert_eq!(server.count("POST", "/api/system/user/share/list"), 5);
    assert_eq!(server.count("POST", "/api/system/user/backup/update"), 0);
    assert_eq!(
        server.count("DELETE", "/api/system/user/backup/delete/81"),
        0
    );
}

#[tokio::test]
async fn modus_delete_stays_pending_until_detail_confirms_not_found() {
    let deleted = AtomicBool::new(false);
    let readbacks = AtomicUsize::new(0);
    let server = Server::start(move |request, _| {
        let value = match request.path.as_str() {
            "/api/system/user/backup/detail/81" if deleted.load(Ordering::SeqCst) => {
                return match readbacks.fetch_add(1, Ordering::SeqCst) {
                    0 => Response::json(403, json!({})),
                    1 => Response::json(200, json!({"code": 403, "success": false})),
                    2 => Response::json(
                        200,
                        json!({"code":500,"msg":"cache entry not found","data":null}),
                    ),
                    _ => Response::json(404, json!({})),
                };
            }
            "/api/system/user/backup/detail/81" => {
                json!({"id": 81, "serverType": 0, "backupName": "same"})
            }
            "/api/system/user/backup/list" if deleted.load(Ordering::SeqCst) => json!([]),
            "/api/system/user/backup/list" => json!([{"id": 81}]),
            "/api/system/user/share/list" => json!({"list": [], "total": 0}),
            "/api/system/user/backup/delete/81" => {
                assert_eq!(request.method, "DELETE");
                deleted.store(true, Ordering::SeqCst);
                json!({})
            }
            _ => panic!("unexpected request {:?}", request.path),
        };
        Response::json(200, json!({"code": 200, "data": value}))
    })
    .await;
    let platform =
        Modus::with_endpoint("fixture", Some("mock-device"), &server.url, fixture_key).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    let mut request = request(PlatformId::Modus, Resource::Backup, "0");
    request.target.id = Some("81".into());
    request.action = Action::Update;
    request.metadata = json!({"backupName": "same"});
    assert_eq!(execute(&engine, &request).await.exit_code(), 0);
    assert_eq!(engine.delete(&request.op_id).await.unwrap().exit_code(), 6);
    assert_eq!(engine.resume(&request.op_id).await.unwrap().exit_code(), 6);
    assert_eq!(engine.resume(&request.op_id).await.unwrap().exit_code(), 6);
    assert_eq!(
        engine.resume(&request.op_id).await.unwrap().operation.state,
        State::Deleted
    );
    assert_eq!(
        server.count("DELETE", "/api/system/user/backup/delete/81"),
        1
    );
}

#[tokio::test]
async fn curseforge_readback_rejection_is_terminal() {
    let bytes = archive();
    let file = file_row(&bytes);
    let readback_ready = AtomicBool::new(false);
    let server = Server::start(move |request, _| match request.path.as_str() {
        "/api/projects/23/upload-file" => Response::json(200, json!({"id": 81})),
        "/v1/mods/23/files/81" if readback_ready.swap(true, Ordering::SeqCst) => {
            let mut file = file.clone();
            file["fileStatus"] = json!(5);
            Response::json(200, json!({"data": file}))
        }
        "/v1/mods/23/files/81" => Response::json(404, json!({})),
        _ => list(&[]),
    })
    .await;
    let platform = cf(&server);
    let dir = tempdir().unwrap();
    let request = cf_request(dir.path(), &bytes);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    assert_eq!(execute(&engine, &request).await.exit_code(), 6);
    let rejected = engine.status(&request.op_id).await.unwrap();
    assert_eq!(
        (rejected.operation.state, rejected.exit_code()),
        (State::Rejected, 5)
    );
    assert_eq!(engine.resume(&request.op_id).await.unwrap(), rejected);
    assert_eq!(server.count("GET", "/v1/mods/23/files/81"), 2);
    assert_eq!(server.count("POST", "/api/projects/23/upload-file"), 1);
}

#[tokio::test]
async fn exact_execute_recovers_persisted_only_operation_for_one_write() {
    let bytes = archive();
    let file = file_row(&bytes);
    let server = Server::start(move |request, _| match request.path.as_str() {
        "/api/projects/23/upload-file" => Response::json(200, json!({"id": 81})),
        "/v1/mods/23/files/81" => Response::json(200, json!({"data": file})),
        "/v1/mods/23/files?index=0&pageSize=50" => list(&[]),
        _ => panic!("unexpected request {:?}", request.path),
    })
    .await;
    let platform = cf(&server);
    let dir = tempdir().unwrap();
    let request = cf_request(dir.path(), &bytes);
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let Run::Plan(plan) = engine.run(PlanMode::Plan, &request).await.unwrap() else {
        panic!("expected a local plan");
    };
    assert_eq!(plan.operation.state, State::Planned);
    // Simulate a crash after Execute persisted the operation and before submission.
    let mut persisted = plan.operation;
    persisted.state = State::Persisted;
    let record = journal.join(blake3::hash(request.op_id.as_bytes()).to_hex().as_str());
    fs::create_dir_all(&record).unwrap();
    fs::write(
        record.join("persisted.json"),
        serde_json::to_vec(&persisted).unwrap(),
    )
    .unwrap();

    assert_eq!(
        engine.resume(&request.op_id).await.unwrap().operation.state,
        State::Persisted
    );
    let mut different = request.clone();
    different.metadata["changelog"] = json!("changed input");
    assert_eq!(
        engine
            .run(PlanMode::Execute, &different)
            .await
            .unwrap_err()
            .exit_code(),
        2
    );
    assert!(server.calls().is_empty());
    assert_eq!(
        execute(&engine, &request).await.operation.state,
        State::Verified
    );
    assert_eq!(
        execute(&engine, &request).await.operation.state,
        State::Verified
    );
    assert_eq!(server.count("POST", "/api/projects/23/upload-file"), 1);
}

#[tokio::test]
async fn curseforge_baseline_503_leaves_first_write_available() {
    let bytes = archive();
    let file = file_row(&bytes);
    let baseline_unavailable = Arc::new(AtomicBool::new(true));
    let unavailable = Arc::clone(&baseline_unavailable);
    let server = Server::start(move |request, _| match request.path.as_str() {
        "/api/projects/23/upload-file" => Response::json(200, json!({"id": 81})),
        "/v1/mods/23/files/81" => Response::json(200, json!({"data": file})),
        "/v1/mods/23/files?index=0&pageSize=50" if unavailable.load(Ordering::SeqCst) => {
            Response::json(503, json!({}))
        }
        "/v1/mods/23/files?index=0&pageSize=50" => list(&[]),
        _ => panic!("unexpected request {:?}", request.path),
    })
    .await;
    let platform = cf(&server);
    let dir = tempdir().unwrap();
    let request = cf_request(dir.path(), &bytes);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();

    assert_eq!(
        execute(&engine, &request).await.operation.state,
        State::Persisted
    );
    baseline_unavailable.store(false, Ordering::SeqCst);
    assert_eq!(engine.resume(&request.op_id).await.unwrap().exit_code(), 6);
    assert_eq!(server.count("GET", "/v1/mods/23/files"), 1);
    assert_eq!(server.count("POST", "/api/projects/23/upload-file"), 0);
    assert_eq!(
        execute(&engine, &request).await.operation.state,
        State::Verified
    );
    assert_eq!(server.count("POST", "/api/projects/23/upload-file"), 1);
}

fn zip_members(members: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::{Cursor, Write as _};

    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, bytes) in members {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

async fn check_curseforge_zip_plan(bytes: &[u8]) -> Result<Run, PublishError> {
    let server =
        Server::start(|request, _| panic!("plan made a request to {:?}", request.path)).await;
    let platform = cf(&server);
    let dir = tempdir().unwrap();
    let request = cf_request(dir.path(), bytes);
    let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
    engine.run(PlanMode::Plan, &request).await
}

#[tokio::test]
async fn archive_plan_rejects_duplicate_zip_members() {
    let mut zip = zip_members(&[("Fixture/a.txt", b"a"), ("Fixture/b.txt", b"b")]);
    let original = b"Fixture/b.txt";
    let replacement = b"Fixture/a.txt";
    let duplicates: Vec<_> = zip
        .windows(original.len())
        .enumerate()
        .filter_map(|(offset, name)| (name == original).then_some(offset))
        .collect();
    assert_eq!(duplicates.len(), 2, "local and central ZIP headers");
    for offset in duplicates {
        zip[offset..offset + original.len()].copy_from_slice(replacement);
    }
    assert!(matches!(
        check_curseforge_zip_plan(&zip).await,
        Err(PublishError::Input(_))
    ));
}

#[tokio::test]
async fn archive_plan_rejects_windows_forbidden_member_characters() {
    for forbidden in ['?', '*', '<', '>', ':', '"', '|', '\u{001f}', '\u{007f}'] {
        let name = format!("Fixture/item{forbidden}.txt");
        let zip = zip_members(&[(&name, b"fixture")]);
        assert!(
            matches!(
                check_curseforge_zip_plan(&zip).await,
                Err(PublishError::Input(_))
            ),
            "accepted {name:?}"
        );
    }
}

#[tokio::test]
async fn newbee_preclaim_conflict_stays_rejected_when_version_disappears() {
    let dir = tempdir().unwrap();
    let platform = newbee_push_fixture(dir.path(), &json!({}), 0);
    let request = newbee_push_request(dir.path(), Resource::Plugin);
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&platform, &journal, &[]).unwrap();
    let conflict = dir.path().join("existing-version");
    fs::write(&conflict, b"").unwrap();
    let original = execute(&engine, &request).await;
    assert_eq!(original.operation.state, State::Rejected);
    fs::remove_file(conflict).unwrap();
    assert_eq!(execute(&engine, &request).await, original);
    assert_eq!(engine.resume(&request.op_id).await.unwrap(), original);
    assert!(!journal.join(&request.op_id).join("submitted.json").exists());
    assert!(!dir.path().join("push.called").exists());
}

#[tokio::test]
async fn modus_grant_or_storage_rejection_prevents_registration_and_replay() {
    for reject_grant in [true, false] {
        let server = Server::start(move |request, base| {
            let data = match request.path.as_str() {
                "/api/game/data/author/project/fileId/200000023" => json!({"fileId": 81}),
                "/api/game/data/author/project/upload" => json!({}),
                "/api/game/data/author/project/file/upload/signature/200000023/81"
                    if !reject_grant =>
                {
                    json!({"signedUrl":format!("{base}/object")})
                }
                _ => return Response::json(403, json!({})),
            };
            Response::json(200, json!({"code":200,"data":data}))
        })
        .await;
        let dir = tempdir().unwrap();
        let platform = Modus::with_endpoint("fixture", None, &server.url, fixture_key).unwrap();
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let mut request = request(PlatformId::Modus, Resource::Plugin, "200000023");
        let file = dir.path().join("Fixture.zip");
        fs::write(&file, archive()).unwrap();
        request.artifact = Some(file);
        request.metadata = json!({"version":"v1","type":"Release","supportedGameVersionsReqs":[{"gameVersion":"12.1.5","server":"wow_retail"}]});
        let partial = execute(&engine, &request).await;
        assert_eq!(
            (partial.operation.state, partial.exit_code()),
            (State::Rejected, 5)
        );
        assert_eq!(partial.receipt.as_ref().unwrap().remote_id, "81");
        assert_eq!(execute(&engine, &request).await, partial);
        assert_eq!(
            server.count("POST", "/api/game/data/author/project/upload"),
            0
        );
        assert_eq!(server.count("PUT", "/object"), usize::from(!reject_grant));
    }
}
