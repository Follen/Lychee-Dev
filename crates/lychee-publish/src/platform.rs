use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;

use lychee_core::ExitCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::journal::{Journal, SubmissionEvidence};

/// Publisher identity recorded before submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlatformId {
    Curseforge,
    Blackbox,
    Dd,
    Newbee,
    Modus,
}

impl PlatformId {
    /// Wire `snake_case` name matching JSON serialization.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Curseforge => "curseforge",
            Self::Blackbox => "blackbox",
            Self::Dd => "dd",
            Self::Newbee => "newbee",
            Self::Modus => "modus",
        }
    }
}

impl fmt::Display for PlatformId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Recorded mutation. Deletion is a separate transition on a verified operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Upload,
    Create,
    Update,
}

impl Action {
    /// Wire `snake_case` name matching JSON serialization.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Create => "create",
            Self::Update => "update",
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Remote resource kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Plugin,
    WeakAura,
    Backup,
    Project,
    Share,
}

impl Resource {
    /// Wire `snake_case` name matching JSON serialization.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::WeakAura => "weak_aura",
            Self::Backup => "backup",
            Self::Project => "project",
            Self::Share => "share",
        }
    }
}

impl fmt::Display for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Project or game scope and optional preexisting resource identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub project: String,
    pub resource: Resource,
    pub id: Option<String>,
}

/// Local input for a single operation. Reuse its ID to recover the same operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::metadata::request_schema)]
pub struct PublishRequest {
    pub op_id: String,
    pub platform: PlatformId,
    pub action: Action,
    pub target: Target,
    pub artifact: Option<PathBuf>,
    /// Reserved for backup downloads. Current publish actions reject a destination.
    pub backup_output: Option<PathBuf>,
    /// Platform-specific fields. The `allOf` rules give the exact schema and an
    /// example for each platform, resource and action.
    #[serde(default = "empty_metadata")]
    pub metadata: Value,
}

fn empty_metadata() -> Value {
    Value::Object(Default::default())
}

/// Fingerprints of the exact local bytes selected for the operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactDigest {
    pub blake3: String,
    pub sha1: String,
    pub md5: String,
    pub bytes: u64,
}

/// In-memory artifact snapshot shared by the local validator and HTTP writer.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Artifact {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) bytes: Vec<u8>,
}

impl fmt::Debug for Artifact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Artifact")
            .field("name", &self.name)
            .field("byte_count", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Artifact {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Requested execution mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    Plan,
    Execute,
}

/// Validation result derived entirely from local inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    pub operation: Operation,
    pub backup_output: Option<PathBuf>,
    pub remote_prerequisites: Vec<String>,
}

/// Lifecycle state. `Planned` is the result of a plan: validated locally and
/// never written. Every journaled operation starts as `Persisted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Planned,
    Persisted,
    Submitted,
    Unknown,
    Verified,
    Rejected,
    Deleted,
}

/// Immutable journal payload. Metadata is represented by a fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub op_id: String,
    pub platform: PlatformId,
    pub action: Action,
    pub target: Target,
    pub artifact: Option<ArtifactDigest>,
    pub state: State,
    pub(crate) binding: String,
    pub(crate) request_blake3: String,
    pub(crate) evidence: Option<String>,
    pub(crate) baseline: Option<Vec<String>>,
    pub(crate) finalizing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) backup_components: Option<BTreeMap<String, BackupComponentDigest>>,
    /// Fingerprint of the uploaded groups when DD confirmed creation but did not acknowledge the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) backup_rename_unconfirmed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) receipt_conflict: Option<ReceiptConflict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) newbee_file: Option<crate::platforms::newbee::PluginFileEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) blackbox_logo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupComponentDigest {
    pub size: u64,
    pub md5: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ReceiptConflict {
    pub(crate) reported_project: Option<String>,
    pub(crate) reported_version_hash: Option<String>,
    pub(crate) reported_file: Option<String>,
}

/// Remote identity obtained while submitting the original operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub remote_id: String,
}

