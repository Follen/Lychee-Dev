//! Transactional add-on publishing with durable readback and local planning.

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod fixture;

mod engine;
mod journal;
pub mod metadata;
mod platform;
pub mod platforms;
pub mod session;

pub use engine::{PublishEngine, validate_backup_output};
pub use platform::{
    Action, Artifact, ArtifactDigest, Deletion, Operation, Outcome, Plan, PlanMode, PlatformId,
    PublishError, PublishPlatform, PublishRequest, Readback, Receipt, Resource, Run, State,
    Submission, Target,
};
