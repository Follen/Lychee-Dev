//! Transactional add-on publishing with durable readback and local planning.

#[cfg(test)]
extern crate self as lychee_publish;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

mod engine;
mod journal;
pub mod metadata;
mod platform;
pub mod platforms;
pub mod session;

pub use engine::{PublishEngine, validate_backup_output};
pub use platform::{
    Action, Artifact, ArtifactDigest, CatalogReport, Deletion, DiagnosticStage, E2E_SWEEP_PREFIX,
    Operation, Outcome, Plan, PlanMode, PlatformId, PreflightCheck, PreflightReport, ProblemDetail,
    PublishError, PublishPlatform, PublishRequest, Readback, ReadbackOutcome, Receipt, RemoteState,
    Resource, Run, State, Submission, SweepCandidate, SweepFailure, SweepReport, Target,
};
pub use platforms::http::{CassetteEntry, CassetteRecorder, record_cassettes};