/// Stage where a publishing diagnostic was captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticStage {
    Preflight,
    Submit,
    Readback,
    Delete,
    DeleteReadback,
}

/// High-level classification of an unverified or failed remote state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteState {
    AwaitingReview,
    Processing,
    PendingVisibility,
    Mismatch,
    TransportError,
    AuthRequired,
    Rejected,
    ProtocolError,
}

/// Redacted machine-readable diagnostic persisted alongside a journaled operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProblemDetail {
    pub stage: DiagnosticStage,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_state: Option<RemoteState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mismatched_fields: Vec<String>,
    pub detail: String,
}

impl ProblemDetail {
    #[must_use]
    pub fn from_error(stage: DiagnosticStage, error: &PublishError) -> Self {
        let (kind, remote_state) = match error {
            PublishError::Selection(_) => ("selection", Some(RemoteState::ProtocolError)),
            PublishError::Input(_) => ("input", Some(RemoteState::Rejected)),
            PublishError::Capability(_) => ("capability", Some(RemoteState::AuthRequired)),
            PublishError::Protocol(_) => ("protocol", Some(RemoteState::ProtocolError)),
            PublishError::Rejected(_) => ("rejected", Some(RemoteState::Rejected)),
            PublishError::Pending(_) => ("pending", Some(RemoteState::TransportError)),
            PublishError::Journal(_) => ("journal", Some(RemoteState::ProtocolError)),
        };
        let detail = error.to_string();
        let http_status = extract_http_status(&detail);
        Self {
            stage,
            kind: kind.into(),
            remote_state,
            http_status,
            remote_code: None,
            mismatched_fields: Vec::new(),
            detail,
        }
    }

    #[must_use]
    pub fn awaiting_review(
        stage: DiagnosticStage,
        remote_code: Option<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            stage,
            kind: "pending".into(),
            remote_state: Some(RemoteState::AwaitingReview),
            http_status: None,
            remote_code,
            mismatched_fields: Vec::new(),
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn processing(
        stage: DiagnosticStage,
        remote_code: Option<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            stage,
            kind: "pending".into(),
            remote_state: Some(RemoteState::Processing),
            http_status: None,
            remote_code,
            mismatched_fields: Vec::new(),
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn pending_visibility(stage: DiagnosticStage, detail: impl Into<String>) -> Self {
        Self {
            stage,
            kind: "pending".into(),
            remote_state: Some(RemoteState::PendingVisibility),
            http_status: None,
            remote_code: None,
            mismatched_fields: Vec::new(),
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn mismatch(
        stage: DiagnosticStage,
        mut mismatched_fields: Vec<String>,
        detail: impl Into<String>,
    ) -> Self {
        mismatched_fields.sort();
        mismatched_fields.dedup();
        Self {
            stage,
            kind: "pending".into(),
            remote_state: Some(RemoteState::Mismatch),
            http_status: None,
            remote_code: None,
            mismatched_fields,
            detail: detail.into(),
        }
    }

    #[must_use]
    pub fn rejected(
        stage: DiagnosticStage,
        remote_code: Option<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            stage,
            kind: "rejected".into(),
            remote_state: Some(RemoteState::Rejected),
            http_status: None,
            remote_code,
            mismatched_fields: Vec::new(),
            detail: detail.into(),
        }
    }

    /// One-line summary safe for CLI error surfaces.
    #[must_use]
    pub fn summary(&self) -> String {
        if !self.mismatched_fields.is_empty() {
            return format!(
                "{} (mismatched fields: {})",
                self.detail,
                self.mismatched_fields.join(", ")
            );
        }
        self.detail.clone()
    }
}

fn extract_http_status(text: &str) -> Option<u16> {
    let idx = text.find("HTTP ")?;
    let digits: String = text[idx + 5..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (digits.len() == 3)
        .then(|| digits.parse::<u16>().ok())
        .flatten()
}

/// Readback result paired with an optional redacted diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadbackOutcome {
    pub readback: Readback,
    pub diagnostic: Option<ProblemDetail>,
}

impl ReadbackOutcome {
    #[must_use]
    pub fn from_readback(readback: Readback) -> Self {
        Self {
            readback,
            diagnostic: None,
        }
    }

    #[must_use]
    pub fn verified(receipt: Receipt) -> Self {
        Self {
            readback: Readback::Verified(receipt),
            diagnostic: None,
        }
    }

    #[must_use]
    pub fn deleted() -> Self {
        Self {
            readback: Readback::Deleted,
            diagnostic: None,
        }
    }

    #[must_use]
    pub fn pending(diagnostic: ProblemDetail) -> Self {
        Self {
            readback: Readback::Pending,
            diagnostic: Some(diagnostic),
        }
    }

    #[must_use]
    pub fn rejected(diagnostic: ProblemDetail) -> Self {
        Self {
            readback: Readback::Rejected,
            diagnostic: Some(diagnostic),
        }
    }
}

/// Single check inside an online read-only preflight report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PreflightCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// Result of a read-only online preflight check before any mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PreflightReport {
    pub platform: PlatformId,
    pub ok: bool,
    pub binding: String,
    pub checks: Vec<PreflightCheck>,
}

/// Hard-coded synthetic prefix required for orphan test resource sweeping.
pub const E2E_SWEEP_PREFIX: &str = "lychee-e2e-";

/// Remote test resource matched by the prefix-locked orphan sweeper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SweepCandidate {
    pub resource: Resource,
    pub project: String,
    pub remote_id: String,
    pub label: String,
}

/// Failure encountered while sweeping a single matched orphan test resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SweepFailure {
    pub candidate: SweepCandidate,
    pub reason: String,
}

