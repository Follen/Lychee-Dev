#[allow(dead_code)]
mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::{Response, Server, archive};
use lychee_publish::platforms::blackbox::Blackbox;
use lychee_publish::platforms::curseforge::CurseForge;
use lychee_publish::platforms::dd::{Dd, DdSigner, SignedRequest};
use lychee_publish::platforms::modus::Modus;
use lychee_publish::session::StoredSession;
use lychee_publish::{
    Action, DiagnosticStage, E2E_SWEEP_PREFIX, PlanMode, PlatformId, PublishEngine, PublishError,
    PublishRequest, RemoteState, Resource, Run, State, Target, record_cassettes,
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use tempfile::tempdir;
use url::Url;

struct TestDdSigner;

impl DdSigner for TestDdSigner {
    fn sign(&self, endpoint: &Url, _: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
        Ok(SignedRequest {
            url: endpoint.as_str().to_owned(),
            headers: vec![("Cookie".into(), "ntes_yd_sess=secret-cookie".into())],
        })
    }
}

fn req(
    op_id: &str,
    platform: PlatformId,
    resource: Resource,
    action: Action,
    project: &str,
    id: Option<&str>,
    metadata: Value,
) -> PublishRequest {
    PublishRequest {
        op_id: op_id.into(),
        platform,
        action,
        target: Target {
            project: project.into(),
            resource,
            id: id.map(str::to_owned),
        },
        artifact: None,
        backup_output: None,
        metadata,
    }
}

#[tokio::test]
async fn dd_field_ownership_strips_unknown_readonly_fields_on_wa_and_share_update() {
    let seen_wa = Arc::new(Mutex::new(None::<Value>));
    let seen_share = Arc::new(Mutex::new(None::<Value>));
    let wa_out = Arc::clone(&seen_wa);
    let share_out = Arc::clone(&seen_share);
    let server = Server::start(
        move |request, _| match request.path.split('?').next().unwrap() {
            "/wa/detail" => Response::json(
                200,
                json!({
                    "code": 0,
                    "result": {
                        "sn": "wa1",
                        "game_type": 10001,
                        "game_version": "3.80.2",
                        "scope": "public",
                        "creation_statement": "original",
                        "update_desc": "v1",
                        "name": "FixtureWA",
                        "version": "1",
                        "content": "!WA:2!old",
                        "is_owner": true,
                        "author_sn": "readonly-author",
                        "downloads": 999,
                        "ctime": 1700000000,
                        "review_reason": "server-only"
                    }
                }),
            ),
            "/wa/modify" => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                *wa_out.lock().unwrap() = Some(body);
                Response::json(200, json!({"code": 0, "result": {"sn": "wa1"}}))
            }
            "/backup/detail" => Response::json(
                200,
                json!({"code":0,"result":{"sn":"bk1","game_type":10001}}),
            ),
            "/share/detail" => Response::json(
                200,
                json!({
                    "code": 0,
                    "result": {
                        "sn": "sh1",
                        "game_type": 10001,
                        "backup_sn": "bk1",
                        "title": "Before",
                        "brief_desc": "b",
                        "desc": "d",
                        "display_imgs": ["https://test.invalid/a.png"],
                        "need_buy": 0,
                        "is_owner": true,
                        "audit_state": "ready",
                        "unknown_server_metric": 42
                    }
                }),
            ),
            "/share/modify" => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                *share_out.lock().unwrap() = Some(body);
                Response::json(200, json!({"code": 0, "result": {"sn": "sh1"}}))
            }
            "/share/list" => Response::json(
                200,
                json!({"code": 0, "result": {"shares": [{"sn": "sh1", "audit_state": "ready"}]}}),
            ),
            other => panic!("unexpected DD route: {other}"),
        },
    )
    .await;

    let dd = Dd::with_endpoint("1374813", &server.url, TestDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

    let wa_req = req(
        "dd-wa-update",
        PlatformId::Dd,
        Resource::WeakAura,
        Action::Update,
        "10001",
        Some("wa1"),
        json!({"version": "2"}),
    );
    let _ = engine.run(PlanMode::Execute, &wa_req).await.unwrap();
    let wa_body = seen_wa.lock().unwrap().clone().unwrap();
    for forbidden in [
        "is_owner",
        "author_sn",
        "downloads",
        "ctime",
        "review_reason",
    ] {
        assert!(
            wa_body.get(forbidden).is_none(),
            "leaked WA key {forbidden}"
        );
    }
    assert_eq!(wa_body["name"], "FixtureWA");
    assert_eq!(wa_body["version"], "2");
    assert_eq!(wa_body["scope"], "public");
    assert_eq!(wa_body["game_version"], "3.80.2");
    assert_eq!(wa_body["creation_statement"], "original");
    assert_eq!(wa_body["update_desc"], "v1");

    let share_req = req(
        "dd-share-update",
        PlatformId::Dd,
        Resource::Share,
        Action::Update,
        "10001",
        Some("sh1"),
        json!({"title": "After"}),
    );
    let _ = engine.run(PlanMode::Execute, &share_req).await.unwrap();
    let share_body = seen_share.lock().unwrap().clone().unwrap();
    for forbidden in ["is_owner", "audit_state", "unknown_server_metric", "sn"] {
        assert!(
            share_body.get(forbidden).is_none(),
            "leaked Share key {forbidden}"
        );
    }
    assert_eq!(share_body["share_sn"], "sh1");
    assert_eq!(share_body["title"], "After");
}

