use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lychee_core::ProductCatalog;
use serde_json::Value;

const BINARY: &str = env!("CARGO_BIN_EXE_lycheedev");

fn invoke(args: &[&str]) -> Output {
    Command::new(BINARY).args(args).output().unwrap()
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
        "data",
        "describe",
        "live",
        "products",
        "source",
        "source query",
    ];
    if cfg!(feature = "publish") {
        expected.insert(5, "publish");
    }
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
        assert_eq!(detail["command"]["mutating"], false);
        for key in ["input_schema", "output_schema"] {
            assert!(detail[key].is_object(), "{path} {key}");
            jsonschema::meta::validate(&detail[key])
                .unwrap_or_else(|error| panic!("{path} {key}: {error}"));
        }
        let output = jsonschema::validator_for(&detail["output_schema"]).unwrap();
        let examples = detail["examples"].as_array().unwrap();
        assert_eq!(examples.len(), 2);
        for example in examples {
            let example = example.as_str().unwrap();
            let args: Vec<_> = example
                .strip_prefix("lycheedev ")
                .unwrap()
                .split_whitespace()
                .collect();
            let expected_exit = if !detail["command"]["implemented"].as_bool().unwrap()
                && !args.contains(&"--help")
            {
                3
            } else {
                0
            };
            if args.contains(&"--help") {
                assert!(invoke(&args).status.success(), "{example}");
            } else {
                output
                    .validate(&envelope(&args, expected_exit))
                    .unwrap_or_else(|error| panic!("{example}: {error}"));
            }
        }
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
        (&["describe", "source", "qery"][..], "source query"),
        (&["products", "--resolv", "titan"][..], "--resolve"),
        (&["products", "--hlep"][..], "--help"),
        (&["products", "--resolve", "wlkk"][..], "product"),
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
}

#[test]
fn release_version_matches_binary() {
    let version: Value =
        serde_json::from_str(&fs::read_to_string(root().join("release/version.json")).unwrap())
            .unwrap();
    let output = invoke(&["--version"]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("lycheedev {}", version["version"].as_str().unwrap())
    );
}