/// Read-only platform catalog of dynamic game versions, categories, and author-owned items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogReport {
    pub platform: PlatformId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<Resource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Platform game types, branches, or game version catalogs.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub game_versions: Value,
    /// Platform category or tag definitions for the selected resource.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub categories: Value,
    /// Author-owned items or release rows visible to the authenticated account.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Value>,
}

/// Result of scanning and optionally deleting prefix-matched orphan test resources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SweepReport {
    pub platform: PlatformId,
    pub prefix: String,
    pub dry_run: bool,
    pub matched: Vec<SweepCandidate>,
    pub deleted: Vec<SweepCandidate>,
    pub failed: Vec<SweepFailure>,
}

/// Platform readback evidence for the original mutation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Readback {
    Pending,
    Verified(Receipt),
    Rejected,
    Deleted,
}

/// Observable journal state returned by execution or status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Outcome {
    pub operation: Operation,
    pub receipt: Option<Receipt>,
    pub delete_submitted: bool,
    pub delete_rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<ProblemDetail>,
}

impl Outcome {
    /// Map the recorded state to the CLI's exit contract.
    pub fn exit_code(&self) -> u8 {
        if self.delete_rejected {
            return ExitCode::ExternalOrBusinessFailure.as_u8();
        }
        match self.operation.state {
            State::Rejected => ExitCode::ExternalOrBusinessFailure,
            State::Verified | State::Deleted => ExitCode::Complete,
            State::Planned | State::Persisted | State::Submitted | State::Unknown => {
                ExitCode::Pending
            }
        }
        .as_u8()
    }
}

/// Result of executing the selected mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Run {
    Plan(Plan),
    Execute(Outcome),
}

/// Publishing failures without credentials, signed URLs or raw remote bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum PublishError {
    Selection(String),
    Input(String),
    Capability(String),
    Protocol(String),
    Rejected(String),
    Pending(String),
    Journal(String),
}