#[tokio::test]
async fn dd_status_3_update_reports_awaiting_review_diagnostic_and_sweeper_respects_prefix() {
    let deleted_share = Arc::new(AtomicBool::new(false));
    let deleted_backup = Arc::new(AtomicBool::new(false));
    let del_s = Arc::clone(&deleted_share);
    let del_b = Arc::clone(&deleted_backup);
    let server = Server::start(move |request, _| match request.path.split('?').next().unwrap() {
        "/game_type/list" => Response::json(
            200,
            json!({"code": 0, "result": {"list": [{"game_type": 10001}], "total": 1}}),
        ),
        "/addon/detail_v2" => Response::json(
            200,
            json!({
                "code": 0,
                "result": {
                    "sn": "addon1",
                    "game_types": [10001],
                    "name": "Fixture",
                    "is_owner": true,
                    "status": 3,
                    "latest_version": {"sn": 10, "file_path": "https://uires.w.163.com/old.zip", "version": "1.0.0", "release_type": 1}
                }
            }),
        ),
        "/addon/modify" => Response::json(200, json!({"code": 0})),
        "/share/list" => Response::json(
            200,
            json!({
                "code": 0,
                "result": {
                    "shares": if del_s.load(Ordering::SeqCst) {
                        json!([{"sn": "prod-share", "title": "LycheeGroup Official"}])
                    } else {
                        json!([
                            {"sn": "prod-share", "title": "LycheeGroup Official"},
                            {"sn": "test-share", "title": "lychee-e2e-run1-share"}
                        ])
                    }
                }
            }),
        ),
        "/wa/list" => Response::json(200, json!({"code": 0, "result": {"wa_list": []}})),
        "/addon/addon_list" => Response::json(
            200,
            json!({"code": 0, "result": [{"sn": "prod-addon", "name": "LycheeGroup"}]}),
        ),
        "/backup/list" => Response::json(
            200,
            json!({
                "code": 0,
                "result": if del_b.load(Ordering::SeqCst) {
                    json!([{"sn": "prod-bk", "name": "Production Backup", "game_type": 10001}])
                } else {
                    json!([
                        {"sn": "prod-bk", "name": "Production Backup", "game_type": 10001},
                        {"sn": "test-bk", "name": "lychee-e2e-run1-backup", "game_type": 10001}
                    ])
                }
            }),
        ),
        "/share/delete" => {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["sn"], "test-share");
            del_s.store(true, Ordering::SeqCst);
            Response::json(200, json!({"code": 0}))
        }
        "/backup/delete" => {
            assert!(del_s.load(Ordering::SeqCst), "share must be deleted before backup");
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["sn"], "test-bk");
            del_b.store(true, Ordering::SeqCst);
            Response::json(200, json!({"code": 0}))
        }
        other => panic!("unexpected DD route: {other}"),
    })
    .await;

    let dd = Dd::with_endpoint("1374813", &server.url, TestDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

    // Online preflight succeeds and confirms game catalog + ownership.
    let update = req(
        "dd-review-op",
        PlatformId::Dd,
        Resource::Plugin,
        Action::Update,
        "10001",
        Some("addon1"),
        json!({"name": "FixtureUpdated", "release_type": 1}),
    );
    let preflight = engine.preflight_online(&update).await.unwrap();
    assert!(preflight.ok);

    // Update landing on status 3 reports structured AwaitingReview diagnostic instead of opaque unknown.
    let Run::Execute(outcome) = engine.run(PlanMode::Execute, &update).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(outcome.operation.state, State::Unknown);
    let diag = outcome.diagnostic.expect("diagnostic must be recorded");
    assert_eq!(diag.stage, DiagnosticStage::Readback);
    assert_eq!(diag.remote_state, Some(RemoteState::AwaitingReview));
    assert_eq!(diag.remote_code.as_deref(), Some("status=3"));

    // Sweeper rejects non-synthetic prefixes.
    assert!(matches!(
        engine.sweep_orphans("LycheeGroup", true).await,
        Err(PublishError::Selection(_))
    ));

    // Sweeper dry-run matches only lychee-e2e-run1 items, never LycheeGroup or Production Backup.
    let dry = engine.sweep_orphans("lychee-e2e-run1", true).await.unwrap();
    assert_eq!(dry.matched.len(), 2);
    assert!(dry.deleted.is_empty());

    // Live sweep deletes Share before Backup and confirms both disappeared.
    let swept = engine
        .sweep_orphans("lychee-e2e-run1", false)
        .await
        .unwrap();
    assert_eq!(swept.deleted.len(), 2);
    assert!(swept.failed.is_empty());
    let after = engine.sweep_orphans("lychee-e2e-run1", true).await.unwrap();
    assert!(after.matched.is_empty());
}

