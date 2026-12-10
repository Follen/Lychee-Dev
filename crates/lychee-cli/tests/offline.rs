mod common;

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use common::{cli, data, fixture};
use serde_json::json;

// A version-one whole-window fixture, produced independently of the reader.
fn seed_wago(root: &Path, cells: serde_json::Value) -> std::path::PathBuf {
    let identity = r#"{"magic":"LYCWAG01","parser_version":1,"base_url":"https://wago.tools","effective_search":"SpellName","first_page":1,"pages":2}"#;
    let make_row = |id: u64, status: u8, region: u32, payload: serde_json::Value| {
        json!({
            "id":id,"push_id":-1,"record_id":7,"status":status,"build":71346,"table_name":"SpellName",
            "region_id":region,"locale":"enUS","created_at":"2024-02-01 03:04:05","data":payload
        })
    };
    let payload = json!({"identity":serde_json::from_str::<serde_json::Value>(identity).unwrap(), "fetched_at_unix":1,
        "pages":[{"current_page":1,"last_page":1,"per_page":25,"total":3,"next_page_url":null,
            "data":[make_row(9000000001,1,93,cells), make_row(2,2,91,json!("removed")),make_row(3,1,92,serde_json::Value::Null)]}]});
    let dir = root.join(".test-cache/wago");
    fs::create_dir_all(&dir).unwrap();
    let key = blake3::hash(identity.as_bytes()).to_hex();
    let path = dir.join(format!("{}.bin", &key[..32]));
    let mut bytes = b"LYCWAG01".to_vec();
    serde_json::to_writer(&mut bytes, &payload).unwrap();
    let digest = blake3::hash(&bytes);
    bytes.extend_from_slice(digest.as_bytes());
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn wago_offline_replay_and_cleanup_follow_whole_windows() {
    let fixture = fixture();
    let root = fixture.path();
    let base = ["data", "online-hotfix", "SpellName", "--push-id", "-1"];
    cli(root, &base, 3);
    assert!(!root.join(".test-cache").exists());
    let path = seed_wago(root, json!([7, "Fire"]));
    let call = |flags: &[&str], code| cli(root, &[base.as_slice(), flags].concat(), code);
    let output = data(root, &base);
    assert_eq!(output["source"], "wago");
    assert_eq!(output["records"][0]["id"], 9000000001_u64);
    assert_eq!(output["records"][0]["data"], json!([7, "Fire"]));
    assert!(output["records"][0].get("decode").is_none());
    assert_eq!(output["stale"], true);
    assert_eq!(output["from_cache"], true);
    assert!(!root.join(".test-cache/.cache.lock").exists());
    assert_eq!(
        call(&["--region-id", "91", "--status", "2"], 0)["data"]["records"][0]["id"],
        2
    );
    assert_eq!(
        call(
            &[
                "--from",
                "2024-02-01T04:04:05+01:00",
                "--to",
                "2024-02-01T03:04:05Z"
            ],
            0
        )["data"]["records"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(
        call(&["--from", "2024-03-01 00:00:00"], 0)["data"]["records"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    call(&["--refresh"], 3);
    call(&["--pages", "1"], 3);
    let dbd = "COLUMNS\nint ID\nlocstring Name_lang\n\nBUILD 1.60.1.71346\n$noninline,id$ID<32>\nName_lang\n";
    fs::write(root.join("spell.dbd"), dbd).unwrap();
    let decoded = data(root, &[base.as_slice(), &["--dbd", "spell.dbd"]].concat());
    let records = decoded["records"].as_array().unwrap();
    assert_eq!(
        records[0]["decode"],
        json!({"kind":"fields","full_build":"1.60.1.71346","fields":{"ID":7,"Name_lang":"Fire"}})
    );
    assert_eq!(records[1]["decode"]["kind"], "not_valid");
    assert_eq!(records[2]["decode"]["kind"], "no_payload");
    fs::create_dir_all(root.join(".test-cache/dbd")).unwrap();
    fs::write(root.join(".test-cache/dbd/SpellName.dbd"), dbd).unwrap();
    let branch = ["--search", "SpellName", "--build", "12.1.7.71346"];
    let missing = call(&[&branch[..], &["--decode"]].concat(), 0);
    assert_eq!(missing["data"]["decode_failures"], 1);
    assert_eq!(
        missing["data"]["records"][0]["decode"]["kind"],
        "schema_missing"
    );
    assert_eq!(missing["data"]["records"][0]["data"], json!([7, "Fire"]));
    call(&[&branch[..], &["--dbd", "spell.dbd"]].concat(), 3);
    fs::create_dir_all(root.join("WoW/_classic_")).unwrap();
    fs::write(root.join("WoW/.build.info"),"Branch|Active|Build Key|CDN Key|CDN Path|CDN Hosts|Version|Product\ncn|1|11111111111111111111111111111111|22222222222222222222222222222222|tpr/wow|fixture.invalid|1.60.1.71346|wow_classic\n").unwrap();
    let local = call(
        &[
            "--search",
            "SpellName",
            "--client",
            "WoW/_classic_",
            "--decode",
        ],
        0,
    );
    assert_eq!(local["data"]["resolved_build"], "1.60.1.71346");
    assert_eq!(local["data"]["records"].as_array().unwrap().len(), 3);
    seed_wago(root, json!([99, "Fire"]));
    call(&["--dbd", "spell.dbd"], 4);
    fs::write(&path, b"bad checksum").unwrap();
    call(&[], 4);
    for scope in ["wago", "all"] {
        seed_wago(root, json!(null));
        data(root, &["cache", "clean", "--scope", scope]);
        assert!(!path.exists());
    }
}

#[test]
fn wago_rejects_linked_cache_directories() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    let other = root.join("other");
    fs::create_dir(&cache).unwrap();
    fs::create_dir(&other).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, cache.join("wago")).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .current_dir(&cache)
            .args(["/D", "/C", "mklink", "/J", "wago"])
            .arg(&other)
            .output()
            .unwrap()
            .status
            .success()
    );
    cli(root, &["data", "online-hotfix"], 4);
}

#[test]
fn cleaners_reject_links_into_state_before_any_deletions() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    let state = root.join(".test-home/state");
    fs::create_dir_all(cache.join("cdn/config")).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(cache.join("cdn/config/one"), b"cache").unwrap();
    fs::write(state.join("journal"), b"state").unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .current_dir(cache.join("cdn"))
            .args([
                "/D",
                "/C",
                "mklink",
                "/J",
                "data",
                r"..\..\.test-home\state"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&state, cache.join("cdn/data")).unwrap();
    for args in [
        vec!["cache", "clean", "--scope", "all"],
        vec!["cache", "prune"],
    ] {
        cli(root, &args, 4);
        assert_eq!(fs::read(state.join("journal")).unwrap(), b"state");
        assert_eq!(fs::read(cache.join("cdn/config/one")).unwrap(), b"cache");
    }
}

#[test]
fn explicit_invalid_source_mirror_names_the_setting() {
    let dir = fixture();
    let output = common::command(dir.path())
        .env("LYCHEEDEV_SOURCE_MIRROR", dir.path().join("missing"))
        .args(["source", "query", "--product", "ptr", "C_Spell"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stdout).contains("LYCHEEDEV_SOURCE_MIRROR"));
}

#[cfg(feature = "publish")]
#[test]
fn publish_plan_rejects_test_channels_as_backup_targets() {
    let dir = fixture();
    for channel in ["ptr", "beta"] {
        let request = json!({
            "op_id":"probe","platform":"modus","action":"update",
            "target":{"project":channel,"resource":"backup","id":"81"},
            "metadata":{"backupName":"sample"}
        });
        fs::write(dir.path().join("request.json"), request.to_string()).unwrap();
        let reply = cli(
            dir.path(),
            &["publish", "plan", "--request", "request.json"],
            4,
        );
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("target.project")
        );
    }
}

#[test]
fn empty_cache_status_does_not_create_storage() {
    let fixture = fixture();
    let root = fixture.path();
    let result = data(root, &["cache", "status"]);
    assert_eq!(result["files"], 0);
    assert_eq!(result["bytes"], 0);
    assert_eq!(
        result["roots"],
        json!({"version":1,"snapshots":{},"cdn_builds":{}})
    );
    assert!(!root.join(".test-home").exists());
    assert!(!root.join(".test-cache").exists());
}

#[test]
fn cache_commands_respect_game_installation_markers() {
    let fixture = fixture();
    let root = fixture.path();
    let game = root.join("game");
    let cache = game.join("sample-cache");
    let definition = cache.join("dbd/Example.dbd");
    let snapshot = cache.join("snapshots/orphan.lycsrc");
    let registry = cache.join("gc-roots.json");
    let roots = r#"{ "version": 1, "snapshots": {}, "cdn_builds": {} }"#;
    fs::create_dir_all(cache.join("dbd")).unwrap();
    fs::create_dir_all(cache.join("snapshots")).unwrap();
    fs::write(&definition, b"definition").unwrap();
    fs::write(&snapshot, b"snapshot").unwrap();
    fs::write(&registry, roots).unwrap();
    fs::write(game.join(".build.info"), "").unwrap();
    fs::write(root.join("sample.csv"), "123;sample.blp\n").unwrap();

    let run = |cache: &Path, args: &[&str]| {
        common::command(root)
            .env("LYCHEEDEV_CACHE_DIR", cache)
            .args(args)
            .output()
            .unwrap()
    };
    let clean = &["cache", "clean", "--scope", "dbd"][..];
    let prune = &["cache", "prune"][..];
    let status = &["cache", "status"][..];
    let read = &["data", "listfile", "--file", "sample.csv"][..];
    let fresh = game.join("fresh-cache");
    for (dir, args) in [
        (&cache, clean),
        (&cache, prune),
        (&cache, status),
        (&fresh, read),
    ] {
        let output = run(dir, args);
        assert!(!output.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("game root"));
        assert_eq!(fs::read(&definition).unwrap(), b"definition");
        assert_eq!(fs::read(&snapshot).unwrap(), b"snapshot");
        assert_eq!(fs::read_to_string(&registry).unwrap(), roots);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 3);
        assert!(!fresh.exists());
    }

    fs::remove_file(game.join(".build.info")).unwrap();
    assert!(run(&cache, status).status.success());
    assert!(run(&cache, clean).status.success());
    assert!(!definition.exists());
    assert!(run(&cache, prune).status.success());
    assert!(!snapshot.exists());
    assert!(run(&fresh, read).status.success());
    assert!(fresh.is_dir());
}

