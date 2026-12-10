use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use lychee_publish::platforms::blackbox::Blackbox;
use lychee_publish::platforms::curseforge::CurseForge;
use lychee_publish::platforms::dd::{Dd, DdSigner, SignedRequest};
use lychee_publish::platforms::modus::Modus;
use lychee_publish::platforms::newbee::{NewBee, Options};
use lychee_publish::{
    Action, PlanMode, PlatformId, PublishEngine, PublishError, PublishPlatform, PublishRequest,
    Resource, Run, Target,
};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use url::Url;
use zip::write::SimpleFileOptions;

const LOOPBACK: &str = "http://127.0.0.1:9";

fn archive_entry(name: &str, content: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(name, SimpleFileOptions::default())
        .unwrap();
    writer.write_all(content).unwrap();
    writer.finish().unwrap().into_inner()
}

fn never() -> Result<String, PublishError> {
    panic!("plan must not read credentials")
}

struct Signer;

impl DdSigner for Signer {
    fn sign(&self, _: &Url, _: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
        panic!("plan must not sign requests")
    }
}

/// Owns one plan-only adapter per platform plus local artifacts.
struct Planner {
    dir: TempDir,
    curseforge: CurseForge,
    blackbox: Blackbox,
    modus: Modus,
    newbee: NewBee,
    dd: Dd<Signer>,
}

impl Planner {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("Fixture.zip"),
            archive_entry("Fixture/Fixture.toc", b"## Interface: 120105\n"),
        )
        .unwrap();
        fs::write(dir.path().join("wa.txt"), "!WA:2!fixture").unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("ncc.json"), r#"{"id":23}"#).unwrap();
        Self {
            curseforge: CurseForge::with_endpoints("fixture", LOOPBACK, LOOPBACK, never, never)
                .unwrap(),
            blackbox: Blackbox::from_session_provider("fixture", LOOPBACK, || {
                panic!("plan must not authorize")
            })
            .unwrap(),
            modus: Modus::with_endpoint("fixture", None, LOOPBACK, never).unwrap(),
            newbee: NewBee::new(
                "15",
                Options {
                    cli_path: None,
                    profile: None,
                },
            )
            .unwrap(),
            dd: Dd::with_endpoint("fixture", LOOPBACK, Signer).unwrap(),
            dir,
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// A request shaped like a real one for the platform/resource/action variant.
    fn request(
        &self,
        platform: PlatformId,
        resource: Resource,
        action: Action,
        metadata: Value,
    ) -> PublishRequest {
        let (project, id) = match (platform, resource) {
            (PlatformId::Modus, Resource::Backup | Resource::WeakAura | Resource::Share) => {
                ("1", "5")
            }
            (PlatformId::Modus, _) => ("200000023", "200000081"),
            (PlatformId::Blackbox, Resource::Backup | Resource::WeakAura | Resource::Share) => {
                ("wowretail", "backup")
            }
            (PlatformId::Blackbox, Resource::Project) => ("23", "23"),
            (PlatformId::Dd, _) => ("1", "81"),
            _ => ("23", "81"),
        };
        let artifact = match (platform, resource) {
            (PlatformId::Newbee, Resource::Plugin) => Some(self.root().join("project")),
            (PlatformId::Newbee | PlatformId::Dd, Resource::WeakAura) => {
                Some(self.root().join("wa.txt"))
            }
            (_, Resource::Plugin) => Some(self.root().join("Fixture.zip")),
            _ => None,
        };
        PublishRequest {
            op_id: "metadata-plan".into(),
            platform,
            action,
            target: Target {
                project: project.into(),
                resource,
                id: (action == Action::Update).then(|| id.into()),
            },
            artifact,
            backup_output: None,
            metadata,
        }
    }

    async fn plan(&self, request: &PublishRequest) -> Result<Run, PublishError> {
        async fn run(
            platform: &impl PublishPlatform,
            root: &Path,
            request: &PublishRequest,
        ) -> Result<Run, PublishError> {
            let journal = root.join("journal");
            let result = PublishEngine::new(platform, &journal, &[])?
                .run(PlanMode::Plan, request)
                .await;
            assert!(!journal.exists(), "plan wrote a journal");
            result
        }
        match request.platform {
            PlatformId::Curseforge => run(&self.curseforge, self.root(), request).await,
            PlatformId::Blackbox => run(&self.blackbox, self.root(), request).await,
            PlatformId::Modus => run(&self.modus, self.root(), request).await,
            PlatformId::Newbee => run(&self.newbee, self.root(), request).await,
            PlatformId::Dd => run(&self.dd, self.root(), request).await,
        }
    }

    async fn error(&self, request: &PublishRequest) -> String {
        match self.plan(request).await {
            Ok(_) => panic!("plan accepted {:?}", request.metadata),
            Err(error) => {
                assert_eq!(error.exit_code(), 4, "{error}");
                eprintln!(
                    "{:?} {:?}: {error}",
                    request.platform, request.target.resource
                );
                error.to_string()
            }
        }
    }
}

