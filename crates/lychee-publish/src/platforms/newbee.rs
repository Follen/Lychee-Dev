//! Official NewBee Creator Center CLI integration.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::http::{self, PageCoverage, identifier, input, positive, protocol, required_id};
use crate::engine::load_artifact;
use crate::journal::SubmissionEvidence;
use crate::metadata::{Fields, non_blank};
use crate::platform::ReceiptConflict;
use crate::{
    Action, Artifact, CatalogReport, DiagnosticStage, Operation, PlatformId, PreflightCheck,
    PreflightReport, ProblemDetail, PublishError, PublishPlatform, PublishRequest, Readback,
    ReadbackOutcome, Receipt, Resource, Submission,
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
            for (key, _) in std::env::vars_os() {
                if key
                    .to_string_lossy()
                    .get(..4)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("NCC_"))
                {
                    command.env_remove(key);
                }
            }
            command
                .env("HOME", profile)
                .env("USERPROFILE", profile)
                .current_dir(profile);
        }
        let mut child = command
            .args(args)
            .args(["-o", "json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                PublishError::Capability(format!("cannot start official ncc ({})", error.kind()))
            })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol("ncc stdout unavailable"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| protocol("ncc stderr unavailable"))?;
        tokio::time::timeout(Duration::from_secs(600), async {
            let read_out = async {
                let mut output = Vec::new();
                stdout
                    .take(http::MAX_RESPONSE_BYTES as u64 + 1)
                    .read_to_end(&mut output)
                    .await
                    .map_err(|_| PublishError::Pending("interrupted ncc response".into()))?;
                Ok::<_, PublishError>(output)
            };
            let read_err = async {
                let mut err_buf = Vec::new();
                let _ = stderr.take(64 * 1024).read_to_end(&mut err_buf).await;
                err_buf
            };
            let (output, err_buf) = tokio::join!(read_out, read_err);
            let output = output?;
            if output.len() > http::MAX_RESPONSE_BYTES {
                return Err(protocol("official ncc output exceeds size limit"));
            }
            let status = child
                .wait()
                .await
                .map_err(|_| PublishError::Pending("official ncc did not exit cleanly".into()))?;
            ncc_output_with_stderr(status.code(), &output, &err_buf)
        })
        .await
        .map_err(|_| PublishError::Pending("official ncc timed out".into()))?
    }

    async fn check_account(&self) -> Result<(), PublishError> {
        let reply = self.run(&["whoami".into()]).await?;
        let id = ["uid", "author_id", "user_id", "id"]
            .iter()
            .find_map(|key| identifier(&reply[*key]));
        if id.as_deref() != Some(&self.account) {
            return Err(PublishError::Capability(
                "official ncc login differs from selected author".into(),
            ));
        }
        Ok(())
    }

    async fn pull_wa(&self, project: &str) -> Result<Option<Value>, PublishError> {
        // pull returns the import string in JSON and requires a file destination too.
        let discard = if cfg!(windows) {
            r"\\.\NUL"
        } else {
            "/dev/null"
        };
        let row = self
            .run(&args(["wow", "wa", "pull", project, "--out", discard]))
            .await?;
        Ok(
            (identifier(&row["wa_id"]).as_deref() == Some(project) && row["wa_str"].is_string())
                .then_some(row),
        )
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

    async fn matching_plugin(
        &self,
        operation: &Operation,
        baseline: &[String],
        receipt: Option<&Receipt>,
        file: Option<&PluginFileEvidence>,
    ) -> Result<Option<Receipt>, PublishError> {
        let mut candidates = Vec::new();
        for row in self.versions(&operation.target.project).await? {
            let id = version_id(&row)?;
            if baseline.contains(&id) || receipt.is_some_and(|r| r.remote_id != id) {
                continue;
            }
            if release_matches(&row, operation, false)
                && file.is_none_or(|f| f.matches_strict(&id, &row))
            {
                candidates.push((id, row));
            }
        }
        if candidates.len() == 1 {
            return Ok(Some(Receipt {
                remote_id: candidates.remove(0).0,
            }));
        }
        if candidates.len() > 1
            && let Some(evidence) = file.filter(|f| f.size.is_some())
        {
            candidates.retain(|(_, row)| evidence.matches_client_size(row));
            if candidates.len() == 1 {
                return Ok(Some(Receipt {
                    remote_id: candidates.remove(0).0,
                }));
            }
        }
        Ok(None)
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
        let version = http::fingerprint(&request.metadata["version"]);
        let metadata = &request.metadata;
        let versions = metadata["game_versions"]
            .as_str()
            .filter(|v| !v.eq_ignore_ascii_case("auto"))
            .map(|v| game_versions_hash(v.split(',')));
        let changelog = metadata["changelog"].as_str().map(changelog_hash);
        Some(
            json!({"version":version, "changelog":changelog,
            "game_versions":versions})
            .to_string(),
        )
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
        let (command, baseline) = if request.target.resource == Resource::Plugin {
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
            (command, baseline)
        } else {
            let previous = self
                .pull_wa(project)
                .await?
                .ok_or_else(|| protocol("official ncc pull omitted the original WeakAura"))?;
            let mut command = args(["wow", "wa", "push", project, "--file"]);
            command.push(path.as_os_str().into());
            append(&mut command, "--log", metadata.changelog.as_deref());
            append(&mut command, "--version", Some(&metadata.version));
            (command, wa_fingerprints(&previous))
        };
        ensure_same(artifact)?;
        submission.claim_with_evidence(SubmissionEvidence::Baseline(baseline.clone()))?;
        let response = match self.run(&command).await {
            Ok(response) => response,
            Err(PublishError::Rejected(msg)) if msg.contains("(api_error)") => {
                // Generic upstream api_error after claim may have already committed; recover via readback.
                return Err(PublishError::Pending(msg));
            }
            Err(error) => return Err(error),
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
            let file = &response["server_result"];
            let remote_id = version_id(file)
                .or_else(|_| version_id(&file["data"]))
                .or_else(|_| version_id(&response))
                .ok();
            let server_size = http::number(&file["file_size"])
                .or_else(|| http::number(&file["t_file_length"]))
                .or_else(|| http::number(&file["data"]["file_size"]))
                .or_else(|| http::number(&file["data"]["t_file_length"]));
            let facts = PluginFileEvidence {
                id: remote_id.clone(),
                size: http::number(&response["zip_bytes"]),
                server_size,
                md5: digest_field(file, "md5", 32)
                    .or_else(|| digest_field(&file["data"], "md5", 32)),
                sha1: digest_field(file, "sha1", 40)
                    .or_else(|| digest_field(&file["data"], "sha1", 40)),
            };
            if facts.size.is_some()
                || facts.server_size.is_some()
                || facts.md5.is_some()
                || facts.sha1.is_some()
            {
                submission
                    .journal
                    .remember_newbee_file(&submission.operation().op_id, &facts)?;
            }
            if let Some(remote_id) = remote_id {
                return Ok(Receipt { remote_id });
            }
            // A failed list request cannot reject an already accepted upload.
            match self
                .matching_plugin(submission.operation(), &baseline, None, Some(&facts))
                .await
            {
                Ok(Some(receipt)) => Ok(receipt),
                Ok(None) | Err(_) => Err(PublishError::Pending(
                    "official ncc upload accepted; waiting for version list readback".into(),
                )),
            }
        } else {
            let updated = response.get("pushed").unwrap_or(&response["updated"]);
            if updated != true || !version_matches {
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
        self.readback_with_diagnostic(operation, receipt)
            .await
            .map(|outcome| outcome.readback)
    }

    async fn readback_with_diagnostic(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<ReadbackOutcome, PublishError> {
        if operation.receipt_conflict.is_some() {
            return Ok(ReadbackOutcome::from_readback(Readback::Pending));
        }
        let project = &operation.target.project;
        if operation.target.resource == Resource::Plugin {
            let Some(baseline) = &operation.baseline else {
                return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "NewBee plugin operation has no recorded version baseline",
                )));
            };
            self.check_account().await?;
            let matched = self
                .matching_plugin(operation, baseline, receipt, operation.newbee_file.as_ref())
                .await?;
            return Ok(match matched {
                Some(verified) => ReadbackOutcome::verified(verified),
                None => ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "NewBee plugin version is not yet uniquely matched in version list",
                )),
            });
        }

        if receipt.is_some_and(|receipt| &receipt.remote_id != project) {
            return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                vec!["remote_id".into()],
                "NewBee WeakAura receipt does not match target.project",
            )));
        }
        self.check_account().await?;
        let Some(readback) = self.pull_wa(project).await? else {
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "official ncc pull returned no WeakAura record",
            )));
        };
        let mut mismatched = release_diff(&readback, operation, receipt.is_none());
        let code_matches = readback["wa_str"].as_str().is_some_and(|code| {
            operation.artifact.as_ref().is_some_and(|digest| {
                blake3::hash(code.as_bytes()).to_hex().as_str() == digest.blake3
                    || blake3::hash(http::normalize_newlines(code).as_bytes())
                        .to_hex()
                        .as_str()
                        == digest.blake3
            })
        });
        if !code_matches {
            mismatched.push("wa_str".into());
        }
        let confirmed = receipt.is_some()
            || operation.baseline.as_deref().is_some_and(|before| {
                let after = wa_fingerprints(&readback);
                before
                    .iter()
                    .zip(&after)
                    .enumerate()
                    .any(|(index, (old, new))| {
                        old != WA_FIELD_UNAVAILABLE
                            && new != WA_FIELD_UNAVAILABLE
                            && old != new
                            && !(index == 2
                                && wa_changelog(&readback)
                                    .and_then(Value::as_str)
                                    .is_some_and(|log| legacy_log_matches(old, log)))
                    })
            });
        Ok(if mismatched.is_empty() && confirmed {
            ReadbackOutcome::verified(Receipt {
                remote_id: project.clone(),
            })
        } else if !mismatched.is_empty() {
            ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                mismatched,
                "NewBee WeakAura readback fields do not match submitted release",
            ))
        } else {
            ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "NewBee WeakAura baseline has not yet changed",
            ))
        })
    }

    async fn preflight_online(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<PreflightReport, PublishError> {
        let mut checks = Vec::new();
        let mut ok = true;
        self.check_account().await?;
        checks.push(PreflightCheck {
            name: "ncc_whoami".into(),
            ok: true,
            detail: format!("ncc authenticated for account {}", self.account),
        });
        let project = &request.target.project;
        let metadata = release_options(request)?;
        if request.target.resource == Resource::Plugin {
            let previous = self.versions(project).await?;
            let dup = previous
                .iter()
                .any(|row| version_name(row) == Some(metadata.version.as_str()));
            checks.push(PreflightCheck {
                name: "ncc_version_unused".into(),
                ok: !dup,
                detail: if dup {
                    format!(
                        "NewBee version {} already exists on project {project}",
                        metadata.version
                    )
                } else {
                    format!(
                        "NewBee project {project} readable ({} version(s)); {} is unused",
                        previous.len(),
                        metadata.version
                    )
                },
            });
            ok &= !dup;
            if let Some(artifact) = artifact {
                let path = artifact
                    .path()
                    .canonicalize()
                    .map_err(|_| input("NewBee artifact is not readable"))?;
                let path = command_path(&path);
                let mut command = args(["wow", "addons", "push", "--dry-run"]);
                command.push(path.as_os_str().into());
                command.extend(args(["--id", project, "--version", &metadata.version]));
                append(&mut command, "--changelog", metadata.changelog.as_deref());
                append(
                    &mut command,
                    "--game-versions",
                    metadata.game_versions.as_deref(),
                );
                match self.run(&command).await {
                    Ok(_) => checks.push(PreflightCheck {
                        name: "ncc_push_dry_run".into(),
                        ok: true,
                        detail: "ncc wow addons push --dry-run succeeded".into(),
                    }),
                    Err(error) => {
                        ok = false;
                        checks.push(PreflightCheck {
                            name: "ncc_push_dry_run".into(),
                            ok: false,
                            detail: error.to_string(),
                        });
                    }
                }
            }
        } else {
            let previous = self.pull_wa(project).await?;
            let exists = previous.is_some();
            checks.push(PreflightCheck {
                name: "ncc_wa_pull".into(),
                ok: exists,
                detail: if exists {
                    format!("NewBee WeakAura {project} is readable")
                } else {
                    format!("NewBee WeakAura {project} was not found")
                },
            });
            ok &= exists;
        }
        Ok(PreflightReport {
            platform: PlatformId::Newbee,
            ok,
            binding: self.binding.clone(),
            checks,
        })
    }

    async fn catalog(
        &self,
        resource: Option<Resource>,
        project: Option<&str>,
    ) -> Result<CatalogReport, PublishError> {
        self.check_account().await?;
        let items = if let Some(mod_id) = project {
            if !positive(mod_id) {
                return Err(input("NewBee --project must be a positive integer mod ID"));
            }
            self.versions(mod_id)
                .await?
                .into_iter()
                .map(|row| http::scrub_json(&row))
                .collect()
        } else {
            let reply = self
                .run(&args(["wow", "addons", "list", "--pagesize", "100"]))
                .await?;
            reply["list"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|row| http::scrub_json(&row))
                .collect()
        };
        Ok(CatalogReport {
            platform: PlatformId::Newbee,
            resource,
            project: project.map(str::to_owned),
            game_versions: Value::Null,
            categories: Value::Null,
            items,
        })
    }
}

