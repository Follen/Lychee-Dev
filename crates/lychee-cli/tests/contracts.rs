use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lychee_core::ProductCatalog;
use serde_json::Value;

const BINARY: &str = env!("CARGO_BIN_EXE_lycheedev");

#[test]
fn legacy_directory_paths_are_absent() {
    fn check(dir: &Path) {
        let legacy = concat!(".", "lycheedev");
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                check(&entry.path());
                continue;
            }
            let bytes = fs::read(entry.path()).unwrap();
            let Ok(content) = std::str::from_utf8(&bytes) else {
                continue;
            };
            for (line, raw) in content.lines().enumerate() {
                let normalized = raw.replace('\\', "/");
                let test_file = entry.path().components().any(|p| p.as_os_str() == "tests");
                if test_file && raw.contains("assert!(!") && raw.contains(".exists()") {
                    continue;
                }
                for (offset, _) in normalized.match_indices(legacy) {
                    let tail = &normalized[offset + legacy.len()..];
                    if tail.starts_with("-install.json") {
                        continue;
                    }
                    assert!(
                        !tail.is_empty() && !tail.starts_with(['/', '"', '\'', '\x60']),
                        "legacy directory in {}:{}: {}",
                        entry.path().display(),
                        line + 1,
                        raw
                    );
                }
            }
        }
    }
    for dir in ["crates", "skills"] {
        check(&root().join(dir));
    }
}

#[test]
fn release_profile_matches_unwind_requirement() {
    let sql = fs::read_to_string(root().join("crates/lychee-data/src/sql.rs")).unwrap();
    if sql.contains("catch_unwind") {
        let cargo = fs::read_to_string(root().join("Cargo.toml")).unwrap();
        let release = cargo
            .split_once("[profile.release]")
            .map(|(_, tail)| tail.split_once("\n[").map_or(tail, |(sec, _)| sec))
            .unwrap_or_default();
        assert!(
            !release.contains("panic = \"abort\""),
            "Cargo.toml [profile.release] cannot use panic = \"abort\" while sql.rs relies on catch_unwind"
        );
    }
}

#[test]
fn core_storage_paths_avoid_expect() {
    let source = fs::read_to_string(root().join("crates/lychee-core/src/path.rs")).unwrap();
    let prod = source
        .split_once("#[cfg(test)]")
        .map_or(source.as_str(), |(head, _)| head);
    assert!(
        !prod.contains(".expect("),
        "crates/lychee-core/src/path.rs production code must return io::Result instead of .expect()"
    );
}

fn invoke(args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(BINARY)
        .env("LYCHEEDEV_HOME", home.path())
        .env("LYCHEEDEV_CACHE_DIR", home.path().join("cache"))
        .env("LYCHEEDEV_WOW_ROOT", "")
        .env("LYCHEEDEV_SOURCE_MIRROR", "")
        .env("LYCHEEDEV_TACT_KEYS", "")
        .env("LYCHEEDEV_OFFLINE", "1")
        .args(args)
        .output()
        .unwrap()
}