fn contains_all(message: &str, parts: &[&str]) {
    for part in parts {
        assert!(message.contains(part), "{message:?} lacks {part:?}");
    }
}

#[tokio::test]
async fn curseforge_metadata_errors_name_fields_and_formats() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Curseforge,
        Resource::Plugin,
        Action::Upload,
        json!({"releaseType": "nightly", "gameVersion": [1]}),
    );
    contains_all(
        &planner.error(&request).await,
        &[
            "CurseForge upload metadata requires changelog (string",
            "releaseType (alpha|beta|release)",
            "missing: changelog",
            "invalid: releaseType (expected alpha|beta|release)",
            "unknown fields: gameVersion",
            "gameVersions",
        ],
    );
}

#[tokio::test]
async fn blackbox_metadata_errors_name_fields_and_formats() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Blackbox,
        Resource::Plugin,
        Action::Upload,
        json!({"name": "1.0", "gameVersions": []}),
    );
    contains_all(
        &planner.error(&request).await,
        &[
            "Blackbox module version metadata requires name",
            "missing: type",
            "invalid: gameVersions (expected non-empty array",
        ],
    );
}

#[tokio::test]
async fn blackbox_icon_and_proof_fields_accept_only_supported_sources() {
    let planner = Planner::new();
    let hosted = "https://wow.max-c.com/wow/img/icon.png";
    let icon = planner.root().join("icon.png");
    fs::write(&icon, b"image").unwrap();
    let mut plugin = planner.request(
        PlatformId::Blackbox,
        Resource::Plugin,
        Action::Create,
        json!({"mode":"ORIGINAL","pluginName":"Addon","pluginSummary":"Summary","type":1,
            "versionName":"1","categoryIds":[1],"gameVersionIds":[23]}),
    );
    let mut project = planner.request(
        PlatformId::Blackbox,
        Resource::Project,
        Action::Update,
        json!({"name":"Addon"}),
    );
    contains_all(&planner.error(&plugin).await, &["iconFile", "iconUrl"]);
    for (req, file, url, aliases) in [
        (
            &mut plugin,
            "iconFile",
            "iconUrl",
            ["icon_file", "logo_file", "logoFile"],
        ),
        (
            &mut project,
            "logoFile",
            "logoUrl",
            ["logo_file", "icon_file", "iconFile"],
        ),
    ] {
        for bad in [
            "",
            "http://wow.max-c.com/wow/img/a",
            "https://external.example/icon.png",
            "https://wow.max-c.com:8443/wow/img/a",
            "https://wow.max-c.com/wow/img/",
            "https://wow.max-c.com/wow/img/a//b",
            "https://wow.max-c.com/wow/img/a/../b",
            "https://wow.max-c.com/wow/img/%2e/a",
            "https://wow.max-c.com/wow/img/%5C",
            "https://wow.max-c.com/wow/img/%0A",
            "https://wow.max-c.com/wow/img/a?key=1",
            "https://wow.max-c.com/wow/img/a#b",
            r"https://wow.max-c.com/wow/img/a\b",
        ] {
            req.metadata[url] = json!(bad);
            contains_all(
                &planner.error(req).await,
                &[file, "https://wow.max-c.com/wow/img/"],
            );
        }
        req.metadata[url] = json!(hosted);
        req.metadata[file] = json!(icon);
        contains_all(&planner.error(req).await, &[file, url]);
        req.metadata[url] = Value::Null;
        for alias in aliases {
            req.metadata[alias] = json!(icon);
            contains_all(&planner.error(req).await, &[alias, file, url]);
            req.metadata.as_object_mut().unwrap().remove(alias);
        }
        planner.plan(req).await.unwrap();
        req.metadata[file] = json!(planner.root().join("missing.png"));
        contains_all(&planner.error(req).await, &["cannot open local image"]);
        req.metadata[file] = json!(42);
        contains_all(&planner.error(req).await, &[file]);
        req.metadata[file] = Value::Null;
        req.metadata[url] = json!(hosted);
        planner.plan(req).await.unwrap();
    }
    plugin.metadata["proof_files"] = json!([icon]);
    contains_all(&planner.error(&plugin).await, &["proofFiles", "proofUrls"]);
    plugin.metadata["proof_files"] = Value::Null;
    plugin.metadata["proofUrls"] = json!([hosted]);
    contains_all(&planner.error(&plugin).await, &["ORIGINAL"]);
    plugin.metadata["mode"] = json!("MODIFIED");
    plugin.metadata["proofUrls"] = json!([]);
    contains_all(&planner.error(&plugin).await, &["MODIFIED"]);
    for (field, value) in [
        ("proofUrls", json!("url")),
        ("proofUrls", json!(["https://external.example/p"])),
        ("proofFiles", json!("path")),
        ("proofFiles", json!([false])),
    ] {
        plugin.metadata[field] = value;
        contains_all(&planner.error(&plugin).await, &[field]);
        plugin.metadata[field] = Value::Null;
    }
    plugin.metadata["proofFiles"] = json!([icon]);
    plugin.metadata["proofUrls"] = json!(vec![hosted; 9]);
    planner.plan(&plugin).await.unwrap();
    plugin.metadata["proofUrls"] = json!(vec![hosted; 10]);
    contains_all(
        &planner.error(&plugin).await,
        &["10", "proofFiles", "proofUrls"],
    );
}

