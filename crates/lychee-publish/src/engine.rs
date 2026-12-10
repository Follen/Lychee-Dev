use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use sha1::Sha1;

use crate::journal::{Journal, SubmissionClaim, SubmissionEvidence, invalid_record};
use crate::platform::valid_id;
use crate::{
    Action, Artifact, ArtifactDigest, Deletion, DiagnosticStage, Operation, Outcome, Plan,
    PlanMode, PlatformId, PreflightReport, ProblemDetail, PublishError, PublishPlatform,
    PublishRequest, Readback, ReadbackOutcome, Run, State, Submission, SweepReport,
};

const MAX_ARTIFACT_BYTES: u64 = 300 * 1024 * 1024;

/// Orders publishing and readback around the durable journal.
#[derive(Debug)]
pub struct PublishEngine<'platform, P> {
    platform: &'platform P,
    journal: Journal,
    game_roots: &'platform [PathBuf],
}

impl<'platform, P: PublishPlatform> PublishEngine<'platform, P> {
    /// Bind a platform to a journal outside the game roots.
    ///
    /// # Errors
    ///
    /// Returns an error if the journal path cannot be safely resolved.
    pub fn new(
        platform: &'platform P,
        journal_path: &Path,
        game_roots: &'platform [PathBuf],
    ) -> Result<Self, PublishError> {
        Ok(Self {
            platform,
            journal: Journal::new(validate_backup_output(journal_path, game_roots)?),
            game_roots,
        })
    }