fn wa_changelog(row: &Value) -> Option<&Value> {
    ["wa_log", "changelog", "log"]
        .into_iter()
        .find_map(|key| row.get(key).filter(|value| !value.is_null()))
}

fn normalize_newlines(text: &str) -> String {
    http::normalize_newlines(text)
}

fn changelog_hash(text: &str) -> String {
    http::fingerprint(&json!(normalize_newlines(text)))
}

// Previous WA baselines stored the raw log. A change in line endings alone cannot prove a push.
fn legacy_log_matches(hash: &str, text: &str) -> bool {
    let lf = normalize_newlines(text);
    lf.contains('\n')
        && [
            text.to_owned(),
            lf.replace('\n', "\r\n"),
            lf.replace('\n', "\r"),
        ]
        .iter()
        .any(|spelling| http::fingerprint(&json!(spelling)) == hash)
}

const WA_FIELD_UNAVAILABLE: &str = "unavailable";

fn wa_fingerprints(row: &Value) -> Vec<String> {
    // Preserve field positions so a field appearing or disappearing cannot prove a push.
    let field_hash = |field: &Value| field.is_string().then(|| http::fingerprint(field));
    [
        field_hash(&row["version"]),
        field_hash(&row["wa_str"]),
        wa_changelog(row)
            .and_then(Value::as_str)
            .map(changelog_hash),
    ]
    .map(|hash| hash.unwrap_or_else(|| WA_FIELD_UNAVAILABLE.to_owned()))
    .into()
}