impl PublishError {
    pub(crate) fn redact_if(
        mut self,
        fallback: &str,
        contains_secret: impl FnOnce(&str) -> bool,
    ) -> Self {
        let message = match &mut self {
            Self::Selection(s)
            | Self::Input(s)
            | Self::Capability(s)
            | Self::Protocol(s)
            | Self::Rejected(s)
            | Self::Pending(s)
            | Self::Journal(s) => s,
        };
        if contains_secret(message) {
            fallback.clone_into(message);
        }
        self
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Selection(_) => ExitCode::InvalidArgs,
            Self::Capability(_) => ExitCode::CapabilityOrEnv,
            Self::Input(_) | Self::Protocol(_) => ExitCode::InvalidInputOrProtocol,
            Self::Rejected(_) => ExitCode::ExternalOrBusinessFailure,
            Self::Pending(_) => ExitCode::Pending,
            Self::Journal(_) => ExitCode::Internal,
        }
        .as_u8()
    }
}

impl fmt::Display for PublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Selection(message)
            | Self::Input(message)
            | Self::Capability(message)
            | Self::Protocol(message)
            | Self::Rejected(message)
            | Self::Pending(message)
            | Self::Journal(message) => message,
        };
        f.write_str(message)
    }
}

impl std::error::Error for PublishError {}

/// Capability to record a submission while the engine holds the operation lease.
#[derive(Debug)]
pub struct Submission<'journal> {
    pub(crate) operation: &'journal Operation,
    pub(crate) journal: &'journal Journal,
}

impl Submission<'_> {
    pub fn operation(&self) -> &Operation {
        self.operation
    }

    /// Record the durable claim immediately before the first remote mutation.
    ///
    /// # Errors
    ///
    /// Returns an error if the journal cannot record the claim or was already claimed.
    pub fn claim(&self) -> Result<(), PublishError> {
        self.journal.claim(&self.operation.op_id, None)
    }

    pub(crate) fn claim_with_evidence(
        &self,
        evidence: SubmissionEvidence,
    ) -> Result<(), PublishError> {
        self.journal.claim(&self.operation.op_id, Some(evidence))
    }

    pub(crate) fn mark_finalizing(&self) -> Result<(), PublishError> {
        if !self.journal.mark(&self.operation.op_id, "finalizing")? {
            return Err(crate::journal::invalid_record());
        }
        Ok(())
    }

    pub(crate) fn remember_backup_rename_failure(
        &self,
        groups_hash: &str,
    ) -> Result<(), PublishError> {
        self.journal
            .remember_backup_rename_failure(&self.operation.op_id, groups_hash)
    }

    pub(crate) fn remember_blackbox_logo(&self, url: &str) -> Result<(), PublishError> {
        self.journal
            .remember_blackbox_logo(&self.operation.op_id, url)
    }

    pub(crate) fn remember_receipt_conflict(
        &self,
        conflict: &ReceiptConflict,
    ) -> Result<(), PublishError> {
        self.journal
            .remember_conflict(&self.operation.op_id, conflict)
    }

    /// Save the platform's original identity before taking a subsequent write step.
    ///
    /// # Errors
    ///
    /// Returns an error if the identity is invalid or differs from the saved receipt.
    pub fn remember(&self, receipt: &Receipt) -> Result<(), PublishError> {
        self.journal.remember(&self.operation.op_id, receipt)
    }
}

/// Capability created after the engine records reference-checked delete intent.
#[derive(Debug)]
pub struct Deletion<'journal> {
    pub(crate) operation: &'journal Operation,
    pub(crate) receipt: &'journal Receipt,
}

impl Deletion<'_> {
    pub fn operation(&self) -> &Operation {
        self.operation
    }

    pub fn receipt(&self) -> &Receipt {
        self.receipt
    }
}

/// Platform-specific transport, validation and readback.
pub trait PublishPlatform: Send + Sync {
    fn id(&self) -> PlatformId;

    /// Stable, credential-free endpoint and account/configuration identity.
    fn binding(&self) -> &str;

    /// Local validation and human-readable runtime prerequisites. Must be pure.
    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError>;

    /// Compute a local fingerprint of the fields the platform can read back.
    fn evidence(&self, _request: &PublishRequest, _artifact: Option<&Artifact>) -> Option<String> {
        None
    }

