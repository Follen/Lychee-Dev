//! Pure-logic World of Warcraft UI simulation engine for Lychee Dev.
//!
//! Incorporates adapted core modules from `Osso/wow-ui-sim`
//! (`1e975edc010e75632ada2db31d5f74c70950dd99`, GPL-3.0-only) backed by
//! `lychee-lua-vm` (`Osso/rilua@dfb33a0d`, MIT OR Apache-2.0).
//! The generation-owned engine also adapts Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).

#[allow(clippy::all, unused_imports, unused_variables, unreachable_pub)]
pub mod bridge;
#[allow(clippy::all, unused_imports, unused_variables, unreachable_pub)]
pub mod event;
pub(crate) mod fx_hash;
pub mod input;
pub mod input_dispatch;
pub mod layout;
pub mod ports;
pub mod profile;
pub mod scene;
pub mod scene_emit;
pub mod session;
#[allow(clippy::all, unused_imports, unused_variables, unreachable_pub)]
pub mod widget;
pub mod world;
#[allow(clippy::all, unused_imports, unused_variables, unreachable_pub)]
pub mod xml;

pub use input::{HostInputEvent, MouseButton, hit_test_regions};
pub use ports::{
    ApiCatalogOverlay, AtlasEntry, AtlasSliceRecord, BytecodeCachePolicy, CVarMetaRecord,
    DataLookup, DataProvenance, DataProvider, FallbackIntlProvider, FallbackTextMeasurer,
    IntlProvider, ItemTooltipQuery, ItemTooltipRecord, NullDataProvider, SourceLayer, SourceOrigin,
    SourceReadError, TextMeasureIcon, TextMeasureRequest, TextMeasurer, TextMetrics,
};
pub use profile::{
    AlignmentLevel, ApiCapabilitySet, BlizzardBootMode, RuntimeProfile, SourceFamily,
};
pub use scene::{
    DrawRun, FontOutlineMode, FrameScene, HitRegion, PostProcessConfig, SceneInlineIcon,
    StrataDrawList, TexAddressMode, TexFilterMode, TexWrapMode, TextDrawRun, UiBlendMode, UiPoint,
    UiRect, UiSize, UiVertex, Unsupported3dRegion, vertex_flags,
};
pub use session::{
    ApplyReceipt, EmulateSession, EventRecord, FrameSummary, LoadedAddonReport, SessionConfig,
    SessionError, SessionStatus,
};
pub use world::{
    ActionPlan, AdminAction, ApiStubRule, AuraRecord, CoverageSummary, ManualClock, UnitRecord,
    WorldState,
};

mod c_api;
mod compat;
pub use c_api::gameplay::{AccountRegion, EventSchedule, GameplayState, PetBattleQueueState};
pub use c_api::offline_contracts::has_contract as has_offline_contract;
pub mod cvars;
pub mod loader;
pub mod lua_api;
pub mod saved_vars;
pub mod startup;
pub mod toc;
pub use lua_api::{
    CursorShape, RecordedSound, ResizeAnchor, SimState, SoundRequest, SoundSource, WowLuaEnv,
};