#[test]
fn cache_status_distinguishes_missing_directories_from_blocking_files() {
    let fixture = fixture();
    let root = fixture.path();
    let home = root.join("fresh-home");
    let blocked = root.join("blocked");
    let run = |home: &Path, cache: Option<&Path>| {
        let mut cmd = common::command(root);
        cmd.env("LYCHEEDEV_HOME", home)
            .env_remove("LYCHEEDEV_CACHE_DIR");
        if let Some(cache) = cache {
            cmd.env("LYCHEEDEV_CACHE_DIR", cache);
        }
        cmd.args(["cache", "status"]).output().unwrap()
    };
    let fresh = run(&home, None);
    assert_eq!(fresh.status.code(), Some(0));
    let result: serde_json::Value = serde_json::from_slice(&fresh.stdout).unwrap();
    assert_eq!(result["data"]["files"], 0);
    assert_eq!(result["data"]["bytes"], 0);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);

    fs::write(&blocked, b"keep").unwrap();
    let nested = blocked.join("subdir/cache");
    for (home, cache) in [
        (&blocked, None),
        (&blocked, Some(home.as_path())),
        (&home, Some(blocked.as_path())),
        (&home, Some(nested.as_path())),
    ] {
        let output = run(home, cache);
        assert_eq!(output.status.code(), Some(3));
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let message = result["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("not a directory") && message.contains("blocked"),
            "{message}"
        );
    }
    assert_eq!(fs::read(&blocked).unwrap(), b"keep");
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
}

#[test]
fn prune_validates_every_root_before_removing_objects() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    let snaps = cache.join("snapshots");
    fs::create_dir_all(&snaps).unwrap();
    let orphan = snaps.join("orphan.lycsrc");
    fs::write(&orphan, b"orphan").unwrap();
    let registry = cache.join("gc-roots.json");
    fs::create_dir_all(cache.join("dbd")).unwrap();
    fs::write(cache.join("dbd/example.dbd"), b"old").unwrap();
    assert_eq!(
        data(root, &["cache", "clean", "--scope", "dbd"])["deleted_files"],
        1
    );
    assert!(!registry.exists());
    let missing = cli(root, &["cache", "prune"], 4);
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing")
    );
    for corrupt in [
        "{",
        r#"{"version":2,"snapshots":{},"cdn_builds":{}}"#,
        r#"{"version":1,"snapshots":{"channel:ptr":{"file":"lost.lycsrc","commit":"dead","source_ref":"ptr"}},"cdn_builds":{}}"#,
        r#"{"version":1,"snapshots":{"channel:ptr":{"file":"orphan.lycsrc","commit":"dead","source_ref":"ptr"}},"cdn_builds":{}}"#,
    ] {
        fs::write(&registry, corrupt).unwrap();
        cli(root, &["cache", "prune"], 4);
        assert_eq!(fs::read(&orphan).unwrap(), b"orphan");
    }

    // Two distinct builds share an encoding table and its referenced root blob.
    let cdn = cache.join("cdn");
    let seed = |class: &str, hash: &str, bytes: &[u8]| {
        let path = cdn
            .join(class)
            .join(&hash[..2])
            .join(&hash[2..4])
            .join(hash);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    };
    let digest = |hex: &str| -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    };
    let root_hash = "63a9f0ea7bb98050796b649e85481845";
    let root_encoding = "f73447a62c198cb59065b3bea5e1c580";
    let root_blob = seed("data", root_encoding, b"BLTE\0\0\0\0Nroot");
    let mut page = vec![0; 1024];
    page[0] = 1;
    page[5] = 4;
    page[6..22].copy_from_slice(&digest(root_hash));
    page[22..38].copy_from_slice(&digest(root_encoding));
    let mut encoding = vec![0; 22];
    encoding[..7].copy_from_slice(b"EN\x01\x10\x10\0\x01");
    encoding[12] = 1;
    encoding.extend(digest(root_hash));
    encoding.extend(digest("4f424f535845516e7db14943e15231e0"));
    encoding.extend(page);
    let mut blob = b"BLTE\0\0\0\0N".to_vec();
    blob.extend(encoding);
    let encoding_hash = "3efd85b40401672c87ddab716b11af16";
    let encoding_path = seed("data", encoding_hash, &blob);
    let build = format!(
        "encoding = 76082a84b857f5b235a8668a74ef421b {encoding_hash}\nencoding-size = 1078 1087\nroot = {root_hash}\n"
    );
    let first = "40f0362b9f9ed09f66010d49d6a1267f";
    let second = "d0ea0c935ee6c7cc10b033ded7f95f1a";
    let cdn_key = "7b4aadf765de24f8ccb3cadab7b62515";
    seed("config", first, build.as_bytes());
    seed("config", cdn_key, b"archives =\n");
    fs::remove_file(&registry).unwrap();
    fs::create_dir_all(cdn.join("routes/us")).unwrap();
    for (flag, value, tact) in [
        ("--product", "ptr", "wowt"),
        ("--product", "beta", "wow_beta"),
        ("--cdn-product", "my_test", "my_test"),
    ] {
        fs::write(
            cdn.join("routes/us").join(tact),
            b"Name!STRING:0|Path!STRING:0|Hosts!STRING:0\nus|tpr/wow|127.0.0.1",
        )
        .unwrap();
        let info = data(
            root,
            &[
                "data",
                "build-info",
                flag,
                value,
                "--cdn",
                "--build-key",
                first,
                "--cdn-key",
                cdn_key,
            ],
        );
        assert_eq!(info["product"], tact);
        assert!(info.get("product_id").is_none());
        if flag == "--product" {
            assert_eq!(info["channel_id"], value);
        } else {
            assert!(info.get("channel_id").is_none());
        }
        assert!(!registry.exists());
    }
    fs::write(
        &registry,
        json!({"version":1,"snapshots":{},"cdn_builds":{
            "wow:us":{"build_key":first,"cdn_key":cdn_key},
            "wowt:us":{"build_key":second,"cdn_key":cdn_key}
        }})
        .to_string(),
    )
    .unwrap();
    cli(root, &["cache", "prune"], 4);
    assert!(orphan.exists());
    seed("config", second, format!("{build}\n").as_bytes());
    let stale = seed("data", "11111111111111111111111111111111", b"old");
    fs::write(&root_blob, b"BLTE\0\0\0\0Nrot!").unwrap();
    let corrupt = cli(root, &["cache", "prune"], 4);
    assert!(
        corrupt["error"]["message"]
            .as_str()
            .unwrap()
            .contains("BLTE")
    );
    assert_eq!(fs::read(&stale).unwrap(), b"old");
    assert_eq!(fs::read(&orphan).unwrap(), b"orphan");
    fs::write(&root_blob, b"BLTE\0\0\0\0Nroot").unwrap();
    #[cfg(windows)]
    let root_blob = {
        let renamed = root_blob.with_file_name(root_encoding.to_ascii_uppercase());
        fs::rename(&root_blob, &renamed).unwrap();
        renamed
    };
    let result = data(root, &["cache", "prune"]);
    assert_eq!(result["deleted_files"], 2);
    assert_eq!(result["freed_bytes"], 9);
    assert_eq!(result["retained_cdn_builds"], 2);
    assert!(root_blob.exists() && encoding_path.exists());
    assert!(!stale.exists() && !orphan.exists());
}

#[test]
fn cleanup_preserves_state_routes_and_the_lock() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    let state = root.join(".test-home/state");
    for dir in [
        "cdn/config",
        "cdn/data",
        "cdn/index",
        "cdn/routes",
        "snapshots",
        "mirrors",
        "dbd",
        "tact",
        "listfile",
    ] {
        fs::create_dir_all(cache.join(dir)).unwrap();
        fs::write(cache.join(dir).join("keep"), dir).unwrap();
    }
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("journal"), [0, 255, 42]).unwrap();
    let reg = json!({"version":1,"snapshots":{"channel:ptr":{"file":"x.lycsrc","commit":"x","source_ref":"ptr"}},"cdn_builds":{"wow:us":{"build_key":"abc","cdn_key":"def"}}});
    fs::write(cache.join("gc-roots.json"), reg.to_string()).unwrap();
    let changes = data(root, &["cache", "clean", "--scope", "cdn"]);
    assert_eq!(changes["deleted_files"], 3);
    assert_eq!(changes["retained_snapshots"], 1);
    assert_eq!(changes["retained_cdn_builds"], 0);
    assert_eq!(
        data(root, &["cache", "clean", "--scope", "all"])["deleted_files"],
        5
    );
    assert!(cache.join(".cache.lock").is_file() && cache.join("gc-roots.json").is_file());
    assert_eq!(
        fs::read(cache.join("cdn/routes/keep")).unwrap(),
        b"cdn/routes"
    );
    assert_eq!(data(root, &["cache", "status"])["files"], 1);
    for args in [
        vec!["cache", "status"],
        vec!["cache", "clean", "--scope", "all"],
        vec!["cache", "prune"],
    ] {
        let refused = common::command(root)
            .env("LYCHEEDEV_CACHE_DIR", &state)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&refused.stdout).contains("overlap"));
    }
    assert_eq!(fs::read(state.join("journal")).unwrap(), [0, 255, 42]);
    assert_eq!(fs::read_dir(state).unwrap().count(), 1);
}

#[test]
fn collectors_wait_for_a_shared_reader_in_another_process() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    fs::create_dir(&cache).unwrap();
    let lock = fs::File::create_new(cache.join(".cache.lock")).unwrap();
    for args in [
        vec!["cache", "prune"],
        vec!["cache", "clean", "--scope", "dbd"],
    ] {
        lock.lock_shared().unwrap();
        let mut collector = common::command(root)
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(250));
        let pending = collector.try_wait().unwrap();
        lock.unlock().unwrap();
        let result = collector.wait_with_output().unwrap();
        assert!(pending.is_none());
        assert!(result.status.success(), "{result:?}");
    }
}

