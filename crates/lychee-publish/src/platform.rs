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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct BackupComponentDigest {
    pub(crate) size: u64,
    pub(crate) md5: String,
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