fn game_versions_hash<'a>(versions: impl Iterator<Item = &'a str>) -> String {
    let set = versions
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    http::fingerprint(&json!(set))
}

fn release_matches(row: &Value, operation: &Operation, require_changelog: bool) -> bool {
    release_diff(row, operation, require_changelog).is_empty()
}

fn release_diff(row: &Value, operation: &Operation, require_changelog: bool) -> Vec<String> {
    let (version, changelog) = if operation.target.resource == Resource::WeakAura {
        (row["version"].as_str(), wa_changelog(row))
    } else {
        (
            version_name(row),
            row.get("changelog").filter(|v| !v.is_null()),
        )
    };
    let (Some(version), Some(expected)) = (version, operation.evidence.as_deref()) else {
        return vec!["version".into()];
    };
    let version = http::fingerprint(&json!(version));
    if !expected.starts_with('{') {
        return if expected == version {
            Vec::new()
        } else {
            vec!["version".into()]
        };
    }
    let Ok(fields) = serde_json::from_str::<Value>(expected) else {
        return vec!["evidence".into()];
    };
    let mut mismatched = Vec::new();
    if fields["version"] != version {
        mismatched.push("version".into());
    }
    let changelog_ok = match fields["changelog"].as_str() {
        Some(hash) => match changelog {
            Some(log) => {
                http::fingerprint(log) == hash
                    || log
                        .as_str()
                        .is_some_and(|text| changelog_hash(text) == hash)
            }
            None => !require_changelog,
        },
        None => true,
    };
    if !changelog_ok {
        mismatched.push("changelog".into());
    }
    let versions_ok = row
        .get("game_versions")
        .or_else(|| row.get("versions"))
        .filter(|v| !v.is_null())
        .is_none_or(|values| {
            fields["game_versions"].as_str().is_none_or(|hash| {
                values.as_array().is_some_and(|rows| {
                    rows.iter().all(Value::is_string)
                        && game_versions_hash(rows.iter().filter_map(Value::as_str)) == hash
                })
            })
        });
    if !versions_ok {
        mismatched.push("game_versions".into());
    }
    mismatched
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct PluginFileEvidence {
    id: Option<String>,
    /// Pre-upload local ZIP size reported by `ncc` (`zip_bytes`); used only as a tie-breaker
    /// because NewBee's backend repacks uploaded ZIPs and changes `file_size`.
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server_size: Option<u64>,
    md5: Option<String>,
    sha1: Option<String>,
}

impl PluginFileEvidence {
    fn matches_strict(&self, id: &str, row: &Value) -> bool {
        self.id.as_deref().is_none_or(|expected| id == expected)
            && self
                .server_size
                .is_none_or(|size| row_size_matches(row, size))
            && [("md5", &self.md5), ("sha1", &self.sha1)]
                .into_iter()
                .all(|(key, expected)| {
                    expected.as_deref().is_none_or(|expected| {
                        row.get(key).filter(|v| !v.is_null()).is_none_or(|v| {
                            v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(expected))
                        })
                    })
                })
    }

    fn matches_client_size(&self, row: &Value) -> bool {
        self.size.is_none_or(|size| row_size_matches(row, size))
    }
}