#[test]
fn pin_and_selector_conflicts_fail_at_argument_parsing() {
    let fixture = fixture();
    let root = fixture.path();
    let key = "1234567890abcdef1234567890abcdef";
    for args in [
        vec!["data", "build-info", "--cdn", "--build-key", key],
        vec!["data", "build-info", "--cdn", "--cdn-key", key],
        vec!["data", "build-info", "--build-key", key, "--cdn-key", key],
        vec![
            "data",
            "build-info",
            "--cdn",
            "--build-key",
            "bad",
            "--cdn-key",
            key,
        ],
        vec![
            "data",
            "build-info",
            "--cdn",
            "--client",
            ".",
            "--build-key",
            key,
            "--cdn-key",
            key,
        ],
        vec!["data", "build-info", "--cdn-product", "wow_beta"],
        vec!["data", "build-info", "--cdn", "--cdn-product", "wow/beta"],
        vec![
            "data",
            "build-info",
            "--cdn",
            "--cdn-product",
            "wow_beta",
            "--product",
            "ptr",
        ],
        vec![
            "data",
            "db2",
            "--file",
            "a",
            "--cdn",
            "--build-key",
            key,
            "--cdn-key",
            key,
        ],
        vec![
            "data",
            "sql",
            "--db2",
            "a",
            "--cdn",
            "--build-key",
            key,
            "--cdn-key",
            key,
            "SELECT 1",
        ],
        vec![
            "source",
            "query",
            "--snapshot",
            "a",
            "--ref",
            "live",
            "spell",
        ],
    ] {
        cli(root, &args, 2);
    }
    for arg in ["", "a b", "a..b", "a@{1}", "-x"] {
        cli(root, &["source", "query", "--ref", arg, "spell"], 2);
    }
    for (side, hint) in [("--from", "--after-ref"), ("--to", "--before-ref")] {
        assert!(
            cli(root, &["source", "diff", side, "ptr"], 2)["hints"]
                .to_string()
                .contains(hint)
        );
    }
}

#[test]
fn synced_channels_and_raw_refs_keep_distinct_snapshot_roots() {
    let fixture = fixture();
    let root = fixture.path();
    source_repo(root);
    git(root, &["--git-dir", "ui.git", "branch", "ptr", "live"]);
    for selector in ["--product", "--ref"] {
        let synced = data(
            root,
            &["source", "sync", selector, "ptr", "--url", "ui.git"],
        );
        let branch = &synced["synced"][0];
        assert!(branch.get("product").is_none());
        if selector == "--ref" {
            assert!(branch.get("channel").is_none());
        } else {
            assert_eq!(branch["channel"], "ptr");
        }
        data(
            root,
            &["source", "query", selector, "ptr", "C_Test", "--limit", "3"],
        );
    }
    let roots = &data(root, &["cache", "status"])["roots"]["snapshots"];
    assert_eq!(
        roots["channel:ptr"]["file"],
        roots["ref:refs/heads/ptr"]["file"]
    );
    assert!(roots["ref:refs/heads/ptr"]["commit"].is_string());
    let changes = data(root, &["cache", "prune"]);
    assert_eq!(changes["retained_snapshots"], 2);
    assert_eq!(changes["deleted_files"], 0);
}

