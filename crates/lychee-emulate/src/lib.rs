//! Pure-logic World of Warcraft UI simulation engine for Lychee Dev.
//!
//! Incorporates adapted core modules from `Osso/wow-ui-sim`
//! (`1e975edc010e75632ada2db31d5f74c70950dd99`, GPL-3.0-only) backed by
//! `lychee-lua-vm` (`Osso/rilua@dfb33a0d`, MIT OR Apache-2.0).

#[allow(
    clippy::all,
    dead_code,
    unused_imports,
    unused_variables,
    unreachable_pub
)]
pub mod bridge;
#[allow(
    clippy::all,
    dead_code,
    unused_imports,
    unused_variables,
    unreachable_pub
)]
pub mod event;
pub mod input;
pub mod layout;
pub mod ports;
pub mod profile;
pub mod scene;
pub mod session;
#[allow(
    clippy::all,
    dead_code,
    unused_imports,
    unused_variables,
    unreachable_pub
)]
pub mod widget;
pub mod world;
#[allow(
    clippy::all,
    dead_code,
    unused_imports,
    unused_variables,
    unreachable_pub
)]
pub mod xml;

pub use input::{HostInputEvent, MouseButton, hit_test_regions};
pub use layout::{Anchor, AnchorPoint, ComputedFrame, DrawLayer, FrameNode, FrameStrata, WowRect};
pub use ports::{
    ApiCatalogOverlay, AtlasEntry, AtlasSliceRecord, BytecodeCachePolicy, CVarMetaRecord,
    DataLookup, DataProvenance, DataProvider, FallbackIntlProvider, FallbackTextMeasurer,
    IntlProvider, NullDataProvider, SourceLayer, SourceOrigin, SourceReadError,
    TextMeasureRequest, TextMeasurer, TextMetrics,
};
pub use profile::{
    AlignmentLevel, ApiCapabilitySet, BlizzardBootMode, RuntimeProfile, SourceFamily,
};
pub use scene::{
    DrawRun, FontOutlineMode, FrameScene, HitRegion, SceneInlineIcon, StrataDrawList,
    TexAddressMode, TextDrawRun, UiBlendMode, UiPoint, UiRect, UiSize, UiVertex,
    Unsupported3dRegion, vertex_flags,
};
pub use session::{
    ApplyReceipt, EmulateSession, EventRecord, FrameSummary, LoadedAddonReport, SessionConfig,
    SessionError, SessionStatus,
};
pub use world::{
    AdminAction, ApiStubRule, AuraRecord, CoverageSummary, ManualClock, UnitRecord, WorldState,
};