#[tokio::test]
async fn modus_metadata_and_target_errors_name_fields_and_formats() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Modus,
        Resource::Plugin,
        Action::Upload,
        json!({"version": "1.0", "extra": true}),
    );
    contains_all(
        &planner.error(&request).await,
        &[
            "ModUs release metadata requires version",
            "missing: type, supportedGameVersionsReqs",
            "unknown fields: extra",
        ],
    );
    let mut request = request;
    request.target.project = "23".into();
    contains_all(
        &planner.error(&request).await,
        &["target.project", "200000000"],
    );
}

#[tokio::test]
async fn newbee_metadata_errors_name_fields_and_formats() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Newbee,
        Resource::Plugin,
        Action::Upload,
        json!({"changelog": "notes", "gameVersions": "12.0"}),
    );
    contains_all(
        &planner.error(&request).await,
        &[
            "NewBee release metadata requires version",
            "missing: version",
            "unknown fields: gameVersions",
        ],
    );
    let request = planner.request(
        PlatformId::Newbee,
        Resource::WeakAura,
        Action::Upload,
        json!({"version": "1.0"}),
    );
    contains_all(&planner.error(&request).await, &["changelog"]);
}

#[tokio::test]
async fn dd_metadata_errors_name_fields_and_formats() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Dd,
        Resource::Plugin,
        Action::Upload,
        json!({"version": "1.0", "sn": "x"}),
    );
    contains_all(
        &planner.error(&request).await,
        &["DD add-on metadata requires name", "missing: name", "sn"],
    );
    let mut request = request;
    request.metadata = json!({"name": "Fixture", "version": "1.0"});
    request.target.id = Some("81".into());
    contains_all(&planner.error(&request).await, &["target.id", "update"]);
}

