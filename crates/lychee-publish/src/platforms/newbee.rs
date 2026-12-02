//! Official NewBee Creator Center CLI integration.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::http::{self, PageCoverage, identifier, input, positive, protocol, required_id};
use crate::engine::load_artifact;
use crate::journal::SubmissionEvidence;
use crate::metadata::{Fields, non_blank};
use crate::platform::ReceiptConflict;
use crate::{
    Action, Artifact, Operation, PlatformId, PublishError, PublishPlatform, PublishRequest,
    Readback, Receipt, Resource, Submission,
};

/// Optional exact official CLI entrypoint and explicitly selected login profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub cli_path: Option<PathBuf>,
    pub profile: Option<PathBuf>,
}

/// Release options accepted by the official add-on and WeakAura CLI commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseOptions {
    pub version: String,
    pub changelog: Option<String>,
    pub game_versions: Option<String>,
}

/// NewBee publisher backed by the installed official CLI.
#[derive(Debug)]
pub struct NewBee {
    options: Options,
    account: String,
    binding: String,
}

impl NewBee {
    /// Select an official login profile and account without opening either.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid identities or relative profile paths.
    pub fn new(account: &str, options: Options) -> Result<Self, PublishError> {
        if !positive(account)
            || options
                .profile
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
            || options
                .cli_path
                .as_ref()
                .is_some_and(|path| !path.is_absolute())
        {
            return Err(input(
                "NewBee requires an account ID and absolute override paths",
            ));
        }
        let binding = format!("ncc#{account}#{:?}#{:?}", options.profile, options.cli_path);
        Ok(Self {
            options,
            account: account.into(),
            binding,
        })
    }

    async fn run(&self, args: &[OsString]) -> Result<Value, PublishError> {
        let (program, entrypoint) = discover(self.options.cli_path.as_deref())?;
        let mut command = Command::new(program);
        if let Some(path) = entrypoint {
            command.arg(path);
        }
        if let Some(profile) = &self.options.profile {
            // An explicit profile can be used without inheriting a token or gateway override.
            command.env_clear();
            if let Some(system) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", system);
            }
            for key in [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "TEMP",
                "TMP",
            ] {
                command.env(key, profile);
            }
            command.current_dir(profile);
        }
        let mut child = command
            .args(args)
            .args(["-o", "json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| PublishError::Pending("official ncc did not start".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol("ncc stdout unavailable"))?;
        tokio::time::timeout(Duration::from_secs(600), async {
            let mut output = Vec::new();
            stdout
                .take(http::MAX_RESPONSE_BYTES as u64 + 1)
                .read_to_end(&mut output)
                .await
                .map_err(|_| PublishError::Pending("interrupted ncc response".into()))?;
            if output.len() > http::MAX_RESPONSE_BYTES {
                return Err(protocol("official ncc output exceeds size limit"));
            }
            let status = child
                .wait()
                .await
                .map_err(|_| PublishError::Pending("official ncc did not exit cleanly".into()))?;
            let value: Value = serde_json::from_slice(&output)
                .map_err(|_| protocol("official ncc returned invalid JSON"))?;
            if matches!(
                value["error"].as_str(),
                Some("version_conflict" | "version_exists" | "invalid_game_version")
            ) && value["message"]
                .as_str()
                .is_some_and(|message| !message.trim().is_empty())
            {
                return Err(PublishError::Rejected(
                    "official ncc rejected the release".into(),
                ));
            }
            if value.get("error").is_some_and(|v| !v.is_null()) || !status.success() {
                return Err(PublishError::Pending(
                    "official ncc returned an unconfirmed outcome".into(),
                ));
            }
            Ok(value)
        })
        .await
        .map_err(|_| PublishError::Pending("official ncc timed out".into()))?
    }

    async fn check_account(&self) -> Result<(), PublishError> {
        let reply = self.run(&["whoami".into()]).await?;
        let id = ["author_id", "user_id", "id"]
            .iter()
            .find_map(|key| identifier(&reply[*key]));
        if id.as_deref() != Some(&self.account) {
            return Err(PublishError::Capability(
                "official ncc login differs from selected author".into(),
            ));
        }
        Ok(())
    }

    async fn versions(&self, project: &str) -> Result<Vec<Value>, PublishError> {
        let mut rows = Vec::new();
        let mut coverage = PageCoverage::default();
        for page in 1..=100 {
            let reply = self
                .run(&args([
                    "wow",
                    "addons",
                    "versions",
                    &page.to_string(),
                    "--id",
                    project,
                    "--pagesize",
                    "100",
                ]))
                .await?;
            let chunk = reply["list"]
                .as_array()
                .ok_or_else(|| protocol("ncc versions omitted the list"))?;
            if chunk.iter().any(|row| {
                ["mod_id", "t_mod_id"].into_iter().any(|key| {
                    row.get(key)
                        .is_some_and(|id| identifier(id).as_deref() != Some(project))
                })
            }) {
                return Err(protocol("ncc versions include a different project"));
            }
            let complete = coverage.include(
                &reply["total"],
                chunk.len(),
                100,
                chunk.iter().map(version_id),
            )?;
            rows.extend(chunk.iter().cloned());
            if complete {
                return Ok(rows);
            }
        }
        Err(protocol("ncc version pagination exceeded its limit"))
    }
}

impl PublishPlatform for NewBee {
    fn id(&self) -> PlatformId {
        PlatformId::Newbee
    }

