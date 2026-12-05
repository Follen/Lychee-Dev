use std::path::PathBuf;

use lychee_publish::platforms::cos::{CosObject, CosSigningInput, sign_v5};
use lychee_publish::{Action, PlatformId, PublishRequest, Resource, Target};

#[test]
fn cos_refuses_origin_normalization_and_dot_segments() {
    let origin = "https://test-1250000000.cos.ap-shanghai.myqcloud.com";
    assert!(CosObject::new(origin, "wow/module/file.zip").is_ok());
    assert!(CosObject::new(&format!("{origin}/x/.."), "wow/module/file.zip").is_err());
    assert!(CosObject::new(origin, "wow/../file.zip").is_err());
    assert!(CosObject::new(origin, "wow/%2e%2e/file.zip").is_err());
}

#[test]
fn cos_matches_independent_signature_vector() {
    let authorization = sign_v5(&CosSigningInput {
        method: "GET".into(),
        path: "/exampleobject".into(),
        headers: vec![(
            "Host".into(),
            "examplebucket-1250000000.cos.ap-beijing.myqcloud.com".into(),
        )],
        query: vec![],
        secret_id: "AKIDEXAMPLE".into(),
        secret_key: "example-key".into(),
        start: 1557902800,
        end: 1557904000,
    })
    .unwrap();
    assert_eq!(
        authorization,
        "q-sign-algorithm=sha1&q-ak=AKIDEXAMPLE&q-sign-time=1557902800;1557904000&q-key-time=1557902800;1557904000&q-header-list=host&q-url-param-list=&q-signature=c6a29343972ce61f1b54e1e27d9b61d5f6c9b019"
    );
}

#[test]
fn request_schema_can_be_published() {
    let _ = schemars::schema_for!(PublishRequest);
    let request = PublishRequest {
        op_id: "fixture".into(),
        platform: PlatformId::Blackbox,
        action: Action::Upload,
        target: Target {
            project: "19".into(),
            resource: Resource::Plugin,
            id: None,
        },
        artifact: Some(PathBuf::from("fixture.zip")),
        backup_output: None,
        metadata: serde_json::json!({}),
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(
        serde_json::from_value::<PublishRequest>(json).unwrap(),
        request
    );
}

use lychee_publish::validate_backup_output;
use proptest::prelude::*;
use std::path::Path;

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn cos_address_parser_handles_arbitrary_utf8(origin in any::<String>(), key in any::<String>()) {
        if let Ok(object) = CosObject::new(&origin, &key) {
            let parsed = object.url().unwrap();
            prop_assert_eq!(parsed.scheme(), "https");
            prop_assert!(parsed.fragment().is_none() && parsed.query().is_none());
        }
        let origin = "https://fixture-1250000000.cos.ap-beijing.myqcloud.com";
        if let Ok(object) = CosObject::new(origin, &key) {
            let url = object.url().unwrap();
            prop_assert_eq!(url.host_str(), Some("fixture-1250000000.cos.ap-beijing.myqcloud.com"));
        }
    }

    #[test]
    fn cos_canonicalization_handles_arbitrary_strings(
        method in any::<String>(), path in any::<String>(),
        name in any::<String>(), value in any::<String>(), key in any::<String>(),
        start in any::<u64>(), end in any::<u64>()
    ) {
        let input = CosSigningInput {
            method, path,
            headers: vec![("host".into(), "example.test".into()), (name.clone(), value.clone())],
            query: vec![(name, value)],
            secret_id: "fixture".into(),
            secret_key: key, start, end,
        };
        let _ = sign_v5(&input);
        let input = CosSigningInput { method: "GET".into(), path: "/fixture".into(), start: 1,
            end: 2, secret_key: "fixture".into(), headers: vec![("host".into(), "example.test".into())],
            ..input };
        if let Ok(first) = sign_v5(&input) {
            prop_assert_eq!(first, sign_v5(&input).unwrap());
        }
    }

    #[test]
    fn arbitrary_output_inside_game_root_is_rejected(name in "[a-zA-Z0-9]{1,30}") {
        let directory = tempfile::tempdir().unwrap();
        let game = directory.path().join("Game");
        std::fs::create_dir(&game).unwrap();
        let forbidden = game.join(&name).join("backup.zip");
        let allowed = directory.path().join("Export").join(&name).join("backup.zip");
        prop_assert!(validate_backup_output(&forbidden, std::slice::from_ref(&game)).is_err());
        prop_assert!(validate_backup_output(&allowed, std::slice::from_ref(&game)).is_ok());
    }
}