#[tokio::test]
async fn plan_reports_planned_not_persisted() {
    let planner = Planner::new();
    let request = planner.request(
        PlatformId::Curseforge,
        Resource::Plugin,
        Action::Upload,
        json!({"changelog": "notes", "releaseType": "release", "gameVersions": [1]}),
    );
    let Run::Plan(plan) = planner.plan(&request).await.unwrap() else {
        panic!("plan executed");
    };
    assert_eq!(
        serde_json::to_value(plan.operation.state).unwrap(),
        "planned"
    );
}

/// `(platform, resource, actions, metadata schema)` for every conditional
/// metadata schema the request schema publishes.
fn published_variants() -> Vec<(PlatformId, Resource, Vec<Action>, Value)> {
    let schema = schemars::schema_for!(PublishRequest).to_value();
    let all = schema["allOf"]
        .as_array()
        .unwrap_or_else(|| panic!("request schema has no per-platform metadata: {schema}"));
    all.iter()
        .map(|rule| {
            let when = &rule["if"]["properties"];
            let platform = serde_json::from_value(when["platform"]["const"].clone()).unwrap();
            let resource =
                serde_json::from_value(when["target"]["properties"]["resource"]["const"].clone())
                    .unwrap();
            let actions = serde_json::from_value(when["action"]["enum"].clone()).unwrap();
            (
                platform,
                resource,
                actions,
                rule["then"]["properties"]["metadata"].clone(),
            )
        })
        .collect()
}

#[test]
fn request_schema_publishes_metadata_for_every_platform() {
    let variants = published_variants();
    let listed = lychee_publish::metadata::platform_metadata_schemas();
    assert_eq!(listed.len(), variants.len());
    for (entry, (platform, resource, actions, schema)) in listed.iter().zip(&variants) {
        assert_eq!(
            (
                &entry.platform,
                &entry.resource,
                &entry.actions,
                &entry.schema
            ),
            (platform, resource, actions, schema)
        );
    }
    for platform in [
        PlatformId::Curseforge,
        PlatformId::Blackbox,
        PlatformId::Modus,
        PlatformId::Newbee,
        PlatformId::Dd,
    ] {
        assert!(
            variants.iter().any(|(id, ..)| *id == platform),
            "{platform:?} metadata is undocumented"
        );
    }
    for (platform, resource, _, schema) in &variants {
        assert!(
            schema["examples"].as_array().is_some_and(|e| !e.is_empty()),
            "{platform:?} {resource:?} lacks an example"
        );
        assert!(
            schema["description"].is_string(),
            "{platform:?} {resource:?}"
        );
    }
}

#[tokio::test]
async fn published_examples_plan_and_each_required_field_is_diagnosed() {
    let planner = Planner::new();
    for (platform, resource, actions, schema) in published_variants() {
        if platform == PlatformId::Dd && resource == Resource::Backup {
            continue; // Metadata is ignored; the manifest inside the ZIP is authoritative.
        }
        let action = actions[0];
        let example = schema["examples"][0].clone();
        let request = planner.request(platform, resource, action, example.clone());
        planner
            .plan(&request)
            .await
            .unwrap_or_else(|error| panic!("{platform:?} {resource:?} example rejected: {error}"));
        for field in schema["required"].as_array().into_iter().flatten() {
            let field = field.as_str().unwrap();
            let mut metadata = example.clone();
            metadata.as_object_mut().unwrap().remove(field);
            let request = planner.request(platform, resource, action, metadata);
            let message = planner.error(&request).await;
            assert!(
                message.contains(field),
                "{platform:?} {resource:?} missing {field}: {message}"
            );
        }
    }
}

