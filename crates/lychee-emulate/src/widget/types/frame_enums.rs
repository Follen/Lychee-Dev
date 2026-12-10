// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-widget/src/widget/frame_enums.rs, GPL-3.0-only).
//! Frame-related enums: FrameStrata, DrawLayer.

macro_rules! enum_names {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        pub fn from_str(s: &str) -> Option<Self> {
            $(if s.eq_ignore_ascii_case($name) { return Some(Self::$variant); })+
            None
        }

        pub fn as_str(&self) -> &'static str {
            match self { $(Self::$variant => $name,)+ }
        }
    };
}

/// Frame strata (draw order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum FrameStrata {
    World,
    Background,
    Low,
    #[default]
    Medium,
    High,
    Dialog,
    Fullscreen,
    FullscreenDialog,
    Tooltip,
}

impl FrameStrata {
    /// Number of strata variants (for fixed-size arrays/vecs).
    pub const COUNT: usize = 9;

    /// Convert to index (0..COUNT) for array indexing.
    pub fn as_index(self) -> usize {
        self as usize
    }

    enum_names! {
        World => "WORLD",
        Background => "BACKGROUND",
        Low => "LOW",
        Medium => "MEDIUM",
        High => "HIGH",
        Dialog => "DIALOG",
        Fullscreen => "FULLSCREEN",
        FullscreenDialog => "FULLSCREEN_DIALOG",
        Tooltip => "TOOLTIP",
    }
}

/// Draw layer for regions (textures/fontstrings) within a frame.
/// Determines render order: BACKGROUND < BORDER < ARTWORK < OVERLAY < HIGHLIGHT
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum DrawLayer {
    Background = 1,
    Border = 2,
    #[default]
    Artwork = 3,
    Overlay = 4,
    Highlight = 5,
}

impl DrawLayer {
    enum_names! {
        Background => "BACKGROUND",
        Border => "BORDER",
        Artwork => "ARTWORK",
        Overlay => "OVERLAY",
        Highlight => "HIGHLIGHT",
    }
}