#[test]
fn nested_game_installation_survives_cache_cleanup() {
    let fixture = fixture();
    let root = fixture.path();
    let cache = root.join(".test-cache");
    let game = cache.join("cdn/data/nested/Game");
    fs::create_dir_all(&game).unwrap();
    fs::write(game.join(".build.info"), "game").unwrap();
    fs::write(cache.join("cdn/data/unrelated"), "cache").unwrap();
    let mirror = game.join("mirror.git");
    let error = cli(
        root,
        &[
            "source",
            "sync",
            "--mirror",
            mirror.to_str().unwrap(),
            "--ref",
            "live",
            "--url",
            "ui.git",
        ],
        2,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("game root")
    );
    assert!(!mirror.exists());
    for args in [
        &["cache", "clean", "--scope", "cdn"][..],
        &["cache", "prune"],
    ] {
        let error = cli(root, args, 2);
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("game root")
        );
        assert!(game.join(".build.info").is_file());
        assert!(cache.join("cdn/data/unrelated").is_file());
        assert!(!cache.join("gc-roots.json").exists());
    }
    assert_eq!(
        common::command(root)
            .env("LYCHEEDEV_WOW_ROOT", &game)
            .args(["cache", "status"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn offline_sync_refuses_https_before_git_fetch() {
    let fixture = fixture();
    let trace = fixture.path().join("git-trace");
    let output = common::command(fixture.path())
        .env("GIT_TRACE", &trace)
        .args([
            "source",
            "sync",
            "--ref",
            "live",
            "--url",
            "https://127.0.0.1:1/repo",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stdout).contains("LYCHEEDEV_OFFLINE"));
    assert!(
        !fs::read_to_string(trace)
            .unwrap_or_default()
            .contains("git fetch")
    );
}

#[test]
fn custom_state_directories_are_checked_before_use() {
    let dir = fixture();
    let root = dir.path();
    fs::create_dir(root.join("game")).unwrap();
    let state = ".test-cache/snapshots/journal";
    let error = cli(
        root,
        &[
            "live",
            "doctor",
            "--installation",
            "game",
            "--project-connection",
            state,
            "--fix",
        ],
        2,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inside the cache")
    );
    let error = cli(
        root,
        &[
            "live",
            "recover",
            "--ticket",
            RECOVERY_TICKET,
            "--project-connection",
            state,
            "--journal-only",
        ],
        2,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("inside the cache")
    );
    #[cfg(feature = "publish")]
    {
        let error = cli(
            root,
            &[
                "publish",
                "auth-status",
                "--platform",
                "dd",
                "--account",
                "fixture",
                "--journal",
                state,
            ],
            2,
        );
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("inside the cache")
        );
    }
    assert!(!root.join(state).exists());
    assert_eq!(fs::read_dir(root.join("game")).unwrap().count(), 0);
}

#[test]
fn custom_state_cannot_contain_the_cache() {
    let dir = fixture();
    let mut commands = vec![vec![
        "live",
        "recover",
        "--ticket",
        RECOVERY_TICKET,
        "--project-connection",
        ".",
        "--journal-only",
    ]];
    if cfg!(feature = "publish") {
        commands.push(vec![
            "publish",
            "auth-status",
            "--platform",
            "dd",
            "--account",
            "fixture",
            "--journal",
            ".",
        ]);
    }
    for args in commands {
        let reply = cli(dir.path(), &args, 2);
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("overlap"),
            "{reply}"
        );
    }
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}

#[test]
fn tag_and_similarly_named_branch_survive_prune_and_archive_repair() {
    let dir = fixture();
    let root = dir.path();
    let first = source_repo(root);
    let head = git(root, &["--git-dir", "ui.git", "rev-parse", "live"]);
    let tag = "refs/tags/historical";
    let branch = "refs/heads/refs/tags/historical";
    for (reference, commit) in [(tag, &first), (branch, &head)] {
        git(
            root,
            &["--git-dir", "ui.git", "update-ref", reference, commit],
        );
        data(
            root,
            &["source", "sync", "--ref", reference, "--url", "ui.git"],
        );
        data(root, &["source", "query", "--ref", reference, "C_Test"]);
    }
    let snaps = root.join(".test-cache/snapshots");
    let current = snaps.join(format!("{head}.lycsrc"));
    let historical = snaps.join(format!("{first}.lycsrc"));
    for damaged in [fs::read(&historical).unwrap(), b"truncated".to_vec()] {
        fs::write(&current, damaged).unwrap();
        let query = data(root, &["source", "query", "--ref", branch, "C_Test.Pong"]);
        assert_eq!(query["items"][0]["name"], "C_Test.Pong");
        assert_eq!(
            lychee_source::index::SnapshotFile::open(&current)
                .unwrap()
                .commit(),
            head
        );
    }
    // Simulate an existing v1 registry written before full branch keys were used.
    let registry = root.join(".test-cache/gc-roots.json");
    let mut saved: serde_json::Value =
        serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    let roots = saved["snapshots"].as_object_mut().unwrap();
    let old_branch = roots.remove(&format!("ref:{branch}")).unwrap();
    // Prior to the fix these two keys collided, so only the branch survived.
    roots.insert(format!("ref:{tag}"), old_branch);
    fs::write(&registry, saved.to_string()).unwrap();
    data(root, &["source", "query", "--ref", tag, "C_Test.Ping"]);
    let roots = &data(root, &["cache", "status"])["roots"]["snapshots"];
    assert_eq!(roots[format!("ref:{tag}")]["commit"], first);
    assert_eq!(roots[format!("ref:{branch}")]["commit"], head);
    #[cfg(windows)]
    fs::rename(
        &historical,
        snaps.join(format!("{}.lycsrc", first.to_ascii_uppercase())),
    )
    .unwrap();
    fs::write(snaps.join("orphan.lycsrc"), "orphan").unwrap();
    let changes = data(root, &["cache", "prune"]);
    assert_eq!(changes["retained_snapshots"], 2);
    assert_eq!(changes["deleted_files"], 1);
    assert!(historical.is_file() && current.is_file());
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn source_repo(root: &Path) -> String {
    git(root, &["init", "--bare", "ui.git"]);
    let mut child = Command::new("git")
        .current_dir(root)
        .args(["--git-dir", "ui.git", "fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (name, mark) in [("Ping", 1), ("Pong", 2)] {
        let source = format!(
            r#"APIDocumentation:AddDocumentationTable({{
    Namespace = "C_Test",
    Functions = {{ {{ Name = "{name}", Type = "Function" }} }},
}})
function FixtureCaller()
    C_Test.{name}()
end
"#
        );
        write!(input, "commit refs/heads/live\nmark :{mark}\ncommitter Fixture <fixture@example.invalid> {mark}000 +0000\ndata 8\nFixture\n\n").unwrap();
        if mark == 2 {
            writeln!(input, "from :1").unwrap();
        }
        writeln!(
            input,
            "M 100644 inline Interface/Fixture.lua\ndata {}\n{source}",
            source.len()
        )
        .unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    git(root, &["--git-dir", "ui.git", "rev-parse", "live^"])
}

#[test]
fn pinned_source_commands_execute_against_bare_repository() {
    let dir = fixture();
    let cwd = dir.path();
    let first = source_repo(cwd);
    let old = data(
        cwd,
        &[
            "source",
            "build",
            "--repo",
            "ui.git",
            "--commit",
            &first.to_ascii_uppercase(),
            "--output",
            "old.index",
        ],
    );
    assert_eq!(old["commit"], first);
    git(
        cwd,
        &[
            "--git-dir",
            "ui.git",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "tag",
            "-a",
            "annotated",
            "-m",
            "fixture",
            &first,
        ],
    );
    let tag_oid = git(
        cwd,
        &["--git-dir", "ui.git", "rev-parse", "refs/tags/annotated"],
    );
    assert_ne!(tag_oid, first);
    let tagged = data(
        cwd,
        &[
            "source",
            "build",
            "--repo",
            "ui.git",
            "--commit",
            &tag_oid,
            "--output",
            "tagged.index",
        ],
    );
    let archive = lychee_source::index::SnapshotFile::open(&cwd.join("tagged.index")).unwrap();
    assert_eq!(tagged["commit"], archive.commit());
    assert_eq!(tagged["commit"], first);
    let current = data(
        cwd,
        &[
            "source",
            "build",
            "--repo",
            "ui.git",
            "--product",
            "正式服",
            "--output",
            "new.index",
        ],
    );
    assert_eq!(current["product"], "retail");
    assert_ne!(current["commit"], old["commit"]);

    let query = data(
        cwd,
        &[
            "source",
            "query",
            "--snapshot",
            "new.index",
            "C_Test.Pong",
            "--limit",
            "1",
        ],
    );
    assert_eq!(query["items"][0]["name"], "C_Test.Pong");
    let view = data(
        cwd,
        &[
            "source",
            "inspect",
            "--snapshot",
            "new.index",
            "Interface/Fixture.lua",
            "--first",
            "5",
            "--last",
            "5",
        ],
    );
    assert_eq!(view["lines"], json!(["function FixtureCaller()"]));
    let refs = data(
        cwd,
        &[
            "source",
            "refs",
            "--snapshot",
            "new.index",
            "C_Test.Pong",
            "--direction",
            "incoming",
        ],
    );
    assert!(!refs["items"].as_array().unwrap().is_empty(), "{refs}");
    let context = data(
        cwd,
        &[
            "source",
            "context",
            "--snapshot",
            "new.index",
            "C_Test.Pong",
        ],
    );
    assert!(
        !context["signatures"].as_array().unwrap().is_empty(),
        "{context}"
    );
    let diff = data(
        cwd,
        &[
            "source",
            "diff",
            "--before",
            "old.index",
            "--after",
            "new.index",
        ],
    );
    assert!(
        diff["changes"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["name"] == "C_Test.Pong")
    );

    fs::create_dir(cwd.join("Example")).unwrap();
    fs::write(
        cwd.join("Example/Example.toc"),
        "## Interface: 120105\nExample.lua\n",
    )
    .unwrap();
    fs::write(cwd.join("Example/Example.lua"), "C_Test.Pong()\n").unwrap();
    let validation = data(
        cwd,
        &[
            "source",
            "validate",
            "--addon",
            "Example",
            "--snapshot",
            "new.index",
            "--product",
            "retail",
        ],
    );
    assert_eq!(validation["manifest"], "Example/Example.toc");
    assert_eq!(validation["commit"], current["commit"]);
    assert!(
        validation["analysis"].is_null(),
        "compact by default: {validation}"
    );

    // Canonical --manifest path inside --addon and opt-in --include-analysis.
    let canonical_toc = cwd.join("Example/Example.toc").canonicalize().unwrap();
    let verbose = data(
        cwd,
        &[
            "source",
            "validate",
            "--addon",
            "Example",
            "--snapshot",
            "new.index",
            "--product",
            "retail",
            "--manifest",
            canonical_toc.to_str().unwrap(),
            "--include-analysis",
        ],
    );
    assert!(verbose["analysis"].is_object());

    fs::write(
        cwd.join("Example/Example.lua"),
        "print(UNKNOWN_ADDON_GLOBAL)",
    )
    .unwrap();
    let args = [
        "source",
        "validate",
        "--addon",
        "Example",
        "--snapshot",
        "new.index",
        "--product",
        "retail",
    ];
    for (extra, status, severity) in [(None, 0, 3), (Some("--strict-globals"), 5, 1)] {
        let arguments: Vec<_> = args.into_iter().chain(extra).collect();
        let result = cli(cwd, &arguments, status);
        let diag = &result["data"]["diagnostics"][0];
        assert_eq!(diag["code"], "undefined-global");
        assert_eq!(diag["severity"], severity);
        assert!(result["data"]["issues"].as_array().unwrap().is_empty());
    }

    // Failing addon validation exits 5 while still returning the full Validation payload.
    fs::create_dir(cwd.join("Broken")).unwrap();
    fs::write(
        cwd.join("Broken/Broken.toc"),
        "## Interface: 11509\nBroken.lua\n",
    )
    .unwrap();
    fs::write(cwd.join("Broken/Broken.lua"), "C_Test.MissingApi()\n").unwrap();
    let failed = cli(
        cwd,
        &[
            "source",
            "validate",
            "--addon",
            "Broken",
            "--snapshot",
            "new.index",
            "--product",
            "retail",
        ],
        5,
    );
    assert!(!failed["data"]["issues"].as_array().unwrap().is_empty());

    // Filtered source diff (--filter, --topic, --change).
    let filtered_diff = data(
        cwd,
        &[
            "source",
            "diff",
            "--before",
            "old.index",
            "--after",
            "new.index",
            "--filter",
            "Pong",
            "--topic",
            "function",
            "--change",
            "added",
        ],
    );
    assert_eq!(filtered_diff["changes"]["items"][0]["name"], "C_Test.Pong");

    // Normal Git worktree accepted by `source build --repo` and split directory export-defs.
    git(cwd, &["clone", "ui.git", "worktree-ui"]);
    let worktree_build = data(
        cwd,
        &[
            "source",
            "build",
            "--repo",
            "worktree-ui",
            "--product",
            "retail",
            "--output",
            "wt.index",
        ],
    );
    assert_eq!(worktree_build["commit"], current["commit"]);
    assert!(!worktree_build["output"].as_str().unwrap().contains(r"\\?\"));

    let split_defs = data(
        cwd,
        &[
            "source",
            "export-defs",
            "--snapshot",
            "new.index",
            "--output",
            "split_defs",
        ],
    );
    assert!(
        !split_defs["directory"]["files"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(cwd.join("split_defs/wow_api_001.d.lua").is_file());
    let sentinel = cwd.join("sentinel");
    fs::write(&sentinel, b"original definitions sentinel").unwrap();
    fs::hard_link(&sentinel, cwd.join("defs.lua")).unwrap();
    let definitions = data(cwd, &["source", "export-defs", "--snapshot", "new.index"]);
    assert!(definitions["lua"].as_str().unwrap().contains("Pong"));
    data(
        cwd,
        &[
            "source",
            "export-defs",
            "--snapshot",
            "new.index",
            "--output",
            "defs.lua",
        ],
    );
    assert_eq!(
        fs::read_to_string(cwd.join("defs.lua")).unwrap(),
        definitions["lua"]
    );
    assert_eq!(
        fs::read(sentinel).unwrap(),
        b"original definitions sentinel"
    );
}

const ACTOR: &str = "COLUMNS\nuint ID\nint<Kind::ID> KindID\nint Flags\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nKindID<u32>\nFlags<32>\n";
const KIND: &str = "COLUMNS\nuint ID\nuint Value\n\nLAYOUT AABBCCDD\n$id$ID<u32>\nValue<u32>\n";

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn wdc(rows: &[&[u32]], hash: u32) -> Vec<u8> {
    let count = rows[0].len();
    let start = 112 + count * 28;
    let mut bytes = vec![0; start];
    bytes[..4].copy_from_slice(b"WDC3");
    for (offset, value) in [
        (4, rows.len()),
        (8, count),
        (12, count * 4),
        (20, hash as usize),
        (24, 0xAABBCCDD),
        (44, count),
        (56, count * 24),
        (68, 1),
        (80, start),
        (84, rows.len()),
    ] {
        put(&mut bytes, offset, value as u32);
    }
    for i in 0..count {
        put(
            &mut bytes,
            112 + count * 4 + i * 24,
            (i as u32 * 32) | (32 << 16),
        );
    }
    bytes.extend(
        rows.iter()
            .flat_map(|row| row.iter().flat_map(|value| value.to_le_bytes())),
    );
    bytes
}

fn hotfix() -> Vec<u8> {
    let mut cache = vec![0; 44 + 24];
    cache[..4].copy_from_slice(b"XFTH");
    put(&mut cache, 4, 7);
    put(&mut cache, 8, 12345);
    cache[44..48].copy_from_slice(b"XFTH");
    put(&mut cache, 48, 1);
    put(&mut cache, 52, 17);
    put(&mut cache, 56, 2);
    put(&mut cache, 60, 12);
    cache[64] = 1;
    cache.extend([2_u32, 5, 42].into_iter().flat_map(u32::to_le_bytes));
    cache
}

#[test]
fn data_commands_project_filter_join_and_bound_queries() {
    let dir = fixture();
    let cwd = dir.path();
    fs::write(
        cwd.join("listfile.csv"),
        b"123;DBFilesClient/Actor.db2\n456;Interface/Badge.blp\n",
    )
    .unwrap();
    let list = data(
        cwd,
        &[
            "data",
            "listfile",
            "--file",
            "listfile.csv",
            "--extension",
            "db2",
        ],
    );
    assert_eq!(list["entries"][0]["id"], 123);
    for folder in ["db2", "dbd"] {
        fs::create_dir(cwd.join(folder)).unwrap();
    }
    fs::write(
        cwd.join("db2/Actor.db2"),
        wdc(&[&[1, 5, 3], &[2, 6, 1]], 17),
    )
    .unwrap();
    fs::write(cwd.join("db2/Kind.db2"), wdc(&[&[5, 50], &[6, 60]], 18)).unwrap();
    fs::write(cwd.join("dbd/Actor.dbd"), ACTOR).unwrap();
    fs::write(cwd.join("dbd/Kind.dbd"), KIND).unwrap();
    fs::write(cwd.join("DBCache.bin"), hotfix()).unwrap();
    let shadow = data(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "WITH Actor AS (SELECT ID FROM static.Actor) SELECT ID FROM Actor ORDER BY ID",
        ],
    );
    assert_eq!(shadow["rows"], json!([{"id":1},{"id":2}]));

    let rows = data(
        cwd,
        &[
            "data",
            "db2",
            "--file",
            "db2/Actor.db2",
            "--dbd",
            "dbd/Actor.dbd",
            "--hotfix",
            "DBCache.bin",
            "--id",
            "2",
            "--columns",
            "Flags",
        ],
    );
    assert_eq!(rows["rows"], json!([{"Flags": 42}]));
    assert_eq!(rows["coverage"]["cells"], 1);
    assert_eq!(rows["hotfix_applied"], true);
    assert!(!rows["hotfix_path"].as_str().unwrap().contains(r"\\?\"));

    // --dbd accepts a directory and auto-selects <Table>.dbd, and coverage.rows has no off-by-one.
    let bounded = data(
        cwd,
        &[
            "data",
            "db2",
            "--file",
            "db2/Actor.db2",
            "--dbd",
            "dbd",
            "--limit",
            "1",
        ],
    );
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["rows"].as_array().unwrap().len(), 1);
    assert_eq!(bounded["coverage"]["rows"], 1);
    assert_eq!(bounded["hotfix_applied"], false);
    let hinted = cli(
        cwd,
        &[
            "data",
            "graph",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--table",
            "Actor",
            "--id",
            "2",
            "--columns",
            "AbsentField",
        ],
        0,
    );
    assert!(
        hinted["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hint| hint.as_str().unwrap().contains("AbsentField"))
    );

    let graph = data(
        cwd,
        &[
            "data",
            "graph",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--hotfix",
            "DBCache.bin",
            "--table",
            "Actor",
            "--id",
            "2",
        ],
    );
    assert_eq!(
        graph["entities"][0]["links"][0]["entities"][0]["fields"]["Value"],
        50
    );

    let query = "SELECT a.Flags, k.Value FROM effective.Actor a JOIN static.Kind k ON a.KindID = k.ID WHERE a.ID = 2";
    let sql = data(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--hotfix",
            "DBCache.bin",
            query,
        ],
    );
    assert_eq!(sql["rows"], json!([{"flags": 42, "value": 50}]));

    // With --hotfix, unqualified table names default to effective while explicit static.* stays static.
    let sql_default_eff = data(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--hotfix",
            "DBCache.bin",
            "SELECT Flags FROM Actor WHERE ID = 2",
        ],
    );
    assert_eq!(sql_default_eff["rows"], json!([{"flags": 42}]));
    let sql_explicit_diff = data(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--hotfix",
            "DBCache.bin",
            "SELECT s.Flags AS static_flags, e.Flags AS eff_flags FROM static.Actor s JOIN effective.Actor e ON s.ID = e.ID WHERE s.ID = 2",
        ],
    );
    assert_eq!(
        sql_explicit_diff["rows"],
        json!([{"static_flags": 1, "eff_flags": 42}])
    );

    // Missing --file must fail immediately with exit 3 before attempting any DBD download.
    let missing_db2 = cli(cwd, &["data", "db2", "--file", "nonexistent.db2"], 3);
    assert!(
        missing_db2["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--file nonexistent.db2"),
        "{missing_db2}"
    );
    let limited = cli(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "--memory-bytes",
            "1",
            "SELECT Flags FROM Actor",
        ],
        3,
    );
    assert!(
        limited["error"]["message"]
            .as_str()
            .unwrap()
            .contains("limit exceeded")
    );
    for (query, hint) in [
        ("SELECT Flagz FROM Actor", "Flags"),
        ("SELECT Flags FROM Actro", "actor"),
    ] {
        let invalid = cli(
            cwd,
            &["data", "sql", "--db2", "db2", "--dbd", "dbd", query],
            2,
        );
        assert!(
            invalid["hints"]
                .to_string()
                .to_lowercase()
                .contains(&hint.to_lowercase()),
            "{invalid}"
        );
    }
    let empty = data(
        cwd,
        &[
            "data",
            "sql",
            "--db2",
            "db2",
            "--dbd",
            "dbd",
            "SELECT Flags FROM Actor WHERE ID = 100",
        ],
    );
    assert_eq!(empty["rows"], json!([]));
}

#[test]
fn local_catalog_opens_only_tables_used_by_the_query() {
    let dir = fixture();
    let cwd = dir.path();
    fs::write(cwd.join("Actor.db2"), wdc(&[&[1, 5, 3]], 17)).unwrap();
    fs::write(cwd.join("Actor.dbd"), ACTOR).unwrap();
    fs::write(cwd.join("Kind.db2"), b"WDC3").unwrap();
    fs::write(cwd.join("Kind.dbd"), KIND).unwrap();
    let query = |sql, code| cli(cwd, &["data", "sql", "--db2", ".", "--dbd", ".", sql], code);
    assert_eq!(
        query("SELECT ID FROM Actor", 0)["data"]["rows"],
        json!([{"id":1}])
    );
    assert_eq!(
        query("SELECT * FROM meta.tables", 0)["data"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let direct = cli(
        cwd,
        &["data", "db2", "--file", "Kind.db2", "--dbd", "Kind.dbd"],
        4,
    );
    assert_eq!(query("SELECT * FROM Kind", 4)["error"], direct["error"]);
    assert_eq!(
        query("SELECT * FROM meta.gaps", 4)["error"],
        direct["error"]
    );
}

fn chunk(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    let mut result = tag.to_vec();
    result.extend((bytes.len() as u32).to_le_bytes());
    result.extend(bytes);
    if !bytes.len().is_multiple_of(2) {
        result.push(0);
    }
    result
}

#[test]
fn texture_and_vp9_exports_enforce_game_root() {
    let dir = fixture();
    let cwd = dir.path();
    let mut blp = vec![0; 152];
    blp[..4].copy_from_slice(b"BLP2");
    blp[8..12].copy_from_slice(&[3, 8, 0, 1]);
    for (offset, value) in [(4, 1), (12, 1), (16, 1), (20, 148), (84, 4)] {
        put(&mut blp, offset, value);
    }
    blp[148..].copy_from_slice(&[7, 80, 191, 255]);
    fs::write(cwd.join("badge.blp"), blp).unwrap();
    let sentinel = cwd.join("sentinel");
    let original = b"original asset sentinel";
    fs::write(&sentinel, original).unwrap();
    for name in ["badge.png", "badge.webp", "badge.rgba", "frame.vp9"] {
        fs::hard_link(&sentinel, cwd.join(name)).unwrap();
    }
    let texture = data(
        cwd,
        &[
            "asset",
            "export",
            "--file",
            "badge.blp",
            "--output",
            "badge.png",
        ],
    );
    assert_eq!(texture["kind"], "texture");
    assert_eq!(texture["width"], 1);
    assert!(
        fs::read(cwd.join("badge.png"))
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );

    for (format, path, prefix) in [
        ("webp", "badge.webp", b"RIFF".as_slice()),
        ("rgba", "badge.rgba", &[191, 80, 7, 255]),
    ] {
        data(
            cwd,
            &[
                "asset",
                "export",
                "--file",
                "badge.blp",
                "--format",
                format,
                "--output",
                path,
            ],
        );
        assert!(fs::read(cwd.join(path)).unwrap().starts_with(prefix));
    }

    fs::create_dir(cwd.join("WoW")).unwrap();
    fs::write(cwd.join("WoW/.build.info"), "").unwrap();
    cli(
        cwd,
        &[
            "asset",
            "export",
            "--file",
            "badge.blp",
            "--output",
            "WoW/badge.png",
        ],
        2,
    );
    assert!(!cwd.join("WoW/badge.png").exists());

    let mut format = [0; 40];
    put(&mut format, 4, 32);
    put(&mut format, 8, 16);
    format[16..20].copy_from_slice(b"VP90");
    let frame = chunk(b"00dc", b"frame");
    let media = chunk(b"LIST", &[b"movi", frame.as_slice()].concat());
    let movie = chunk(
        b"RIFF",
        &[
            b"AVI ",
            chunk(b"avih", &10_000_u32.to_le_bytes()).as_slice(),
            chunk(b"strf", &format).as_slice(),
            media.as_slice(),
        ]
        .concat(),
    );
    fs::write(cwd.join("movie.avi"), movie).unwrap();
    let video = data(
        cwd,
        &[
            "asset",
            "export",
            "--file",
            "movie.avi",
            "--format",
            "vp9",
            "--output",
            "frame.vp9",
        ],
    );
    assert_eq!(video["frame_count"], 1);
    assert_eq!(fs::read(cwd.join("frame.vp9")).unwrap(), b"frame");
    assert_eq!(fs::read(sentinel).unwrap(), original);
}

#[test]
fn doctor_checks_and_repairs_only_the_fake_installation() {
    let dir = fixture();
    let cwd = dir.path();
    let install = cwd.join("fake");
    fs::create_dir(&install).unwrap();
    let args = [
        "live",
        "doctor",
        "--installation",
        "fake",
        "--project-connection",
        "project",
    ];
    let report = data(cwd, &args);
    assert_eq!(report["addon_repaired"], false);
    assert_eq!(report["inventory"]["windows"], json!([]));
    assert!(!install.join("Interface").exists());

    let mut fix = args.to_vec();
    fix.push("--fix");
    let repair = data(cwd, &fix);
    assert_eq!(repair["addon_repaired"], true);
    assert_eq!(
        repair["repaired_slots"].as_array().unwrap().len(),
        usize::from(lychee_live::protocol::SLOT_COUNT)
    );
    let addons = install.join("Interface/AddOns");
    assert!(addons.join("Lychee Dev/.lycheedev-install.json").is_file());
    assert!(!cwd.join("project").exists());
    let after = data(cwd, &args);
    assert!(
        after["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["check"] == "addon" && check["severity"] == "ok")
    );
}

#[test]
fn build_info_resolves_an_alias_in_a_local_casc_manifest() {
    let dir = fixture();
    let cwd = dir.path();
    fs::create_dir_all(cwd.join("WoW/Data/data")).unwrap();
    fs::create_dir(cwd.join("WoW/_classic_")).unwrap();
    fs::write(
        cwd.join("WoW/.build.info"),
        "Branch|Active|Build Key|CDN Key|CDN Path|CDN Hosts|Version|Product\n\
         cn|1|11111111111111111111111111111111|22222222222222222222222222222222|tpr/wow|fixture.invalid|5.5.4.12345|wow_classic\n",
    ).unwrap();
    let mut index = vec![0; 40];
    put(&mut index, 0, 16);
    put(&mut index, 4, 0xA608F6F3);
    index[8..16].copy_from_slice(&[7, 0, 0, 0, 4, 5, 9, 30]);
    fs::write(cwd.join("WoW/Data/data/0000000000.idx"), index).unwrap();
    let info = data(
        cwd,
        &[
            "data",
            "build-info",
            "--client",
            "WoW/_classic_",
            "--product",
            "怀旧服",
        ],
    );
    assert_eq!(info["product"], "wow_classic");
    assert_eq!(info["product_id"], "classic");
    assert_eq!(info["version"], "5.5.4.12345");
    assert_eq!(info["build_key"], "11111111111111111111111111111111");
    assert_eq!(info["cdn_key"], "22222222222222222222222222222222");
    assert!(!info["client_root"].as_str().unwrap().contains(r"\\?\"));

    // Auto-infer --product from --client flavor subdirectory when --product is omitted.
    let inferred = data(cwd, &["data", "build-info", "--client", "WoW/_classic_"]);
    assert_eq!(inferred["product"], "wow_classic");
    assert_eq!(inferred["product_id"], "classic");
}

#[test]
fn journal_only_recovery_keeps_original_ticket_and_deadline_without_writes() {
    let dir = fixture();
    let cwd = dir.path();
    fs::create_dir(cwd.join("fake")).unwrap();
    fs::create_dir(cwd.join("project")).unwrap();
    let ticket = "12341234123412341234123412341234";
    let journal = json!({
        "connection": {
            "window": {"installation": cwd.join("fake"), "executable": cwd.join("fake/Wow.exe"), "pid": 1, "creation_time": 1, "hwnd": 1},
            "runtime": "11111111111111111111111111111111",
            "owner": "22222222222222222222222222222222",
            "fence": 1, "guid": "Fixture", "build": "12345"
        },
        "entries": {
            (ticket): {
                "ticket": ticket, "deadline_millis": 6789, "state": "uncertain",
                "receipt": null, "reason": null, "cleanup_error": null,
                "request_digest": "fixture", "slot": null
            }
        },
        "ack_ticket": null
    }).to_string();
    let path = cwd.join("project/journal.json");
    fs::write(&path, &journal).unwrap();
    fs::create_dir(cwd.join("other")).unwrap();
    let arguments = [
        "live",
        "recover",
        "--project-connection",
        "project",
        "--ticket",
        ticket,
        "--journal-only",
        "--installation",
    ];
    let wrong = cli(cwd, &[&arguments[..], &["other"]].concat(), 2);
    assert!(
        wrong["error"]["message"]
            .as_str()
            .unwrap()
            .contains("different --installation")
    );
    let matching = cli(cwd, &[&arguments[..], &["./fake"]].concat(), 6);
    assert_eq!(matching["data"]["entry"]["ticket"], ticket);
    for action in ["doctor", "reload"] {
        let wrong = cli(
            cwd,
            &[
                "live",
                action,
                "--installation",
                "other",
                "--project-connection",
                "project",
            ],
            2,
        );
        assert!(
            wrong["error"]["message"]
                .as_str()
                .unwrap()
                .contains("different --installation")
        );
    }
    let report = cli(
        cwd,
        &[
            "live",
            "recover",
            "--project-connection",
            "project",
            "--ticket",
            ticket,
            "--journal-only",
        ],
        6,
    );
    assert_eq!(report["data"]["entry"]["ticket"], ticket);
    assert_eq!(report["data"]["entry"]["deadline_millis"], 6789);
    assert_eq!(report["data"]["entry"]["state"], "uncertain");
    assert_eq!(fs::read_to_string(path).unwrap(), journal);
    assert_eq!(fs::read_dir(cwd.join("project")).unwrap().count(), 1);
}

#[test]
fn sql_requires_distinct_output_names() {
    let dir = fixture();
    let cwd = dir.path();
    fs::create_dir(cwd.join("db2")).unwrap();
    fs::create_dir(cwd.join("dbd")).unwrap();
    for (table, value) in [("A", 50), ("B", 60)] {
        fs::write(
            cwd.join(format!("db2/{table}.db2")),
            wdc(&[&[1, value]], 18),
        )
        .unwrap();
        fs::write(cwd.join(format!("dbd/{table}.dbd")), KIND).unwrap();
    }
    let args = ["data", "sql", "--db2", "db2", "--dbd", "dbd"];
    let distinct = data(
        cwd,
        &[
            args.as_slice(),
            &["SELECT A.Value AS left_value, B.Value AS right_value FROM A JOIN B ON A.ID=B.ID"],
        ]
        .concat(),
    );
    assert_eq!(
        distinct["rows"],
        json!([{"left_value": 50, "right_value": 60}])
    );
    let duplicate = cli(
        cwd,
        &[
            args.as_slice(),
            &["SELECT A.Value, B.Value FROM A JOIN B ON A.ID=B.ID"],
        ]
        .concat(),
        2,
    );
    assert!(
        duplicate["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|hint| hint.as_str().unwrap().contains("AS"))
    );
}

#[test]
fn journal_only_recovery_requires_completion_evidence() {
    check_journal_entry(json!({"state": "done"}), 4);
}

#[test]
fn journal_only_recovery_reports_failed_lua() {
    check_journal_entry(
        json!({
            "state": "done",
            "receipt": {
                "head": {
                    "runtime": "11111111111111111111111111111111",
                    "owner": "22222222222222222222222222222222",
                    "fence": 1, "ticket": RECOVERY_TICKET, "state": "reported"
                },
                "report": {"ok": false}
            }
        }),
        5,
    );
}

#[test]
fn journal_only_not_sent_preserves_would_block_exit() {
    check_journal_entry(
        json!({
            "state": "not_sent", "reason": "INPUT stale or blocked", "not_sent_code": "pending"
        }),
        6,
    );
}

const RECOVERY_TICKET: &str = "12341234123412341234123412341234";

fn check_journal_entry(overrides: serde_json::Value, code: i32) {
    let dir = fixture();
    fs::create_dir(dir.path().join("game")).unwrap();
    let mut entry =
        json!({"ticket": RECOVERY_TICKET, "deadline_millis": 6789, "request_digest": "fixture"});
    entry
        .as_object_mut()
        .unwrap()
        .extend(overrides.as_object().unwrap().clone());
    let journal = json!({
        "connection": {
            "window": {"installation": dir.path().join("game"), "executable": dir.path().join("game/Wow.exe"), "pid": 1, "creation_time": 1, "hwnd": 1},
            "runtime": "11111111111111111111111111111111",
            "owner": "22222222222222222222222222222222",
            "fence": 1, "guid": "Fixture", "build": "12345"
        },
        "entries": {(RECOVERY_TICKET): entry}
    });
    let project = dir.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("journal.json"), journal.to_string()).unwrap();
    let result = cli(
        dir.path(),
        &[
            "live",
            "recover",
            "--project-connection",
            "project",
            "--ticket",
            RECOVERY_TICKET,
            "--journal-only",
        ],
        code,
    );
    assert_eq!(result["data"]["entry"]["ticket"], RECOVERY_TICKET);
}

#[test]
fn source_dir_build_addon_query_listfile_positional_and_graph_hint_work_offline() {
    let dir = fixture();
    let cwd = dir.path();
    let addon = cwd.join("SampleAddon");
    fs::create_dir_all(&addon).unwrap();
    fs::write(
        addon.join("SampleAddon.toc"),
        "## Interface: 120105\nCore.lua\n",
    )
    .unwrap();
    fs::write(
        addon.join("Core.lua"),
        "SampleAddon = {}\nfunction SampleAddon:Greet(name)\n  return name\nend\nSampleAddon:Greet('hi')\n",
    )
    .unwrap();

    // 1. source build --dir builds a valid snapshot without Git.
    let built = data(
        cwd,
        &[
            "source",
            "build",
            "--dir",
            "SampleAddon",
            "--output",
            "sample.lycsrc",
        ],
    );
    assert_eq!(built["commit"].as_str().unwrap().len(), 64);
    assert_eq!(built["coverage"]["lua_files"], 1);
    assert_eq!(built["coverage"]["toc_files"], 1);

    // A different valid archive and a truncated one must both be repaired on the next query.
    let commit = built["commit"].as_str().unwrap();
    let cache = cwd.join(".test-cache/snapshots");
    fs::create_dir_all(&cache).unwrap();
    let cached = cache.join(format!("dir-{commit}.lycsrc"));
    fs::create_dir(cwd.join("other-addon")).unwrap();
    fs::write(cwd.join("other-addon/file.lua"), "Other = 1").unwrap();
    data(
        cwd,
        &[
            "source",
            "build",
            "--dir",
            "other-addon",
            "--output",
            "other.lycsrc",
        ],
    );
    for damaged in [fs::read(cwd.join("other.lycsrc")).unwrap(), vec![0; 4]] {
        fs::write(&cached, damaged).unwrap();
        data(
            cwd,
            &["source", "query", "--addon", "SampleAddon", "SampleAddon"],
        );
        assert_eq!(
            lychee_source::index::SnapshotFile::open(&cached)
                .unwrap()
                .commit(),
            commit
        );
    }

    // 2. source query & context --addon <local_dir> work directly.
    let queried = data(
        cwd,
        &["source", "query", "--addon", "SampleAddon", "SampleAddon"],
    );
    assert!(
        queried["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "SampleAddon.Greet"),
        "{queried}"
    );
    let ctx = data(
        cwd,
        &[
            "source",
            "context",
            "--addon",
            "SampleAddon",
            "SampleAddon.Greet",
        ],
    );
    assert!(!ctx["declarations"].as_array().unwrap().is_empty(), "{ctx}");

    // 3. data listfile accepts optional positional [QUERY] and rejects both positional + --query.
    fs::write(
        cwd.join("list.csv"),
        "100;dbfilesclient/spellname.db2\n200;interface/icons/inv_sword.blp\n",
    )
    .unwrap();
    let listed = data(
        cwd,
        &["data", "listfile", "--file", "list.csv", "spellname"],
    );
    assert_eq!(listed["entries"].as_array().unwrap().len(), 1);
    assert_eq!(listed["entries"][0]["id"], 100);
    cli(
        cwd,
        &[
            "data",
            "listfile",
            "--file",
            "list.csv",
            "--query",
            "spellname",
            "other",
        ],
        2,
    );

    // 4. data graph missing --id/--search hint includes both --id and --search examples.
    let missing = cli(cwd, &["data", "graph", "--table", "ChrClasses"], 2);
    let hints = missing["hints"].to_string();
    assert!(hints.contains("--id"), "{missing}");
    assert!(hints.contains("--search"), "{missing}");
}

#[test]
fn source_context_builtin_typedefs_and_chained_aci_contracts() {
    let dir = fixture();
    let cwd = dir.path();
    let src = cwd.join("wow-src");
    fs::create_dir_all(src.join("Interface/AddOns/Blizzard_APIDocumentationGenerated")).unwrap();
    fs::create_dir_all(src.join("Interface/AddOns/Blizzard_FrameXMLUtil")).unwrap();
    fs::create_dir_all(src.join("Interface/AddOns/Blizzard_Menu")).unwrap();
    fs::write(
        src.join("Interface/AddOns/Blizzard_APIDocumentationGenerated/UnitAuraDocumentation.lua"),
        r#"APIDocumentation:AddDocumentationTable({
            Namespace = "C_UnitAuras",
            Functions = {
                {
                    Name = "GetAuraDataByIndex",
                    Type = "Function",
                    Arguments = {
                        { Name = "unit", Type = "UnitTokenRestrictedForAddOns", Nilable = false },
                        { Name = "index", Type = "luaIndex", Nilable = false },
                    },
                    Returns = {
                        { Name = "aura", Type = "AuraData", Nilable = true },
                    },
                },
            },
            Tables = {
                {
                    Name = "UnitAuraUpdateInfo",
                    Type = "Structure",
                    Fields = {
                        { Name = "addedAuras", Type = "table", InnerType = "AuraData", Nilable = true },
                    },
                },
                {
                    Name = "BagIndex",
                    Type = "Enumeration",
                    Fields = {
                        { Name = "Backpack", Type = "BagIndex", EnumValue = 0 },
                    },
                },
            },
        })"#,
    )
    .unwrap();
    fs::write(
        src.join("Interface/AddOns/Blizzard_FrameXMLUtil/EditModeAuraDataProvider.lua"),
        "local editModeAuraDataProvider = {\n  GetAuraDataBySlot = function() return nil end,\n}\n",
    )
    .unwrap();
    fs::write(
        src.join("Interface/AddOns/Blizzard_Menu/Menu.lua"),
        "MenuTemplates = {}\nfunction MenuTemplates.CreateCheckbox() end\nMenuUtil = {}\nfunction MenuUtil.CreateCheckbox() end\n",
    )
    .unwrap();

    let snap = cwd.join("fixture.lycsrc");
    let snap_str = snap.to_str().unwrap();
    data(
        cwd,
        &[
            "source",
            "build",
            "--dir",
            src.to_str().unwrap(),
            "--output",
            snap_str,
        ],
    );

    // 1. Chained query: GetAuraDataByIndex -> AuraData builtin typedef exact match.
    let fn_ctx = data(
        cwd,
        &[
            "source",
            "context",
            "C_UnitAuras.GetAuraDataByIndex",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(fn_ctx["resolution"], "exact");
    let aura_from_fn = fn_ctx["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "AuraData")
        .expect("AuraData in types")
        .clone();

    let aura_ctx = data(
        cwd,
        &[
            "source",
            "context",
            "AuraData",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(aura_ctx["resolution"], "exact");
    assert_eq!(aura_ctx["name"], "AuraData");
    assert!(aura_ctx.get("candidates").is_none());
    assert_eq!(aura_ctx["signatures"][0], aura_from_fn);

    // 2. `source query AuraData --topic api` returns exact builtin typedef hit first.
    let queried = data(
        cwd,
        &[
            "source",
            "query",
            "AuraData",
            "--topic",
            "api",
            "--snapshot",
            snap_str,
            "--limit",
            "5",
        ],
    );
    assert_eq!(queried["items"][0]["name"], "AuraData");
    assert_eq!(queried["items"][0]["layer"], "exact");
    assert_eq!(queried["items"][0]["kind"], "structure");
    assert_eq!(queried["items"][0]["path"], "<builtin>");

    // 3. Valid alias vs invalid alias.
    let enum_ok = data(
        cwd,
        &[
            "source",
            "context",
            "Enum.BagIndex.Backpack",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(enum_ok["resolution"], "alias");
    assert_eq!(enum_ok["name"], "BagIndex");

    let enum_bad = data(
        cwd,
        &[
            "source",
            "context",
            "Enum.UnitAuraUpdateInfo",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(enum_bad["resolution"], "not_found");
    assert_eq!(enum_bad["name"], "Enum.UnitAuraUpdateInfo");
    assert!(enum_bad["signatures"].as_array().unwrap().is_empty());

    // 4. Ambiguous and fuzzy candidates never masquerade as exact hits.
    let amb = data(
        cwd,
        &[
            "source",
            "context",
            "CreateCheckbox",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(amb["resolution"], "ambiguous");
    assert_eq!(amb["name"], "CreateCheckbox");
    assert_eq!(amb["candidates"].as_array().unwrap().len(), 2);
    assert!(
        amb["declarations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["layer"] == "declaration")
    );

    let fuzzy = data(
        cwd,
        &[
            "source",
            "context",
            "Aura",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(fuzzy["resolution"], "fuzzy");
    assert_eq!(fuzzy["name"], "Aura");
    assert!(!fuzzy["candidates"].as_array().unwrap().is_empty());
    assert!(
        fuzzy["declarations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["layer"] == "declaration")
    );

    // 5. Truly missing symbol.
    let missing = data(
        cwd,
        &[
            "source",
            "context",
            "CompletelyMissing999",
            "--snapshot",
            snap_str,
            "--examples",
            "0",
        ],
    );
    assert_eq!(missing["resolution"], "not_found");
    assert_eq!(missing["name"], "CompletelyMissing999");
    assert!(missing["signatures"].as_array().unwrap().is_empty());
    assert!(missing["declarations"].as_array().unwrap().is_empty());
    assert!(missing.get("candidates").is_none());

    // 6. Virtual `<builtin>` inspect returns exit 2 with actionable hint; real file inspect works.
    let virtual_err = cli(
        cwd,
        &["source", "inspect", "<builtin>", "--snapshot", snap_str],
        2,
    );
    assert!(
        virtual_err["hints"].to_string().contains("source context"),
        "{virtual_err}"
    );
    let real_path = fn_ctx["declarations"][0]["path"].as_str().unwrap();
    let inspected = data(
        cwd,
        &[
            "source",
            "inspect",
            real_path,
            "--snapshot",
            snap_str,
            "--first",
            "1",
            "--last",
            "5",
        ],
    );
    assert_eq!(inspected["first_line"], 1);
    assert!(!inspected["lines"].as_array().unwrap().is_empty());

    // 7. Empty `source refs` explains open-world coverage boundary.
    let aura_refs = data(cwd, &["source", "refs", "AuraData", "--snapshot", snap_str]);
    assert!(aura_refs["items"].as_array().unwrap().is_empty());
    assert!(
        aura_refs["notes"].to_string().contains("builtin structure"),
        "{aura_refs}"
    );
}

#[test]
fn daemon_read_only_blocks_network_and_cache_writes_on_empty_cache() {
    use std::io::Read;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    let dir = fixture();
    let root = dir.path();
    let home = root.join(".test-home");
    let cache = root.join(".test-cache");
    let runtime = root.join(".test-runtime");
    fs::create_dir_all(&runtime).unwrap();
    let sample_csv = root.join("sample.csv");
    fs::write(&sample_csv, "123;dbfilesclient/spellname.db2\n").unwrap();
    let actor_db2 = root.join("Actor.db2");
    fs::write(&actor_db2, wdc(&[&[1, 5, 3]], 17)).unwrap();

    // Local counting HTTP proxy that rejects immediately with 403 Forbidden (zero internet access).
    // Any outbound network attempt from the daemon or fallback CLI increments `network_attempts`.
    let proxy_listener =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let proxy_port = proxy_listener.local_addr().unwrap().port();
    proxy_listener.set_nonblocking(true).unwrap();
    let network_attempts = Arc::new(AtomicUsize::new(0));
    let proxy_stop = Arc::new(AtomicBool::new(false));
    let attempts_bg = Arc::clone(&network_attempts);
    let stop_bg = Arc::clone(&proxy_stop);
    let proxy_thread = std::thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match proxy_listener.accept() {
                Ok((mut conn, _)) => {
                    attempts_bg.fetch_add(1, Ordering::SeqCst);
                    let _ = conn.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut buf = [0u8; 512];
                    let _ = conn.read(&mut buf);
                    let _ = conn.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
                    let _ = conn.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    let proxy_url = format!("http://127.0.0.1:{proxy_port}");

    // Spawn the real daemon process directly with an isolated runtime directory and empty cache.
    // Unset LYCHEEDEV_OFFLINE / LYCHEEDEV_TACT_KEYS / LYCHEEDEV_LISTFILE so ONLY the daemon's
    // internal read-only enforcement can block network downloads and derived cache writes.
    let child = Command::new(env!("CARGO_BIN_EXE_lycheedev"))
        .current_dir(root)
        .env("LYCHEEDEV_DAEMON_SERVE", "1")
        .env("LYCHEEDEV_DAEMON_IDLE_SECS", "15")
        .env("LYCHEEDEV_HOME", &home)
        .env("LYCHEEDEV_CACHE_DIR", &cache)
        .env("LYCHEEDEV_WOW_ROOT", "")
        .env("LYCHEEDEV_SOURCE_MIRROR", "")
        .env("LOCALAPPDATA", &runtime)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("HTTPS_PROXY", &proxy_url)
        .env("HTTP_PROXY", &proxy_url)
        .env_remove("LYCHEEDEV_OFFLINE")
        .env_remove("LYCHEEDEV_TACT_KEYS")
        .env_remove("LYCHEEDEV_LISTFILE")
        .env_remove("LYCHEEDEV_NO_DAEMON")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    struct CleanupGuard {
        child: std::process::Child,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }
    let _guard = CleanupGuard {
        child,
        stop: proxy_stop,
        thread: Some(proxy_thread),
    };

    // Wait for the daemon to publish its descriptor in the isolated runtime directory.
    let runtime_dir = runtime.join("lycheedev-runtime");
    let deadline = Instant::now() + Duration::from_secs(5);
    let (desc_path, desc): (std::path::PathBuf, serde_json::Value) = loop {
        if let Ok(entries) = fs::read_dir(&runtime_dir) {
            let found = entries.flatten().find_map(|entry| {
                let path = entry.path();
                let name = path.file_name()?.to_str()?;
                if name.starts_with("daemon-") && name.ends_with(".json") {
                    let raw = fs::read(&path).ok()?;
                    let parsed = serde_json::from_slice::<serde_json::Value>(&raw).ok()?;
                    Some((path, parsed))
                } else {
                    None
                }
            });
            if let Some(d) = found {
                break d;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for daemon descriptor in {}",
            runtime_dir.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    let port = desc["port"].as_u64().unwrap() as u16;
    let token = desc["token"].as_str().unwrap().to_owned();
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    // Send raw framed RPC requests directly over the daemon TCP socket (zero possibility of
    // silent local fallback).
    let mut rpc = |args: &[&str]| -> (u8, serde_json::Value) {
        let mut full_args = vec!["lycheedev"];
        full_args.extend_from_slice(args);
        let req = json!({
            "token": token,
            "cwd": root,
            "args": full_args,
        });
        let payload = serde_json::to_vec(&req).unwrap();
        stream
            .write_all(&(payload.len() as u32).to_le_bytes())
            .unwrap();
        stream.write_all(&payload).unwrap();
        stream.flush().unwrap();

        let mut hdr = [0u8; 5];
        stream.read_exact(&mut hdr).unwrap();
        let code = hdr[0];
        let out_len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
        let mut stdout = vec![0u8; out_len];
        stream.read_exact(&mut stdout).unwrap();
        let mut err_len_buf = [0u8; 4];
        stream.read_exact(&mut err_len_buf).unwrap();
        let err_len = u32::from_le_bytes(err_len_buf) as usize;
        let mut stderr = vec![0u8; err_len];
        stream.read_exact(&mut stderr).unwrap();
        assert!(
            stderr.is_empty(),
            "unexpected daemon stderr: {}",
            String::from_utf8_lossy(&stderr)
        );
        (code, serde_json::from_slice(&stdout).unwrap())
    };

    // 1. Live RPC health check on empty cache.
    let (code, status_json) = rpc(&["cache", "status"]);
    assert_eq!(code, 0, "{status_json}");
    assert_eq!(status_json["data"]["files"], 0);

    // 2. Managed listfile query on empty cache must fail offline without network or cache writes.
    let (code, missing_json) = rpc(&["data", "listfile", "--extension", "db2", "spell"]);
    assert_eq!(code, 3, "{missing_json}");
    assert!(
        missing_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("offline cache entry (LYCHEEDEV_OFFLINE)"),
        "{missing_json}"
    );
    assert!(!cache.exists(), "daemon created cache dir on listfile miss");

    // 3. Explicit --file listfile query must succeed purely in memory without writing derived v5 indexes.
    let (code, local_json) = rpc(&[
        "data",
        "listfile",
        "--file",
        sample_csv.to_str().unwrap(),
        "--extension",
        "db2",
        "spell",
    ]);
    assert_eq!(code, 0, "{local_json}");
    assert_eq!(local_json["data"]["entries"][0]["id"], 123);
    assert!(
        !cache.exists(),
        "daemon wrote derived listfile index into empty cache"
    );

    // 4. Local WDC5 DB2 without --dbd on empty cache must hit managed DBD lookup, fail offline
    //    with zero network attempts and zero cache files created.
    let (code, missing_dbd_json) = rpc(&["data", "db2", "--file", actor_db2.to_str().unwrap()]);
    assert_eq!(code, 3, "{missing_dbd_json}");
    assert!(
        missing_dbd_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("offline cache entry (LYCHEEDEV_OFFLINE)"),
        "{missing_dbd_json}"
    );
    assert!(
        !cache.exists(),
        "daemon created cache files on db2 DBD miss"
    );
    assert!(!home.exists(), "daemon created home dir on read-only query");
    assert_eq!(
        network_attempts.load(Ordering::SeqCst),
        0,
        "daemon attempted outbound network access on empty cache"
    );

    // 5. Stale cached managed DBD (layout mismatch) over raw TCP must signal layout refresh
    //    without making network requests or modifying the cached DBD.
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(cache.join("dbd")).unwrap();
    let stale_dbd = ACTOR.replace("LAYOUT AABBCCDD", "LAYOUT 11223344");
    let cached_dbd_path = cache.join("dbd/Actor.dbd");
    fs::write(&cached_dbd_path, &stale_dbd).unwrap();
    let (code, stale_json) = rpc(&["data", "db2", "--file", actor_db2.to_str().unwrap()]);
    assert_eq!(code, 3, "{stale_json}");
    assert!(
        stale_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("managed DBD layout refresh required"),
        "{stale_json}"
    );
    assert_eq!(fs::read_to_string(&cached_dbd_path).unwrap(), stale_dbd);
    assert_eq!(
        network_attempts.load(Ordering::SeqCst),
        0,
        "daemon attempted outbound network access on stale DBD layout"
    );

    // Close the raw persistent TCP test connection before invoking the normal CLI entry point
    // so the single-threaded daemon accept loop immediately services the CLI connection.
    drop(rpc);
    drop(stream);

    // Interpose a transparent loopback TCP tap in front of the SAME running daemon so we prove
    // the normal CLI entry point actually delivered the Actor.db2 RPC to the daemon, received the
    // read-only layout-refresh sentinel while network_attempts == 0, and ONLY THEN fell back to
    // direct HTTP refresh.
    let tap_listener =
        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let tap_port = tap_listener.local_addr().unwrap().port();
    tap_listener.set_nonblocking(true).unwrap();
    let mut tapped_desc = desc.clone();
    tapped_desc["port"] = json!(tap_port);
    fs::write(&desc_path, serde_json::to_vec(&tapped_desc).unwrap()).unwrap();

    let daemon_hits = Arc::new(AtomicUsize::new(0));
    let saw_actor_req = Arc::new(AtomicBool::new(false));
    let daemon_replied_refresh = Arc::new(AtomicBool::new(false));
    let zero_net_before_fallback = Arc::new(AtomicBool::new(false));
    let tap_stop = Arc::new(AtomicBool::new(false));
    let hits_bg = Arc::clone(&daemon_hits);
    let actor_bg = Arc::clone(&saw_actor_req);
    let refresh_bg = Arc::clone(&daemon_replied_refresh);
    let net_before_bg = Arc::clone(&zero_net_before_fallback);
    let net_for_tap = Arc::clone(&network_attempts);
    let tap_stop_bg = Arc::clone(&tap_stop);
    let tap_thread = std::thread::spawn(move || {
        let mut client_conn = loop {
            match tap_listener.accept() {
                Ok((conn, _)) => break conn,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if tap_stop_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return,
            }
        };
        let _ = client_conn.set_nonblocking(false);
        let _ = client_conn.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = client_conn.set_write_timeout(Some(Duration::from_secs(2)));
        hits_bg.fetch_add(1, Ordering::SeqCst);
        let mut len_buf = [0u8; 4];
        if client_conn.read_exact(&mut len_buf).is_err() {
            return;
        }
        let req_len = u32::from_le_bytes(len_buf) as usize;
        let mut req_payload = vec![0u8; req_len];
        if client_conn.read_exact(&mut req_payload).is_err() {
            return;
        }
        if String::from_utf8_lossy(&req_payload).contains("Actor.db2") {
            actor_bg.store(true, Ordering::SeqCst);
        }
        let Ok(mut daemon_conn) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
            return;
        };
        let _ = daemon_conn.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = daemon_conn.set_write_timeout(Some(Duration::from_secs(2)));
        if daemon_conn.write_all(&len_buf).is_err()
            || daemon_conn.write_all(&req_payload).is_err()
            || daemon_conn.flush().is_err()
        {
            return;
        }
        let mut resp_hdr = [0u8; 5];
        if daemon_conn.read_exact(&mut resp_hdr).is_err() {
            return;
        }
        let out_len =
            u32::from_le_bytes([resp_hdr[1], resp_hdr[2], resp_hdr[3], resp_hdr[4]]) as usize;
        let mut resp_out = vec![0u8; out_len];
        if daemon_conn.read_exact(&mut resp_out).is_err() {
            return;
        }
        let mut err_len_buf = [0u8; 4];
        if daemon_conn.read_exact(&mut err_len_buf).is_err() {
            return;
        }
        let err_len = u32::from_le_bytes(err_len_buf) as usize;
        let mut resp_err = vec![0u8; err_len];
        if daemon_conn.read_exact(&mut resp_err).is_err() {
            return;
        }
        if resp_hdr[0] == 3
            && String::from_utf8_lossy(&resp_out).contains("managed DBD layout refresh required")
        {
            refresh_bg.store(true, Ordering::SeqCst);
        }
        if net_for_tap.load(Ordering::SeqCst) == 0 {
            net_before_bg.store(true, Ordering::SeqCst);
        }
        let _ = client_conn.write_all(&resp_hdr);
        let _ = client_conn.write_all(&resp_out);
        let _ = client_conn.write_all(&err_len_buf);
        let _ = client_conn.write_all(&resp_err);
        let _ = client_conn.flush();
    });

    // 6. Normal online CLI entry point hitting the SAME running daemon with the stale DBD
    //    must contact the daemon first, receive the layout-refresh sentinel, and automatically
    //    fall back to direct execution to attempt the DBD refresh over HTTP.
    let cli_fallback = Command::new(env!("CARGO_BIN_EXE_lycheedev"))
        .current_dir(root)
        .env("LYCHEEDEV_HOME", &home)
        .env("LYCHEEDEV_CACHE_DIR", &cache)
        .env("LYCHEEDEV_WOW_ROOT", "")
        .env("LYCHEEDEV_SOURCE_MIRROR", "")
        .env("LOCALAPPDATA", &runtime)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("HTTPS_PROXY", &proxy_url)
        .env("HTTP_PROXY", &proxy_url)
        .env_remove("LYCHEEDEV_OFFLINE")
        .env_remove("LYCHEEDEV_TACT_KEYS")
        .env_remove("LYCHEEDEV_LISTFILE")
        .env_remove("LYCHEEDEV_NO_DAEMON")
        .env_remove("LYCHEEDEV_DAEMON")
        .args(["data", "db2", "--file", actor_db2.to_str().unwrap()])
        .output()
        .unwrap();
    tap_stop.store(true, Ordering::Relaxed);
    tap_thread.join().unwrap();
    let cli_json: serde_json::Value = serde_json::from_slice(&cli_fallback.stdout).unwrap();
    assert_eq!(
        daemon_hits.load(Ordering::SeqCst),
        1,
        "normal CLI bypassed the running daemon instead of contacting it first"
    );
    assert!(
        saw_actor_req.load(Ordering::SeqCst),
        "daemon tap did not observe the Actor.db2 request from the CLI"
    );
    assert!(
        daemon_replied_refresh.load(Ordering::SeqCst),
        "daemon did not return the managed DBD layout refresh sentinel to the CLI"
    );
    assert!(
        zero_net_before_fallback.load(Ordering::SeqCst),
        "network attempt occurred before the daemon returned the fallback sentinel"
    );
    assert_eq!(
        cli_fallback.status.code(),
        Some(5),
        "expected HTTP refresh attempt via direct fallback (exit 5), got: {cli_json}"
    );
    assert!(
        network_attempts.load(Ordering::SeqCst) >= 1,
        "normal CLI entry point did not fall back to direct DBD refresh"
    );
}