fn row_size_matches(row: &Value, size: u64) -> bool {
    ["file_size", "t_file_length"].into_iter().all(|key| {
        row.get(key)
            .filter(|v| !v.is_null())
            .is_none_or(|v| http::number(v) == Some(size))
    })
}

fn digest_field(file: &Value, key: &str, length: usize) -> Option<String> {
    file[key]
        .as_str()
        .filter(|s| s.len() == length && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_owned)
}

#[cfg(test)]
fn ncc_output(exit: Option<i32>, output: &[u8]) -> Result<Value, PublishError> {
    ncc_output_with_stderr(exit, output, b"")
}

fn ncc_output_with_stderr(
    exit: Option<i32>,
    output: &[u8],
    stderr: &[u8],
) -> Result<Value, PublishError> {
    let parsed = serde_json::from_slice::<Value>(output);
    let payload = parsed.as_ref().ok();
    if exit == Some(0) && payload.is_none_or(|v| v["error"].is_null()) {
        return parsed.map_err(|_| protocol("official ncc returned invalid JSON"));
    }

    let code = payload.and_then(|v| v["error"].as_str()).unwrap_or("");
    let mut known = true;
    let code_kind = match code {
        "auth_failed" | "missing_token" | "invalid_token" => PublishError::Capability,
        "network_error" | "download_failed" | "upload_failed" => PublishError::Pending,
        "cli_version_outdated"
        | "cli_disabled"
        | "cli_not_authorized"
        | "nbbcore_missing"
        | "write_failed"
        | "unsupported" => PublishError::Capability,
        "missing_version"
        | "missing_game_versions"
        | "toc_not_found"
        | "manifest_missing"
        | "manifest_invalid"
        | "file_too_large"
        | "file_not_found"
        | "empty_dir"
        | "invalid_param"
        | "invalid_usage"
        | "invalid_output"
        | "need_confirm"
        | "already_initialized" => PublishError::Input,
        "version_conflict"
        | "version_exists"
        | "invalid_game_version"
        | "quota_exceeded"
        | "mod_not_found"
        | "not_found"
        | "api_error" => PublishError::Rejected,
        _ => {
            known = false;
            PublishError::Pending
        }
    };
    let kind = match exit {
        Some(2) => PublishError::Capability,
        Some(3) | None => PublishError::Pending,
        _ => code_kind,
    };
    let mut message = match exit {
        Some(status) => format!("official ncc exited with {status}"),
        None => "official ncc was interrupted".into(),
    };
    if known && !payload.is_some_and(|v| http::echoes_credential(v, code)) {
        message.push_str(&format!(" ({code})"));
    }
    let mut had_detail = false;
    for field in ["message", "hint"] {
        if let Some(detail) = payload
            .and_then(|v| v[field].as_str())
            .and_then(public_detail)
            .filter(|message| !payload.is_some_and(|v| http::echoes_credential(v, message)))
        {
            message.push_str(&format!("; {field}: {detail}"));
            had_detail = true;
        }
    }
    if !had_detail
        && let Ok(text) = std::str::from_utf8(stderr)
        && let Some(line) = text
            .lines()
            .find_map(public_detail)
            .filter(|line| !payload.is_some_and(|v| http::echoes_credential(v, line)))
    {
        message.push_str(&format!("; stderr: {line}"));
    }
    Err(kind(message))
}