fn envelope(args: &[&str], exit: i32) -> Value {
    let output = invoke(args);
    assert_eq!(output.status.code(), Some(exit), "{args:?}: {output:?}");
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    let value: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
    assert_eq!(value["schema"], "lycheedev.result.v2");
    assert_eq!(value["ok"], exit == 0);
    assert_eq!(value["exit_code"], exit);
    value
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn skill_product_table_matches_catalog() {
    let skill = fs::read_to_string(root().join("skills/lycheedev/SKILL.md")).unwrap();
    let (_, table) = skill.split_once("<!-- product-aliases:start -->").unwrap();
    let (table, _) = table.split_once("<!-- product-aliases:end -->").unwrap();
    let mut rows = table.trim().lines();
    assert_eq!(rows.next().map(str::trim), Some("| Product | Aliases |"));
    assert_eq!(rows.next().map(str::trim), Some("| --- | --- |"));
    assert_eq!(ProductCatalog::ALL.products.len(), 6);
    for product in ProductCatalog::ALL.products {
        let cells: Vec<_> = rows
            .next()
            .unwrap()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        let [id, aliases] = cells.as_slice() else {
            panic!("expected a product code and aliases, got {cells:?}");
        };
        assert_eq!(id.trim_matches('`'), product.id.as_str());
        let aliases: Vec<_> = aliases
            .split(',')
            .map(|alias| alias.trim().trim_matches('`'))
            .collect();
        assert_eq!(aliases, product.aliases);
    }
    assert!(rows.next().is_none(), "unexpected product row");
}

#[test]
fn addon_tocs_and_client_gate_align_with_product_catalog() {
    let parse_toc_interfaces = |rel: &str| -> Vec<u32> {
        let content = fs::read_to_string(root().join(rel)).unwrap();
        let line = content
            .lines()
            .find(|line| line.starts_with("## Interface:"))
            .unwrap_or_else(|| panic!("missing ## Interface in {rel}"));
        line.trim_start_matches("## Interface:")
            .split(',')
            .map(|item| item.trim().parse::<u32>().unwrap())
            .collect()
    };
    let addon_ifaces = parse_toc_interfaces("addon/Lychee Dev.toc");
    let slot_ifaces = parse_toc_interfaces("crates/lychee-live/src/slot.toc.in");
    assert_eq!(
        addon_ifaces, slot_ifaces,
        "addon/Lychee Dev.toc and slot.toc.in must declare identical ## Interface lists"
    );
    let gate = fs::read_to_string(root().join("addon/Core/ClientGate.lua")).unwrap();
    for product in ProductCatalog::ALL.products {
        let (min, max) = product.id.interface_range();
        for &iface in product.interfaces {
            assert!(
                product.id.matches_interface(iface),
                "{:?} interface {iface} outside range {min}..={max}",
                product.id
            );
            assert!(
                addon_ifaces.contains(&iface),
                "{:?} interface {iface} missing from addon/Lychee Dev.toc",
                product.id
            );
        }
        let expected_band = format!("product = \"{}\"", product.id.as_str());
        let line = gate
            .lines()
            .find(|line| line.contains(&expected_band))
            .unwrap_or_else(|| panic!("missing {:?} in ClientGate.lua", product.id));
        assert!(
            line.contains(&format!("minInterface = {min}"))
                && line.contains(&format!("maxInterface = {max}")),
            "ClientGate.lua range mismatch for {:?}: {line}",
            product.id
        );
    }
}

#[test]
fn source_selectors_and_cdn_pins_are_described_like_cli_arguments() {
    use serde_json::json;
    for leaf in [
        "sync",
        "build",
        "query",
        "inspect",
        "refs",
        "context",
        "validate",
        "export-defs",
    ] {
        let detail = envelope(&["describe", "source", leaf], 0);
        assert!(detail["data"]["input_schema"]["properties"]["ref"].is_object());
        assert!(
            detail["data"]["cli_args"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["flag"] == "--ref")
        );
    }
    let diff = envelope(&["describe", "source", "diff"], 0);
    let schema = jsonschema::validator_for(&diff["data"]["input_schema"]).unwrap();
    assert!(schema.is_valid(&json!({"before_ref":"live","after_product":"ptr"})));
    assert!(!schema.is_valid(&json!({"before_ref":"live","before":"a","after_ref":"ptr"})));
    let detail = envelope(&["describe", "data", "build-info"], 0);
    let schema = jsonschema::validator_for(&detail["data"]["input_schema"]).unwrap();
    let key = "1234567890abcdef1234567890abcdef";
    assert!(
        schema.is_valid(&json!({"cdn":"us","cdn_product":"wowt","build_key":key,"cdn_key":key}))
    );
    for bad in [
        json!({"cdn_product":"wowt"}),
        json!({"cdn":"us","cdn_product":"wow/t"}),
        json!({"cdn":"us","build_key":key}),
        json!({"build_key":key,"cdn_key":key}),
        json!({"cdn":"us","build_key":key,"cdn_key":"bad"}),
        json!({"client":".","cdn":"us","build_key":key,"cdn_key":key}),
    ] {
        assert!(!schema.is_valid(&bad), "{bad}");
    }
    let asset = envelope(&["describe", "asset", "export"], 0);
    assert!(
        asset["data"]["cli_args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "path" && a["flag"] == "--path")
    );
    assert!(asset["data"]["input_schema"]["$defs"]["AssetFormat"]["description"].is_string());
    let sql = envelope(&["describe", "data", "sql"], 0);
    assert!(
        sql["data"]["cli_args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "text" && a["required"] == true)
    );
}

#[test]
fn all_commands_have_valid_schemas() {
    let summary = envelope(&["describe"], 0);
    let commands = summary["data"]["commands"].as_array().unwrap();
    let mut paths: Vec<_> = commands
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    let mut expected = vec![
        "asset",
        "asset export",
        "cache",
        "cache clean",
        "cache prune",
        "cache status",
        "data",
        "data build-info",
        "data db2",
        "data graph",
        "data listfile",
        "data online-hotfix",
        "data sql",
        "describe",
        "live",
        "live doctor",
        "live exec",
        "live recover",
        "live reload",
        "live status",
        "products",
        "source",
        "source build",
        "source context",
        "source diff",
        "source export-defs",
        "source inspect",
        "source query",
        "source refs",
        "source sync",
        "source validate",
    ];
    if cfg!(feature = "publish") {
        expected.extend([
            "publish",
            "publish auth-list",
            "publish auth-login",
            "publish auth-logout",
            "publish auth-status",
            "publish backup-pack",
            "publish catalog",
            "publish delete",
            "publish plan",
            "publish preflight",
            "publish run",
            "publish status",
            "publish sweep",
        ]);
    }
    if cfg!(feature = "emulate") {
        expected.extend([
            "emulate",
            "emulate apply",
            "emulate import",
            "emulate inspect",
            "emulate prepare",
            "emulate run",
            "emulate screenshot",
            "emulate start",
            "emulate stop",
            "emulate visual-diff",
        ]);
    }
    expected.sort_unstable();
    assert_eq!(paths, expected);
    assert_eq!(summary["data"]["products"].as_array().unwrap().len(), 6);
    let listed = envelope(&["products"], 0);
    let listed_ids: Vec<_> = listed["data"]["products"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    let catalog_ids: Vec<_> = ProductCatalog::ALL
        .products
        .iter()
        .map(|product| product.id.as_str())
        .collect();
    assert_eq!(listed_ids, catalog_ids);
    let codes: Vec<_> = summary["data"]["exit_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["code"].as_u64().unwrap())
        .collect();
    assert_eq!(codes, [0, 2, 3, 4, 5, 6, 7, 8]);

    for path in paths {
        let args: Vec<_> = std::iter::once("describe")
            .chain(path.split_whitespace())
            .collect();
        let response = envelope(&args, 0);
        let detail = &response["data"];
        assert_eq!(detail["command"]["path"], path);
        assert_eq!(detail["command"]["implemented"], true);
        assert_eq!(
            detail["command"]["mutating"],
            matches!(
                path,
                "asset export"
                    | "cache clean"
                    | "cache prune"
                    | "live doctor"
                    | "live exec"
                    | "live reload"
                    | "source build"
                    | "source export-defs"
                    | "source sync"
                    | "publish auth-login"
                    | "publish auth-logout"
                    | "publish backup-pack"
                    | "publish delete"
                    | "publish run"
                    | "publish status"
                    | "publish sweep"
                    | "emulate prepare"
                    | "emulate start"
                    | "emulate apply"
                    | "emulate screenshot"
                    | "emulate visual-diff"
                    | "emulate stop"
            )
        );
        // Every CLI argument must have a non-empty description.
        let cli_args = detail["cli_args"].as_array().unwrap();
        for arg in cli_args {
            let desc = arg["description"].as_str().unwrap_or_default();
            assert!(
                !desc.trim().is_empty(),
                "blank description on {path} arg {:?}",
                arg["name"]
            );
        }
        for key in ["input_schema", "output_schema"] {
            assert!(detail[key].is_object(), "{path} {key}");
            jsonschema::meta::validate(&detail[key])
                .unwrap_or_else(|error| panic!("{path} {key}: {error}"));
        }
        if let Some(files) = detail["file_schemas"].as_object() {
            for (name, schema) in files {
                jsonschema::meta::validate(schema)
                    .unwrap_or_else(|error| panic!("{path} {name}: {error}"));
            }
        }
        let full_args: Vec<_> = ["describe", "--full"]
            .into_iter()
            .chain(path.split_whitespace())
            .collect();
        let full_response = envelope(&full_args, 0);
        let full_output_schema = &full_response["data"]["output_schema"];
        jsonschema::meta::validate(full_output_schema)
            .unwrap_or_else(|error| panic!("{path} --full output_schema: {error}"));

        let compact_validator = jsonschema::validator_for(&detail["output_schema"]).unwrap();
        let full_validator = jsonschema::validator_for(full_output_schema).unwrap();
        let examples = detail["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 2);
        assert!(examples.iter().all(|example| {
            let text = example.as_str().unwrap();
            text.starts_with(&format!("lycheedev {path}")) && !text.contains("--help")
        }));
        let mut args: Vec<_> = path.split_whitespace().collect();
        if args.len() == 1 {
            let sample = envelope(&args, 0);
            compact_validator.validate(&sample).unwrap();
            full_validator.validate(&sample).unwrap();
        }
        args.push("--help");
        assert!(invoke(&args).status.success(), "{args:?}");
    }
}

#[test]
fn minimal_md_gate() {
    fn walk(directory: &Path, root: &Path, paths: &mut Vec<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                if !matches!(
                    relative.as_str(),
                    ".agents/skills" | ".git" | "target" | ".tmp"
                ) {
                    walk(&path, root, paths);
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                paths.push(relative);
            }
        }
    }

    let root = root();
    let mut paths = Vec::new();
    walk(&root, &root, &mut paths);
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["AGENTS.md", "README.md", "skills/lycheedev/SKILL.md"]
    );
}

#[test]
fn command_and_product_errors_use_envelopes() {
    for (args, hint) in [
        (&["prodcts"][..], "products"),
        (&["doctor"][..], "live doctor"),
        (&["live", "doctr"][..], "doctor"),
        (&["asset", "export", "--outpt", "path"][..], "--output"),
        (&["describe", "source", "qery"][..], "source query"),
        (&["products", "--resolv", "titan"][..], "--resolve"),
        (&["products", "--resolve", "wlkk"][..], "titan"),
        (&["products", "--resolve", "国服时光服"][..], "泰坦重铸"),
        (
            &[
                "source",
                "validate",
                "--addon",
                "A",
                "--interface",
                "12.1.5",
            ][..],
            "120105",
        ),
        (
            &["data", "graph", "--table", "A", "--id", "1", "--depth", "4"][..],
            "1 and 3",
        ),
        (&["data", "sql", "--text", "SELECT 1"][..], "positional"),
        (&["data", "build-info", "--cdn", "cn"][..], "--cdn=cn"),
    ] {
        let response = envelope(args, 2);
        assert!(response["data"].is_null());
        assert!(response["error"]["message"].is_string());
        assert!(
            response["hints"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry.as_str().unwrap().contains(hint)),
            "{args:?}: {response}"
        );
    }

    // --help must never appear in flag typo suggestions, and unrelated queries must not dump 3 guesses.
    let help_typo = envelope(&["products", "--hlep"], 2);
    assert!(
        !help_typo["hints"].to_string().contains("--help"),
        "{help_typo}"
    );
    let unrelated = envelope(&["products", "--resolve", "xyz123"], 2);
    assert!(
        !unrelated["hints"].to_string().contains("Did you mean"),
        "{unrelated}"
    );
    assert!(
        unrelated["hints"]
            .to_string()
            .contains("lycheedev products"),
        "{unrelated}"
    );
}

#[cfg(not(feature = "publish"))]
#[test]
fn publishing_is_absent_without_its_feature() {
    envelope(&["publish"], 2);
    envelope(&["describe", "publish"], 2);
}

#[test]
fn release_version_matches_binary() {
    let version: Value =
        serde_json::from_str(&fs::read_to_string(root().join("release/version.json")).unwrap())
            .unwrap();
    let expected = version["version"].as_str().unwrap();
    let output = invoke(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("lycheedev {expected}")
    );

    let channel: Value =
        serde_json::from_str(&fs::read_to_string(root().join("release/npm-channel.json")).unwrap())
            .unwrap();
    assert_eq!(
        channel["version"].as_str(),
        Some(expected),
        "release/npm-channel.json version must match release/version.json ({expected})"
    );

    let pkg: Value = serde_json::from_str(
        &fs::read_to_string(root().join("packages/npm/lycheedev/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        pkg["version"].as_str(),
        Some(expected),
        "packages/npm/lycheedev/package.json version must match release/version.json ({expected})"
    );
    assert_ne!(
        pkg["private"].as_bool(),
        Some(true),
        "packages/npm/lycheedev/package.json must remain publishable (private != true)"
    );

    let pkg_lock: Value = serde_json::from_str(
        &fs::read_to_string(root().join("packages/npm/lycheedev/package-lock.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        pkg_lock["version"].as_str(),
        Some(expected),
        "packages/npm/lycheedev/package-lock.json version must match release/version.json ({expected})"
    );
    assert_eq!(
        pkg_lock["packages"][""]["version"].as_str(),
        Some(expected),
        "packages/npm/lycheedev/package-lock.json root package version must match release/version.json ({expected})"
    );

    let cargo = fs::read_to_string(root().join("Cargo.toml")).unwrap();
    assert!(
        cargo
            .lines()
            .any(|line| line.trim() == format!("version = \"{expected}\"")),
        "Cargo.toml workspace version must match release/version.json ({expected})"
    );

    let toc = fs::read_to_string(root().join("addon/Lychee Dev.toc")).unwrap();
    assert!(
        toc.lines()
            .any(|line| line.trim() == format!("## Version: {expected}")),
        "addon/Lychee Dev.toc ## Version must match release/version.json ({expected})"
    );

    let runtime = fs::read_to_string(root().join("addon/Core/Runtime.lua")).unwrap();
    assert!(
        runtime
            .lines()
            .any(|line| line.trim() == format!("ns.Release = \"{expected}\"")),
        "addon/Core/Runtime.lua ns.Release must match release/version.json ({expected})"
    );
}

#[test]
fn input_schemas_enforce_argument_groups() {
    use serde_json::json;

    let cases = [
        (
            "data online-hotfix",
            vec![
                (
                    json!({"build":"71346","product":"retail"}),
                    vec!["--build", "71346", "--product", "retail"],
                    false,
                ),
                (
                    json!({"build":"71346","client":"wow"}),
                    vec!["--build", "71346", "--client", "wow"],
                    false,
                ),
                (
                    json!({"build":"71346","cdn":"us"}),
                    vec!["--build", "71346", "--cdn"],
                    false,
                ),
                (
                    json!({"client":"wow","cdn":"us"}),
                    vec!["--client", "wow", "--cdn=us"],
                    false,
                ),
                (
                    json!({"table":"A","table_pos":"A"}),
                    vec!["A", "--table", "A"],
                    false,
                ),
                (json!({"decode":true}), vec!["--decode"], false),
                (json!({"dbd":"a.dbd"}), vec!["--dbd", "a.dbd"], false),
                (json!({"pages":0}), vec!["--pages", "0"], false),
                (json!({"pages":21}), vec!["--pages", "21"], false),
                (json!({"page":0}), vec!["--page", "0"], false),
                (
                    json!({"table_pos":"A","decode":true}),
                    vec!["A", "--decode"],
                    true,
                ),
                (
                    json!({"table":"A","dbd":"A.dbd"}),
                    vec!["--table", "A", "--dbd", "A.dbd"],
                    true,
                ),
            ],
        ),
        (
            "source build",
            vec![
                (
                    json!({"repo":"missing.git","output":"index"}),
                    vec!["--repo", "missing.git", "--output", "index"],
                    false,
                ),
                (
                    json!({"repo":"missing.git","output":"index","commit":"abc","product":"retail"}),
                    vec![
                        "--repo",
                        "missing.git",
                        "--output",
                        "index",
                        "--commit",
                        "abc",
                        "--product",
                        "retail",
                    ],
                    false,
                ),
                (
                    json!({"repo":"missing.git","output":"index","commit":"abc"}),
                    vec![
                        "--repo",
                        "missing.git",
                        "--output",
                        "index",
                        "--commit",
                        "abc",
                    ],
                    true,
                ),
                (
                    json!({"dir":"missing-dir","output":"index"}),
                    vec!["--dir", "missing-dir", "--output", "index"],
                    true,
                ),
                (
                    json!({"dir":"missing-dir","repo":"missing.git","output":"index"}),
                    vec![
                        "--dir",
                        "missing-dir",
                        "--repo",
                        "missing.git",
                        "--output",
                        "index",
                    ],
                    false,
                ),
                (
                    json!({"dir":"missing-dir","product":"retail","output":"index"}),
                    vec![
                        "--dir",
                        "missing-dir",
                        "--product",
                        "retail",
                        "--output",
                        "index",
                    ],
                    false,
                ),
            ],
        ),
        (
            "source diff",
            vec![
                (
                    json!({"before": "a.index"}),
                    vec!["--before", "a.index"],
                    false,
                ),
                (
                    json!({"before": "a.index", "before_product": "retail", "after": "b.index"}),
                    vec![
                        "--before",
                        "a.index",
                        "--before-product",
                        "retail",
                        "--after",
                        "b.index",
                    ],
                    false,
                ),
                (
                    json!({"before": "a.index", "after": "b.index"}),
                    vec!["--before", "a.index", "--after", "b.index"],
                    true,
                ),
            ],
        ),
        (
            "asset export",
            vec![
                (
                    json!({"output":"badge.png","file":"missing.blp","format":"png","frame":0}),
                    vec![
                        "--output",
                        "badge.png",
                        "--file",
                        "missing.blp",
                        "--format",
                        "png",
                        "--frame",
                        "0",
                    ],
                    false,
                ),
                (
                    json!({"output":"frame.vp9","file":"missing.avi","frame":0}),
                    vec![
                        "--output",
                        "frame.vp9",
                        "--file",
                        "missing.avi",
                        "--frame",
                        "0",
                    ],
                    true,
                ),
                (
                    json!({"output":"badge.png"}),
                    vec!["--output", "badge.png"],
                    false,
                ),
                (
                    json!({"output":"badge.png","file":"missing.blp","file_id":1}),
                    vec![
                        "--output",
                        "badge.png",
                        "--file",
                        "missing.blp",
                        "--file-id",
                        "1",
                    ],
                    false,
                ),
                (
                    json!({"output":"badge.png","file_id":1,"client":"missing-client"}),
                    vec![
                        "--output",
                        "badge.png",
                        "--file-id",
                        "1",
                        "--client",
                        "missing-client",
                    ],
                    true,
                ),
            ],
        ),
        (
            "data sql",
            vec![
                (
                    json!({"db2": "missing.db2"}),
                    vec!["--db2", "missing.db2"],
                    false,
                ),
                (
                    json!({"dbd":"missing.dbd","text":"SELECT 1","db2":"missing.db2"}),
                    vec!["--dbd", "missing.dbd", "--db2", "missing.db2", "SELECT 1"],
                    true,
                ),
            ],
        ),
        (
            "data graph",
            vec![
                (
                    json!({"dbd":"missing.dbd","db2":"missing.db2","table":"A"}),
                    vec![
                        "--dbd",
                        "missing.dbd",
                        "--db2",
                        "missing.db2",
                        "--table",
                        "A",
                    ],
                    false,
                ),
                (
                    json!({"dbd":"missing.dbd","db2":"missing.db2","table":"A","id":1,"search":"A"}),
                    vec![
                        "--dbd",
                        "missing.dbd",
                        "--db2",
                        "missing.db2",
                        "--table",
                        "A",
                        "--id",
                        "1",
                        "--search",
                        "A",
                    ],
                    false,
                ),
                (
                    json!({"dbd":"missing.dbd","db2":"missing.db2","table":"A","id":1}),
                    vec![
                        "--dbd",
                        "missing.dbd",
                        "--db2",
                        "missing.db2",
                        "--table",
                        "A",
                        "--id",
                        "1",
                    ],
                    true,
                ),
            ],
        ),
        (
            "live doctor",
            vec![(json!({"fix":true}), vec!["--fix"], false)],
        ),
    ];
    for (path, cases) in cases {
        let words: Vec<_> = path.split_whitespace().collect();
        let response = envelope(&[&["describe"], words.as_slice()].concat(), 0);
        let validator = jsonschema::validator_for(&response["data"]["input_schema"]).unwrap();
        for (input, flags, valid) in cases {
            assert_eq!(validator.is_valid(&input), valid, "{path}: {input}");
            let output = invoke(&[words.as_slice(), flags.as_slice()].concat());
            assert_eq!(
                output.status.code() != Some(2),
                valid,
                "{path}: {flags:?} {output:?}"
            );
        }
    }
}

fn source_files(path: PathBuf) -> Vec<PathBuf> {
    let mut pending = vec![path];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                pending.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    files
}

#[test]
fn emulate_c_api_is_rust_typed_per_family_with_zero_lua_files() {
    let files = source_files(root().join("crates/lychee-emulate/src/c_api"));
    let count = |suffix: &str| {
        files
            .iter()
            .filter(|p| {
                p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(suffix))
            })
            .count()
    };
    assert_eq!(count("lua"), 0);
    assert!(count("rs") >= 150);
}

#[test]
fn emulate_legacy_wow_runtime_is_permanently_absent() {
    let src = root().join("crates/lychee-emulate/src");
    assert!(!src.join("wow_runtime.lua").exists());
    for path in source_files(src) {
        let text = fs::read_to_string(&path).unwrap();
        for marker in [
            "attachCatalogTracker",
            ".__lychee_id",
            "SessionCore",
            "FrameNode",
        ] {
            assert!(
                !text.contains(marker),
                "{} contains {marker}",
                path.display()
            );
        }
    }
}

#[test]
fn emulate_zero_catch_unwind_and_forbidden_crates() {
    for name in ["lychee-lua-vm", "lychee-emulate", "lychee-emulate-win"] {
        for path in source_files(root().join("crates").join(name).join("src")) {
            if path.extension().is_some_and(|ext| ext == "rs") {
                assert!(
                    !fs::read_to_string(&path).unwrap().contains("catch_unwind"),
                    "{}",
                    path.display()
                );
            }
        }
    }
    fn check(table: &toml::Table, path: &Path) {
        for (key, value) in table {
            if let Some(t) = value.as_table() {
                if matches!(
                    key.as_str(),
                    "dependencies" | "dev-dependencies" | "build-dependencies"
                ) {
                    for (alias, spec) in t {
                        let name = spec
                            .get("package")
                            .and_then(toml::Value::as_str)
                            .unwrap_or(alias);
                        assert!(
                            !matches!(name, "iced" | "wgpu" | "cosmic-text")
                                && !name.starts_with("sim-data"),
                            "{} depends on {name}",
                            path.display()
                        );
                    }
                } else {
                    check(t, path);
                }
            }
        }
    }
    let mut manifests = vec![root().join("Cargo.toml")];
    manifests.extend(
        source_files(root().join("crates"))
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|f| f == "Cargo.toml")),
    );
    for path in manifests {
        check(
            &fs::read_to_string(&path)
                .unwrap()
                .parse::<toml::Table>()
                .unwrap(),
            &path,
        );
    }
}

#[test]
fn emulate_crates_never_depend_on_lychee_live_or_enter_daemon() {
    for rel in [
        "crates/lychee-lua-vm/Cargo.toml",
        "crates/lychee-emulate/Cargo.toml",
        "crates/lychee-emulate-win/Cargo.toml",
    ] {
        let toml = fs::read_to_string(root().join(rel)).unwrap();
        assert!(
            !toml.contains("lychee-live"),
            "{rel} must never depend on lychee-live"
        );
    }
    let daemon = fs::read_to_string(root().join("crates/lychee-cli/src/daemon.rs")).unwrap();
    assert!(
        !daemon.contains("\"emulate\""),
        "emulate commands must never be proxied through the read-only daemon"
    );
}

#[cfg(feature = "emulate")]
#[test]
fn emulate_action_catalog_covers_every_schema_discriminator_offline() {
    use std::collections::BTreeSet;
    let result = envelope(&["emulate", "inspect", "--kind", "actions"], 0);
    let catalog = &result["data"]["payload"];
    let schema = &catalog["schema"];
    let validator = jsonschema::validator_for(schema).unwrap();
    let mut listed = BTreeSet::new();
    for examples in catalog["categories"].as_object().unwrap().values() {
        for example in examples.as_array().unwrap() {
            assert!(validator.is_valid(example), "{example}");
            let action: lychee_emulate::AdminAction =
                serde_json::from_value(example.clone()).unwrap();
            assert!(
                listed.insert(
                    serde_json::to_value(action).unwrap()["op"]
                        .as_str()
                        .unwrap()
                        .to_owned()
                )
            );
        }
    }
    let defined: BTreeSet<_> = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| {
            variant["properties"]["op"]["const"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(listed, defined);
    for op in [
        "set_unit_identity",
        "spawn_nameplate",
        "start_cast",
        "set_group",
        "set_secrecy",
    ] {
        assert!(defined.contains(op));
    }
}

#[cfg(feature = "emulate")]
#[test]
fn emulate_describe_exposes_wtf_workbench_and_scenarios() {
    for leaf in ["start", "run"] {
        let result = envelope(&["describe", "emulate", leaf], 0);
        let detail = &result["data"];
        let args = detail["cli_args"].as_array().unwrap();
        let flag = |name: &str| args.iter().find(|arg| arg["flag"] == name).unwrap();
        for name in [
            "--import-wtf",
            "--wtf-account",
            "--wtf-character",
            "--saved-vars",
        ] {
            flag(name);
            assert!(!detail["input_schema"]["properties"][name[2..].replace('-', "_")].is_null());
        }
        if leaf == "start" {
            flag("--fstack");
            flag("--audio");
            flag("--scenario");
            assert_eq!(
                detail["input_schema"]["$defs"]["ScenarioChoice"]["enum"],
                serde_json::json!(["none", "combat-demo", "party-demo", "raid-demo"])
            );
        } else {
            assert!(
                flag("--actions-json")["description"]
                    .as_str()
                    .unwrap()
                    .contains("inspect --kind actions")
            );
        }
    }
}

#[cfg(feature = "emulate")]
#[test]
fn emulate_wtf_import_reads_both_scopes_and_preserves_source() {
    use std::{collections::BTreeMap, time::SystemTime};
    fn tree(dir: &Path) -> BTreeMap<PathBuf, (SystemTime, Option<Vec<u8>>)> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                files.extend(tree(&path));
            }
            let bytes = path.is_file().then(|| fs::read(&path).unwrap());
            let modified = fs::metadata(&path).unwrap().modified().unwrap();
            files.insert(path, (modified, bytes));
        }
        files
    }
    let temp = tempfile::tempdir().unwrap();
    let wtf = temp.path().join("WTF");
    let acct = wtf.join("Account/Demo");
    let toon = acct.join("Realm/Hero/SavedVariables");
    let store = temp.path().join("sandbox");
    for dir in [&acct.join("SavedVariables"), &toon, &store] {
        fs::create_dir_all(dir).unwrap();
    }
    let addon = temp.path().join("Probe");
    fs::create_dir(&addon).unwrap();
    fs::write(addon.join("Probe.toc"),"## Interface: 120000\n## SavedVariables: AccountDB\n## SavedVariablesPerCharacter: HeroDB\n").unwrap();
    fs::write(
        acct.join("SavedVariables/Probe.lua"),
        "AccountDB = 'account'",
    )
    .unwrap();
    fs::write(toon.join("Probe.lua"), "HeroDB = 'hero'").unwrap();
    fs::write(store.join("Probe.lua"), "AccountDB = 'sandbox'").unwrap();
    let before = tree(&wtf);
    for (extra, expected) in [
        (vec![], "account\thero"),
        (
            vec!["--saved-vars", store.to_str().unwrap()],
            "sandbox\thero",
        ),
    ] {
        let mut args = vec![
            "emulate",
            "run",
            "--blizzard-ui",
            "minimal",
            "--addon",
            addon.to_str().unwrap(),
            "--import-wtf",
            wtf.to_str().unwrap(),
            "--wtf-account",
            "Demo",
            "--wtf-character",
            "Realm/Hero",
            "--eval",
            "AccountDB, HeroDB",
        ];
        args.extend(extra);
        assert_eq!(envelope(&args, 0)["data"]["eval_result"], expected);
        assert_eq!(before, tree(&wtf));
    }
}

#[cfg(feature = "emulate")]
#[test]
fn emulate_run_is_non_mutating_stdout_only_and_tags_emulated_evidence() {
    let desc = envelope(&["describe", "emulate", "run"], 0);
    assert_eq!(desc["data"]["command"]["mutating"], false);

    let home = tempfile::tempdir().unwrap();
    let cache = home.path().join("cache");
    let store = tempfile::tempdir().unwrap();
    let account = store.path().join("Lychee Dev.lua");
    let seed = "LycheeToolkitDB = { schema = 1, contractProbe = 'from disk' }\n";
    fs::write(&account, seed).unwrap();
    let addon = root().join("addon");
    let output = Command::new(BINARY)
        .env("LYCHEEDEV_HOME", home.path())
        .env("LYCHEEDEV_CACHE_DIR", &cache)
        .env("LYCHEEDEV_WOW_ROOT", "")
        .env("LYCHEEDEV_OFFLINE", "1")
        .args([
            "emulate",
            "run",
            "--addon",
            addon.to_str().unwrap(),
            "--saved-vars",
            store.path().to_str().unwrap(),
            "--actions-json",
            r#"[{"op":"eval_addon_lua","code":"assert(LycheeToolkitDB.contractProbe=='from disk'); LycheeToolkitDB.contractProbe='memory'; ReloadUI()"}]"#,
            "--slash",
            "/dev",
            "--eval",
            "type(A_Admin), LycheeToolkitDB.contractProbe",
            "--viewport",
            "2560x1440",
            "--ui-scale",
            "1.0",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let val: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(val["data"]["evidence_kind"], "emulated");
    assert_eq!(val["data"]["eval_result"], "nil\tmemory");
    assert_eq!(fs::read_to_string(account).unwrap(), seed);
    assert_eq!(fs::read_dir(store.path()).unwrap().count(), 1);
    assert_eq!(val["data"]["lua_errors"].as_array().unwrap().len(), 0);
    assert_eq!(
        fs::read_dir(home.path()).unwrap().count(),
        0,
        "emulate run must write zero files to LYCHEEDEV_HOME"
    );
    assert!(!cache.exists(), "emulate run must not create cache dir");
}

#[cfg(all(
    feature = "emulate-render",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
#[test]
fn emulate_e2e_session_lifecycle_2560x1440_screenshot_and_visual_diff() {
    let home = tempfile::tempdir().unwrap();
    let out_dir = tempfile::tempdir().unwrap();
    let addon = root().join("addon");
    let run_cli = |args: &[&str]| -> Output {
        Command::new(BINARY)
            .env("LYCHEEDEV_HOME", home.path())
            .env("LYCHEEDEV_CACHE_DIR", home.path().join("cache"))
            .env("LYCHEEDEV_WOW_ROOT", "")
            .env("LYCHEEDEV_OFFLINE", "1")
            .args(args)
            .output()
            .unwrap()
    };

    // 1. Start detached session, apply idempotent transaction, verify replay + conflict, inspect, screenshot, stop.
    let sid = format!("e2e_{}", std::process::id());
    let store = out_dir.path().join("saved");
    let started = run_cli(&[
        "emulate",
        "start",
        "--session",
        &sid,
        "--addon",
        addon.to_str().unwrap(),
        "--saved-vars",
        store.to_str().unwrap(),
        "--viewport",
        "2560x1440",
        "--ui-scale",
        "1.0",
    ]);
    assert_eq!(started.status.code(), Some(0), "{started:?}");
    let start_json: Value = serde_json::from_slice(&started.stdout).unwrap();
    assert_eq!(start_json["data"]["evidence_kind"], "emulated");

    let apply1 = run_cli(&[
        "emulate",
        "apply",
        "--session",
        &sid,
        "--request-id",
        "req-open",
        "--if-revision",
        "0",
        "--slash",
        "/dev",
        "--eval",
        "LycheeDevInternal.Workbench.ShowPage('events')",
    ]);
    assert_eq!(apply1.status.code(), Some(0), "{apply1:?}");
    let apply1_json: Value = serde_json::from_slice(&apply1.stdout).unwrap();
    assert_eq!(apply1_json["data"]["journal_revision"], 1);
    assert_eq!(apply1_json["data"]["eval_result"], "true");

    // Exact retry with same request_id + if_revision returns identical cached receipt (AtMostOnceCommit).
    let replay = run_cli(&[
        "emulate",
        "apply",
        "--session",
        &sid,
        "--request-id",
        "req-open",
        "--if-revision",
        "0",
        "--slash",
        "/dev",
        "--eval",
        "LycheeDevInternal.Workbench.ShowPage('events')",
    ]);
    assert_eq!(replay.status.code(), Some(0), "{replay:?}");
    let replay_json: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay_json["data"]["journal_revision"], 1);

    // Stale if_revision with a new request_id is rejected (StaleRevisionRejected).
    let stale = run_cli(&[
        "emulate",
        "apply",
        "--session",
        &sid,
        "--request-id",
        "req-stale",
        "--if-revision",
        "0",
        "--eval",
        "1+1",
    ]);
    assert_eq!(stale.status.code(), Some(4), "{stale:?}");

    // Render two 2560x1440 WARP screenshots and verify atomic PNG + manifest + visual-diff.
    let ref_png = out_dir.path().join("ref.png");
    let cand_png = out_dir.path().join("cand.png");
    let shot1 = run_cli(&[
        "emulate",
        "screenshot",
        "--session",
        &sid,
        "--adapter",
        "warp",
        "--out",
        ref_png.to_str().unwrap(),
    ]);
    assert_eq!(shot1.status.code(), Some(0), "{shot1:?}");
    let shot2 = run_cli(&[
        "emulate",
        "screenshot",
        "--session",
        &sid,
        "--adapter",
        "warp",
        "--out",
        cand_png.to_str().unwrap(),
    ]);
    assert_eq!(shot2.status.code(), Some(0), "{shot2:?}");
    let s1: Value = serde_json::from_slice(&shot1.stdout).unwrap();
    let s2: Value = serde_json::from_slice(&shot2.stdout).unwrap();
    assert_eq!(
        s1["data"]["manifest"]["viewport"],
        serde_json::json!([2560, 1440])
    );
    assert_eq!(
        s1["data"]["manifest"]["pixel_sha256"],
        s2["data"]["manifest"]["pixel_sha256"]
    );

    let heatmap = out_dir.path().join("diff.png");
    let diff = run_cli(&[
        "emulate",
        "visual-diff",
        "--reference",
        ref_png.to_str().unwrap(),
        "--candidate",
        cand_png.to_str().unwrap(),
        "--heatmap",
        heatmap.to_str().unwrap(),
    ]);
    assert_eq!(diff.status.code(), Some(0), "{diff:?}");
    let diff_json: Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert_eq!(diff_json["data"]["comparable"], true);
    assert_eq!(diff_json["data"]["passed"], true);
    assert!(heatmap.is_file());

    let reload = run_cli(&[
        "emulate",
        "apply",
        "--session",
        &sid,
        "--request-id",
        "persist-reload",
        "--eval",
        "LycheeToolkitDB.contractProbe='reload-marker'; ReloadUI()",
    ]);
    assert_eq!(reload.status.code(), Some(0), "{reload:?}");
    let account = store.join("Lychee Dev.lua");
    assert!(
        fs::read_to_string(&account)
            .unwrap()
            .contains("reload-marker")
    );
    let change = run_cli(&[
        "emulate",
        "apply",
        "--session",
        &sid,
        "--request-id",
        "persist-stop",
        "--eval",
        "LycheeToolkitDB.contractProbe='shutdown-marker'",
    ]);
    assert_eq!(change.status.code(), Some(0), "{change:?}");
    // A successful stop acknowledges that the latest state reached disk.
    let stopped = run_cli(&["emulate", "stop", "--session", &sid]);
    assert_eq!(stopped.status.code(), Some(0), "{stopped:?}");
    assert!(
        fs::read_to_string(account)
            .unwrap()
            .contains("shutdown-marker")
    );
}
