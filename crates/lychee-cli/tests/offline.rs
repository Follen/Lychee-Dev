mod common;

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use common::{cli, data, fixture};
use serde_json::json;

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
            &first,
            "--output",
            "old.index",
        ],
    );
    assert_eq!(old["commit"], first);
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
    let bounded = data(
        cwd,
        &[
            "data",
            "db2",
            "--file",
            "db2/Actor.db2",
            "--dbd",
            "dbd/Actor.dbd",
            "--limit",
            "1",
        ],
    );
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["rows"].as_array().unwrap().len(), 1);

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
    assert_eq!(info["version"], "5.5.4.12345");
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
    fs::write(dir.path().join("journal.json"), journal.to_string()).unwrap();
    let result = cli(
        dir.path(),
        &[
            "live",
            "recover",
            "--project-connection",
            ".",
            "--ticket",
            RECOVERY_TICKET,
            "--journal-only",
        ],
        code,
    );
    assert_eq!(result["data"]["entry"]["ticket"], RECOVERY_TICKET);
}