#[tokio::test]
async fn unsupported_combination_errors_use_wire_snake_case_enum_names() {
    let planner = Planner::new();

    let mut modus_missing_artifact = planner.request(
        PlatformId::Modus,
        Resource::Plugin,
        Action::Upload,
        json!({"version": "1.0", "type": 1, "supportedGameVersionsReqs": [{"gameVersion": "12.0.5", "server": "wow_retail"}]}),
    );
    modus_missing_artifact.artifact = None;
    let modus_msg = planner.error(&modus_missing_artifact).await;
    contains_all(&modus_msg, &["resource plugin, action upload, no artifact"]);
    for leaked in ["Plugin", "Upload", "WeakAura", "Backup"] {
        assert!(
            !modus_msg.contains(leaked),
            "leaked Rust Debug name {leaked} in {modus_msg:?}"
        );
    }

    let mut blackbox_missing_artifact = planner.request(
        PlatformId::Blackbox,
        Resource::Plugin,
        Action::Upload,
        json!({"name": "1.0", "type": 1, "gameVersions": [23]}),
    );
    blackbox_missing_artifact.artifact = None;
    let blackbox_msg = planner.error(&blackbox_missing_artifact).await;
    contains_all(
        &blackbox_msg,
        &["resource plugin, action upload, no artifact"],
    );
    for leaked in ["Plugin", "Upload", "WeakAura", "Backup"] {
        assert!(
            !blackbox_msg.contains(leaked),
            "leaked Rust Debug name {leaked} in {blackbox_msg:?}"
        );
    }

    let mut blackbox_wa = planner.request(
        PlatformId::Blackbox,
        Resource::WeakAura,
        Action::Create,
        json!({}),
    );
    blackbox_wa.artifact = Some(planner.root().join("wa.txt"));
    let wa_msg = planner.error(&blackbox_wa).await;
    contains_all(
        &wa_msg,
        &["got resource weak_aura, action create, with artifact"],
    );
    assert!(
        !wa_msg.contains("WeakAura"),
        "leaked WeakAura in {wa_msg:?}"
    );
    assert!(!wa_msg.contains("Create"), "leaked Create in {wa_msg:?}");
}

#[test]
fn metadata_schemas_document_enum_codes_and_curseforge_any_of() {
    let schemas = lychee_publish::metadata::platform_metadata_schemas();
    let find = |platform: PlatformId, resource: Resource| {
        &schemas
            .iter()
            .find(|entry| entry.platform == platform && entry.resource == resource)
            .unwrap()
            .schema
    };

    let cf = find(PlatformId::Curseforge, Resource::Plugin);
    let any_of = cf["anyOf"].as_array().expect(
        "CurseForge schema must declare anyOf for gameVersions/gameVersionNames/parentFileID",
    );
    assert_eq!(any_of.len(), 3, "expected 3 anyOf branches: {any_of:?}");
    let any_of_text = serde_json::to_string(any_of).unwrap();
    contains_all(
        &any_of_text,
        &["gameVersions", "gameVersionNames", "parentFileID"],
    );

    let bb = find(PlatformId::Blackbox, Resource::Plugin);
    let bb_type_desc = bb["properties"]["type"]["description"]
        .as_str()
        .expect("Blackbox type must have description");
    contains_all(bb_type_desc, &["1", "release", "2", "beta", "3", "alpha"]);
    let bb_gv_desc = bb["properties"]["gameVersions"]["description"]
        .as_str()
        .expect("Blackbox gameVersions must have description");
    contains_all(bb_gv_desc, &["integer", "ID"]);
    let bb_gv_items = bb["properties"]["gameVersions"]["items"]["anyOf"]
        .as_array()
        .expect("Blackbox gameVersions items must have anyOf");
    assert_eq!(
        bb_gv_items.len(),
        2,
        "expected integer/string anyOf: {bb_gv_items:?}"
    );

    let modus = find(PlatformId::Modus, Resource::Plugin);
    let modus_type_desc = modus["properties"]["type"]["description"]
        .as_str()
        .expect("ModUs type must have description");
    contains_all(modus_type_desc, &["Release", "Beta", "Alpha"]);
    let modus_gv_desc = modus["properties"]["supportedGameVersionsReqs"]["description"]
        .as_str()
        .expect("ModUs supportedGameVersionsReqs must have description");
    contains_all(modus_gv_desc, &["wow_retail"]);
}