// Only the human-facing fields from the CLI are diagnostic. Omit any field
// carrying a credential or a signed URL, independently of the other field.
fn public_detail(value: &str) -> Option<&str> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if value.is_empty()
        || value.len() > 4096
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        || lower.contains("ncc_")
        || [
            "bearer ",
            "authorization:",
            "cookie:",
            "token=",
            "password=",
            "secret=",
            "qr=",
            "set-cookie:",
            "x-api-key:",
            "x-w163-token:",
            "content-type:",
        ]
        .iter()
        .any(|s| lower.contains(s))
        || value
            .split_whitespace()
            .any(|word| word.contains("://") && word.contains(['?', '@']))
    {
        return None;
    }
    Some(value)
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
        .find_map(|key| row[*key].as_str().filter(|s| !s.trim().is_empty()))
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
    let (id, _) = bundle_members(path)?;
    if id != project {
        return Err(input("ncc.json is linked to another NewBee project"));
    }
    Ok(())
}

/// Read the linked ID and the sibling modules that ncc includes in the archive.
pub(crate) fn bundle_members(path: &Path) -> Result<(String, Vec<PathBuf>), PublishError> {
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
    if let Some(path) = data["changelog_file"].as_str() {
        let path = Path::new(path);
        if path
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(input("ncc changelog must be inside the project"));
        }
    }
    let mut members = Vec::new();
    if let Some(bundle) = data["bundle"].as_array() {
        for item in bundle {
            let name = item
                .as_str()
                .ok_or_else(|| input("ncc bundle entries must be sibling directory names"))?
                .trim();
            if name.is_empty() || path.file_name().is_some_and(|root| root == name) {
                continue;
            }
            if name.contains(['/', '\\'])
                || !matches!(
                    Path::new(name).components().next(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err(input("ncc bundle entries must be sibling directory names"));
            }
            let module = path.with_file_name(name);
            if !members.contains(&module) {
                let missing_toc = || {
                    input(&format!(
                        "NewBee bundle sibling {name} requires a top-level .toc file"
                    ))
                };
                let mut has_toc = false;
                for entry in module.read_dir().map_err(|_| missing_toc())? {
                    let entry = entry.map_err(|_| missing_toc())?;
                    if entry
                        .path()
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("toc"))
                        && entry.file_type().map_err(|_| missing_toc())?.is_file()
                    {
                        has_toc = true;
                        break;
                    }
                }
                if !has_toc {
                    return Err(missing_toc());
                }
                members.push(module);
            }
        }
    }
    Ok((required_id(&data["id"])?, members))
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
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).filter(|entry| entry.is_absolute());
    #[cfg(windows)]
    let dirs = dirs.chain(
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("npm")),
    );
    discover_in(explicit, &dirs.collect::<Vec<_>>())
}