    /// Validate local inputs and hashes, or execute the operation in the selected mode.
    ///
    /// # Errors
    ///
    /// Invalid input, missing capabilities and journal failures are returned separately.
    pub async fn run(&self, mode: PlanMode, request: &PublishRequest) -> Result<Run, PublishError> {
        let (plan, artifact) = self.prepare(request)?;
        if mode == PlanMode::Plan {
            return Ok(Run::Plan(plan));
        }
        let mut operation = plan.operation;
        // Only an operation written to the journal is persisted.
        operation.state = State::Persisted;
        let id = &request.op_id;
        let is_new = self.journal.operation(id)?.is_none();
        if is_new {
            self.platform.preflight(request)?;
            self.journal.persist(&operation)?;
        }
        self.bind_original_input(&mut operation)?;
        let Some(lease) = self.journal.try_lease(id)? else {
            return self.original(id).map(Run::Execute);
        };
        if self.journal.submission(id)?.is_some()
            || self.journal.read::<Readback>(id, "outcome")?.is_some()
        {
            drop(lease);
            return self.status(id).await.map(Run::Execute);
        }
        if !is_new {
            self.platform.preflight(request)?;
        }

        let submission = Submission {
            operation: &operation,
            journal: &self.journal,
        };
        let result = self
            .platform
            .submit(&submission, request, artifact.as_ref())
            .await;
        if self.journal.submission(id)?.is_none() {
            return match result {
                Err(error @ PublishError::Rejected(_)) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::from_error(DiagnosticStage::Submit, &error),
                    )?;
                    self.journal.settle(id, "outcome", &Readback::Rejected)?;
                    self.outcome(operation).map(Run::Execute)
                }
                Err(error @ PublishError::Pending(_)) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::from_error(DiagnosticStage::Submit, &error),
                    )?;
                    self.outcome(operation).map(Run::Execute)
                }
                Err(error) => Err(error),
                Ok(_) => Err(invalid_record()),
            };
        }
        match result {
            Ok(receipt) => {
                self.journal.remember(id, &receipt)?;
                drop(lease);
                self.status(id).await.map(Run::Execute)
            }
            Err(error @ PublishError::Rejected(_)) => {
                self.journal.record_diagnostic(
                    id,
                    &ProblemDetail::from_error(DiagnosticStage::Submit, &error),
                )?;
                self.journal.settle(id, "outcome", &Readback::Rejected)?;
                self.outcome(operation).map(Run::Execute)
            }
            Err(error) => {
                self.journal.record_diagnostic(
                    id,
                    &ProblemDetail::from_error(DiagnosticStage::Submit, &error),
                )?;
                self.journal.mark(id, "unknown")?;
                self.outcome(operation).map(Run::Execute)
            }
        }
    }

    /// Run read-only online preflight checks without writing any journal state or remote mutation.
    ///
    /// # Errors
    ///
    /// Returns local validation errors or platform preflight transport/auth errors.
    pub async fn preflight_online(
        &self,
        request: &PublishRequest,
    ) -> Result<PreflightReport, PublishError> {
        let (_plan, artifact) = self.prepare(request)?;
        self.platform.preflight(request)?;
        self.platform
            .preflight_online(request, artifact.as_ref())
            .await
    }

    /// Scan and optionally delete orphan remote test resources matching a `lychee-e2e-` prefix.
    ///
    /// # Errors
    ///
    /// Returns a selection error if `prefix` does not start with `lychee-e2e-` or if sweeping is unavailable.
    pub async fn sweep_orphans(
        &self,
        prefix: &str,
        dry_run: bool,
    ) -> Result<SweepReport, PublishError> {
        if !prefix.starts_with(crate::E2E_SWEEP_PREFIX) || prefix.len() > 64 {
            return Err(PublishError::Selection(format!(
                "orphan sweeper prefix must start with '{}' and be at most 64 bytes",
                crate::E2E_SWEEP_PREFIX
            )));
        }
        self.platform.sweep_orphans(prefix, dry_run).await
    }

    /// Recover the original operation by readback alone.
    ///
    /// # Errors
    ///
    /// Returns an error if the original journal is absent, invalid or bound elsewhere.
    pub async fn status(&self, id: &str) -> Result<Outcome, PublishError> {
        let current = self.original(id)?;
        if !matches!(current.operation.state, State::Submitted | State::Unknown) {
            return Ok(current);
        }
        // A live submitter must record its explicit outcome before polling can settle it.
        let Some(_lease) = self.journal.try_lease(id)? else {
            return self.original(id);
        };
        let current = self.original(id)?;
        if current.delete_submitted
            && !current.delete_rejected
            && current.operation.state == State::Unknown
        {
            let receipt = current.receipt.as_ref().ok_or_else(invalid_record)?;
            match self
                .platform
                .readback_delete(&current.operation, receipt)
                .await
            {
                Ok(readback @ Readback::Deleted) => {
                    self.journal.clear_diagnostic(id)?;
                    self.journal.settle(id, "delete-outcome", &readback)?;
                }
                Ok(readback @ Readback::Rejected) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::rejected(
                            DiagnosticStage::DeleteReadback,
                            None,
                            "platform rejected deletion during readback",
                        ),
                    )?;
                    self.journal.settle(id, "delete-outcome", &readback)?;
                }
                Ok(_) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::pending_visibility(
                            DiagnosticStage::DeleteReadback,
                            "remote resource is still visible after deletion request",
                        ),
                    )?;
                }
                Err(error) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::from_error(DiagnosticStage::DeleteReadback, &error),
                    )?;
                }
            }
        } else if matches!(current.operation.state, State::Submitted | State::Unknown)
            && !current.delete_submitted
        {
            match self
                .platform
                .readback_with_diagnostic(&current.operation, current.receipt.as_ref())
                .await
            {
                Ok(ReadbackOutcome {
                    readback: readback @ Readback::Verified(_),
                    ..
                }) => {
                    self.journal.clear_diagnostic(id)?;
                    self.journal.settle(id, "outcome", &readback)?;
                }
                Ok(ReadbackOutcome {
                    readback: readback @ Readback::Rejected,
                    diagnostic,
                }) => {
                    let problem = diagnostic.unwrap_or_else(|| {
                        ProblemDetail::rejected(
                            DiagnosticStage::Readback,
                            None,
                            "platform readback reported rejection",
                        )
                    });
                    self.journal.record_diagnostic(id, &problem)?;
                    self.journal.settle(id, "outcome", &readback)?;
                }
                Ok(ReadbackOutcome { diagnostic, .. }) => {
                    if let Some(problem) = diagnostic {
                        self.journal.record_diagnostic(id, &problem)?;
                    } else if self.journal.diagnostic(id)?.is_none() {
                        self.journal.record_diagnostic(
                            id,
                            &ProblemDetail::pending_visibility(
                                DiagnosticStage::Readback,
                                "published changes are not yet confirmed on platform readback",
                            ),
                        )?;
                    }
                    self.journal.mark(id, "unknown")?;
                }
                Err(error) => {
                    self.journal.record_diagnostic(
                        id,
                        &ProblemDetail::from_error(DiagnosticStage::Readback, &error),
                    )?;
                    self.journal.mark(id, "unknown")?;
                }
            }
        }
        self.original(id)
    }

    /// Resolve an uncertain result using the same read-only recovery path as status.
    ///
    /// # Errors
    ///
    /// Returns identity and journal errors as in status.
    pub async fn resume(&self, id: &str) -> Result<Outcome, PublishError> {
        self.status(id).await
    }

    /// Delete a verified publication, or a separately verified DD backup whose rename failed.
    ///
    /// # Errors
    ///
    /// Returns an error for pending or rejected originals and for incomplete reference checks.
    pub async fn delete(&self, id: &str) -> Result<Outcome, PublishError> {
        let current = self.original(id)?;
        if current.delete_submitted || current.operation.state == State::Deleted {
            return self.status(id).await;
        }
        match current.operation.state {
            State::Verified => {}
            State::Unknown if current.operation.backup_rename_unconfirmed.is_some() => {}
            State::Rejected => {
                return Err(PublishError::Rejected(
                    "original operation was rejected".into(),
                ));
            }
            _ => {
                return Err(PublishError::Pending(
                    "deletion requires a verified original operation".into(),
                ));
            }
        }
        let lease = self.journal.try_lease(id)?.ok_or_else(|| {
            PublishError::Pending("original publishing operation is active".into())
        })?;
        let current = self.original(id)?;
        if current.delete_submitted {
            drop(lease);
            return self.status(id).await;
        }
        let receipt = current.receipt.as_ref().ok_or_else(invalid_record)?;
        self.platform
            .check_delete(&current.operation, receipt)
            .await?;
        self.journal.claim_delete(&current.operation, receipt)?;
        let deletion = Deletion {
            operation: &current.operation,
            receipt,
        };
        match self.platform.delete(&deletion).await {
            Ok(()) => {
                drop(lease);
                self.status(id).await
            }
            Err(error @ PublishError::Rejected(_)) => {
                self.journal.record_diagnostic(
                    id,
                    &ProblemDetail::from_error(DiagnosticStage::Delete, &error),
                )?;
                self.journal
                    .settle(id, "delete-outcome", &Readback::Rejected)?;
                self.original(id)
            }
            Err(error) => {
                self.journal.record_diagnostic(
                    id,
                    &ProblemDetail::from_error(DiagnosticStage::Delete, &error),
                )?;
                self.original(id)
            }
        }
    }

    fn prepare(&self, request: &PublishRequest) -> Result<(Plan, Option<Artifact>), PublishError> {
        let id_format = "1-128 ASCII letters, digits, '-' or '_'";
        let selection = |problem: String| Err(PublishError::Selection(problem));
        if request.platform != self.platform.id() {
            return selection(format!(
                "request platform {} does not match the configured platform {}",
                platform_name(request.platform),
                platform_name(self.platform.id())
            ));
        }
        if !valid_id(&request.op_id) {
            return selection(format!("op_id must be {id_format}"));
        }
        if !valid_id(&request.target.project) {
            return selection(format!("target.project must be {id_format}"));
        }
        if request.target.id.as_deref().is_some_and(|id| !valid_id(id)) {
            return selection(format!("target.id must be {id_format}"));
        }
        if request.action == Action::Update && request.target.id.is_none() {
            return selection("action update requires target.id (the existing remote ID)".into());
        }
        if !request.metadata.is_object() {
            return selection("metadata must be a JSON object".into());
        }
        if let Some(path) = &request.backup_output {
            validate_backup_output(path, self.game_roots)?;
            return selection(
                "backup_output is unsupported: this action produces no downloadable backup".into(),
            );
        }
        let artifact = request
            .artifact
            .as_deref()
            .map(|path| {
                if request.platform == PlatformId::Dd
                    && request.target.resource == crate::Resource::Backup
                {
                    load_bounded_artifact(
                        path,
                        request.platform,
                        crate::platforms::dd::backup::ARCHIVE_BYTE_LIMIT,
                    )
                } else {
                    load_artifact(path, request.platform)
                }
            })
            .transpose()?;
        let prerequisites = self.platform.validate(request, artifact.as_ref())?;
        let raw = serde_json::to_vec(request)
            .map_err(|_| PublishError::Input("cannot encode publishing input".into()))?;
        let digest = artifact.as_ref().map(|file| ArtifactDigest {
            blake3: blake3::hash(file.bytes()).to_hex().to_string(),
            sha1: hex::encode(Sha1::digest(file.bytes())),
            md5: hex::encode(Md5::digest(file.bytes())),
            bytes: file.bytes().len() as u64,
        });
        let operation = Operation {
            op_id: request.op_id.clone(),
            platform: request.platform,
            action: request.action,
            target: request.target.clone(),
            artifact: digest,
            state: State::Planned,
            binding: self.platform.binding().to_owned(),
            request_blake3: blake3::hash(&raw).to_hex().to_string(),
            evidence: self.platform.evidence(request, artifact.as_ref()),
            baseline: None,
            finalizing: false,
            backup_components: None,
            backup_rename_unconfirmed: None,
            receipt_conflict: None,
            newbee_file: None,
            blackbox_logo: None,
        };
        Ok((
            Plan {
                operation,
                backup_output: None,
                remote_prerequisites: prerequisites,
            },
            artifact,
        ))
    }

    fn bind_original_input(&self, expected: &mut Operation) -> Result<(), PublishError> {
        let original = self
            .journal
            .operation(&expected.op_id)?
            .ok_or_else(invalid_record)?;
        // The request and artifact hashes bind the input even when a newer adapter
        // collects additional readback fields for new operations.
        expected.evidence.clone_from(&original.evidence);
        if original != *expected {
            return Err(PublishError::Selection(
                "operation ID is bound to different original input".into(),
            ));
        }
        Ok(())
    }

    fn original(&self, id: &str) -> Result<Outcome, PublishError> {
        let operation = self.journal.operation(id)?.ok_or_else(|| {
            PublishError::Selection("original publishing operation was not found".into())
        })?;
        if operation.platform != self.platform.id() || operation.binding != self.platform.binding()
        {
            return Err(PublishError::Selection(
                "original operation is bound to another platform configuration".into(),
            ));
        }
        self.outcome(operation)
    }

    fn outcome(&self, mut operation: Operation) -> Result<Outcome, PublishError> {
        let id = &operation.op_id;
        // Read terminal facts before dependent records. A writer installs those first.
        let deletion = self.journal.read(id, "delete-outcome")?;
        let delete_submitted = self.journal.marked(id, "delete-submitted")?;
        let settled = self.journal.read(id, "outcome")?;
        let receipt = self.journal.receipt(id)?;
        let unknown = self.journal.marked(id, "unknown")?;
        let claim = self.journal.submission(id)?;
        let submitted = claim.is_some();

        operation.backup_rename_unconfirmed = if operation.platform == PlatformId::Dd
            && operation.target.resource == crate::Resource::Backup
        {
            self.journal.read(id, "backup-rename-unconfirmed")?
        } else {
            None
        };
        if operation.platform == PlatformId::Blackbox
            && matches!(
                operation.target.resource,
                crate::Resource::Plugin | crate::Resource::Project
            )
        {
            operation.blackbox_logo = self.journal.read(id, "blackbox-logo")?;
        }
        operation.state = match settled {
            Some(Readback::Verified(verified))
                if submitted && receipt.as_ref() == Some(&verified) =>
            {
                State::Verified
            }
            Some(Readback::Rejected) => State::Rejected,
            Some(_) => return Err(invalid_record()),
            None if unknown && submitted => State::Unknown,
            None if submitted => State::Submitted,
            None => State::Persisted,
        };
        let mut delete_rejected = false;
        if delete_submitted {
            if !(operation.state == State::Verified
                || (operation.state == State::Unknown
                    && operation.backup_rename_unconfirmed.is_some()))
            {
                return Err(invalid_record());
            }
            operation.state = match deletion {
                Some(Readback::Deleted) => State::Deleted,
                Some(Readback::Rejected) => {
                    delete_rejected = true;
                    operation.state
                }
                None => State::Unknown,
                Some(_) => return Err(invalid_record()),
            };
        } else if deletion.is_some() {
            return Err(invalid_record());
        }
        match claim {
            Some(SubmissionClaim::WithEvidence(SubmissionEvidence::Baseline(ids))) => {
                operation.baseline = Some(ids);
            }
            Some(SubmissionClaim::WithEvidence(SubmissionEvidence::BackupComponents(
                components,
            ))) => {
                operation.backup_components = Some(components);
            }
            Some(SubmissionClaim::WithEvidence(SubmissionEvidence::Resolved {
                baseline,
                evidence,
            })) => {
                operation.baseline = baseline;
                operation.evidence = Some(evidence);
            }
            Some(SubmissionClaim::Marker(_)) => {
                operation.baseline = self.journal.read(id, "baseline")?;
            }
            None => {}
        }
        operation.finalizing = self.journal.marked(id, "finalizing")?;
        operation.receipt_conflict = self.journal.read(id, "receipt-conflict")?;
        if operation.platform == PlatformId::Newbee
            && operation.target.resource == crate::Resource::Plugin
        {
            operation.newbee_file = self.journal.read(id, "newbee-file")?;
        }
        let diagnostic =
            if matches!(operation.state, State::Verified | State::Deleted) && !delete_rejected {
                None
            } else {
                self.journal.diagnostic(id)?
            };
        Ok(Outcome {
            operation,
            receipt,
            delete_submitted,
            delete_rejected,
            diagnostic,
        })
    }
}