    fn binding(&self) -> &str {
        &self.binding
    }

    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        let artifact = artifact
            .ok_or_else(|| input("NewBee requires a local add-on project or WeakAura file"))?;
        let metadata = release_options(request)?;
        if request.action != Action::Upload {
            return Err(input("NewBee supports only action upload"));
        }
        if !positive(&request.target.project) {
            return Err(input(
                "NewBee target.project must be the positive integer linked project ID",
            ));
        }
        if request.target.id.is_some() {
            return Err(input("NewBee upload must not set target.id"));
        }
        match request.target.resource {
            Resource::Plugin if artifact.path().is_dir() => {
                validate_project(artifact.path(), &request.target.project)?
            }
            Resource::Plugin => {
                return Err(input(
                    "NewBee plugin upload requires artifact to be the add-on project directory \
                     containing ncc.json",
                ));
            }
            Resource::WeakAura if !artifact.path().is_file() => {
                return Err(input(
                    "NewBee WeakAura upload requires artifact to be a WeakAura import text file",
                ));
            }
            Resource::WeakAura => {
                if metadata.game_versions.is_some()
                    || metadata.changelog.as_ref().is_none_or(String::is_empty)
                {
                    return Err(input(
                        "NewBee WeakAura upload metadata requires changelog (non-empty string) \
                         and does not accept game_versions",
                    ));
                }
                if !std::str::from_utf8(artifact.bytes()).is_ok_and(|code| code.starts_with("!WA:"))
                {
                    return Err(input("expected UTF-8 WeakAura import text"));
                }
            }
            _ => {
                return Err(input("NewBee supports target.resource plugin or weak_aura"));
            }
        }
        Ok(vec![
            "official ncc executable and authorized CLI login".into(),
            "existing NewBee project and unused release version".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, _artifact: Option<&Artifact>) -> Option<String> {
        Some(http::fingerprint(&request.metadata["version"]))
    }

    fn preflight(&self, _request: &PublishRequest) -> Result<(), PublishError> {
        discover(self.options.cli_path.as_deref())?;
        Ok(())
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let artifact = artifact.ok_or_else(|| input("missing NewBee artifact"))?;
        let path = artifact
            .path()
            .canonicalize()
            .map_err(|_| input("NewBee artifact is not readable"))?;
        let path = command_path(&path);
        let metadata = release_options(request)?;
        self.check_account().await?;
        let project = &request.target.project;
        let response = if request.target.resource == Resource::Plugin {
            let previous = self.versions(project).await?;
            if previous
                .iter()
                .any(|row| version_name(row) == Some(metadata.version.as_str()))
            {
                return Err(PublishError::Rejected(
                    "NewBee version already exists".into(),
                ));
            }
            let baseline = previous.iter().map(version_id).collect::<Result<_, _>>()?;
            let mut command = args(["wow", "addons", "push"]);
            command.push(path.as_os_str().into());
            command.extend(args(["--id", project, "--version", &metadata.version]));
            append(&mut command, "--changelog", metadata.changelog.as_deref());
            append(
                &mut command,
                "--game-versions",
                metadata.game_versions.as_deref(),
            );
            ensure_same(artifact)?;
            submission.claim_with_evidence(SubmissionEvidence::Baseline(baseline))?;
            self.run(&command).await?
        } else {
            let mut command = args(["wow", "wa", "push", project, "--file"]);
            command.push(path.as_os_str().into());
            append(&mut command, "--log", metadata.changelog.as_deref());
            append(&mut command, "--version", Some(&metadata.version));
            ensure_same(artifact)?;
            submission.claim()?;
            self.run(&command).await?
        };

        let project_key = if request.target.resource == Resource::Plugin {
            "mod_id"
        } else {
            "wa_id"
        };
        let reported_project = identifier(&response[project_key]).filter(|id| positive(id));
        let version = response.get("version");
        let version_matches = version.and_then(Value::as_str) == Some(metadata.version.as_str());
        if response.get(project_key).is_some() && reported_project.as_ref() != Some(project)
            || version.is_some() && !version_matches
        {
            submission.remember_receipt_conflict(&ReceiptConflict {
                reported_project,
                reported_version_hash: version.map(http::fingerprint),
                reported_file: version_id(&response["server_result"]).ok(),
            })?;
            return Err(protocol(
                "official ncc receipt contradicts the original release",
            ));
        }
        if reported_project.as_ref() != Some(project) {
            return Err(protocol(
                "official ncc receipt omitted the original project",
            ));
        }
        if request.target.resource == Resource::Plugin {
            if response["uploaded"] != true || !version_matches {
                return Err(protocol(
                    "official ncc receipt does not identify the uploaded release",
                ));
            }
            let remote_id = version_id(&response["server_result"])?;
            Ok(Receipt { remote_id })
        } else {
            let updated = if response.get("pushed").is_some() {
                response["pushed"] == true && version_matches
            } else {
                response["updated"] == true
            };
            if !updated {
                return Err(protocol(
                    "official ncc receipt does not identify the updated WeakAura",
                ));
            }
            Ok(Receipt {
                remote_id: project.clone(),
            })
        }
    }

    async fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        if operation.receipt_conflict.is_some() {
            return Ok(Readback::Pending);
        }
        let project = &operation.target.project;
        if operation.target.resource == Resource::Plugin {
            let Some(baseline) = &operation.baseline else {
                return Ok(Readback::Pending);
            };
            self.check_account().await?;
            let mut matched = None;
            for row in self.versions(project).await? {
                let id = version_id(&row)?;
                if baseline.contains(&id) || receipt.is_some_and(|receipt| receipt.remote_id != id)
                {
                    continue;
                }
                if version_name(&row).is_some_and(|name| {
                    operation.evidence.as_ref()
                        == Some(&http::fingerprint(&Value::String(name.into())))
                }) {
                    if matched.is_some() {
                        return Ok(Readback::Pending);
                    }
                    matched = Some(Receipt { remote_id: id });
                }
            }
            return Ok(matched.map_or(Readback::Pending, Readback::Verified));
        }

        let Some(receipt) = receipt.filter(|receipt| &receipt.remote_id == project) else {
            return Ok(Readback::Pending);
        };
        self.check_account().await?;
        let readback = self.run(&args(["wow", "wa", "info", project])).await?;
        let original = identifier(&readback["wa_id"]).as_ref() == Some(project)
            && readback["wa_str"].as_str().is_some_and(|code| {
                operation.artifact.as_ref().is_some_and(|digest| {
                    blake3::hash(code.as_bytes()).to_hex().as_str() == digest.blake3
                })
            });
        Ok(if original {
            Readback::Verified(receipt.clone())
        } else {
            Readback::Pending
        })
    }
}

fn version_id(row: &Value) -> Result<String, PublishError> {
    ["file_id", "t_id", "id"]
        .iter()
        .find_map(|key| identifier(&row[*key]))
        .filter(|id| positive(id))
        .ok_or_else(|| protocol("ncc version omitted file ID"))
}

fn version_name(row: &Value) -> Option<&str> {
    ["version_name", "t_display_name", "t_file_name", "version"]
        .iter()
        .find_map(|key| row[*key].as_str())
}

fn release_options(request: &PublishRequest) -> Result<ReleaseOptions, PublishError> {
    const ARGUMENT: &str = "string up to 16384 bytes, not starting with '-' or '@', without NUL";
    let argument = |value: &Value| {
        value.as_str().is_some_and(|text| {
            !text.starts_with(['-', '@']) && !text.contains('\0') && text.len() <= 16_384
        })
    };
    Fields::new("NewBee release metadata", &request.metadata)
        .required("version", &format!("non-blank {ARGUMENT}"), |value| {
            argument(value) && non_blank(value)
        })
        .optional("changelog", ARGUMENT, argument)
        .optional("game_versions", &format!("non-empty {ARGUMENT}"), |value| {
            argument(value) && value.as_str().is_some_and(|text| !text.is_empty())
        })
        .deny_unknown()
        .finish()?;
    serde_json::from_value(request.metadata.clone())
        .map_err(|error| input(&format!("invalid NewBee release metadata: {error}")))
}

fn validate_project(path: &Path, project: &str) -> Result<(), PublishError> {
    use std::fs::File;
    use std::io::Read as _;

    let raw = File::open(path.join("ncc.json"))
        .map_err(|_| input("NewBee project requires a linked ncc.json"))?;
    let mut bytes = Vec::new();
    raw.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| input("cannot read ncc.json"))?;
    if bytes.len() > 64 * 1024 {
        return Err(input("ncc.json is too large"));
    }
    let data: Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
            .map_err(|_| input("invalid ncc.json"))?;
    if required_id(&data["id"])? != project {
        return Err(input("ncc.json is linked to another NewBee project"));
    }
    if data.get("bundle").is_some_and(|bundle| {
        !bundle.is_null() && bundle.as_array().is_none_or(|items| !items.is_empty())
    }) {
        return Err(input("select a self-contained ncc project directory"));
    }
    if let Some(path) = data["changelog_file"].as_str() {
        let path = Path::new(path);
        if path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(input("ncc changelog must be inside the project"));
        }
    }
    Ok(())
}

