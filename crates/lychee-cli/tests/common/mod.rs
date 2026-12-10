use std::{fs, path::Path, process::Command};

use serde_json::Value;
use tempfile::TempDir;

pub fn fixture() -> TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tmp");
    fs::create_dir_all(&parent).unwrap();
    tempfile::Builder::new()
        .prefix("cli-test-")
        .tempdir_in(parent)
        .unwrap()
}

pub fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lycheedev"));
    command
        .current_dir(root)
        .env("LYCHEEDEV_HOME", root.join(".test-home"))
        .env("LYCHEEDEV_CACHE_DIR", root.join(".test-cache"))
        .env("LYCHEEDEV_WOW_ROOT", "")
        .env("LYCHEEDEV_SOURCE_MIRROR", "")
        .env("LYCHEEDEV_TACT_KEYS", "")
        .env("LYCHEEDEV_OFFLINE", "1");
    command
}

pub fn cli(root: &Path, args: &[&str], code: i32) -> Value {
    let output = command(root).args(args).output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    let result: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
    assert_eq!(result["schema"], "lycheedev.result.v2");
    assert_eq!(result["ok"], code == 0);
    assert_eq!(result["exit_code"], code);
    result
}

pub fn data(root: &Path, args: &[&str]) -> Value {
    let result = cli(root, args, 0);
    let contract = cli(root, &["describe", "--full", args[0], args[1]], 0);
    let schema = &contract["data"]["output_schema"];
    jsonschema::validator_for(schema)
        .unwrap()
        .validate(&result)
        .unwrap_or_else(|error| panic!("{args:?}: {error}"));
    result["data"].clone()
}

pub fn words(command: &str) -> Vec<&str> {
    command.split_ascii_whitespace().collect()
}
