//! Coordinates are physical pixels with the origin at the top left. Clip rectangles are half open.

pub const FLAG_CIRCLE_CLIP: u32 = 0x100;
pub const FLAG_COOLDOWN_SWIPE: u32 = 0x200;
pub const FLAG_MASK_LUMINANCE: u32 = 0x800;
pub const FLAG_COOLDOWN_REVERSE: u32 = 0x1000;
pub const FLAG_MASK1_LUMINANCE: u32 = 0x2000;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UiVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    pub local_uv: [f32; 2],
    pub mask_uv: [[f32; 2]; 2],
    /// Min U/V and max U/V for tiling within a texture.
    pub uv_rect: [f32; 4],
    pub flags: u32,
    pub desaturation: f32,
    pub cooldown_progress: f32,
}

impl Default for UiVertex {
    fn default() -> Self {
        Self {
            position: [0.; 2],
            uv: [0.; 2],
            color: [1.; 4],
            local_uv: [0.; 2],
            mask_uv: [[0.; 2]; 2],
            uv_rect: [0., 0., 1., 1.],
            flags: 0,
            desaturation: 0.,
            cooldown_progress: 0.,
        }
    }
}

const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<UiVertex>() == 84);
    assert!(offset_of!(UiVertex, position) == 0);
    assert!(offset_of!(UiVertex, uv) == 8);
    assert!(offset_of!(UiVertex, color) == 16);
    assert!(offset_of!(UiVertex, local_uv) == 32);
    assert!(offset_of!(UiVertex, mask_uv) == 40);
    assert!(offset_of!(UiVertex, uv_rect) == 56);
    assert!(offset_of!(UiVertex, flags) == 72);
    assert!(offset_of!(UiVertex, desaturation) == 76);
    assert!(offset_of!(UiVertex, cooldown_progress) == 80);
};

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiBlendMode {
    Disable,
    Blend,
    AlphaKey,
    Add,
    Mod,
    Mod2x,
}
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexAddressMode {
    Clamp,
    TileU,
    TileV,
    TileUV,
}

#[derive(Debug, Clone)]
pub struct DrawRun {
    pub index_start: u32,
    pub index_count: u32,
    pub blend_mode: UiBlendMode,
    pub scissor_rect: [i32; 4],
    pub address_mode: TexAddressMode,
    pub texture_srv_id: Option<u32>,
    pub mask0_srv_id: Option<u32>,
    pub mask1_srv_id: Option<u32>,
}

pub fn intersect_clip(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    [left, top, a[2].min(b[2]).max(left), a[3].min(b[3]).max(top)]
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FontOutline {
    #[default]
    None,
    Outline,
    ThickOutline,
}
#[derive(Debug, Clone)]
pub struct InlineIcon {
    /// UTF-16 index of the U+FFFC placeholder.
    pub uv_rect: [f32; 4],
    pub utf16_index: u32,
    pub size: [f32; 2],
    pub texture_srv_id: u32,
}
#[derive(Debug, Clone)]
pub struct TextDrawRun {
    /// Draw before this geometry run, or after the last run at runs.len().
    pub before_run: usize,
    pub text: String,
    pub font_key: String,
    pub size: f32,
    pub origin: [f32; 2],
    pub wrap_width: f32,
    pub word_wrap: bool,
    pub justify_h: lychee_emulate::widget::TextJustify,
    pub line_spacing: f32,
    pub color_spans: Vec<lychee_emulate::scene::TextColorSpan>,
    pub color: [f32; 4],
    pub shadow_offset: [f32; 2],
    pub shadow_color: [f32; 4],
    pub outline: FontOutline,
    pub monochrome: bool,
    pub inline_icons: Vec<InlineIcon>,
    pub scissor_rect: [i32; 4],
}
#[derive(Clone, Debug, Default)]
pub struct FrameScene {
    pub vertices: Vec<UiVertex>,
    pub indices: Vec<u32>,
    pub runs: Vec<DrawRun>,
    pub text: Vec<TextDrawRun>,
    /// Linear RGBA, as accepted by ClearRenderTargetView.
    pub clear: [f32; 4],
}
#[derive(Clone, Debug, PartialEq)]
pub struct RenderFingerprint {
    pub build: String,
    pub viewport: [u32; 2],
    pub ui_scale: f32,
    pub font_hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostInputEvent {
    MouseMove([i32; 2]),
    MouseDown(MouseButton, [i32; 2]),
    MouseUp(MouseButton, [i32; 2]),
    MouseWheel { position: [i32; 2], delta: [i32; 2] },
    KeyDown(u32),
    KeyUp(u32),
    Char(char),
    ImePreedit { text: String, cursor: usize },
    ImeCommit(String),
    ImeCancel,
    Resize([u32; 2]),
    Dpi(u32),
    FocusLost,
}

#[derive(Clone, Debug)]
pub struct TextureMips {
    pub size: [u32; 2],
    pub levels: Vec<Vec<u8>>,
}
#[derive(Clone, Debug)]
pub enum GpuTextureUpload {
    Rgba8(TextureMips),
    Bc1Srgb(TextureMips),
    Bc2Srgb(TextureMips),
    Bc3Srgb(TextureMips),
}
