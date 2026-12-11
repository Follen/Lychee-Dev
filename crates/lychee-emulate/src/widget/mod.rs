// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-widget/src/lib.rs, GPL-3.0-only).
//! Profile-neutral widget types, identities and geometry.
pub mod atlas;
pub(crate) mod clamp_geometry;
pub(crate) mod editbox;
mod editbox_history;
mod frame;
mod frame_size;
pub mod property_tree;
mod registry;
pub mod types;

pub use crate::fx_hash::FxHashMap;
pub use atlas::NineSliceAtlasInfo;
pub use clamp_geometry::{ClampGeometryAuxWord, ClampInsetAccessInput};
pub use editbox::EditBoxPresentation;
pub use frame::Frame;
pub use property_tree::{ClipState, PreLayoutProperties, PropertyTree};
pub use registry::{AnchorCyclePath, RenderDirtyBatch, RenderDirtySource, WidgetRegistry};
pub(crate) const UNTRUSTED_LAYOUT_SCRIPT_EXECUTION: u64 = 8;
pub use types::{Anchor, AnchorPoint, DrawLayer, FrameStrata, WidgetType, frame_types::*};
use types::{frame_enums, frame_types};

/// Blend mode for quad rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum BlendMode {
    /// Standard alpha blending: src * alpha + dst * (1 - alpha)
    #[default]
    Alpha = 0,
    /// Additive blending: src + dst (for highlight textures)
    Additive = 1,
    /// Multiply source and destination colors.
    Modulate = 2,
    /// Replace destination color without alpha blending.
    Opaque = 3,
    /// Discard fragments below the alpha cutoff.
    AlphaKey = 4,
    /// Multiply the source and destination, then double the result.
    Mod2x = 5,
}

impl BlendMode {
    pub fn from_token(token: &str) -> Self {
        use crate::UiBlendMode;
        match UiBlendMode::from_wow_token(token) {
            UiBlendMode::Disable => Self::Opaque,
            UiBlendMode::Blend => Self::Alpha,
            UiBlendMode::AlphaKey => Self::AlphaKey,
            UiBlendMode::Add => Self::Additive,
            UiBlendMode::Mod => Self::Modulate,
            UiBlendMode::Mod2x => Self::Mod2x,
        }
    }
}

pub type LayoutRect = crate::UiRect;
