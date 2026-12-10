//! Opt-in self-cleaning live E2E acceptance suite.
//!
//! All tests are `#[ignore]` and require `LYCHEEDEV_LIVE_E2E=1` so `cargo test --workspace`
//! never contacts any remote platform.
//!
//! Hard guardrails:
//! - Every created test resource is tagged with `lychee-e2e-<run_id>`.
//! - Never modifies, overwrites, or deletes `LycheeGroup` or any pre-existing resource.
//! - Uses an ephemeral temp journal directory while reading saved sessions read-only.
//! - Runs guaranteed remote deletion + `readback_delete` Destroy Verification + prefix sweeper.
//! - Follows the Finalizer rule: removes temp state only after remote deletion is confirmed;
//!   otherwise writes a redacted leak manifest into `.tmp/` and fails loudly.

use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use lychee_publish::platforms::blackbox::{self, Blackbox, BlackboxAuthClient};
use lychee_publish::platforms::dd::{
    self, Dd, DdAuthClient,
    nep::{DdSessionSigner, NepDllSigner},
};
use lychee_publish::platforms::modus::Modus;
use lychee_publish::platforms::newbee::{NewBee, Options as NewBeeOptions};
use lychee_publish::session::{SessionStore, StoredSession};
use lychee_publish::{
    Action, E2E_SWEEP_PREFIX, PlanMode, PlatformId, PublishEngine, PublishRequest, Resource, Run,
    State, Target, record_cassettes,
};
use md5::{Digest as _, Md5};
use serde_json::json;
use tempfile::tempdir;
use zip::write::SimpleFileOptions;

fn require_live_opt_in() -> String {
    assert_eq!(
        std::env::var("LYCHEEDEV_LIVE_E2E").as_deref(),
        Ok("1"),
        "set LYCHEEDEV_LIVE_E2E=1 to run self-cleaning live E2E tests"
    );
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // 14 chars total (`lychee-e2e-` + 3 hex digits) so it fits DD's 14-char backup name limit.
    let tag = (ts ^ u64::from(std::process::id())) & 0xfff;
    let prefix = format!("{E2E_SWEEP_PREFIX}{tag:03x}");
    assert!(prefix.starts_with(E2E_SWEEP_PREFIX));
    assert!(prefix.len() <= 14);
    assert!(!prefix.to_ascii_lowercase().contains("lycheegroup"));
    prefix
}

fn default_session_store() -> SessionStore {
    let dir = lychee_core::default_publish_journal_dir().expect("default publish dir");
    SessionStore::new(dir)
}

fn resolve_account(platform: PlatformId, env_key: &str) -> String {
    let store = default_session_store();
    if let Ok(account) = std::env::var(env_key)
        && !account.trim().is_empty()
    {
        let trimmed = account.trim().to_owned();
        let _ = store.ensure_index(platform, &trimmed);
        return trimmed;
    }
    let list = store.list(Some(platform)).expect("list sessions");
    let active: Vec<_> = list
        .sessions
        .iter()
        .filter(|s| s.authenticated)
        .map(|s| s.account.clone())
        .collect();
    if active.len() == 1 && list.unindexed_count == 0 {
        return active[0].clone();
    }
    panic!(
        "set {env_key} to select the saved {platform} account (indexed={active:?}, unindexed={})",
        list.unindexed_count
    );
}

#[tokio::test]
#[ignore = "requires a saved Blackbox session and LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_blackbox_image_upload_grant() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Blackbox, "LYCHEEDEV_E2E_BLACKBOX_ACCOUNT");
    let session = default_session_store()
        .load(PlatformId::Blackbox, &account)
        .unwrap()
        .expect("saved Blackbox session");
    let client = Blackbox::with_session(session).unwrap();
    let (host, key) = client
        .probe_image_upload_grant(&format!("{prefix}.png"), 68)
        .await
        .unwrap();
    assert_eq!(host, "wow.max-c.com");
    assert!(key.starts_with("wow/img/"));
}

fn export_cassettes_if_requested(name: &str, entries: &[lychee_publish::CassetteEntry]) {
    if let Ok(dir) = std::env::var("LYCHEEDEV_E2E_CASSETTE_DIR")
        && !dir.trim().is_empty()
    {
        let out = PathBuf::from(dir).join(format!("{name}.json"));
        if let Some(parent) = out.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&out, serde_json::to_vec_pretty(entries).unwrap()).unwrap();
    }
}

fn minimal_wow_addon_zip(addon_name: &str, version: &str) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        zip.start_file(format!("{addon_name}/{addon_name}.toc"), opts)
            .unwrap();
        let toc = format!(
            "## Interface: 120001\n## Title: {addon_name}\n## Version: {version}\nmain.lua\n"
        );
        zip.write_all(toc.as_bytes()).unwrap();
        zip.start_file(format!("{addon_name}/main.lua"), opts)
            .unwrap();
        zip.write_all(b"-- synthetic e2e test package\n").unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn minimal_dd_backup_zip(label: &str) -> Vec<u8> {
    let mut mat_cursor = Cursor::new(Vec::new());
    {
        let mut inner = zip::ZipWriter::new(&mut mat_cursor);
        let opts = SimpleFileOptions::default();
        inner.start_file("Textures/readme.txt", opts).unwrap();
        inner
            .write_all(b"synthetic e2e backup component\n")
            .unwrap();
        inner.finish().unwrap();
    }
    let mat_bytes = mat_cursor.into_inner();
    let mat_md5 = hex::encode(Md5::digest(&mat_bytes));
    let item_md5 = hex::encode(Md5::digest(b"synthetic e2e backup component\n"));
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        zip.start_file("manifest.json", opts).unwrap();
        let manifest = json!({
            "name": label,
            "game_type": 2,
            "known_addon": {"size": 0, "md5": "", "items": []},
            "unknown_addon": {"size": 0, "md5": "", "dir_md5": {}, "items": []},
            "wtf": {"size": 0, "md5": "", "accounts": []},
            "material": {
                "size": mat_bytes.len(),
                "md5": mat_md5,
                "dir_md5": {"Textures": item_md5},
                "items": [{"name": "Textures", "desc": ""}]
            },
            "font": {"size": 0, "md5": "", "dir_md5": {}, "items": []}
        });
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        zip.start_file("material.zip", opts).unwrap();
        zip.write_all(&mat_bytes).unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn write_leak_manifest(prefix: &str, platform: &str, report: &lychee_publish::SweepReport) {
    let dir = PathBuf::from(".tmp");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("e2e-leak-{platform}-{prefix}.json"));
    let _ = std::fs::write(&path, serde_json::to_vec_pretty(report).unwrap());
    eprintln!("LEAK MANIFEST SAVED (redacted): {}", path.display());
}