/// Resolve the destination and reject paths that lead into a game installation.
///
/// # Errors
///
/// Returns an input error for a forbidden, invalid or unresolvable destination.
pub fn validate_backup_output(
    path: &Path,
    game_roots: &[PathBuf],
) -> Result<PathBuf, PublishError> {
    lychee_core::safe_output_path(path, game_roots)
        .map_err(|error| PublishError::Input(error.to_string()))
}

pub(crate) fn load_artifact(path: &Path, platform: PlatformId) -> Result<Artifact, PublishError> {
    load_bounded_artifact(path, platform, MAX_ARTIFACT_BYTES)
}

fn load_bounded_artifact(
    path: &Path,
    platform: PlatformId,
    limit: u64,
) -> Result<Artifact, PublishError> {
    let info = fs::symlink_metadata(path).map_err(artifact_io)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.contains(['\r', '\n']))
        .ok_or_else(artifact_error)?
        .to_owned();
    let bytes = if info.is_file() && !is_link(&info) {
        if platform == PlatformId::Modus
            && info.len() > crate::platforms::modus::MAX_ZIP_BYTES as u64
        {
            return Err(PublishError::Input("ModUs ZIP exceeds 200 MiB".into()));
        }
        read_artifact(path, limit)?
    } else if info.is_dir() && platform == PlatformId::Newbee && !is_link(&info) {
        directory_snapshot(path)?
    } else {
        return Err(artifact_error());
    };
    if bytes.is_empty() {
        return Err(artifact_error());
    }
    Ok(Artifact {
        name,
        path: path.to_owned(),
        bytes,
    })
}

