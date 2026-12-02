//! Transactional add-on publishing with durable readback and local planning.

mod engine;
mod journal;
pub mod leveldb;
pub mod metadata;
mod platform;
pub mod platforms;
pub mod sqlite_wal;

pub use engine::{PublishEngine, validate_backup_output};
pub use platform::{
    Action, Artifact, ArtifactDigest, Deletion, Operation, Outcome, Plan, PlanMode, PlatformId,
    PublishError, PublishPlatform, PublishRequest, Readback, Receipt, Resource, Run, State,
    Submission, Target,
};