#[cfg(windows)]
const NCC_PACKAGE_BIN: &str = "@newbeebox/newbeebox-creator-center-cli/dist/ncc.cjs";

fn discover_in(
    explicit: Option<&Path>,
    dirs: &[PathBuf],
) -> Result<(PathBuf, Option<PathBuf>), PublishError> {
    let missing = || {
        PublishError::Capability(
            "install the official ncc CLI and its runtime, or select its executable".into(),
        )
    };
    if let Some(path) = explicit {
        return ncc_command(path, dirs).ok_or_else(missing);
    }
    for dir in dirs {
        #[cfg(windows)]
        let candidates = [
            dir.join("ncc.exe"),
            dir.join("ncc.cmd"),
            dir.join("ncc.bat"),
            dir.join("node_modules").join(NCC_PACKAGE_BIN),
        ];
        #[cfg(not(windows))]
        let candidates = [dir.join("ncc")];
        if let Some(command) = candidates.iter().find_map(|path| ncc_command(path, dirs)) {
            return Ok(command);
        }
    }
    Err(missing())
}

fn ncc_command(path: &Path, dirs: &[PathBuf]) -> Option<(PathBuf, Option<PathBuf>)> {
    if !path.is_file() {
        return None;
    }
    let directory = path.parent()?;
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_str()?
        .to_ascii_lowercase();
    let script = match extension.as_str() {
        "js" | "cjs" => path.to_owned(),
        #[cfg(windows)]
        "cmd" | "bat" => {
            // npm shims forward arbitrary arguments through cmd.exe. Invoke the
            // package bin directly for both global and node_modules/.bin shims.
            if !path.file_stem()?.eq_ignore_ascii_case("ncc") {
                return None;
            }
            let modules = if directory.ends_with(".bin") {
                directory.parent()?.to_owned()
            } else {
                directory.join("node_modules")
            };
            let bin = modules.join(NCC_PACKAGE_BIN);
            if !bin.is_file() {
                return None;
            }
            bin
        }
        #[cfg(windows)]
        "exe" => return Some((path.to_owned(), None)),
        #[cfg(windows)]
        _ => return None,
        #[cfg(not(windows))]
        _ => return executable_file(path).then(|| (path.to_owned(), None)),
    };
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    let node = std::iter::once(directory)
        .chain(dirs.iter().map(PathBuf::as_path))
        .map(|dir| dir.join(node_name))
        .find(|node| executable_file(node))?;
    Some((node, Some(script)))
}