#[cfg(windows)]
#[test]
fn backup_output_rejects_a_real_windows_junction() {
    let root = tempfile::tempdir().unwrap();
    let game = root.path().join("Game");
    let junction = root.path().join("junction");
    std::fs::create_dir(&game).unwrap();
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J", "junction", "Game"])
        .current_dir(root.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "mklink failed: {output:?}");
    assert_eq!(
        junction.canonicalize().unwrap(),
        game.canonicalize().unwrap()
    );
    let result = validate_backup_output(&junction.join("missing/backup.zip"), &[game]);
    std::fs::remove_dir(junction).unwrap();
    assert!(result.is_err());
}

#[test]
fn newbee_contains_no_retired_creator_endpoint_or_credential_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let forbidden = [concat!("newbee", "box.com"), concat!("auth", "-store")];
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| matches!(ext, "rs" | "toml" | "json" | "md"))
            {
                let source = std::fs::read_to_string(&path).unwrap().to_ascii_lowercase();
                assert!(
                    forbidden.iter().all(|pattern| !source.contains(pattern)),
                    "retired NewBee string in {path:?}"
                );
            }
        }
    }
}

#[test]
fn modus_rejects_control_characters_in_an_explicit_device_id() {
    use lychee_publish::PublishError;
    use lychee_publish::platforms::modus::Modus;

    for character in ['\r', '\n', '\0'] {
        let device = format!("fixture{character}device");
        let result = Modus::with_endpoint("fixture", Some(&device), "http://127.0.0.1:1", || {
            panic!("creating a ModUs client must not read the credential")
        });
        assert!(matches!(result, Err(PublishError::Input(_))));
    }
}

#[test]
fn published_metadata_covers_authoring_actions_and_exact_release_channels() {
    use lychee_publish::metadata::platform_metadata_schemas;
    let entries = platform_metadata_schemas();
    let schema = |platform, resource, action| {
        &entries
            .iter()
            .find(|s| {
                s.platform == platform && s.resource == resource && s.actions.contains(&action)
            })
            .unwrap_or_else(|| panic!("missing schema for {platform} {resource} {action}"))
            .schema
    };
    for platform in [PlatformId::Dd, PlatformId::Blackbox, PlatformId::Modus] {
        for action in [Action::Create, Action::Update] {
            schema(platform, Resource::Share, action);
            schema(platform, Resource::WeakAura, action);
        }
    }
    for platform in [PlatformId::Blackbox, PlatformId::Modus] {
        for action in [Action::Create, Action::Upload] {
            schema(platform, Resource::Backup, action);
        }
    }
    schema(PlatformId::Blackbox, Resource::Plugin, Action::Create);
    schema(PlatformId::Blackbox, Resource::Project, Action::Update);
    let modus = schema(PlatformId::Modus, Resource::Plugin, Action::Upload);
    assert_eq!(
        modus["properties"]["type"]["enum"],
        serde_json::json!(["Release", "Beta", "Alpha"])
    );
    assert_eq!(modus["examples"][0]["type"], "Release");
    let blackbox =
        &schema(PlatformId::Blackbox, Resource::Plugin, Action::Upload)["properties"]["type"];
    assert_eq!(
        (blackbox["minimum"].as_f64(), blackbox["maximum"].as_f64()),
        (Some(1.0), Some(3.0))
    );
}

#[test]
fn live_e2e_tests_are_strictly_ignored_and_opt_in() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/live_e2e.rs");
    let source = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = source.lines().collect();
    let mut test_count = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed == "#[test]" || trimmed == "#[tokio::test]" {
            test_count += 1;
            let window = lines[idx.saturating_sub(2)..(idx + 4).min(lines.len())].join("\n");
            assert!(
                window.contains("#[ignore"),
                "live_e2e.rs:{} must carry #[ignore] so offline cargo test never touches remote platforms",
                idx + 1
            );
            let fn_window = lines[idx..(idx + 12).min(lines.len())].join("\n");
            assert!(
                fn_window.contains("require_live_opt_in()"),
                "live_e2e.rs:{} must call require_live_opt_in() before any live network call",
                idx + 1
            );
        }
    }
    assert!(
        test_count > 0,
        "expected opt-in live E2E tests in live_e2e.rs"
    );
}