#[tokio::test]
async fn published_dd_and_blackbox_field_limits_match_plan() {
    let planner = Planner::new();
    let schemas = lychee_publish::metadata::platform_metadata_schemas();
    let schema = |platform, resource, action| {
        &schemas
            .iter()
            .find(|s| {
                s.platform == platform && s.resource == resource && s.actions.contains(&action)
            })
            .unwrap()
            .schema
    };
    let dd = schema(PlatformId::Dd, Resource::Plugin, Action::Upload);
    let top = &dd["properties"];
    let nested = &top["latest_version"]["properties"];
    assert_eq!(top["version"]["type"], "string");
    assert_eq!(top["version"], nested["version"]);
    assert_eq!(top["release_type"], nested["release_type"]);
    for channel in top["release_type"]["enum"].as_array().unwrap() {
        let req = planner.request(
            PlatformId::Dd,
            Resource::Plugin,
            Action::Upload,
            json!({"name":"Test","latest_version":{"version":"1","release_type":channel}}),
        );
        assert!(planner.plan(&req).await.is_ok(), "{channel}");
    }
    for patch in [
        json!({"version":null}),
        json!({"version":"1","release_type":1,"latest_version":{"release_type":9}}),
        json!({"latest_version":{"version":null}}),
        json!({"latest_version":null}),
    ] {
        let mut req = planner.request(PlatformId::Dd, Resource::Plugin, Action::Upload, patch);
        req.metadata["name"] = json!("Test");
        assert!(planner.plan(&req).await.is_err());
    }
    let share = schema(PlatformId::Dd, Resource::Share, Action::Update);
    assert_eq!(share["properties"]["display_imgs"]["minItems"], 1);
    let req = planner.request(
        PlatformId::Dd,
        Resource::Share,
        Action::Update,
        json!({"display_imgs":[]}),
    );
    assert!(planner.plan(&req).await.is_err());
    let bb = schema(PlatformId::Blackbox, Resource::Plugin, Action::Upload);
    let tokens = &bb["properties"]["gameVersions"]["items"]["anyOf"];
    assert_eq!(tokens[0]["maximum"], u64::MAX);
    assert_eq!(tokens[1]["not"]["pattern"], r"\.\.");
    for (token, valid) in [
        (json!("1.2.3"), true),
        (json!("1..2"), false),
        (json!("v".repeat(129)), false),
    ] {
        let req = planner.request(
            PlatformId::Blackbox,
            Resource::Plugin,
            Action::Upload,
            json!({"name":"Test","type":1,"gameVersions":[token]}),
        );
        assert_eq!(planner.plan(&req).await.is_ok(), valid);
    }
}

#[tokio::test]
async fn modus_upload_reports_bad_zip_and_missing_metadata_together_in_one_hop() {
    let planner = Planner::new();
    let bad_zip = planner.dir.path().join("no_toc.zip");
    fs::write(&bad_zip, archive_entry("Addon/Main.lua", b"print('hi')")).unwrap();
    let mut request = planner.request(
        PlatformId::Modus,
        Resource::Plugin,
        Action::Upload,
        json!({}),
    );
    request.artifact = Some(bad_zip);
    let message = planner.error(&request).await;
    contains_all(
        &message,
        &[
            "ModUs ZIP is missing a .toc file; include <Addon>/<Addon>.toc with a numeric '## Interface:' line",
            "version",
            "type",
            "supportedGameVersionsReqs",
        ],
    );
}