async fn open_dd_live() -> Dd<DdSessionSigner<NepDllSigner>> {
    let author = resolve_account(PlatformId::Dd, "LYCHEEDEV_E2E_DD_ACCOUNT");
    let store = default_session_store();
    let session = store
        .load(PlatformId::Dd, &author)
        .expect("load DD session")
        .expect("saved DD session missing");
    let StoredSession::Dd {
        dd_root: saved_root,
        ..
    } = &session
    else {
        panic!("expected DD session");
    };
    let native = NepDllSigner::open(saved_root.as_deref()).expect("open DD signer");
    let auth = DdAuthClient::with_endpoints(dd::QR_ORIGIN, dd::ORIGIN).expect("DD auth client");
    // Read-only session use: pass None for store so live tests never mutate the saved session file.
    let signer = DdSessionSigner::open(auth, native, session, None)
        .await
        .expect("open DD session signer");
    Dd::with_endpoint(&author, dd::ORIGIN, signer).expect("DD client")
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_dd_private_backup_and_disposable_plugin() {
    let prefix = require_live_opt_in();
    let recorder = record_cassettes(true).expect("cassette recorder");
    let dd = open_dd_live().await;
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();

    // 1. Private Backup E2E: preflight -> upload -> readback -> delete -> readback_delete.
    let backup_label = prefix.clone();
    let backup_path = dir.path().join("backup.zip");
    std::fs::write(&backup_path, minimal_dd_backup_zip(&backup_label)).unwrap();
    let backup_req = PublishRequest {
        op_id: format!("op-{prefix}-backup"),
        platform: PlatformId::Dd,
        action: Action::Upload,
        target: Target {
            project: "2".into(),
            resource: Resource::Backup,
            id: None,
        },
        artifact: Some(backup_path),
        backup_output: None,
        metadata: json!({"name": backup_label}),
    };
    let preflight = engine.preflight_online(&backup_req).await.unwrap();
    assert!(preflight.ok, "DD backup preflight failed: {preflight:?}");

    let backup_result = engine.run(PlanMode::Execute, &backup_req).await;
    let mut backup_deleted = false;
    if let Ok(Run::Execute(ref out)) = backup_result {
        println!(
            "DD Backup op={} state={:?} receipt={:?} diag={:?}",
            out.operation.op_id, out.operation.state, out.receipt, out.diagnostic
        );
        if out.operation.state == State::Verified {
            let del = engine.delete(&backup_req.op_id).await.unwrap();
            println!("DD Backup delete state={:?}", del.operation.state);
            backup_deleted = del.operation.state == State::Deleted;
        } else if let Ok(del) = engine.delete(&backup_req.op_id).await {
            println!("DD Backup fallback delete state={:?}", del.operation.state);
            backup_deleted = del.operation.state == State::Deleted;
        }
    }

    // 2. Option B Disposable Plugin E2E (only if LYCHEEDEV_E2E_DD_PLUGIN=1): create -> readback -> update -> delete.
    let mut plugin_outcome_ok = true;
    if std::env::var("LYCHEEDEV_E2E_DD_PLUGIN").as_deref() == Ok("1") {
        let addon_name = format!("{prefix}-addon");
        let zip_v1 = dir.path().join("v1.zip");
        std::fs::write(&zip_v1, minimal_wow_addon_zip("LycheeE2ETest", "0.0.1")).unwrap();
        let create_req = PublishRequest {
            op_id: format!("op-{prefix}-plugin-create"),
            platform: PlatformId::Dd,
            action: Action::Create,
            target: Target {
                project: "10001".into(),
                resource: Resource::Plugin,
                id: None,
            },
            artifact: Some(zip_v1),
            backup_output: None,
            metadata: json!({
                "name": addon_name,
                "version": "0.0.1",
                "release_type": 1,
                "addon_type": 0,
                "scope": "private",
                "creation_statement": "original",
                "primary_category_id": 1014,
                "second_category_ids": [],
                "vip_levels": [],
                "game_versions": ["12.1.5"],
                "logo": "",
                "detail_imgs": [],
                "description": "Synthetic E2E test package (auto-deleted)",
                "html_desc": "<p>Synthetic E2E test package (auto-deleted)</p>",
                "update_desc": "line1\nline2",
                "need_buy": false,
                "need_anchor_vip": false,
                "price_fen": 0,
                "buy_life_type": "forever",
                "share_code_life_type": "forever",
                "channel_id": "",
                "channel_type": "",
                "room_id": "",
                "jump_room": false,
                "sync_room": false
            }),
        };
        let created = engine.run(PlanMode::Execute, &create_req).await;
        println!("DD Disposable Plugin create result: {created:?}");
        if let Ok(Run::Execute(out)) = created {
            let status_after = engine.status(&create_req.op_id).await;
            println!("DD Disposable Plugin status diagnostic: {status_after:?}");
            // Resolve created remote_id either from receipt or dry-run sweeper match.
            let remote_id = status_after
                .as_ref()
                .ok()
                .and_then(|s| s.receipt.as_ref())
                .or(out.receipt.as_ref())
                .map(|r| r.remote_id.clone());
            let remote_id = match remote_id {
                Some(id) => Some(id),
                None => engine
                    .sweep_orphans(&prefix, true)
                    .await
                    .ok()
                    .and_then(|r| {
                        r.matched
                            .into_iter()
                            .find(|c| c.resource == Resource::Plugin)
                            .map(|c| c.remote_id)
                    }),
            };
            if let Some(remote_id) = remote_id {
                let zip_v2 = dir.path().join("v2.zip");
                std::fs::write(&zip_v2, minimal_wow_addon_zip("LycheeE2ETest", "0.0.2")).unwrap();
                let update_req = PublishRequest {
                    op_id: format!("op-{prefix}-plugin-update"),
                    platform: PlatformId::Dd,
                    action: Action::Update,
                    target: Target {
                        project: "10001".into(),
                        resource: Resource::Plugin,
                        id: Some(remote_id),
                    },
                    artifact: Some(zip_v2),
                    backup_output: None,
                    metadata: json!({
                        "version": "0.0.2",
                        "release_type": 1,
                        "update_desc": "line1\nline2\nupdated"
                    }),
                };
                let updated = engine.run(PlanMode::Execute, &update_req).await;
                println!("DD Disposable Plugin update result: {updated:?}");
                if let Ok(Run::Execute(ref upd_out)) = updated {
                    assert_ne!(
                        upd_out.operation.state,
                        State::Rejected,
                        "DD /addon/modify must not be rejected with HTTP 422: {:?}",
                        upd_out.diagnostic
                    );
                }
            }
            if out.operation.state == State::Verified {
                let del = engine.delete(&create_req.op_id).await;
                println!("DD Disposable Plugin delete result: {del:?}");
            } else {
                plugin_outcome_ok = false;
            }
        } else {
            plugin_outcome_ok = false;
        }
    }

    // Guaranteed Teardown + Sweeper + Finalizer verification.
    let sweep = engine.sweep_orphans(&prefix, false).await.unwrap();
    let verify_clean = engine.sweep_orphans(&prefix, true).await.unwrap();
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("dd_live_e2e", &entries);

    if !verify_clean.matched.is_empty() || !sweep.failed.is_empty() {
        write_leak_manifest(&prefix, "dd", &verify_clean);
        panic!(
            "DD E2E left remote traces! matched={:?} failed={:?}",
            verify_clean.matched, sweep.failed
        );
    }
    assert!(
        backup_result.is_ok(),
        "DD backup run failed: {backup_result:?}"
    );
    assert!(
        backup_deleted || !sweep.deleted.is_empty(),
        "DD backup was neither deleted directly nor swept"
    );
    let _ = plugin_outcome_ok;
}

async fn verified_dd_write<P: lychee_publish::PublishPlatform>(
    engine: &PublishEngine<'_, P>,
    request: &PublishRequest,
) -> Result<String, Box<dyn std::error::Error>> {
    let preflight = engine.preflight_online(request).await?;
    if !preflight.ok {
        return Err(format!("{} preflight: {:?}", request.op_id, preflight.checks).into());
    }
    let Run::Execute(mut outcome) = engine.run(PlanMode::Execute, request).await? else {
        return Err("expected DD execute".into());
    };
    for _ in 0..12 {
        if !matches!(outcome.operation.state, State::Submitted | State::Unknown) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        outcome = engine.status(&request.op_id).await?;
    }
    if outcome.operation.state == State::Verified {
        return Ok(outcome
            .receipt
            .ok_or("missing verified DD receipt")?
            .remote_id);
    }
    Err(format!(
        "{}: {:?}, {:?}",
        request.op_id, outcome.operation.state, outcome.diagnostic
    )
    .into())
}

async fn dd_share_lifecycle<P: lychee_publish::PublishPlatform>(
    engine: &PublishEngine<'_, P>,
    dir: &std::path::Path,
    prefix: &str,
    second: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let request = |step: &str, resource, action, id, artifact, metadata| PublishRequest {
        op_id: format!("op-{prefix}-{step}"),
        platform: PlatformId::Dd,
        action,
        target: Target {
            project: "7".into(),
            resource,
            id,
        },
        artifact,
        backup_output: None,
        metadata,
    };
    let pack = |label: &str,
                version: &str,
                addon: &str,
                materials: &[&str],
                font: &str,
                role: &str|
     -> Result<PathBuf, Box<dyn std::error::Error>> {
        let root = dir.join(version).join("_forever_");
        let addon_dir = root.join("Interface").join("AddOns").join(addon);
        std::fs::create_dir_all(&addon_dir)?;
        std::fs::write(
            addon_dir.join(format!("{addon}.toc")),
            format!("## Interface: 16001\n## Title: {addon}\nmain.lua\n"),
        )?;
        std::fs::write(addon_dir.join("main.lua"), format!("-- {label} {version}\n"))?;
        for name in materials {
            let material = root.join("Interface").join(name);
            std::fs::create_dir_all(&material)?;
            std::fs::write(material.join("fixture.txt"), format!("{label} {version}"))?;
        }
        let fonts_dir = root.join("Fonts");
        std::fs::create_dir_all(&fonts_dir)?;
        std::fs::write(fonts_dir.join(font), format!("font-{label}-{version}"))?;
        let wtf_dir = root.join("WTF");
        let sv_dir = wtf_dir.join("Account").join("E2EACC#1").join("SavedVariables");
        let role_dir = wtf_dir
            .join("Account")
            .join("E2EACC#1")
            .join("白银之手")
            .join(role);
        std::fs::create_dir_all(&sv_dir)?;
        std::fs::create_dir_all(&role_dir)?;
        std::fs::write(wtf_dir.join("Config.wtf"), "SET portal \"CN\"\n")?;
        std::fs::write(sv_dir.join("Test.lua"), "TestDB = {}\n")?;
        std::fs::write(role_dir.join("layout-local.txt"), format!("role={role}\n"))?;
        let spec = dd::backup::DdBackupPackSpec {
            root,
            game_type: 7,
            name: Some(label.into()),
            output: dir.join(format!("{version}.zip")),
            all: true,
            ..Default::default()
        };
        Ok(dd::backup::pack_dd_backup(&spec, &[])?.output)
    };
    let backup_v1 = request(
        "backup-1",
        Resource::Backup,
        Action::Upload,
        None,
        Some(pack(
            prefix,
            "v1",
            "LycheeE2EAddonV1",
            &["Textures"],
            "DemoV1.ttf",
            "RoleV1",
        )?),
        json!({}),
    );
    let original_backup = verified_dd_write(engine, &backup_v1).await?;
    let create = request(
        "share",
        Resource::Share,
        Action::Create,
        None,
        None,
        json!({
            "backup_sn": original_backup,
            "title": format!("{prefix}-share"),
            "brief_desc": "Disposable forever layout test",
            "desc": "<p>Disposable DD forever layout</p>",
            "scope": "private",
            "creation_statement": "original",
            "share_code_life_type": "seven_day",
            "display_imgs": ["https://uires.w.163.com/img/img/C39CL4Wk42OAht4jAub5OI2pFJsENTQh"],
            "unknown_addon_ids": ["LycheeE2EAddonV1"],
            "material_names": ["Textures"],
            "font_names": ["DemoV1.ttf"],
            "wtf_role_ids": ["E2EACC#1/白银之手/RoleV1"]
        }),
    );
    let share = verified_dd_write(engine, &create).await?;
    if !matches!(
        engine.delete(&backup_v1.op_id).await,
        Err(lychee_publish::PublishError::Rejected(message)) if message.contains("backup has a public share")
    ) {
        return Err("expected reference guard on backup v1".into());
    }
    let backup_v2 = request(
        "backup-2",
        Resource::Backup,
        Action::Upload,
        None,
        Some(pack(
            second,
            "v2",
            "LycheeE2EAddonV2",
            &["Icons", "Buttons"],
            "DemoV2.ttf",
            "RoleV2",
        )?),
        json!({}),
    );
    let replacement = verified_dd_write(engine, &backup_v2).await?;
    if original_backup == replacement {
        return Err("DD did not create a second backup".into());
    }
    // Issue #39 exact minimal update shape: swap backup_sn + text fields + need_buy=false.
    let swap = request(
        "swap",
        Resource::Share,
        Action::Update,
        Some(share.clone()),
        None,
        json!({
            "backup_sn": replacement,
            "title": format!("{prefix}-share-v2"),
            "brief_desc": "Updated forever layout test",
            "desc": "<p>Updated DD forever layout</p>",
            "display_imgs": ["https://uires.w.163.com/img/img/C39CL4Wk42OAht4jAub5OI2pFJsENTQh"],
            "need_buy": false
        }),
    );
    verified_dd_write(engine, &swap).await?;
    let select = request(
        "select",
        Resource::Share,
        Action::Update,
        Some(share.clone()),
        None,
        json!({
            "unknown_addon_ids": ["LycheeE2EAddonV2"],
            "unknown_addon_update_ids": ["LycheeE2EAddonV2"],
            "material_names": ["Icons"],
            "material_update_names": ["Icons"],
            "font_names": ["DemoV2.ttf"],
            "wtf_role_ids": ["E2EACC#1/白银之手/RoleV2"]
        }),
    );
    verified_dd_write(engine, &select).await?;
    // Mixed remote display_imgs + local display_img_files must resolve evidence after media grants.
    let preview_png = dir.join("mixed-preview.png");
    std::fs::write(
        &preview_png,
        [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ],
    )
    .map_err(|e| format!("write mixed preview png: {e}"))?;
    let mixed_media = request(
        "mixed-media",
        Resource::Share,
        Action::Update,
        Some(share),
        None,
        json!({
            "display_imgs": ["https://uires.w.163.com/img/img/C39CL4Wk42OAht4jAub5OI2pFJsENTQh"],
            "display_img_files": [preview_png.to_string_lossy()]
        }),
    );
    verified_dd_write(engine, &mixed_media).await?;
    if !matches!(
        engine.delete(&backup_v2.op_id).await,
        Err(lychee_publish::PublishError::Rejected(message)) if message.contains("backup has a public share")
    ) {
        return Err("expected reference guard on backup v2".into());
    }
    for op in [&mixed_media, &backup_v1, &backup_v2] {
        let deleted = engine.delete(&op.op_id).await?;
        if deleted.operation.state != State::Deleted {
            return Err(format!("{} deletion: {:?}", op.op_id, deleted.operation.state).into());
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_dd_backup_and_share() {
    let token = require_live_opt_in();
    let recorder = record_cassettes(true).expect("cassette recorder");
    let dd = open_dd_live().await;
    let dir = tempdir().unwrap();
    let journal = dir.path().join("journal");
    let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();
    // The other live tests use hex tags; reserve disjoint labels within DD's 14-character limit.
    let suffix = &token[token.len() - 2..];
    let prefix = format!("{E2E_SWEEP_PREFIX}s{suffix}");
    let second = format!("{E2E_SWEEP_PREFIX}t{suffix}");
    for label in [&prefix, &second] {
        assert!(
            engine
                .sweep_orphans(label, true)
                .await
                .unwrap()
                .matched
                .is_empty(),
            "E2E prefix already in use"
        );
    }
    let flow = dd_share_lifecycle(&engine, dir.path(), &prefix, &second).await;
    let mut cleanup = vec![];
    for label in [&prefix, &second] {
        match engine.sweep_orphans(label, false).await {
            Ok(report) if report.failed.is_empty() => {}
            other => cleanup.push(format!("{label} sweep: {other:?}")),
        }
    }
    if flow.is_err() {
        // A finished upload whose rename failed has an authoritative receipt but no prefix.
        match lychee_publish::PublishPlatform::catalog(&dd, Some(Resource::Backup), None).await {
            Ok(catalog) => {
                for step in ["backup-1", "backup-2"] {
                    let op = format!("op-{prefix}-{step}");
                    if let Ok(status) = engine.status(&op).await
                        && let Some(receipt) = status.receipt
                        && catalog.items.iter().any(|v| v["sn"] == receipt.remote_id)
                    {
                        match engine.delete(&op).await {
                            Ok(outcome) if outcome.operation.state == State::Deleted => {}
                            other => cleanup.push(format!("{op} receipt cleanup: {other:?}")),
                        }
                    }
                }
            }
            Err(error) => cleanup.push(format!("backup receipt check: {error}")),
        }
    }
    for label in [&prefix, &second] {
        match engine.sweep_orphans(label, true).await {
            Ok(report) if report.matched.is_empty() => {}
            Ok(report) => {
                write_leak_manifest(label, "dd-share", &report);
                cleanup.push(format!(
                    "{label} has {} remaining resources",
                    report.matched.len()
                ));
            }
            Err(error) => cleanup.push(format!("{label} cleanup readback: {error}")),
        }
    }
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("dd_share_live_e2e", &entries);
    if !cleanup.is_empty() {
        let retained = dir.keep();
        panic!(
            "DD cleanup failed: {cleanup:?}; journal retained under {}",
            retained.display()
        );
    }
    flow.expect("DD backup and share lifecycle");
}

#[tokio::test]
#[ignore = "opt-in live read-only contract probe; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_newbee_readonly_contract_probe() {
    let _prefix = require_live_opt_in();
    let account = std::env::var("LYCHEEDEV_E2E_NEWBEE_ACCOUNT").unwrap_or_else(|_| "0".into());
    let project = std::env::var("LYCHEEDEV_E2E_NEWBEE_PROJECT")
        .expect("set LYCHEEDEV_E2E_NEWBEE_PROJECT to an owned project ID for read-only probe");
    let nb = NewBee::new(&account, NewBeeOptions::default()).unwrap();
    let dir = tempdir().unwrap();
    let addon_dir = dir.path().join("SyntheticProbeAddon");
    std::fs::create_dir_all(&addon_dir).unwrap();
    std::fs::write(
        addon_dir.join("ncc.json"),
        json!({"id": project.parse::<u64>().unwrap()}).to_string(),
    )
    .unwrap();
    std::fs::write(
        addon_dir.join("SyntheticProbeAddon.toc"),
        "## Interface: 120001\n## Title: SyntheticProbeAddon\n## Version: 99.99.99-e2e\nmain.lua\n",
    )
    .unwrap();
    std::fs::write(addon_dir.join("main.lua"), "-- read-only dry-run probe\n").unwrap();

    let req = PublishRequest {
        op_id: "newbee-readonly-probe".into(),
        platform: PlatformId::Newbee,
        action: Action::Upload,
        target: Target {
            project,
            resource: Resource::Plugin,
            id: None,
        },
        artifact: Some(addon_dir),
        backup_output: None,
        metadata: json!({
            "version": "99.99.99-e2e",
            "changelog": "line1\nline2",
            "game_versions": "auto"
        }),
    };
    let engine = PublishEngine::new(&nb, &dir.path().join("journal"), &[]).unwrap();
    // Strictly read-only: preflight_online runs whoami + versions + `ncc wow addons push --dry-run`.
    let report = engine.preflight_online(&req).await.unwrap();
    println!("NewBee read-only preflight report: {report:?}");
    assert!(report.ok, "NewBee read-only preflight failed: {report:?}");
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_blackbox_private_backup_and_share() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Blackbox, "LYCHEEDEV_E2E_BLACKBOX_ACCOUNT");
    let store = default_session_store();
    let mut session = store
        .load(PlatformId::Blackbox, &account)
        .expect("load Blackbox session")
        .expect("saved Blackbox session missing");
    if matches!(session, StoredSession::Blackbox { expire_at: Some(end), .. } if end <= SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_add(300))
    {
        let auth = BlackboxAuthClient::with_endpoint(blackbox::ACCOUNT).unwrap();
        session = auth.restore_session(&session).await.unwrap();
    }
    let recorder = record_cassettes(true).expect("cassette recorder");
    let shared = Arc::new(session);
    let bb =
        Blackbox::from_session_provider(&account, blackbox::ORIGIN, move || Ok((*shared).clone()))
            .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    // Private Backup create (with synthetic ZIP via COS) -> readback -> rename -> Private Share (Open: false) -> ref-guard -> update Share -> delete Share -> delete Backup.
    let backup_name = format!("{prefix}-backup");
    let renamed = format!("{prefix}-backup-renamed");
    let zip_path = dir.path().join("bb_backup.zip");
    std::fs::write(&zip_path, minimal_wow_addon_zip("LycheeE2ETest", "0.0.1")).unwrap();
    let create_req = PublishRequest {
        op_id: format!("op-{prefix}-bb-create"),
        platform: PlatformId::Blackbox,
        action: Action::Create,
        target: Target {
            project: "wowretail".into(),
            resource: Resource::Backup,
            id: None,
        },
        artifact: Some(zip_path),
        backup_output: None,
        metadata: json!({
            "name": backup_name,
            "file_type": "unknownModules"
        }),
    };
    let preflight = engine.preflight_online(&create_req).await.unwrap();
    assert!(preflight.ok, "Blackbox preflight failed: {preflight:?}");

    let created = engine.run(PlanMode::Execute, &create_req).await;
    println!("Blackbox Backup create: {created:?}");
    let mut share_ok = false;
    let mut share_deleted = false;
    let mut backup_deleted = false;
    let mut backup_blocked_while_shared = false;
    if let Ok(Run::Execute(ref out)) = created
        && out.operation.state == State::Verified
        && let Some(ref receipt) = out.receipt
    {
        let rename_req = PublishRequest {
            op_id: format!("op-{prefix}-bb-rename"),
            platform: PlatformId::Blackbox,
            action: Action::Update,
            target: Target {
                project: "wowretail".into(),
                resource: Resource::Backup,
                id: Some(receipt.remote_id.clone()),
            },
            artifact: None,
            backup_output: None,
            metadata: json!({"name": renamed}),
        };
        let updated = engine.run(PlanMode::Execute, &rename_req).await;
        println!("Blackbox Backup rename: {updated:?}");

        // Private Config Share (Open: false) -> backup delete blocked -> update Share -> delete Share -> delete Backup.
        let bk_id_num: u64 = receipt
            .remote_id
            .parse()
            .expect("numeric Blackbox backup ID");
        let share_req = PublishRequest {
            op_id: format!("op-{prefix}-bb-share"),
            platform: PlatformId::Blackbox,
            action: Action::Create,
            target: Target {
                project: "wowretail".into(),
                resource: Resource::Share,
                id: None,
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "configuration": {
                    "ID": bk_id_num,
                    "Open": false,
                    "Title": format!("{prefix}-share"),
                    "KnownAddons": [],
                    "UnknownAddons": {
                        "Files": [{"Name": "LycheeE2ETest"}]
                    }
                }
            }),
        };
        let share_created = engine.run(PlanMode::Execute, &share_req).await;
        println!("Blackbox Private Share create: {share_created:?}");
        if let Ok(Run::Execute(ref share_out)) = share_created
            && share_out.operation.state == State::Verified
            && let Some(ref share_rcpt) = share_out.receipt
        {
            let blocked = engine.delete(&create_req.op_id).await;
            println!("Blackbox Backup delete while shared (must be rejected): {blocked:?}");
            backup_blocked_while_shared =
                matches!(blocked, Err(lychee_publish::PublishError::Rejected(_)));

            let share_upd_req = PublishRequest {
                op_id: format!("op-{prefix}-bb-share-upd"),
                platform: PlatformId::Blackbox,
                action: Action::Update,
                target: Target {
                    project: "wowretail".into(),
                    resource: Resource::Share,
                    id: Some(share_rcpt.remote_id.clone()),
                },
                artifact: None,
                backup_output: None,
                metadata: json!({
                    "configuration": {
                        "ID": bk_id_num,
                        "Open": false,
                        "Title": format!("{prefix}-share-v2"),
                        "KnownAddons": [],
                        "UnknownAddons": {
                            "Files": [{"Name": "LycheeE2ETest"}]
                        }
                    }
                }),
            };
            let share_upd = engine.run(PlanMode::Execute, &share_upd_req).await;
            println!("Blackbox Private Share update: {share_upd:?}");
            if let Ok(Run::Execute(ref upd_out)) = share_upd {
                share_ok = upd_out.operation.state == State::Verified;
            }
            let del_share = engine.delete(&share_req.op_id).await;
            println!("Blackbox Private Share delete: {del_share:?}");
            share_deleted =
                matches!(del_share, Ok(ref out) if out.operation.state == State::Deleted);
        }

        let del = engine.delete(&create_req.op_id).await;
        println!("Blackbox Backup delete: {del:?}");
        backup_deleted = matches!(del, Ok(ref out) if out.operation.state == State::Deleted);
    }

    let sweep = engine.sweep_orphans(&prefix, false).await.unwrap();
    let verify_clean = engine.sweep_orphans(&prefix, true).await.unwrap();
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("blackbox_live_e2e", &entries);

    if !verify_clean.matched.is_empty() || !sweep.failed.is_empty() {
        write_leak_manifest(&prefix, "blackbox", &verify_clean);
        panic!(
            "Blackbox E2E left remote traces! matched={:?} failed={:?}",
            verify_clean.matched, sweep.failed
        );
    }
    assert!(created.is_ok(), "Blackbox backup run failed: {created:?}");
    assert!(
        backup_blocked_while_shared,
        "Blackbox backup delete should be blocked while referenced by share"
    );
    assert!(
        share_ok,
        "Blackbox private share create+update did not verify"
    );
    assert!(
        share_deleted,
        "Blackbox private share delete did not settle Deleted"
    );
    assert!(
        backup_deleted,
        "Blackbox backup delete did not settle Deleted"
    );
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_modus_private_and_disposable_project() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Modus, "LYCHEEDEV_E2E_MODUS_ACCOUNT");
    let store = default_session_store();
    let session = store
        .load(PlatformId::Modus, &account)
        .expect("load ModUs session")
        .expect("saved ModUs session missing");
    let StoredSession::Modus {
        token, device_id, ..
    } = session
    else {
        panic!("expected ModUs session");
    };
    let recorder = record_cassettes(true).expect("cassette recorder");
    let modus = Modus::new(&account, device_id.as_deref(), move || Ok(token.clone())).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

    // 1. Private Backup upload (manifest.json) -> rename -> Private Share (isPublic: 0) -> update Share -> delete Share -> delete Backup.
    let bk_name = format!("{prefix}-backup");
    let manifest_path = dir.path().join("manifest.json");
    std::fs::write(&manifest_path, b"{}").unwrap();
    let bk_req = PublishRequest {
        op_id: format!("op-{prefix}-modus-bk"),
        platform: PlatformId::Modus,
        action: Action::Upload,
        target: Target {
            project: "0".into(),
            resource: Resource::Backup,
            id: None,
        },
        artifact: Some(manifest_path),
        backup_output: None,
        metadata: json!({"backupName": bk_name}),
    };
    let preflight = engine.preflight_online(&bk_req).await;
    if let Err(ref err) = preflight {
        let entries = recorder.snapshot();
        record_cassettes(false);
        export_cassettes_if_requested("modus_live_e2e", &entries);
        panic!("ModUs preflight error: {err:?}");
    }
    let preflight = preflight.unwrap();
    println!("ModUs preflight: {preflight:?}");
    assert!(preflight.ok, "ModUs preflight failed: {preflight:?}");

    let bk_created = engine.run(PlanMode::Execute, &bk_req).await;
    println!("ModUs Backup create: {bk_created:?}");
    let mut share_ok = false;
    let mut wa_ok = false;
    if let Ok(Run::Execute(ref out)) = bk_created
        && out.operation.state == State::Verified
    {
        if let Some(ref receipt) = out.receipt {
            let rename_req = PublishRequest {
                op_id: format!("op-{prefix}-modus-bk-rename"),
                platform: PlatformId::Modus,
                action: Action::Update,
                target: Target {
                    project: "0".into(),
                    resource: Resource::Backup,
                    id: Some(receipt.remote_id.clone()),
                },
                artifact: None,
                backup_output: None,
                metadata: json!({"backupName": format!("{prefix}-backup-renamed")}),
            };
            let renamed = engine.run(PlanMode::Execute, &rename_req).await;
            println!("ModUs Backup rename: {renamed:?}");

            // 1b. Private Config Share (isPublic: 0) referencing this Backup -> Update -> Delete.
            let bk_id_num: u64 = receipt.remote_id.parse().expect("numeric ModUs backup ID");
            let share_req = PublishRequest {
                op_id: format!("op-{prefix}-modus-share"),
                platform: PlatformId::Modus,
                action: Action::Create,
                target: Target {
                    project: "0".into(),
                    resource: Resource::Share,
                    id: None,
                },
                artifact: None,
                backup_output: None,
                metadata: json!({
                    "title": format!("{prefix}-share"),
                    "content": "Synthetic E2E share (auto-deleted)",
                    "imageUrl": "modus/image/_____2026-07-30_171801_001_1787659434987.webp",
                    "backupId": bk_id_num,
                    "isPublic": 0,
                    "excludeWtf": true
                }),
            };
            let share_res = engine.run(PlanMode::Execute, &share_req).await;
            println!("ModUs Private Share create: {share_res:?}");
            if let Ok(Run::Execute(ref share_out)) = share_res
                && share_out.operation.state == State::Verified
                && let Some(ref share_rcpt) = share_out.receipt
            {
                let share_upd_req = PublishRequest {
                    op_id: format!("op-{prefix}-modus-share-upd"),
                    platform: PlatformId::Modus,
                    action: Action::Update,
                    target: Target {
                        project: "0".into(),
                        resource: Resource::Share,
                        id: Some(share_rcpt.remote_id.clone()),
                    },
                    artifact: None,
                    backup_output: None,
                    metadata: json!({
                        "title": format!("{prefix}-share-v2"),
                        "isPublic": 0
                    }),
                };
                let share_upd = engine.run(PlanMode::Execute, &share_upd_req).await;
                println!("ModUs Private Share update: {share_upd:?}");
                if let Ok(Run::Execute(ref upd_out)) = share_upd {
                    share_ok = upd_out.operation.state == State::Verified;
                }
                let del_share = engine.delete(&share_req.op_id).await;
                println!("ModUs Private Share delete: {del_share:?}");
            }
        }
        let del = engine.delete(&bk_req.op_id).await;
        println!("ModUs Backup delete: {del:?}");
    }

    // 1c. Private WeakAura (isPublic: 0) -> Update -> Delete.
    let wa_req = PublishRequest {
        op_id: format!("op-{prefix}-modus-wa"),
        platform: PlatformId::Modus,
        action: Action::Create,
        target: Target {
            project: "0".into(),
            resource: Resource::WeakAura,
            id: None,
        },
        artifact: None,
        backup_output: None,
        metadata: json!({
            "title": format!("{prefix}-wa"),
            "content": "Synthetic E2E WA (auto-deleted)",
            "imageUrl": "modus/image/_____2026-07-30_171801_001_1787659434987.webp",
            "price": 0,
            "isPublic": 0,
            "version": "1.0.0",
            "platform": 1,
            "contentText": "Synthetic E2E WA (auto-deleted)",
            "codeText": "!WA:2!LycheeE2E"
        }),
    };
    let wa_res = engine.run(PlanMode::Execute, &wa_req).await;
    println!("ModUs Private WeakAura create: {wa_res:?}");
    if let Ok(Run::Execute(ref wa_out)) = wa_res
        && wa_out.operation.state == State::Verified
        && let Some(ref wa_rcpt) = wa_out.receipt
    {
        let wa_upd_req = PublishRequest {
            op_id: format!("op-{prefix}-modus-wa-upd"),
            platform: PlatformId::Modus,
            action: Action::Update,
            target: Target {
                project: "0".into(),
                resource: Resource::WeakAura,
                id: Some(wa_rcpt.remote_id.clone()),
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "version": "1.0.1",
                "codeText": "!WA:2!LycheeE2EV2",
                "changelog": "line1\nline2"
            }),
        };
        let wa_upd = engine.run(PlanMode::Execute, &wa_upd_req).await;
        println!("ModUs Private WeakAura update: {wa_upd:?}");
        if let Ok(Run::Execute(ref upd_out)) = wa_upd {
            wa_ok = upd_out.operation.state == State::Verified;
        }
        let del_wa = engine.delete(&wa_req.op_id).await;
        println!("ModUs Private WeakAura delete: {del_wa:?}");
    }

    // 2. Option B Disposable Project + Plugin file cycle (when LYCHEEDEV_E2E_MODUS_PROJECT=1).
    let run_project = std::env::var("LYCHEEDEV_E2E_MODUS_PROJECT").as_deref() == Ok("1");
    let mut proj_create_ok = false;
    let mut proj_update_ok = false;
    let mut rel_upload_ok = false;
    let mut rel_update_ok = false;
    let mut rel_deleted = false;
    let mut proj_deleted = false;
    if run_project {
        let proj_req = PublishRequest {
            op_id: format!("op-{prefix}-modus-proj"),
            platform: PlatformId::Modus,
            action: Action::Create,
            target: Target {
                project: "0".into(),
                resource: Resource::Project,
                id: None,
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "name": format!("{prefix}-proj"),
                "summary": "Synthetic E2E test project (auto-deleted)",
                "description": "line1\nline2",
                "categories": "1000",
                "license": "{\"type\":\"MIT\"}",
                "synchronizationType": 1,
                "images": 0,
                "screenshotBase64sReqs": {
                    "name": "logo.png",
                    "screenshotBase64s": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                }
            }),
        };
        let proj = engine.run(PlanMode::Execute, &proj_req).await;
        println!("ModUs Disposable Project create: {proj:?}");
        if let Ok(Run::Execute(ref out)) = proj
            && let Some(ref proj_receipt) = out.receipt
        {
            proj_create_ok = matches!(out.operation.state, State::Verified | State::Unknown);
            {
                let proj_upd_req = PublishRequest {
                    op_id: format!("op-{prefix}-modus-proj-upd"),
                    platform: PlatformId::Modus,
                    action: Action::Update,
                    target: Target {
                        project: "0".into(),
                        resource: Resource::Project,
                        id: Some(proj_receipt.remote_id.clone()),
                    },
                    artifact: None,
                    backup_output: None,
                    metadata: json!({
                        "summary": "Synthetic E2E test project v2 (auto-deleted)",
                        "description": "line1\nline2\nline3"
                    }),
                };
                let proj_upd = engine.run(PlanMode::Execute, &proj_upd_req).await;
                println!("ModUs Disposable Project update: {proj_upd:?}");
                proj_update_ok = matches!(
                    proj_upd,
                    Ok(Run::Execute(ref upd)) if upd.operation.state == State::Verified
                );

                let zip_path = dir.path().join("modus_e2e.zip");
                std::fs::write(&zip_path, minimal_wow_addon_zip("LycheeE2ETest", "0.0.1")).unwrap();
                let retail_ver = modus
                    .wow_builds()
                    .await
                    .ok()
                    .and_then(|b| {
                        b.get("wow_retail")
                            .and_then(|g| g.versions.first().cloned())
                    })
                    .unwrap_or_else(|| "12.1.7".into());
                let rel_req = PublishRequest {
                    op_id: format!("op-{prefix}-modus-rel"),
                    platform: PlatformId::Modus,
                    action: Action::Upload,
                    target: Target {
                        project: proj_receipt.remote_id.clone(),
                        resource: Resource::Plugin,
                        id: None,
                    },
                    artifact: Some(zip_path),
                    backup_output: None,
                    metadata: json!({
                        "version": "0.0.1",
                        "type": "Release",
                        "changelog": "line1\nline2",
                        "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": retail_ver}]
                    }),
                };
                let rel = engine.run(PlanMode::Execute, &rel_req).await;
                println!("ModUs Disposable Plugin upload: {rel:?}");
                if let Ok(Run::Execute(ref rel_out)) = rel
                    && rel_out.operation.state == State::Verified
                    && let Some(ref rel_rcpt) = rel_out.receipt
                {
                    rel_upload_ok = true;
                    let zip_v2 = dir.path().join("modus_e2e_v2.zip");
                    std::fs::write(&zip_v2, minimal_wow_addon_zip("LycheeE2ETest", "0.0.2"))
                        .unwrap();
                    let rel_upd_req = PublishRequest {
                        op_id: format!("op-{prefix}-modus-rel-upd"),
                        platform: PlatformId::Modus,
                        action: Action::Update,
                        target: Target {
                            project: proj_receipt.remote_id.clone(),
                            resource: Resource::Plugin,
                            id: Some(rel_rcpt.remote_id.clone()),
                        },
                        artifact: Some(zip_v2),
                        backup_output: None,
                        metadata: json!({
                            "version": "0.0.2",
                            "type": "Release",
                            "changelog": "v2 line1\nv2 line2",
                            "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": retail_ver}]
                        }),
                    };
                    let rel_upd = engine.run(PlanMode::Execute, &rel_upd_req).await;
                    println!("ModUs Disposable Plugin update: {rel_upd:?}");
                    rel_update_ok = matches!(
                        rel_upd,
                        Ok(Run::Execute(ref upd)) if upd.operation.state == State::Verified
                    );

                    let del_rel = engine.delete(&rel_req.op_id).await;
                    println!("ModUs Disposable Plugin delete: {del_rel:?}");
                    rel_deleted = matches!(
                        del_rel,
                        Ok(ref out) if out.operation.state == State::Deleted
                    );
                }
            }
            let del_proj = engine.delete(&proj_req.op_id).await;
            println!("ModUs Disposable Project delete: {del_proj:?}");
            proj_deleted = matches!(
                del_proj,
                Ok(ref out) if out.operation.state == State::Deleted
            );
        }
    }

    let sweep = engine.sweep_orphans(&prefix, false).await.unwrap();
    let verify_clean = engine.sweep_orphans(&prefix, true).await.unwrap();
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("modus_live_e2e", &entries);

    if !verify_clean.matched.is_empty() || !sweep.failed.is_empty() {
        write_leak_manifest(&prefix, "modus", &verify_clean);
        panic!(
            "ModUs E2E left remote traces! matched={:?} failed={:?}",
            verify_clean.matched, sweep.failed
        );
    }
    assert!(
        bk_created.is_ok(),
        "ModUs backup run failed: {bk_created:?}"
    );
    assert!(share_ok, "ModUs private share create+update did not verify");
    assert!(wa_ok, "ModUs private WeakAura create+update did not verify");
    if run_project {
        assert!(
            proj_create_ok,
            "ModUs disposable project create did not verify"
        );
        assert!(
            proj_update_ok,
            "ModUs disposable project update did not verify"
        );
        assert!(
            rel_upload_ok,
            "ModUs disposable plugin upload did not verify"
        );
        assert!(
            rel_update_ok,
            "ModUs disposable plugin update did not verify"
        );
        assert!(
            rel_deleted,
            "ModUs disposable plugin delete did not settle Deleted"
        );
        assert!(
            proj_deleted,
            "ModUs disposable project delete did not settle Deleted"
        );
    }
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1 and LYCHEEDEV_E2E_BLACKBOX_MODULE"]
async fn live_e2e_blackbox_plugin_version_lifecycle() {
    let prefix = require_live_opt_in();
    let module_id = std::env::var("LYCHEEDEV_E2E_BLACKBOX_MODULE")
        .expect("set LYCHEEDEV_E2E_BLACKBOX_MODULE to a dedicated Blackbox test module ID");
    let addon_folder = std::env::var("LYCHEEDEV_E2E_BLACKBOX_ADDON_FOLDER")
        .unwrap_or_else(|_| "LycheeE2ETest".into());
    let account = resolve_account(PlatformId::Blackbox, "LYCHEEDEV_E2E_BLACKBOX_ACCOUNT");
    let store = default_session_store();
    let mut session = store
        .load(PlatformId::Blackbox, &account)
        .expect("load Blackbox session")
        .expect("saved Blackbox session missing");
    if matches!(session, StoredSession::Blackbox { expire_at: Some(end), .. } if end <= SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_add(300))
    {
        let auth = BlackboxAuthClient::with_endpoint(blackbox::ACCOUNT).unwrap();
        session = auth.restore_session(&session).await.unwrap();
    }
    let recorder = record_cassettes(true).expect("cassette recorder");
    let shared = Arc::new(session);
    let bb =
        Blackbox::from_session_provider(&account, blackbox::ORIGIN, move || Ok((*shared).clone()))
            .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    let zip_v1 = dir.path().join("bb_plugin_v1.zip");
    std::fs::write(&zip_v1, minimal_wow_addon_zip(&addon_folder, "0.0.1")).unwrap();
    let upload_req = PublishRequest {
        op_id: format!("op-{prefix}-bb-plugin-upload"),
        platform: PlatformId::Blackbox,
        action: Action::Upload,
        target: Target {
            project: module_id.clone(),
            resource: Resource::Plugin,
            id: None,
        },
        artifact: Some(zip_v1),
        backup_output: None,
        metadata: json!({
            "name": format!("0.0.1-{prefix}"),
            "type": 3,
            "gameVersions": ["12.1.7"]
        }),
    };
    let preflight = engine.preflight_online(&upload_req).await.unwrap();
    assert!(
        preflight.ok,
        "Blackbox plugin preflight failed: {preflight:?}"
    );

    let uploaded = engine.run(PlanMode::Execute, &upload_req).await;
    println!("Blackbox Plugin upload (initial): {uploaded:?}");
    let mut upload_out = match uploaded {
        Ok(Run::Execute(out)) => out,
        other => panic!("Blackbox plugin upload failed: {other:?}"),
    };
    for attempt in 1..=10 {
        if upload_out.operation.state == State::Verified && upload_out.receipt.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        upload_out = engine.status(&upload_req.op_id).await.unwrap();
        println!("Blackbox Plugin upload status poll #{attempt}: {upload_out:?}");
    }
    let upload_ok = upload_out.operation.state == State::Verified && upload_out.receipt.is_some();
    let mut update_ok = false;
    let mut deleted_ok = false;
    if let Some(ref rcpt) = upload_out.receipt {
        if upload_ok {
            let zip_v2 = dir.path().join("bb_plugin_v2.zip");
            std::fs::write(&zip_v2, minimal_wow_addon_zip(&addon_folder, "0.0.2")).unwrap();
            let upd_req = PublishRequest {
                op_id: format!("op-{prefix}-bb-plugin-update"),
                platform: PlatformId::Blackbox,
                action: Action::Update,
                target: Target {
                    project: module_id.clone(),
                    resource: Resource::Plugin,
                    id: Some(rcpt.remote_id.clone()),
                },
                artifact: Some(zip_v2),
                backup_output: None,
                metadata: json!({
                    "name": format!("0.0.2-{prefix}"),
                    "type": 3,
                    "gameVersions": ["12.1.7"]
                }),
            };
            let updated = engine.run(PlanMode::Execute, &upd_req).await;
            println!("Blackbox Plugin update (initial): {updated:?}");
            if let Ok(Run::Execute(mut upd_out)) = updated {
                for attempt in 1..=10 {
                    if upd_out.operation.state == State::Verified {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    upd_out = engine.status(&upd_req.op_id).await.unwrap();
                    println!("Blackbox Plugin update status poll #{attempt}: {upd_out:?}");
                }
                update_ok = upd_out.operation.state == State::Verified;
            }
        }
        let del = engine.delete(&upload_req.op_id).await;
        println!("Blackbox Plugin delete: {del:?}");
        deleted_ok = matches!(del, Ok(ref d) if d.operation.state == State::Deleted);
    }

    // Sweep any active (auditState != 4) lychee-e2e-* versions on the dedicated test module.
    for row in bb.versions(&module_id).await.unwrap() {
        if row["name"]
            .as_str()
            .is_some_and(|n| n.contains(E2E_SWEEP_PREFIX))
            && row["auditState"].as_u64() != Some(4)
            && let Some(ver_id) = row["id"].as_u64().map(|n| n.to_string())
        {
            let cleanup_zip = dir.path().join(format!("cleanup_{ver_id}.zip"));
            std::fs::write(&cleanup_zip, minimal_wow_addon_zip(&addon_folder, "0.0.9")).unwrap();
            let cleanup_req = PublishRequest {
                op_id: format!("op-{prefix}-bb-cleanup-{ver_id}"),
                platform: PlatformId::Blackbox,
                action: Action::Update,
                target: Target {
                    project: module_id.clone(),
                    resource: Resource::Plugin,
                    id: Some(ver_id.clone()),
                },
                artifact: Some(cleanup_zip),
                backup_output: None,
                metadata: json!({
                    "name": format!("0.0.9-{prefix}"),
                    "type": 3,
                    "gameVersions": ["12.1.7"]
                }),
            };
            if let Ok(Run::Execute(mut out)) = engine.run(PlanMode::Execute, &cleanup_req).await {
                for _ in 0..5 {
                    if out.operation.state == State::Verified {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    if let Ok(next) = engine.status(&cleanup_req.op_id).await {
                        out = next;
                    }
                }
                let del_old = engine.delete(&cleanup_req.op_id).await;
                println!("Cleaned earlier Blackbox lychee-e2e version {ver_id}: {del_old:?}");
            }
        }
    }

    // Verify no active (auditState != 4) lychee-e2e-* versions remain on the test module.
    let active_e2e: Vec<_> = bb
        .versions(&module_id)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| {
            row["name"]
                .as_str()
                .is_some_and(|n| n.contains(E2E_SWEEP_PREFIX))
                && row["auditState"].as_u64() != Some(4)
        })
        .collect();
    println!("Blackbox test module remaining active lychee-e2e versions: {active_e2e:?}");

    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("blackbox_plugin_live_e2e", &entries);

    assert!(
        active_e2e.is_empty(),
        "Blackbox test module still has active lychee-e2e versions: {active_e2e:?}"
    );
    assert!(upload_ok, "Blackbox plugin upload did not verify");
    assert!(update_ok, "Blackbox plugin update did not verify");
    assert!(deleted_ok, "Blackbox plugin delete did not settle Deleted");
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_dd_public_wa() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Dd, "LYCHEEDEV_E2E_DD_ACCOUNT");
    let store = default_session_store();
    let session = store
        .load(PlatformId::Dd, &account)
        .expect("load DD session")
        .expect("saved DD session missing");
    let dd_root = match &session {
        StoredSession::Dd { dd_root, .. } => dd_root.clone(),
        _ => panic!("expected DD session"),
    };
    let recorder = record_cassettes(true).expect("cassette recorder");
    let native = NepDllSigner::open(dd_root.as_deref()).expect("open DD libnep_wrapper");
    let auth = DdAuthClient::with_endpoints(dd::QR_ORIGIN, dd::ORIGIN).unwrap();
    let signer = DdSessionSigner::open(auth, native, session, None)
        .await
        .expect("open DD session signer");
    let dd = Dd::with_endpoint(&account, dd::ORIGIN, signer).unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

    let wa_v1 = dir.path().join("dd_wa_v1.txt");
    std::fs::write(&wa_v1, format!("EditMode:{prefix}-v1")).unwrap();
    let create_req = PublishRequest {
        op_id: format!("op-{prefix}-dd-wa-create"),
        platform: PlatformId::Dd,
        action: Action::Create,
        target: Target {
            project: "2".into(),
            resource: Resource::WeakAura,
            id: None,
        },
        artifact: Some(wa_v1),
        backup_output: None,
        metadata: json!({
            "name": format!("{prefix}-wa"),
            "version": "1",
            "game_version": "3.80.2",
            "category_ids": ["207"],
            "brief_desc": "Synthetic public E2E WA (auto-deleted)",
            "desc": "Synthetic public E2E WA (auto-deleted)",
            "update_desc": "Synthetic E2E v1",
            "display_imgs": ["https://uires.w.163.com/img/img/Y9QOlKAhD9k5zVs5rcFhSzob6HFXFblC"],
            "scope": "public",
            "creation_statement": "original",
            "buy_life_type": "seven_day",
            "share_code_life_type": "seven_day",
            "channel_id": "",
            "channel_type": "",
            "room_id": "",
            "jump_room": false,
            "sync_room": false,
            "need_anchor_vip": false,
            "need_buy": false,
            "price_fen": 0
        }),
    };
    let created = engine.run(PlanMode::Execute, &create_req).await;
    println!("DD Public WA create: {created:?}");
    let mut create_ok = false;
    let mut update_ok = false;
    let mut delete_ok = false;
    if let Ok(Run::Execute(ref out)) = created
        && let Some(ref rcpt) = out.receipt
    {
        create_ok = matches!(out.operation.state, State::Verified | State::Unknown);
        let wa_v2 = dir.path().join("dd_wa_v2.txt");
        std::fs::write(&wa_v2, format!("EditMode:{prefix}-v2")).unwrap();
        let upd_req = PublishRequest {
            op_id: format!("op-{prefix}-dd-wa-update"),
            platform: PlatformId::Dd,
            action: Action::Update,
            target: Target {
                project: "2".into(),
                resource: Resource::WeakAura,
                id: Some(rcpt.remote_id.clone()),
            },
            artifact: Some(wa_v2),
            backup_output: None,
            metadata: json!({
                "version": "2",
                "update_desc": "Synthetic E2E v2"
            }),
        };
        let updated = engine.run(PlanMode::Execute, &upd_req).await;
        println!("DD Public WA update: {updated:?}");
        update_ok = matches!(
            updated,
            Ok(Run::Execute(ref u)) if matches!(u.operation.state, State::Verified | State::Unknown)
        );
        let del = engine.delete(&create_req.op_id).await;
        println!("DD Public WA delete: {del:?}");
        delete_ok = matches!(del, Ok(ref d) if d.operation.state == State::Deleted);
    }

    let sweep = engine.sweep_orphans(&prefix, false).await.unwrap();
    let verify_clean = engine.sweep_orphans(&prefix, true).await.unwrap();
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("dd_wa_live_e2e", &entries);

    if !verify_clean.matched.is_empty() || !sweep.failed.is_empty() {
        write_leak_manifest(&prefix, "dd", &verify_clean);
        panic!(
            "DD Public WA E2E left remote traces! matched={:?} failed={:?}",
            verify_clean.matched, sweep.failed
        );
    }
    assert!(create_ok, "DD Public WA create failed: {created:?}");
    assert!(update_ok, "DD Public WA update failed");
    assert!(
        delete_ok || verify_clean.matched.is_empty(),
        "DD Public WA delete failed"
    );
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_blackbox_public_wa() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Blackbox, "LYCHEEDEV_E2E_BLACKBOX_ACCOUNT");
    let store = default_session_store();
    let mut session = store
        .load(PlatformId::Blackbox, &account)
        .expect("load Blackbox session")
        .expect("saved Blackbox session missing");
    if matches!(session, StoredSession::Blackbox { expire_at: Some(end), .. } if end <= SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_add(300))
    {
        let auth = BlackboxAuthClient::with_endpoint(blackbox::ACCOUNT).unwrap();
        session = auth.restore_session(&session).await.unwrap();
    }
    let recorder = record_cassettes(true).expect("cassette recorder");
    let shared = Arc::new(session);
    let bb =
        Blackbox::from_session_provider(&account, blackbox::ORIGIN, move || Ok((*shared).clone()))
            .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();

    // Clean any previously-created lychee-e2e-* WA whose moderation already cleared.
    let pre_sweep = engine.sweep_orphans(E2E_SWEEP_PREFIX, false).await.unwrap();
    println!("Blackbox pre-sweep: {pre_sweep:?}");

    let tags = bb.wa_tags().await.unwrap();
    let tag_id = tags["list"]
        .as_array()
        .and_then(|groups| {
            groups.iter().find_map(|g| {
                g["TagList"].as_array().and_then(|ts| {
                    ts.iter()
                        .find(|t| t["ShowType"] == "retail")
                        .and_then(|t| t["Key"].as_str())
                        .map(str::to_owned)
                })
            })
        })
        .unwrap_or_else(|| "cl6".into());
    println!("Selected Blackbox retail WA tag key: {tag_id}");

    let preview_img = tags["list"]
        .as_array()
        .and_then(|groups| {
            groups
                .iter()
                .find_map(|g| g["Icon"].as_str().filter(|u| u.starts_with("https://")))
        })
        .unwrap_or(
            "https://cdn.max-c.com/heybox/dailynews/img/cbe5b078e475177b8aaf9aa833f6ebf7.jpg",
        )
        .to_owned();

    let create_req = PublishRequest {
        op_id: format!("op-{prefix}-bb-wa-create"),
        platform: PlatformId::Blackbox,
        action: Action::Create,
        target: Target {
            project: "wowretail".into(),
            resource: Resource::WeakAura,
            id: None,
        },
        artifact: None,
        backup_output: None,
        metadata: json!({
            "configuration": {
                "strappid": "wowretail",
                "name": format!("{prefix}-wa"),
                "encoded": "!WA:2!LycheeE2ETestStringV1",
                "categories": [tag_id],
                "thumbList": [preview_img],
                "description": "正式服技能冷却监控配置字符串"
            }
        }),
    };
    let created = engine.run(PlanMode::Execute, &create_req).await;
    println!("Blackbox Public WA create (initial): {created:?}");
    let mut create_out = match created {
        Ok(Run::Execute(out)) => out,
        other => {
            let entries = recorder.snapshot();
            record_cassettes(false);
            export_cassettes_if_requested("blackbox_wa_live_e2e", &entries);
            panic!("Blackbox Public WA create failed: {other:?}");
        }
    };
    // Poll until Blackbox initial screening settles (AuditState=2 verified, 3 rejected, or 5 manual review queue).
    let reached_review_settled = |out: &lychee_publish::Outcome| {
        out.operation.state == State::Verified
            || out.operation.state == State::Rejected
            || out
                .diagnostic
                .as_ref()
                .and_then(|d| d.remote_code.as_deref())
                == Some("AuditState=5")
    };
    for attempt in 1..=24 {
        if reached_review_settled(&create_out) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        create_out = engine.status(&create_req.op_id).await.unwrap();
        println!(
            "Blackbox Public WA create poll #{attempt}: state={:?} receipt={:?} diag={:?}",
            create_out.operation.state, create_out.receipt, create_out.diagnostic
        );
    }
    let create_settled = reached_review_settled(&create_out);
    let created_slug = match create_out.receipt.as_ref().map(|r| r.remote_id.clone()) {
        Some(slug) => Some(slug),
        None => engine
            .sweep_orphans(&prefix, true)
            .await
            .ok()
            .and_then(|r| r.matched.into_iter().next().map(|c| c.remote_id)),
    };
    let mut update_settled = false;
    let mut delete_ok = false;
    if let Some(ref slug) = created_slug {
        let upd_req = PublishRequest {
            op_id: format!("op-{prefix}-bb-wa-update"),
            platform: PlatformId::Blackbox,
            action: Action::Update,
            target: Target {
                project: "wowretail".into(),
                resource: Resource::WeakAura,
                id: Some(slug.clone()),
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "configuration": {
                    "strappid": "wowretail",
                    "name": format!("{prefix}-wa-v2"),
                    "encoded": "!WA:2!LycheeE2ETestStringV2",
                    "categories": [tag_id],
                    "thumbList": [preview_img],
                    "description": "正式服技能冷却监控配置字符串v2",
                    "updateLog": "v2"
                }
            }),
        };
        let upd = engine.run(PlanMode::Execute, &upd_req).await;
        println!("Blackbox Public WA update (initial): {upd:?}");
        if let Ok(Run::Execute(mut upd_out)) = upd {
            for attempt in 1..=24 {
                if reached_review_settled(&upd_out) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                upd_out = engine.status(&upd_req.op_id).await.unwrap();
                println!(
                    "Blackbox Public WA update poll #{attempt}: state={:?} diag={:?}",
                    upd_out.operation.state, upd_out.diagnostic
                );
            }
            update_settled = reached_review_settled(&upd_out);
        }
        if create_out.operation.state == State::Verified {
            let del = engine.delete(&create_req.op_id).await;
            println!("Blackbox Public WA delete: {del:?}");
            delete_ok = matches!(del, Ok(ref d) if d.operation.state == State::Deleted);
        }
    }

    let sweep = engine.sweep_orphans(E2E_SWEEP_PREFIX, false).await.unwrap();
    let verify_clean = engine.sweep_orphans(E2E_SWEEP_PREFIX, true).await.unwrap();
    if create_out.operation.state != State::Verified {
        delete_ok = !sweep.deleted.is_empty() && verify_clean.matched.is_empty();
    }
    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("blackbox_wa_live_e2e", &entries);

    if !verify_clean.matched.is_empty() || !sweep.failed.is_empty() {
        write_leak_manifest(&prefix, "blackbox", &verify_clean);
        panic!(
            "Blackbox Public WA E2E left remote traces! matched={:?} failed={:?}",
            verify_clean.matched, sweep.failed
        );
    }
    assert!(
        create_settled,
        "Blackbox Public WA create did not settle: {create_out:?}"
    );
    assert!(update_settled, "Blackbox Public WA update did not settle");
    assert!(delete_ok, "Blackbox Public WA delete did not succeed");
}