fn read_artifact(path: &Path, limit: u64) -> Result<Vec<u8>, PublishError> {
    let file = File::open(path).map_err(artifact_io)?;
    let metadata = file.metadata().map_err(|_| artifact_error())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(artifact_error());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| artifact_error())?;
    if bytes.len() as u64 != metadata.len() {
        return Err(artifact_error());
    }
    Ok(bytes)
}

fn directory_snapshot(root: &Path) -> Result<Vec<u8>, PublishError> {
    let mut roots = vec![(String::new(), root.to_owned())];
    if let Ok((_, siblings)) = crate::platforms::newbee::bundle_members(root) {
        for sibling in siblings {
            let info = fs::symlink_metadata(&sibling).map_err(|_| artifact_error())?;
            if !info.is_dir() || is_link(&info) {
                return Err(artifact_error());
            }
            let label = sibling
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(artifact_error)?
                .to_owned();
            roots.push((format!("../{label}/"), sibling));
        }
    }
    let mut snapshot = Vec::new();
    let mut remaining = MAX_ARTIFACT_BYTES;
    for (prefix, dir_root) in roots {
        let mut pending = vec![dir_root.clone()];
        let mut paths = Vec::new();
        while let Some(directory) = pending.pop() {
            for item in fs::read_dir(directory).map_err(|_| artifact_error())? {
                let path = item.map_err(|_| artifact_error())?.path();
                let info = fs::symlink_metadata(&path).map_err(|_| artifact_error())?;
                if is_link(&info) {
                    return Err(artifact_error());
                }
                if info.is_dir() {
                    pending.push(path);
                } else if info.is_file() {
                    paths.push(path);
                } else {
                    return Err(artifact_error());
                }
            }
        }
        paths.sort_unstable();
        for path in paths {
            let rel = path
                .strip_prefix(&dir_root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(artifact_error)?;
            let name = if prefix.is_empty() {
                rel.to_owned()
            } else {
                format!("{prefix}{rel}")
            };
            let bytes = read_artifact(&path, remaining)?;
            remaining -= bytes.len() as u64;
            snapshot.extend_from_slice(&(name.len() as u64).to_le_bytes());
            snapshot.extend_from_slice(name.as_bytes());
            snapshot.extend_from_slice(blake3::hash(&bytes).as_bytes());
        }
    }
    Ok(snapshot)
}

fn is_link(info: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    info.is_symlink()
}

fn artifact_io(error: std::io::Error) -> PublishError {
    PublishError::Capability(format!("artifact is unavailable ({})", error.kind()))
}

fn artifact_error() -> PublishError {
    PublishError::Input(
        "artifact is empty, changed, too large or not a readable regular file".into(),
    )
}

fn platform_name(platform: PlatformId) -> &'static str {
    match platform {
        PlatformId::Curseforge => "curseforge",
        PlatformId::Blackbox => "blackbox",
        PlatformId::Dd => "dd",
        PlatformId::Newbee => "newbee",
        PlatformId::Modus => "modus",
    }
}