    /// Resolve execution prerequisites before the journal issues submission.
    fn preflight(&self, _request: &PublishRequest) -> Result<(), PublishError> {
        Ok(())
    }

    /// Perform the original operation once. Claim submission before the first mutation.
    fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> impl Future<Output = Result<Receipt, PublishError>> + Send;

    /// Check the original operation without issuing a mutation.
    fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> impl Future<Output = Result<Readback, PublishError>> + Send;

    /// Check the original operation and return any structured redacted diagnostic.
    fn readback_with_diagnostic(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> impl Future<Output = Result<ReadbackOutcome, PublishError>> + Send {
        async move {
            self.readback(operation, receipt)
                .await
                .map(ReadbackOutcome::from_readback)
        }
    }

    /// Perform read-only online checks against the platform before any mutation.
    fn preflight_online(
        &self,
        _request: &PublishRequest,
        _artifact: Option<&Artifact>,
    ) -> impl Future<Output = Result<PreflightReport, PublishError>> + Send {
        async move {
            Ok(PreflightReport {
                platform: self.id(),
                ok: true,
                binding: self.binding().to_owned(),
                checks: vec![PreflightCheck {
                    name: "local_preflight".into(),
                    ok: true,
                    detail: "local configuration validated; online checks unavailable".into(),
                }],
            })
        }
    }

    /// Fetch read-only platform catalogs (game versions, categories, and author-owned items).
    fn catalog(
        &self,
        _resource: Option<Resource>,
        _project: Option<&str>,
    ) -> impl Future<Output = Result<CatalogReport, PublishError>> + Send {
        async {
            Err(PublishError::Capability(
                "platform catalog query unavailable".into(),
            ))
        }
    }

    /// Scan and optionally delete orphan remote resources matching a required `lychee-e2e-` prefix.
    fn sweep_orphans(
        &self,
        _prefix: &str,
        _dry_run: bool,
    ) -> impl Future<Output = Result<SweepReport, PublishError>> + Send {
        async {
            Err(PublishError::Capability(
                "platform orphan sweeper unavailable".into(),
            ))
        }
    }

    /// Succeed only with positive evidence of complete coverage and zero references.
    fn check_delete(
        &self,
        _operation: &Operation,
        _receipt: &Receipt,
    ) -> impl Future<Output = Result<(), PublishError>> + Send {
        async {
            Err(PublishError::Capability(
                "platform reference check unavailable".into(),
            ))
        }
    }

    /// Issue one deletion after the original write and delete admission are verified.
    fn delete(
        &self,
        _deletion: &Deletion<'_>,
    ) -> impl Future<Output = Result<(), PublishError>> + Send {
        async {
            Err(PublishError::Capability(
                "platform deletion unavailable".into(),
            ))
        }
    }

    /// Check complete platform readback for the original deletion.
    fn readback_delete(
        &self,
        _operation: &Operation,
        _receipt: &Receipt,
    ) -> impl Future<Output = Result<Readback, PublishError>> + Send {
        async { Ok(Readback::Pending) }
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::{Action, PlatformId, Resource};

    #[test]
    fn enum_display_matches_serde_wire_names() {
        for platform in [
            PlatformId::Curseforge,
            PlatformId::Blackbox,
            PlatformId::Dd,
            PlatformId::Newbee,
            PlatformId::Modus,
        ] {
            assert_eq!(
                platform.to_string(),
                serde_json::to_value(platform).unwrap().as_str().unwrap()
            );
        }
        for action in [Action::Upload, Action::Create, Action::Update] {
            assert_eq!(
                action.to_string(),
                serde_json::to_value(action).unwrap().as_str().unwrap()
            );
        }
        for resource in [
            Resource::Plugin,
            Resource::WeakAura,
            Resource::Backup,
            Resource::Project,
            Resource::Share,
        ] {
            assert_eq!(
                resource.to_string(),
                serde_json::to_value(resource).unwrap().as_str().unwrap()
            );
        }
    }
}