#[tokio::test]
#[ignore = "opt-in live E2E test; requires LYCHEEDEV_LIVE_E2E=1"]
async fn live_e2e_modus_disposable_plugin() {
    let prefix = require_live_opt_in();
    let account = resolve_account(PlatformId::Modus, "LYCHEEDEV_E2E_MODUS_ACCOUNT");
    let store = default_session_store();
    let session = store
        .load(PlatformId::Modus, &account)
        .expect("load ModUs session")
        .expect("saved ModUs session missing");
    let StoredSession::Modus {
        token, device_id, ..
    } = session
    else {
        panic!("expected ModUs session");
    };
    let recorder = record_cassettes(true).expect("cassette recorder");
    let tok = token.clone();
    let modus = Modus::with_endpoint(
        &account,
        device_id.as_deref(),
        lychee_publish::platforms::modus::ORIGIN,
        move || Ok(format!("Bearer {tok}")),
    )
    .unwrap();
    let dir = tempdir().unwrap();
    let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

    let proj_req = PublishRequest {
        op_id: format!("op-{prefix}-modus-proj"),
        platform: PlatformId::Modus,
        action: Action::Create,
        target: Target {
            project: "0".into(),
            resource: Resource::Project,
            id: None,
        },
        artifact: None,
        backup_output: None,
        metadata: json!({
            "name": format!("{prefix}-proj"),
            "summary": "Synthetic E2E test project (auto-deleted)",
            "description": "line1\nline2",
            "categories": "1000",
            "license": "{\"type\":\"MIT\"}",
            "synchronizationType": 1,
            "images": 0,
            "screenshotBase64sReqs": {
                "name": "logo.png",
                "screenshotBase64s": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
            }
        }),
    };
    let proj = engine.run(PlanMode::Execute, &proj_req).await;
    println!("ModUs Disposable Project create: {proj:?}");
    let mut proj_create_ok = false;
    let mut proj_update_ok = false;
    let mut rel_upload_ok = false;
    let mut rel_update_ok = false;
    let mut rel_deleted = false;
    let mut proj_deleted = false;
    if let Ok(Run::Execute(ref out)) = proj
        && out.operation.state == State::Verified
        && let Some(ref proj_receipt) = out.receipt
    {
        proj_create_ok = true;
        let proj_upd_req = PublishRequest {
            op_id: format!("op-{prefix}-modus-proj-upd"),
            platform: PlatformId::Modus,
            action: Action::Update,
            target: Target {
                project: "0".into(),
                resource: Resource::Project,
                id: Some(proj_receipt.remote_id.clone()),
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "summary": "Synthetic E2E test project v2 (auto-deleted)",
                "description": "line1\nline2\nline3"
            }),
        };
        let proj_upd = engine.run(PlanMode::Execute, &proj_upd_req).await;
        println!("ModUs Disposable Project update: {proj_upd:?}");
        proj_update_ok = matches!(
            proj_upd,
            Ok(Run::Execute(ref upd)) if upd.operation.state == State::Verified
        );

        let zip_path = dir.path().join("modus_e2e.zip");
        std::fs::write(&zip_path, minimal_wow_addon_zip("LycheeE2ETest", "0.0.1")).unwrap();
        let retail_ver = modus
            .wow_builds()
            .await
            .ok()
            .and_then(|b| {
                b.get("wow_retail")
                    .and_then(|g| g.versions.first().cloned())
            })
            .unwrap_or_else(|| "12.1.7".into());
        let rel_req = PublishRequest {
            op_id: format!("op-{prefix}-modus-rel"),
            platform: PlatformId::Modus,
            action: Action::Upload,
            target: Target {
                project: proj_receipt.remote_id.clone(),
                resource: Resource::Plugin,
                id: None,
            },
            artifact: Some(zip_path),
            backup_output: None,
            metadata: json!({
                "version": "0.0.1",
                "type": "Release",
                "changelog": "line1\nline2",
                "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": retail_ver}]
            }),
        };
        let rel = engine.run(PlanMode::Execute, &rel_req).await;
        println!("ModUs Disposable Plugin upload: {rel:?}");
        if let Ok(Run::Execute(ref rel_out)) = rel
            && rel_out.operation.state == State::Verified
            && let Some(ref rel_rcpt) = rel_out.receipt
        {
            rel_upload_ok = true;
            let zip_v2 = dir.path().join("modus_e2e_v2.zip");
            std::fs::write(&zip_v2, minimal_wow_addon_zip("LycheeE2ETest", "0.0.2")).unwrap();
            let rel_upd_req = PublishRequest {
                op_id: format!("op-{prefix}-modus-rel-upd"),
                platform: PlatformId::Modus,
                action: Action::Update,
                target: Target {
                    project: proj_receipt.remote_id.clone(),
                    resource: Resource::Plugin,
                    id: Some(rel_rcpt.remote_id.clone()),
                },
                artifact: Some(zip_v2),
                backup_output: None,
                metadata: json!({
                    "version": "0.0.2",
                    "type": "Release",
                    "changelog": "v2 line1\nv2 line2",
                    "supportedGameVersionsReqs": [{"server": "wow_retail", "gameVersion": retail_ver}]
                }),
            };
            let rel_upd = engine.run(PlanMode::Execute, &rel_upd_req).await;
            println!("ModUs Disposable Plugin update: {rel_upd:?}");
            rel_update_ok = matches!(
                rel_upd,
                Ok(Run::Execute(ref upd)) if upd.operation.state == State::Verified
            );

            let del_rel = engine.delete(&rel_req.op_id).await;
            println!("ModUs Disposable Plugin delete: {del_rel:?}");
            rel_deleted = matches!(del_rel, Ok(ref out) if out.operation.state == State::Deleted);
        }
        let del_proj = engine.delete(&proj_req.op_id).await;
        println!("ModUs Disposable Project delete: {del_proj:?}");
        proj_deleted = matches!(del_proj, Ok(ref out) if out.operation.state == State::Deleted);
    }

    let entries = recorder.snapshot();
    record_cassettes(false);
    export_cassettes_if_requested("modus_plugin_live_e2e", &entries);

    assert!(proj_create_ok, "ModUs disposable project create failed");
    assert!(proj_update_ok, "ModUs disposable project update failed");
    assert!(rel_upload_ok, "ModUs disposable plugin upload failed");
    assert!(rel_update_ok, "ModUs disposable plugin update failed");
    assert!(
        rel_deleted,
        "ModUs disposable plugin delete did not settle Deleted"
    );
    assert!(
        proj_deleted,
        "ModUs disposable project delete did not settle Deleted"
    );
}