#[tokio::test]
async fn modus_upload_identifies_corrupt_archive_and_invalid_toc_entries() {
    let planner = Planner::new();
    let request = planner.request(PlatformId::Modus, Resource::Plugin, Action::Upload,
        json!({"version": "1.0", "type": 1, "supportedGameVersionsReqs": [{"gameVersion": "12.0.5", "server": "wow_retail"}]}));
    let path = request.artifact.as_ref().unwrap();
    for megabytes in [200, 301] {
        fs::File::create(path)
            .unwrap()
            .set_len(megabytes * 1024 * 1024 + 1)
            .unwrap();
        contains_all(
            &planner.error(&request).await,
            &["ModUs ZIP exceeds 200 MiB"],
        );
    }
    let invalid_line =
        "ModUs ZIP .toc 'Fixture/Fixture.TOC' is missing a valid numeric '## Interface:' line";
    for (bytes, reason) in [
        (b"broken".to_vec(), "invalid ModUs ZIP archive: "),
        (
            archive_entry("Fixture/../escape", b"x"),
            "unsafe ZIP member path",
        ),
        (
            archive_entry("Fixture/sub/Fixture.toc", b"## Interface: 120105"),
            "missing a .toc file",
        ),
        (
            archive_entry("Fixture/Other.toc", b"## Interface: 120105"),
            "missing a .toc file",
        ),
        (
            archive_entry("Fixture/Fixture_Mainline.toc", b"## Interface: 120105"),
            "missing a .toc file",
        ),
        (
            archive_entry("Fixture/Fixture.TOC", b"## Title: Fixture"),
            invalid_line,
        ),
        (
            archive_entry("Fixture/Fixture.TOC", b"## Interface: x"),
            invalid_line,
        ),
    ] {
        fs::write(path, bytes).unwrap();
        contains_all(&planner.error(&request).await, &[reason]);
    }
    fs::write(
        path,
        archive_entry("Fixture/Fixture.TOC", b"## Interface: 120105"),
    )
    .unwrap();
    assert!(matches!(
        planner.plan(&request).await.unwrap(),
        Run::Plan(_)
    ));
}
#[test]
fn dd_manifest_and_share_selectors_are_published_with_request_examples() {
    use lychee_publish::platforms::dd::backup::DdBackupManifest;
    let variants = published_variants();
    let schema = |resource, action| {
        &variants
            .iter()
            .find(|(p, r, a, _)| *p == PlatformId::Dd && *r == resource && a.contains(&action))
            .unwrap()
            .3
    };
    let upload = schema(Resource::Backup, Action::Upload);
    assert_eq!(upload["examples"], json!([{}]));
    let manifest = &upload["x-artifact-files"]["manifest.json"];
    let example: DdBackupManifest =
        serde_json::from_value(manifest["examples"][0].clone()).unwrap();
    assert_eq!(example.material.items[0].name, "Icons");
    assert_eq!(example.game_type, 7);
    assert!(
        manifest["required"]
            .as_array()
            .unwrap()
            .contains(&json!("wtf"))
    );
    for action in [Action::Create, Action::Update] {
        let schema = schema(Resource::Share, action);
        for key in [
            "backup_sn",
            "known_addon_ids",
            "unknown_addon_ids",
            "wtf_role_ids",
            "material_names",
            "font_names",
            "known_wa_ids",
            "unknown_wa_ids",
            "known_addon_update_ids",
            "unknown_addon_update_ids",
            "material_update_names",
            "font_update_names",
            "known_wa_update_ids",
            "unknown_wa_update_ids",
            "known_addon",
            "unknown_addon",
            "known_wa",
            "unknown_wa",
            "material",
            "font",
            "wtf",
            "retail_ui_config",
            "associated_acts",
            "with_associate",
        ] {
            assert!(schema["properties"][key].is_object(), "{key}");
        }
        assert_eq!(
            schema["properties"]["retail_ui_config"]["properties"]["edit_mode_selectors"]["maxItems"],
            5
        );
    }
    let update = schema(Resource::Share, Action::Update);
    assert!(update["examples"][0]["backup_sn"].is_string());
    assert!(update["examples"][0]["material_names"].is_array());
}