#[tokio::test]
async fn modus_ruoyi_500_business_rejection_and_cassette_redaction() {
    let server = Server::start(|request, _| match request.path.as_str() {
        "/api/game/data/author/project/release" => Response::json(
            200,
            json!({
                "code": 500,
                "msg": "项目名称已存在",
                "token": "secret-token-value",
                "signedUrl": "https://cos.example/k?sign=q-sign-algorithm%3Dsha1%26q-signature%3Dsecret123"
            }),
        ),
        "/api/game/data/config/detail" => Response::json(
            200,
            json!({
                "code": 200,
                "data": [{"key": "wow_builds", "value": json!({"wow_retail":{"order":0,"code":0,"versions":["12.1.5"]}}).to_string()}]
            }),
        ),
        other => panic!("unexpected ModUs route: {other}"),
    })
    .await;

    let recorder = record_cassettes(true).expect("recorder enabled");
    let modus = Modus::with_endpoint("42", Some("dev"), &server.url, || {
        Ok("Bearer secret-token-value".into())
    })
    .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

    let project_req = req(
        "modus-ruoyi-500",
        PlatformId::Modus,
        Resource::Project,
        Action::Create,
        "0",
        None,
        json!({"name": "lychee-e2e-dup", "summary": null}),
    );
    let preflight = engine.preflight_online(&project_req).await.unwrap();
    assert!(preflight.ok);

    let Run::Execute(outcome) = engine.run(PlanMode::Execute, &project_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(outcome.operation.state, State::Rejected);
    let diag = outcome.diagnostic.expect("rejected diagnostic");
    assert_eq!(diag.stage, DiagnosticStage::Submit);
    assert!(diag.detail.contains("项目名称已存在"));
    assert!(!diag.detail.contains("secret-token-value"));

    let entries = recorder.snapshot();
    record_cassettes(false);
    assert!(entries.len() >= 2);
    let serialized = serde_json::to_string(&entries).unwrap();
    assert!(!serialized.contains("secret-token-value"));
    assert!(!serialized.contains("secret123"));
    assert!(serialized.contains("<redacted>"));
}

#[tokio::test]
async fn curseforge_file_status_review_and_error_taxonomy() {
    let zip = archive();
    let sha1 = hex::encode(Sha1::digest(&zip));
    let size = zip.len();
    let server = Server::start(move |request, _| {
        match (
            request.method.as_str(),
            request.path.split('?').next().unwrap(),
        ) {
            ("GET", "/api/game/versions") => {
                Response::json(200, json!([{"id": 12, "name": "12.1.5"}]))
            }
            ("GET", "/v1/mods/23/files") => Response::json(
                200,
                json!({"data": [], "pagination": {"index": 0, "resultCount": 0, "totalCount": 0}}),
            ),
            ("POST", "/api/projects/23/upload-file") => Response::json(200, json!({"id": 90})),
            ("GET", "/v1/mods/23/files/90") => Response::json(
                200,
                json!({
                    "data": {
                        "id": 90,
                        "modId": 23,
                        "fileStatus": 3,
                        "fileLength": size,
                        "hashes": [{"algo": 1, "value": sha1}]
                    }
                }),
            ),
            other => panic!("unexpected CurseForge call: {other:?}"),
        }
    })
    .await;

    let cf = CurseForge::with_endpoints(
        "fixture",
        &server.url,
        &server.url,
        || Ok("k".into()),
        || Ok("t".into()),
    )
    .unwrap();
    let dir = tempdir().unwrap();
    let zip_path = dir.path().join("addon.zip");
    std::fs::write(&zip_path, &zip).unwrap();
    let mut upload = req(
        "cf-review",
        PlatformId::Curseforge,
        Resource::Plugin,
        Action::Upload,
        "23",
        None,
        json!({"changelog": "test", "releaseType": "release", "gameVersions": [12]}),
    );
    upload.artifact = Some(zip_path);
    let engine = PublishEngine::new(&cf, &dir.path().join("journal"), &[]).unwrap();

    let preflight = engine.preflight_online(&upload).await.unwrap();
    assert!(preflight.ok);

    let Run::Execute(outcome) = engine.run(PlanMode::Execute, &upload).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(outcome.operation.state, State::Unknown);
    let diag = outcome.diagnostic.expect("under-review diagnostic");
    assert_eq!(diag.remote_state, Some(RemoteState::AwaitingReview));
    assert_eq!(diag.remote_code.as_deref(), Some("fileStatus=3"));
}

#[tokio::test]
async fn blackbox_waf_403_html_is_capability_not_terminal_rejection() {
    let server = Server::start(|_, _| {
        Response::bytes(403, b"<html><body>WAF blocked</body></html>".to_vec())
            .header("Content-Type", "text/html".into())
    })
    .await;
    let session = StoredSession::Blackbox {
        heybox_id: "42".into(),
        pkey: "fixture-pkey".into(),
        device_id: "dev".into(),
        web_version: "1".into(),
        expire_at: None,
        cookies: Vec::new(),
    };
    let bb =
        Blackbox::from_session_provider("42", &server.url, move || Ok(session.clone())).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
    let backup = req(
        "bb-waf",
        PlatformId::Blackbox,
        Resource::Backup,
        Action::Update,
        "wowretail",
        Some("10"),
        json!({"name": "lychee-e2e-renamed"}),
    );
    let err = engine.preflight_online(&backup).await.unwrap_err();
    assert!(matches!(err, PublishError::Capability(_)), "got {err:?}");
    assert!(E2E_SWEEP_PREFIX.starts_with("lychee-e2e-"));
}

/// Regression fixture derived from scrubbed live DD wire responses:
/// `/addon/create` omits `sn`, `/addon/detail_v2` returns `status: 3` with
/// `latest_version.file_path: ""` (empty string, not null) and `version: null`,
/// and `/addon/addon_versions` returns `[]` while awaiting moderation review.
#[tokio::test]
async fn dd_live_wire_create_blank_file_path_reports_awaiting_review_and_preserves_writable_fields()
{
    let modified = Arc::new(Mutex::new(None::<Value>));
    let mod_capture = Arc::clone(&modified);
    let created = Arc::new(AtomicBool::new(false));
    let created_flag = Arc::clone(&created);
    let server = Server::start(move |request, base| match request.path.split('?').next().unwrap() {
        "/file/upload" => Response::json(
            200,
            json!({"code": 0, "result": {"url": format!("{base}/put"), "d_url": format!("{base}/addon.zip")}}),
        ),
        "/put" => Response::bytes(200, Vec::new()),
        "/addon/addon_list" => Response::json(
            200,
            json!({
                "code": 0,
                "result": if created_flag.load(Ordering::SeqCst) {
                    json!([{"sn": "new-sn", "name": "lychee-e2e-wire"}])
                } else {
                    json!([])
                }
            }),
        ),
        "/addon/create" => {
            created_flag.store(true, Ordering::SeqCst);
            Response::json(200, json!({"code": 0, "msg": "ok"}))
        }
        "/addon/detail_v2" => Response::json(
            200,
            json!({
                "code": 0,
                "msg": "ok",
                "result": {
                    "sn": "new-sn",
                    "name": "lychee-e2e-wire",
                    "addon_type": 0,
                    "scope": "private",
                    "creation_statement": "original",
                    "primary_category_id": 1014,
                    "second_category_ids": [999],
                    "buy_life_type": "forever",
                    "share_code_life_type": "forever",
                    "price_fen": 0,
                    "need_buy": false,
                    "need_anchor_vip": false,
                    "jump_room": false,
                    "sync_room": false,
                    "channel_id": "",
                    "channel_type": "",
                    "room_id": "",
                    "game_types": [10001],
                    "game_versions": ["12.1.5"],
                    "status": 3,
                    "is_owner": true,
                    "author_sn": "readonly-author",
                    "associated_acts": [],
                    "with_associate": false,
                    "latest_version": {
                        "file_path": "",
                        "folders": [],
                        "game_versions": null,
                        "release_type": null,
                        "size": null,
                        "sn": null,
                        "version": null
                    }
                }
            }),
        ),
        "/addon/addon_versions" => Response::json(200, json!({"code": 0, "msg": "ok", "result": []})),
        "/addon/modify" => {
            *mod_capture.lock().unwrap() = Some(serde_json::from_slice(&request.body).unwrap());
            Response::json(200, json!({"code": 0, "msg": "ok"}))
        }
        other => panic!("unexpected DD wire route: {other}"),
    })
    .await;

    let dd = Dd::with_endpoint("1374813", &server.url, TestDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let zip = dir.path().join("addon.zip");
    std::fs::write(&zip, archive()).unwrap();
    let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

    let mut create_req = req(
        "dd-wire-create",
        PlatformId::Dd,
        Resource::Plugin,
        Action::Create,
        "10001",
        None,
        json!({"name": "lychee-e2e-wire", "version": "0.0.1", "release_type": 1}),
    );
    create_req.artifact = Some(zip.clone());
    let Run::Execute(created_out) = engine.run(PlanMode::Execute, &create_req).await.unwrap()
    else {
        panic!("expected execute")
    };
    assert_eq!(created_out.operation.state, State::Unknown);
    let polled = engine.status(&create_req.op_id).await.unwrap();
    let diag = polled.diagnostic.expect("awaiting_review diagnostic");
    assert_eq!(diag.remote_state, Some(RemoteState::AwaitingReview));
    assert_eq!(diag.remote_code.as_deref(), Some("status=3"));

    // Updating the same plugin preserves real DD writable fields and drops read-only server keys.
    let mut update_req = req(
        "dd-wire-update",
        PlatformId::Dd,
        Resource::Plugin,
        Action::Update,
        "10001",
        Some("new-sn"),
        json!({"version": "0.0.2", "release_type": 1, "update_desc": "v2"}),
    );
    update_req.artifact = Some(zip);
    let _ = engine.run(PlanMode::Execute, &update_req).await.unwrap();
    let body = modified.lock().unwrap().clone().unwrap();
    assert_eq!(body["primary_category_id"], 1014);
    assert_eq!(body["creation_statement"], "original");
    assert_eq!(body["scope"], "private");
    assert_eq!(body["second_category_ids"], json!([]));
    for readonly in [
        "is_owner",
        "author_sn",
        "status",
        "associated_acts",
        "with_associate",
    ] {
        assert!(
            body.get(readonly).is_none(),
            "leaked readonly key {readonly}"
        );
    }
}

#[tokio::test]
async fn dd_share_create_defaults_room_fields_and_modify_strips_null_retail_ui_config() {
    let created = Arc::new(Mutex::new(None::<Value>));
    let modified = Arc::new(Mutex::new(None::<Value>));
    let created_cap = Arc::clone(&created);
    let modified_cap = Arc::clone(&modified);
    let server = Server::start(
        move |request, _| match request.path.split('?').next().unwrap() {
            "/share/list" => Response::json(
                200,
                json!({
                    "code": 0,
                    "result": {
                        "shares": if created_cap.lock().unwrap().is_some() {
                            json!([{"sn": "sh-live", "audit_state": "ready"}])
                        } else {
                            json!([])
                        }
                    }
                }),
            ),
            "/backup/detail" => Response::json(200,json!({"code":0,"result":{"sn":"bk-live","game_type":2,"font":{"items":["Raid.ttf"]}}})),
            "/share/create" => {
                *created_cap.lock().unwrap() = Some(serde_json::from_slice(&request.body).unwrap());
                Response::json(200, json!({"code": 0, "result": {"sn": "sh-live"}}))
            }
            "/share/detail" => Response::json(
                200,
                json!({
                    "code": 0,
                    "result": {
                        "sn": "sh-live",
                        "game_type": 2,
                        "backup_sn": "bk-live",
                        "title": "Before",
                        "brief_desc": "b",
                        "desc": "d",
                        "display_imgs": ["https://uires.w.163.com/img/img/demo"],
                        "scope": "private",
                        "creation_statement": "original",
                        "buy_life_type": "seven_day",
                        "share_code_life_type": "seven_day",
                        "channel_id": "",
                        "channel_type": "",
                        "room_id": "",
                        "jump_room": false,
                        "sync_room": false,
                        "update_desc": "",
                        "need_anchor_vip": false,
                        "need_buy": false,
                        "price_fen": 0,
                        "retail_ui_config": null,
                        "is_owner": true,
                        "audit_state": "ready",
                        "share_code": "123456"
                    }
                }),
            ),
            "/share/modify" => {
                *modified_cap.lock().unwrap() =
                    Some(serde_json::from_slice(&request.body).unwrap());
                Response::json(200, json!({"code": 0, "result": {"sn": "sh-live"}}))
            }
            other => panic!("unexpected DD share wire route: {other}"),
        },
    )
    .await;

    let dd = Dd::with_endpoint("1374813", &server.url, TestDdSigner).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

    // Create without room/channel fields: dd.rs defaults them so live /share/create avoids code 500.
    let create_req = req(
        "dd-share-defaults",
        PlatformId::Dd,
        Resource::Share,
        Action::Create,
        "2",
        None,
        json!({
            "backup_sn": "bk-live",
            "title": "Before",
            "brief_desc": "b",
            "desc": "d",
            "display_imgs": ["https://uires.w.163.com/img/img/demo"]
        }),
    );
    let _ = engine.run(PlanMode::Execute, &create_req).await.unwrap();
    let create_body = created.lock().unwrap().clone().unwrap();
    assert_eq!(create_body["channel_id"], "");
    assert_eq!(create_body["channel_type"], "");
    assert_eq!(create_body["room_id"], "");
    assert_eq!(create_body["update_desc"], "");
    assert_eq!(create_body["jump_room"], false);
    assert_eq!(create_body["sync_room"], false);

    // Update when live detail returns retail_ui_config: null preserves writable keys and strips null.
    let update_req = req(
        "dd-share-null-retail",
        PlatformId::Dd,
        Resource::Share,
        Action::Update,
        "2",
        Some("sh-live"),
        json!({"title": "After"}),
    );
    let _ = engine.run(PlanMode::Execute, &update_req).await.unwrap();
    let mod_body = modified.lock().unwrap().clone().unwrap();
    assert!(mod_body.get("retail_ui_config").is_none());
    assert!(mod_body.get("share_code").is_none());
    assert_eq!(mod_body["scope"], "private");
    assert_eq!(mod_body["creation_statement"], "original");
    assert_eq!(mod_body["title"], "After");
}

#[tokio::test]
async fn modus_live_wow_builds_without_code_and_backup_delete_missing_message() {
    let created = Arc::new(AtomicBool::new(false));
    let deleted = Arc::new(AtomicBool::new(false));
    let create_flag = Arc::clone(&created);
    let del_flag = Arc::clone(&deleted);
    let server = Server::start(move |request, base| match request.path.split('?').next().unwrap() {
        "/api/game/data/config/detail" => Response::json(
            200,
            json!({
                "code": 200,
                "data": [{
                    "key": "wow_builds",
                    "value": json!({
                        "wow_retail": {"order": 1, "versions": ["12.1.7"]},
                        "wow_classic": {"order": 2, "versions": ["5.5.4"]}
                    }).to_string()
                }]
            }),
        ),
        "/api/system/user/backup/list" => {
            let present = create_flag.load(Ordering::SeqCst) && !del_flag.load(Ordering::SeqCst);
            Response::json(
                200,
                json!({
                    "code": 200,
                    "rows": if present {
                        json!([{"id": 6404, "backupName": "lychee-e2e-bk", "manifestPath": "k/manifest.json"}])
                    } else {
                        json!([])
                    },
                    "total": usize::from(present)
                }),
            )
        }
        "/api/game/data/file/getSignature" => Response::json(
            200,
            json!({
                "code": 200,
                "data": {
                    "key": "k/manifest.json",
                    "signedUrl": format!("{base}/cos-put?sign=q-sign-algorithm%3Dsha1%26q-signature%3Dsecret123")
                }
            }),
        ),
        "/cos-put" => Response::bytes(200, vec![]).header("ETag", "\"etag\"".into()),
        "/api/game/data/file/upload/data/storage" => Response::json(200, json!({"code": 200})),
        "/api/system/user/backup/create" => {
            create_flag.store(true, Ordering::SeqCst);
            Response::json(200, json!({"code": 200}))
        }
        "/api/system/user/backup/detail/6404" => {
            if del_flag.load(Ordering::SeqCst) {
                Response::json(200, json!({"code": 500, "msg": "没有备份信息，获取失败"}))
            } else {
                Response::json(
                    200,
                    json!({"code": 200, "data": {"id": 6404, "serverType": 0, "backupName": "lychee-e2e-bk", "manifestPath": format!("{base}/manifest-key")}}),
                )
            }
        }
        "/manifest-key" => Response::bytes(200, b"{}".to_vec()),
        "/api/system/user/share/list" => {
            Response::json(200, json!({"code": 200, "rows": [], "total": 0}))
        }
        "/api/system/user/backup/delete/6404" => {
            del_flag.store(true, Ordering::SeqCst);
            Response::json(200, json!({"code": 200, "msg": "删除成功"}))
        }
        other => panic!("unexpected ModUs live-wire route: {other}"),
    })
    .await;

    let modus = Modus::with_endpoint("42", None, &server.url, || Ok("Bearer tok".into())).unwrap();
    let dir = tempdir().unwrap();
    let manifest = dir.path().join("manifest.json");
    std::fs::write(&manifest, b"{}").unwrap();
    let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

    // Live wow_builds omits `code`: preflight and wow_builds() must still succeed.
    let mut bk_req = req(
        "modus-live-wire-bk",
        PlatformId::Modus,
        Resource::Backup,
        Action::Upload,
        "0",
        None,
        json!({"backupName": "lychee-e2e-bk"}),
    );
    bk_req.artifact = Some(manifest);
    let preflight = engine.preflight_online(&bk_req).await.unwrap();
    assert!(preflight.ok);
    let builds = modus.wow_builds().await.unwrap();
    assert_eq!(builds["wow_retail"].versions, vec!["12.1.7"]);

    // Backup delete readback sees code 500 "没有备份信息，获取失败" and settles cleanly to Deleted.
    let Run::Execute(created) = engine.run(PlanMode::Execute, &bk_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(created.operation.state, State::Verified);
    let deleted_out = engine.delete(&bk_req.op_id).await.unwrap();
    assert_eq!(deleted_out.operation.state, State::Deleted);
}

#[tokio::test]
async fn blackbox_live_wire_backup_delete_empty_download_and_share_title_sweeper() {
    use std::sync::atomic::AtomicUsize;

    let deleted = Arc::new(AtomicBool::new(false));
    let download_calls = Arc::new(AtomicUsize::new(0));
    let del_flag = Arc::clone(&deleted);
    let dl_count = Arc::clone(&download_calls);
    let server = Server::start(move |request, _| {
        let path = request.path.split('?').next().unwrap();
        match path {
            "/wow/get_user_configuration_backup_list/" => {
                let rows = if del_flag.load(Ordering::SeqCst) {
                    json!([])
                } else {
                    json!([{
                        "ID": 6331828,
                        "IsClassic": false,
                        "Strappid": "wowretail",
                        "Name": "lychee-e2e-bk-renamed"
                    }])
                };
                Response::json(200, json!({"status": "ok", "msg": "", "result": {"backupList": rows}}))
            }
            "/wow/rename_user_configuration_backup/" => {
                Response::json(200, json!({"status": "ok", "msg": "", "result": {}}))
            }
            "/wow/remove_user_configuration_backup/" => {
                del_flag.store(true, Ordering::SeqCst);
                Response::json(200, json!({"status": "ok", "msg": "", "result": {}}))
            }
            "/wow/download_user_configuration/" => {
                if dl_count.fetch_add(1, Ordering::SeqCst) == 0 {
                    // Non-empty Signs must still keep delete Pending/Unknown.
                    Response::json(
                        200,
                        json!({"status": "ok", "msg": "", "result": {"Signs": [{"Sign": "still-alive"}], "Strategies": []}}),
                    )
                } else {
                    // Real Blackbox wire response for a deleted backup.
                    Response::json(
                        200,
                        json!({"status": "ok", "msg": "", "result": {"Signs": [], "Strategies": []}}),
                    )
                }
            }
            "/wow/v2/share/list/" => {
                let is_classic_era = request.path.contains("strappid=wowclassicera")
                    && request.path.contains("offset=0");
                let shares = if is_classic_era {
                    json!([
                        {"ShareID": 9001, "Title": "lychee-e2e-orphan-share", "HeyboxId": 42},
                        {"ShareID": 9002, "Title": "LycheeGroup", "HeyboxId": 42}
                    ])
                } else {
                    json!([])
                };
                Response::json(200, json!({"status": "ok", "msg": "", "result": {"shares": shares}}))
            }
            "/wow/get_wa_list/" => {
                Response::json(200, json!({"status": "ok", "msg": "", "result": {"waList": []}}))
            }
            other => panic!("unexpected Blackbox live-wire route: {other}"),
        }
    })
    .await;

    let bb = Blackbox::from_session_provider("42", &server.url, || {
        Ok(StoredSession::Blackbox {
            heybox_id: "42".into(),
            pkey: "fixture-pkey".into(),
            device_id: "dev".into(),
            web_version: "1".into(),
            expire_at: None,
            cookies: Vec::new(),
        })
    })
    .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    let rename_req = req(
        "bb-live-wire-del",
        PlatformId::Blackbox,
        Resource::Backup,
        Action::Update,
        "wowretail",
        Some("6331828"),
        json!({"name": "lychee-e2e-bk-renamed"}),
    );
    let Run::Execute(renamed) = engine.run(PlanMode::Execute, &rename_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(renamed.operation.state, State::Verified);

    // First delete readback sees non-empty Signs -> stays Unknown.
    let first = engine.delete(&rename_req.op_id).await.unwrap();
    assert_eq!(first.operation.state, State::Unknown);
    // Second readback sees real Blackbox empty Signs/Strategies -> settles Deleted.
    let second = engine.status(&rename_req.op_id).await.unwrap();
    assert_eq!(second.operation.state, State::Deleted);

    // Sweeper checks real branch `wowclassicera` and Share `"Title"` while ignoring `LycheeGroup`.
    let report = engine.sweep_orphans(E2E_SWEEP_PREFIX, true).await.unwrap();
    assert_eq!(report.matched.len(), 1);
    assert_eq!(report.matched[0].resource, Resource::Share);
    assert_eq!(report.matched[0].project, "wowclassicera");
    assert_eq!(report.matched[0].remote_id, "9001");
    assert_eq!(report.matched[0].label, "lychee-e2e-orphan-share");
}

#[test]
fn dd_session_save_and_ensure_index_eliminate_unindexed_legacy_slots() {
    use lychee_publish::session::{SessionCipher, SessionStore};

    struct PlainCipher;
    impl SessionCipher for PlainCipher {
        fn encrypt(&self, plaintext: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
            Ok(plaintext.to_vec())
        }
        fn decrypt(&self, ciphertext: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
            Ok(ciphertext.to_vec())
        }
    }

    let dir = tempdir().unwrap();
    let store = SessionStore::with_cipher(dir.path(), PlainCipher);
    let session = StoredSession::Dd {
        uid: "1374813".into(),
        ntes_yd_sess: "sess-token".into(),
        cookie_name: lychee_publish::session::DdSessionCookieName::NtesYdSess,
        token: None,
        token_updated_at: None,
        dd_root: None,
    };
    store.save("1374813", &session).unwrap();
    let listed = store.list(Some(PlatformId::Dd)).unwrap();
    assert_eq!(listed.unindexed_count, 0);
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].account, "1374813");

    // Simulate a legacy unindexed session by removing its meta.json sidecar.
    let hash = blake3::hash(b"1374813").to_hex();
    let meta = dir
        .path()
        .join("sessions")
        .join("dd")
        .join(format!("{hash}.meta.json"));
    std::fs::remove_file(&meta).unwrap();
    assert_eq!(store.list(Some(PlatformId::Dd)).unwrap().unindexed_count, 1);

    // ensure_index repairs the sidecar cleanly and is idempotent.
    assert!(store.ensure_index(PlatformId::Dd, "1374813").unwrap());
    assert!(!store.ensure_index(PlatformId::Dd, "1374813").unwrap());
    let repaired = store.list(Some(PlatformId::Dd)).unwrap();
    assert_eq!(repaired.unindexed_count, 0);
    assert_eq!(repaired.sessions.len(), 1);
    assert_eq!(repaired.sessions[0].account, "1374813");
}

#[tokio::test]
async fn modus_live_wire_project_create_logo_plugin_update_cdn_lag_delete_and_leading_zero_import()
{
    let file_deleted = Arc::new(AtomicBool::new(false));
    let proj_deleted = Arc::new(AtomicBool::new(false));
    let f_del = Arc::clone(&file_deleted);
    let p_del = Arc::clone(&proj_deleted);
    let v1_zip = archive();
    let v2_zip = {
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            zip.start_file(
                "A/A.toc",
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
            std::io::Write::write_all(&mut zip, b"## Interface: 120107\n## Version: 0.0.2\n")
                .unwrap();
            zip.finish().unwrap();
        }
        buf
    };
    let v2_md5 = format!("{:x}", md5::Md5::digest(&v2_zip));
    let v2_len = v2_zip.len() as u64;
    let stale_v1 = v1_zip.clone();
    let server = Server::start(move |request, base| {
        let path = request.path.split('?').next().unwrap();
        match path {
            "/api/game/data/author/project/release" => {
                Response::json(200, json!({"code": 200, "data": 200000081, "msg": "发布成功"}))
            }
            "/api/game/data/author/project/detail/200000081" => {
                if p_del.load(Ordering::SeqCst) {
                    Response::json(
                        200,
                        json!({"code": 500, "msg": "项目不存在，ID: 200000081"}),
                    )
                } else {
                    Response::json(
                        200,
                        json!({
                            "code": 200,
                            "data": {
                                "projectId": 200000081,
                                "name": "lychee-e2e-proj",
                                "summary": "sum",
                                "description": "desc",
                                "categories": "1000",
                                "license": "{\"type\":\"MIT\"}",
                                "synchronizationType": 1,
                                "images": 0,
                                "logo": "modus/wow/addons/200000081/images/logo.webp"
                            }
                        }),
                    )
                }
            }
            "/api/game/data/author/project/file/upload/signature/200000081/200000425" => {
                Response::json(
                    200,
                    json!({"code": 200, "data": {"signedUrl": format!("{base}/put-zip")}}),
                )
            }
            "/put-zip" => Response::bytes(200, Vec::new()),
            "/api/game/data/author/project/file/update" => {
                Response::json(200, json!({"code": 200, "msg": "文件更新成功"}))
            }
            "/api/game/data/author/project/file/detail/200000425" => {
                if f_del.load(Ordering::SeqCst) {
                    Response::json(
                        200,
                        json!({"code": 500, "msg": "文件不存在，ID: 200000425"}),
                    )
                } else {
                    Response::json(
                        200,
                        json!({
                            "code": 200,
                            "data": {
                                "fileId": 200000425,
                                "projectId": 200000081,
                                "path": format!("{base}/stale-cdn.zip"),
                                "md5": v2_md5,
                                "zipSize": v2_len,
                                "version": "0.0.2",
                                "type": "Release",
                                "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": "12.1.7"}]
                            }
                        }),
                    )
                }
            }
            // Simulate CDN edge cache still serving v1 bytes right after file/update.
            "/stale-cdn.zip" => Response::bytes(200, stale_v1.clone()),
            "/api/game/data/author/project/delete" => {
                f_del.store(true, Ordering::SeqCst);
                Response::json(200, json!({"code": 200, "msg": "删除成功"}))
            }
            "/api/game/data/author/project/delete/project/200000081" => {
                p_del.store(true, Ordering::SeqCst);
                Response::json(200, json!({"code": 200, "msg": "删除成功"}))
            }
            // Leading-zero 16-digit ModUs Import ID while import/list lags empty.
            "/api/system/user/import/list" => {
                Response::json(200, json!({"code": 200, "rows": [], "total": 0}))
            }
            "/api/system/user/import/create" => Response::json(
                200,
                json!({"code": 200, "data": "0131964501066105", "msg": "字符串创建成功，内容审核中"}),
            ),
            "/api/system/user/import/detail" => Response::json(
                200,
                json!({
                    "code": 200,
                    "data": [{
                        "id": "0131964501066105",
                        "title": "lychee-e2e-wa",
                        "content": "desc",
                        "contentText": "desc",
                        "imageUrl": "modus/image/demo.webp",
                        "price": 0,
                        "isPublic": 0,
                        "version": "1.0.0",
                        "platform": 1,
                        "codeText": "!WA:2!demo"
                    }]
                }),
            ),
            other => panic!("unexpected ModUs plugin live-wire route: {other}"),
        }
    })
    .await;

    let modus = Modus::with_endpoint("42", None, &server.url, || Ok("Bearer tok".into())).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

    // 1. Project::Create with required logo verifies cleanly and deletes cleanly.
    let proj_req = req(
        "modus-proj-create-logo",
        PlatformId::Modus,
        Resource::Project,
        Action::Create,
        "0",
        None,
        json!({
            "name": "lychee-e2e-proj",
            "summary": "sum",
            "description": "desc",
            "categories": "1000",
            "license": "{\"type\":\"MIT\"}",
            "synchronizationType": 1,
            "images": 0,
            "screenshotBase64sReqs": {"name": "logo.png", "screenshotBase64s": "AAAA"}
        }),
    );
    let Run::Execute(proj_out) = engine.run(PlanMode::Execute, &proj_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(proj_out.operation.state, State::Verified);

    // 2. Plugin::Update verifies via file/detail MD5+zipSize despite stale CDN edge bytes,
    // and Plugin delete recognizes "文件不存在，ID: 200000425".
    let zip_path = dir.path().join("v2.zip");
    std::fs::write(&zip_path, &v2_zip).unwrap();
    let mut upd_req = req(
        "modus-plugin-upd-cdn",
        PlatformId::Modus,
        Resource::Plugin,
        Action::Update,
        "200000081",
        Some("200000425"),
        json!({
            "version": "0.0.2",
            "type": "Release",
            "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": "12.1.7"}]
        }),
    );
    upd_req.artifact = Some(zip_path);
    let Run::Execute(upd_out) = engine.run(PlanMode::Execute, &upd_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(upd_out.operation.state, State::Verified);
    assert_eq!(
        engine.delete(&upd_req.op_id).await.unwrap().operation.state,
        State::Deleted
    );
    assert_eq!(
        engine
            .delete(&proj_req.op_id)
            .await
            .unwrap()
            .operation
            .state,
        State::Deleted
    );

    // 3. Leading-zero 16-digit Import ID resolves directly via detail even while list lags.
    let wa_req = req(
        "modus-wa-leading-zero",
        PlatformId::Modus,
        Resource::WeakAura,
        Action::Create,
        "0",
        None,
        json!({
            "title": "lychee-e2e-wa",
            "content": "desc",
            "imageUrl": "modus/image/demo.webp",
            "price": 0,
            "isPublic": 0,
            "version": "1.0.0",
            "platform": 1,
            "contentText": "desc",
            "codeText": "!WA:2!demo"
        }),
    );
    let Run::Execute(wa_out) = engine.run(PlanMode::Execute, &wa_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(wa_out.operation.state, State::Verified);
    assert_eq!(wa_out.receipt.unwrap().remote_id, "0131964501066105");
}

#[tokio::test]
async fn blackbox_live_wire_empty_upsert_correlates_from_version_list() {
    use md5::Md5;

    let upserted = Arc::new(AtomicBool::new(false));
    let up_flag = Arc::clone(&upserted);
    let bytes = archive();
    let etag = format!("\"{:x}\"", Md5::digest(&bytes));
    let zip_bytes = bytes.clone();
    let server = Server::start(move |request, base| {
        let path = request.path.split('?').next().unwrap();
        match path {
            "/wow/open_platform/module_version/list/" => {
                let rows = if up_flag.load(Ordering::SeqCst) {
                    json!([{
                        "id": 213068444,
                        "name": "0.0.1-e2e",
                        "type": 3,
                        "auditState": 2,
                        "gameVersions": ["12.1.7"],
                        "fileUrlHeybox": format!("{base}/wow/wow_module_file/wowretail/test.zip")
                    }])
                } else {
                    json!([])
                };
                Response::json(
                    200,
                    json!({"status": "ok", "msg": "", "result": {"total": rows.as_array().unwrap().len(), "versionList": rows}}),
                )
            }
            "/wow/cos/upload/token/" => Response::json(
                200,
                json!({
                    "status": "ok",
                    "msg": "",
                    "result": {
                        "info": {
                            "bucket": "fixture-123",
                            "region": "ap-shanghai",
                            "host": "wow.max-c.com",
                            "Credentials": {"TmpSecretID": "id", "TmpSecretKey": "key", "Token": "tok"}
                        },
                        "files": [{"key": "wow/module/test.zip"}]
                    }
                }),
            ),
            "/wow/module/test.zip" => Response::bytes(200, Vec::new()).header("ETag", etag.clone()),
            "/wow/open_platform/plugin/package/inspect/" => {
                Response::json(200, json!({"status": "ok", "msg": "", "result": {"isValid": true}}))
            }
            "/wow/open_platform/module_version/upsert/" => {
                up_flag.store(true, Ordering::SeqCst);
                // Real Blackbox upsert returns empty result `{}` without versionId.
                Response::json(200, json!({"status": "ok", "msg": "", "result": {}}))
            }
            "/wow/wow_module_file/wowretail/test.zip" => Response::bytes(200, zip_bytes.clone()),
            other => panic!("unexpected Blackbox upsert route: {other}"),
        }
    })
    .await;

    let bb = Blackbox::from_session_provider("42", &server.url, || {
        Ok(StoredSession::Blackbox {
            heybox_id: "42".into(),
            pkey: "fixture-pkey".into(),
            device_id: "dev".into(),
            web_version: "1".into(),
            expire_at: None,
            cookies: Vec::new(),
        })
    })
    .unwrap();
    let dir = tempdir().unwrap();
    let zip = dir.path().join("addon.zip");
    std::fs::write(&zip, &bytes).unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    let mut upload_req = req(
        "bb-empty-upsert",
        PlatformId::Blackbox,
        Resource::Plugin,
        Action::Upload,
        "211855824",
        None,
        json!({"name": "0.0.1-e2e", "type": 3, "gameVersions": ["12.1.7"]}),
    );
    upload_req.artifact = Some(zip);
    let Run::Execute(out) = engine.run(PlanMode::Execute, &upload_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(out.operation.state, State::Verified);
    assert_eq!(out.receipt.unwrap().remote_id, "213068444");
}

#[tokio::test]
async fn blackbox_wa_audit_state_5_reports_awaiting_review_before_verified() {
    use std::sync::atomic::AtomicU8;

    let audit_state = Arc::new(AtomicU8::new(1));
    let state_ref = Arc::clone(&audit_state);
    let created = Arc::new(AtomicBool::new(false));
    let created_flag = Arc::clone(&created);
    let server = Server::start(move |request, _| {
        let path = request.path.split('?').next().unwrap();
        let st = state_ref.load(Ordering::SeqCst);
        match path {
            "/wow/get_wa_list/" => {
                let rows =
                    if created_flag.load(Ordering::SeqCst) && request.path.contains("offset=0") {
                        json!([{
                            "Slug": "1926076600",
                            "Name": "lychee-e2e-wa",
                            "AuditState": st,
                            "HeyboxId": 42,
                            "LatestVersion": {"Slug": "1926076600", "Version": 1}
                        }])
                    } else {
                        json!([])
                    };
                Response::json(
                    200,
                    json!({"status": "ok", "msg": "", "result": {"waList": rows}}),
                )
            }
            "/wow/create_wa/" => {
                created_flag.store(true, Ordering::SeqCst);
                Response::json(200, json!({"status": "ok", "msg": "", "result": {}}))
            }
            "/wow/get_wa_detail/" => Response::json(
                200,
                json!({
                    "status": "ok",
                    "msg": "",
                    "result": {
                        "Slug": "1926076600",
                        "HeyboxId": 42,
                        "AuditState": st,
                        "Name": "lychee-e2e-wa",
                        "Encoded": "!WA:2!demo",
                        "Categories": ["cl6"],
                        "ThumbList": ["https://cdn.max-c.com/demo.jpg"],
                        "Description": "desc"
                    }
                }),
            ),
            other => panic!("unexpected Blackbox WA route: {other}"),
        }
    })
    .await;

    let bb = Blackbox::from_session_provider("42", &server.url, || {
        Ok(StoredSession::Blackbox {
            heybox_id: "42".into(),
            pkey: "fixture-pkey".into(),
            device_id: "dev".into(),
            web_version: "1".into(),
            expire_at: None,
            cookies: Vec::new(),
        })
    })
    .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    let wa_req = req(
        "bb-wa-audit-5",
        PlatformId::Blackbox,
        Resource::WeakAura,
        Action::Create,
        "wowretail",
        None,
        json!({
            "configuration": {
                "strappid": "wowretail",
                "name": "lychee-e2e-wa",
                "encoded": "!WA:2!demo",
                "categories": ["cl6"],
                "thumbList": ["https://cdn.max-c.com/demo.jpg"],
                "description": "desc"
            }
        }),
    );

    let Run::Execute(initial) = engine.run(PlanMode::Execute, &wa_req).await.unwrap() else {
        panic!("expected execute")
    };
    assert_eq!(initial.operation.state, State::Unknown);
    assert_eq!(
        initial
            .diagnostic
            .as_ref()
            .and_then(|d| d.remote_code.as_deref()),
        Some("AuditState=1")
    );

    // Transition to AuditState=5 (manual review queue): stays Unknown with AwaitingReview.
    audit_state.store(5, Ordering::SeqCst);
    let manual = engine.status(&wa_req.op_id).await.unwrap();
    assert_eq!(manual.operation.state, State::Unknown);
    let diag = manual.diagnostic.expect("AuditState=5 diagnostic");
    assert_eq!(diag.remote_state, Some(RemoteState::AwaitingReview));
    assert_eq!(diag.remote_code.as_deref(), Some("AuditState=5"));

    // Transition to AuditState=2 (publicly approved): settles Verified.
    audit_state.store(2, Ordering::SeqCst);
    let approved = engine.status(&wa_req.op_id).await.unwrap();
    assert_eq!(approved.operation.state, State::Verified);
    assert_eq!(approved.receipt.unwrap().remote_id, "1926076600");
}