fn executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlanMode, PublishEngine, Run};
    use serde_json::json;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn missing_ncc_or_missing_explicit_file_is_a_capability_error() {
        let dir = tempdir().unwrap();
        let dirs = [dir.path().to_owned()];
        for explicit in [
            None,
            Some(dir.path()),
            Some(dir.path().join("missing").as_path()),
        ] {
            let error = discover_in(explicit, &dirs).unwrap_err();
            assert!(matches!(error, PublishError::Capability(_)));
            assert_eq!(error.exit_code(), 3);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_skips_posix_shims_and_resolves_npm_cmd_without_a_shell() {
        let dir = tempdir().unwrap();
        let dirs = [dir.path().to_owned()];
        let posix = dir.path().join("ncc");
        fs::write(&posix, "#!/bin/sh").unwrap();
        assert_eq!(discover_in(None, &dirs).unwrap_err().exit_code(), 3);
        assert_eq!(discover_in(Some(&posix), &dirs).unwrap_err().exit_code(), 3);

        let shim = dir.path().join("ncc.cmd");
        fs::write(&shim, "@exit /b 99").unwrap();
        let bin = dir.path().join("node_modules").join(NCC_PACKAGE_BIN);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "// package bin").unwrap();
        assert_eq!(discover_in(Some(&shim), &dirs).unwrap_err().exit_code(), 3);
        let node = dir.path().join("node.exe");
        fs::write(&node, []).unwrap();
        assert_eq!(
            discover_in(None, &dirs).unwrap(),
            (node.clone(), Some(bin.clone()))
        );
        let exe = dir.path().join("ncc.exe");
        fs::write(&exe, []).unwrap();
        assert_eq!(discover_in(None, &dirs).unwrap(), (exe, None));
        assert_eq!(discover_in(Some(&shim), &dirs).unwrap(), (node, Some(bin)));
        assert_eq!(
            discover_in(Some(&dir.path().join("missing.exe")), &dirs)
                .unwrap_err()
                .exit_code(),
            3
        );
    }

    #[test]
    fn ncc_exit_and_json_errors_keep_public_diagnostics() {
        for (status, code, expected) in [
            (2, "auth_failed", 3),
            (1, "auth_failed", 3),
            (3, "network_error", 6),
            (1, "network_error", 6),
            (3, "api_error", 6),
            (1, "api_error", 5),
            (1, "quota_exceeded", 5),
            (1, "cli_disabled", 3),
            (1, "missing_version", 4),
            (1, "manifest_invalid", 4),
            (1, "toc_not_found", 4),
            (1, "file_too_large", 4),
        ] {
            let body = json!({"error":code,"message":"每天限额","hint":"请明天再试","token":"private-extra"});
            let error = ncc_output(Some(status), &serde_json::to_vec(&body).unwrap()).unwrap_err();
            assert_eq!(error.exit_code(), expected, "{code}");
            let message = error.to_string();
            for public in [code, "每天限额", "请明天再试"] {
                assert!(message.contains(public), "{message}");
            }
            assert!(!message.contains("private-extra"));
        }
        let echoed = br#"{"error":"auth_failed","message":"failed for opaque-value","hint":"Run ncc login","result":{"cookies":[{"value":"opaque-value"}]}}"#;
        let message = ncc_output(Some(2), echoed).unwrap_err().to_string();
        assert!(!message.contains("opaque-value"));
        assert!(message.contains("Run ncc login"));
        let echoed = br#"{"error":"unknown_private_value","message":"failed for reflected","headers":{"Authorization":"Bearer reflected"}}"#;
        let message = ncc_output(Some(3), echoed).unwrap_err().to_string();
        assert!(!message.contains("unknown_private_value") && !message.contains("reflected"));
        assert_eq!(ncc_output(Some(2), b"").unwrap_err().exit_code(), 3);
        assert_eq!(
            ncc_output(Some(3), b"connection reset")
                .unwrap_err()
                .exit_code(),
            6
        );
        let body =
            br#"{"error":"auth_failed","message":"Bearer fictional-token","hint":"Run ncc login"}"#;
        let message = ncc_output(Some(2), body).unwrap_err().to_string();
        assert!(!message.contains("fictional-token"));
        assert!(message.contains("Run ncc login"));
    }

    #[test]
    fn linked_project_accepts_bundle_and_resolves_unique_siblings() {
        let dir = tempdir().unwrap();
        let project = dir.path().join("Example");
        let sibling = dir.path().join("Example_Options");
        fs::create_dir(&project).unwrap();
        fs::create_dir(&sibling).unwrap();
        fs::write(project.join("Example.toc"), "## Interface: 120000").unwrap();
        fs::write(sibling.join("Example_Options.toc"), "## Interface: 120000").unwrap();
        let manifest = project.join("ncc.json");
        fs::write(
            &manifest,
            br#"{"id":23,"bundle":["Example","Example_Options"," Example_Options "]}"#,
        )
        .unwrap();
        validate_project(&project, "23").unwrap();
        assert_eq!(
            bundle_members(&project).unwrap(),
            ("23".into(), vec![sibling.clone()])
        );
        let nested = sibling.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::rename(
            sibling.join("Example_Options.toc"),
            nested.join("Example_Options.toc"),
        )
        .unwrap();
        fs::create_dir(sibling.join("directory.toc")).unwrap();
        assert!(
            matches!(validate_project(&project, "23"), Err(PublishError::Input(message))
            if message.contains("Example_Options") && message.contains(".toc"))
        );
        fs::write(manifest, br#"{"id":23,"bundle":["../escape"]}"#).unwrap();
        assert!(matches!(
            validate_project(&project, "23"),
            Err(PublishError::Input(_))
        ));
    }

    #[tokio::test]
    async fn wa_readback_pulls_string_for_the_original_project_and_version() {
        let dir = tempdir().unwrap();
        let cli = dir.path().join("ncc.cjs");
        fs::write(
            &cli,
            r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const args = process.argv.slice(2);
assert.ok(process.env.PATH);
assert.equal(process.env.USERPROFILE, process.cwd());
assert.equal(process.env.HOME, process.cwd());
assert.equal(Object.keys(process.env).some(k => k.toUpperCase().startsWith('NCC_')), false);
if (process.platform === 'win32') assert.ok(process.env.SystemRoot);
if (args[0] === 'whoami') {
  console.log(JSON.stringify({id:15}));
} else {
  assert.deepEqual(args.slice(0,5), ['wow','wa','pull','23','--out']);
  assert.deepEqual(args.slice(6), ['-o','json']);
  const reply = JSON.parse(fs.readFileSync('remote.json', 'utf8'));
  fs.writeFileSync(path.resolve(args[5]), reply.wa_str);
  console.log(JSON.stringify({saved:true, file:args[5], ...reply}));
}
"#,
        )
        .unwrap();
        let platform = NewBee::new(
            "15",
            Options {
                cli_path: Some(cli),
                profile: Some(dir.path().to_owned()),
            },
        )
        .unwrap();
        let path = dir.path().join("release.txt");
        fs::write(&path, "!WA:original").unwrap();
        let request = serde_json::from_value(json!({
            "op_id":"wa", "platform":"newbee", "action":"upload",
            "target":{"project":"23","resource":"weak_aura"}, "artifact":path,
            "metadata":{"version":"1.0.1", "changelog":"notes"}
        }))
        .unwrap();
        let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
        let Run::Plan(plan) = engine.run(PlanMode::Plan, &request).await.unwrap() else {
            panic!("expected plan")
        };
        let receipt = Receipt {
            remote_id: "23".into(),
        };
        for (id, version, code, expected) in [
            (
                23,
                "1.0.1",
                "!WA:original",
                Readback::Verified(receipt.clone()),
            ),
            (23, "1.0.1", "!WA:changed", Readback::Pending),
            (24, "1.0.1", "!WA:original", Readback::Pending),
            (23, "1.0.0", "!WA:original", Readback::Pending),
        ] {
            fs::write(
                dir.path().join("remote.json"),
                json!({"wa_id":id,"version":version,"wa_str":code}).to_string(),
            )
            .unwrap();
            assert_eq!(
                platform
                    .readback(&plan.operation, Some(&receipt))
                    .await
                    .unwrap(),
                expected
            );
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[tokio::test]
    async fn check_account_accepts_live_ncc_uid_field() {
        let dir = tempdir().unwrap();
        let cli = dir.path().join("ncc.cjs");
        fs::write(
            &cli,
            r#"
const args = process.argv.slice(2);
if (args[0] === 'whoami') {
  console.log(JSON.stringify({uid: 424242, username: 'author', module_access: {wow_mod: true}}));
} else {
  process.exit(1);
}
"#,
        )
        .unwrap();
        let platform = NewBee::new(
            "424242",
            Options {
                cli_path: Some(cli),
                profile: Some(dir.path().to_owned()),
            },
        )
        .unwrap();
        platform.check_account().await.unwrap();
        let wrong = NewBee::new(
            "999999",
            Options {
                cli_path: Some(dir.path().join("ncc.cjs")),
                profile: Some(dir.path().to_owned()),
            },
        )
        .unwrap();
        assert!(matches!(
            wrong.check_account().await,
            Err(PublishError::Capability(_))
        ));
    }
}