fn ensure_same(artifact: &Artifact) -> Result<(), PublishError> {
    let current = load_artifact(artifact.path(), PlatformId::Newbee)?;
    if current.bytes() != artifact.bytes() {
        return Err(input("NewBee artifact changed since planning"));
    }
    Ok(())
}

fn append(command: &mut Vec<OsString>, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        command.extend(args([flag, value]));
    }
}

fn args<const N: usize>(items: [&str; N]) -> Vec<OsString> {
    items.into_iter().map(OsString::from).collect()
}

fn discover(explicit: Option<&Path>) -> Result<(PathBuf, Option<PathBuf>), PublishError> {
    let path = if let Some(path) = explicit {
        path.is_file().then(|| path.to_owned())
    } else {
        search_path("ncc.exe")
            .or_else(|| {
                let path = PathBuf::from(std::env::var_os("APPDATA")?)
                    .join("npm/node_modules/@newbeebox/newbeebox-creator-center-cli/dist/ncc.cjs");
                path.is_file().then_some(path)
            })
            .or_else(|| search_path("ncc"))
    }
    .ok_or_else(|| {
        PublishError::Capability("install the official ncc CLI or select its executable".into())
    })?;
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "js" | "cjs" => {
            let node = search_path(if cfg!(windows) { "node.exe" } else { "node" })
                .ok_or_else(|| PublishError::Capability("official ncc requires Node.js".into()))?;
            Ok((node, Some(path)))
        }
        "cmd" | "bat" | "ps1" => Err(input("select the ncc executable or ncc.cjs entrypoint")),
        _ => Ok((path, None)),
    }
}

fn search_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|entry| entry.is_absolute())
        .map(|directory| directory.join(name))
        .find(|path| path.is_file())
}

fn command_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(path) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        if let Some(unc) = path.strip_prefix("UNC\\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        return PathBuf::from(path);
    }
    path.to_owned()
}
