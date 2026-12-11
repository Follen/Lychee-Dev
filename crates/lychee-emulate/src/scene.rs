use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Pure 2D geometry primitives replacing `iced::{Point, Size, Rectangle}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl UiRect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, p: UiPoint) -> bool {
        p.x >= self.x && p.x < self.x + self.width && p.y >= self.y && p.y < self.y + self.height
    }

    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        if right > left && bottom > top {
            Some(Self::new(left, top, right - left, bottom - top))
        } else {
            None
        }
    }
}

/// Full 6 WoW 2D UI blend modes aligned with Wow.exe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(u32)]
pub enum UiBlendMode {
    Disable = 0,
    #[default]
    Blend = 1,
    AlphaKey = 2,
    Add = 3,
    Mod = 4,
    Mod2x = 5,
}

impl UiBlendMode {
    pub fn from_wow_token(token: &str) -> Self {
        if token.eq_ignore_ascii_case("DISABLE") {
            Self::Disable
        } else if token.eq_ignore_ascii_case("ALPHAKEY") {
            Self::AlphaKey
        } else if token.eq_ignore_ascii_case("ADD") {
            Self::Add
        } else if token.eq_ignore_ascii_case("MOD") {
            Self::Mod
        } else if token.eq_ignore_ascii_case("MOD2X") {
            Self::Mod2x
        } else {
            Self::Blend
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TexAddressMode {
    #[default]
    Clamp,
    TileU,
    TileV,
    TileUv,
}

/// All 6 WoW texture wrap modes verified from `Wow.exe` `ps_ui.bls` (lines 285-329).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TexWrapMode {
    #[default]
    Clamp = 0,
    Repeat = 1,
    ClampToBlack = 2,
    ClampToBlackAdditive = 3,
    ClampToWhite = 4,
    Mirror = 5,
}

impl TexWrapMode {
    pub fn from_wow_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("REPEAT") {
            Self::Repeat
        } else if s.eq_ignore_ascii_case("CLAMPTOBLACKADDITIVE") {
            Self::ClampToBlackAdditive
        } else if s.eq_ignore_ascii_case("CLAMPTOBLACK") {
            Self::ClampToBlack
        } else if s.eq_ignore_ascii_case("CLAMPTOWHITE") {
            Self::ClampToWhite
        } else if s.eq_ignore_ascii_case("MIRROR") {
            Self::Mirror
        } else {
            Self::Clamp
        }
    }
}

/// Texture sampler filter mode matching `Texture:SetTexture(..., filterMode)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TexFilterMode {
    #[default]
    Trilinear = 0,
    Linear = 1,
    Nearest = 2,
}

impl TexFilterMode {
    pub fn from_wow_str(s: &str) -> Self {
        if s.eq_ignore_ascii_case("NEAREST") {
            Self::Nearest
        } else if s.eq_ignore_ascii_case("LINEAR") {
            Self::Linear
        } else {
            Self::Trilinear
        }
    }
}

/// Full-screen post-processing configuration matching `Wow.exe` `ps_ffxcolorcorrection.bls`
/// (`contrast`, `brightness`, `gamma`) and `colorblindSimulator` / `colorblindWeaknessFactor`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PostProcessConfig {
    pub contrast: f32,
    pub brightness: f32,
    pub gamma: f32,
    /// `0` = off, `1` = Protanopia, `2` = Deuteranopia, `3` = Tritanopia.
    pub colorblind_mode: u8,
    pub colorblind_strength: f32,
}

impl Default for PostProcessConfig {
    fn default() -> Self {
        Self {
            contrast: 1.0,
            brightness: 0.0,
            gamma: 1.0,
            colorblind_mode: 0,
            colorblind_strength: 1.0,
        }
    }
}

impl PostProcessConfig {
    pub fn is_identity(self) -> bool {
        (self.contrast - 1.0).abs() <= 1e-4
            && self.brightness.abs() <= 1e-4
            && (self.gamma - 1.0).abs() <= 1e-4
            && (self.colorblind_mode == 0 || self.colorblind_strength <= 1e-4)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FontOutlineMode {
    #[default]
    None,
    Outline,
    ThickOutline,
}

/// Vertex flags bitmask shared with D3D11 HLSL `quad.hlsl`.
pub mod vertex_flags {
    pub const BLEND_MASK: u32 = 0x0F;
    pub const CIRCLE_CLIP: u32 = 1 << 8;
    pub const COOLDOWN_SWIPE: u32 = 1 << 9;
    pub const COOLDOWN_REVERSE: u32 = 1 << 10;
    pub const MASK0_LUMINANCE: u32 = 1 << 11;
    pub const MASK1_LUMINANCE: u32 = 1 << 12;
    pub const TILE_U: u32 = 1 << 13;
    pub const TILE_V: u32 = 1 << 14;
    pub const GLYPH_MONOCHROME: u32 = 1 << 15;
    pub const SNAP_PIXEL_GRID: u32 = 1 << 16;
}

/// Platform-neutral GPU vertex matching D3D11 input layout.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct UiVertex {
    pub position: [f32; 2],
    pub tex_coords: [f32; 2],
    pub color: [f32; 4],
    pub local_uv: [f32; 2],
    pub mask0_uv: [f32; 2],
    pub mask1_uv: [f32; 2],
    pub mask2_uv: [f32; 2],
    pub desat_and_progress: [f32; 2],
    pub tex_slot: i32,
    pub mask0_slot: i32,
    pub mask1_slot: i32,
    pub mask2_slot: i32,
    pub flags: u32,
    pub cell_bounds: [f32; 4],
    pub texel_snapping_bias: f32,
}

// Compile-time layout assertions matching D3D11_INPUT_ELEMENT_DESC (no hand-counted drift).
const _: () = assert!(std::mem::size_of::<UiVertex>() == 112);
const _: () = assert!(std::mem::align_of::<UiVertex>() == 4);
const _: () = assert!(std::mem::offset_of!(UiVertex, position) == 0);
const _: () = assert!(std::mem::offset_of!(UiVertex, tex_coords) == 8);
const _: () = assert!(std::mem::offset_of!(UiVertex, color) == 16);
const _: () = assert!(std::mem::offset_of!(UiVertex, local_uv) == 32);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask0_uv) == 40);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask1_uv) == 48);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask2_uv) == 56);
const _: () = assert!(std::mem::offset_of!(UiVertex, desat_and_progress) == 64);
const _: () = assert!(std::mem::offset_of!(UiVertex, tex_slot) == 72);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask0_slot) == 76);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask1_slot) == 80);
const _: () = assert!(std::mem::offset_of!(UiVertex, mask2_slot) == 84);
const _: () = assert!(std::mem::offset_of!(UiVertex, flags) == 88);
const _: () = assert!(std::mem::offset_of!(UiVertex, cell_bounds) == 92);
const _: () = assert!(std::mem::offset_of!(UiVertex, texel_snapping_bias) == 108);

/// Explicit batch key; adjacent draws merge only when every key matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct DrawRun {
    pub index_start: u32,
    pub index_count: u32,
    pub blend_mode: UiBlendMode,
    pub scissor_rect: [i32; 4],
    pub address_mode: TexAddressMode,
    pub texture_srv_id: Option<u32>,
    pub mask0_srv_id: Option<u32>,
    pub mask1_srv_id: Option<u32>,
    #[serde(default)]
    pub mask2_srv_id: Option<u32>,
    #[serde(default)]
    pub filter_mode: TexFilterMode,
    #[serde(default)]
    pub wrap_u: TexWrapMode,
    #[serde(default)]
    pub wrap_v: TexWrapMode,
    #[serde(default)]
    pub mask_wrap: [[TexWrapMode; 2]; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TextColorSpan {
    pub start: u32,
    pub length: u32,
    pub color: [f32; 4],
}

fn full_uv() -> [f32; 4] {
    [0., 0., 1., 1.]
}

/// Inline icon placeholder (`|T...|t` / `|A...|a`) embedded at a UTF-16 `U+FFFC` slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneInlineIcon {
    #[serde(default = "full_uv")]
    pub uv_rect: [f32; 4],
    pub utf16_index: u32,
    pub width: f32,
    pub height: f32,
    pub texture_srv_id: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TextDrawRun {
    /// Geometry run index in the owning `StrataDrawList` before which this text must draw
    /// (preserves exact intra-strata Z-order interleaving).
    #[serde(default)]
    pub before_run: usize,
    pub frame_id: u64,
    pub rect: UiRect,
    pub scissor_rect: [i32; 4],
    pub text: String,
    pub font_key: String,
    pub font_height: f32,
    #[serde(default)]
    pub line_spacing: f32,
    #[serde(default)]
    pub color_spans: Vec<TextColorSpan>,
    pub color: [f32; 4],
    pub shadow_offset: [f32; 2],
    pub shadow_color: [f32; 4],
    pub outline: FontOutlineMode,
    pub monochrome: bool,
    pub justify_h: std::borrow::Cow<'static, str>,
    pub justify_v: std::borrow::Cow<'static, str>,
    #[serde(default = "default_true")]
    pub word_wrap: bool,
    #[serde(default)]
    pub max_lines: u32,
    #[serde(default)]
    pub truncate_ellipsis: bool,
    #[serde(default)]
    pub inline_icons: Vec<SceneInlineIcon>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StrataDrawList {
    pub vertices: Vec<UiVertex>,
    pub indices: Vec<u32>,
    pub runs: Vec<DrawRun>,
    pub text_runs: Vec<TextDrawRun>,
}

impl StrataDrawList {
    pub fn push_solid_rect(
        &mut self,
        rect: UiRect,
        color: [f32; 4],
        blend_mode: UiBlendMode,
        scissor_rect: [i32; 4],
    ) {
        self.push_quad(
            rect,
            color,
            blend_mode,
            scissor_rect,
            None,
            [0.0, 1.0, 0.0, 1.0],
            0.0,
            TexAddressMode::Clamp,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_quad(
        &mut self,
        rect: UiRect,
        color: [f32; 4],
        blend_mode: UiBlendMode,
        scissor_rect: [i32; 4],
        texture_srv_id: Option<u32>,
        tex_coords: [f32; 4],
        rotation: f32,
        address_mode: TexAddressMode,
        desaturated: bool,
    ) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let flags = (blend_mode as u32) & vertex_flags::BLEND_MASK;
        let cell_bounds = [tex_coords[0], tex_coords[2], tex_coords[1], tex_coords[3]];
        let desat = if desaturated { 1.0 } else { 0.0 };
        let tex_slot = texture_srv_id.map(|id| id as i32).unwrap_or(-1);

        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;
        // WoW SetRotation is counter-clockwise in +Y-up UI space, which is -rotation in +Y-down screen space.
        let (sin_r, cos_r) = if rotation.abs() > 1e-6 {
            (-rotation).sin_cos()
        } else {
            (0.0, 1.0)
        };
        let rot = |x: f32, y: f32| -> [f32; 2] {
            if rotation.abs() <= 1e-6 {
                [x, y]
            } else {
                let dx = x - cx;
                let dy = y - cy;
                [cx + dx * cos_r - dy * sin_r, cy + dx * sin_r + dy * cos_r]
            }
        };

        let mk = |x: f32, y: f32, u: f32, v: f32| UiVertex {
            position: rot(x, y),
            tex_coords: [u, v],
            color,
            local_uv: [u, v],
            mask0_uv: [0.0, 0.0],
            mask1_uv: [0.0, 0.0],
            mask2_uv: [0.0, 0.0],
            desat_and_progress: [desat, 0.0],
            tex_slot,
            mask0_slot: -1,
            mask1_slot: -1,
            mask2_slot: -1,
            flags,
            cell_bounds,
            texel_snapping_bias: 0.0,
        };
        let x0 = rect.x;
        let y0 = rect.y;
        let x1 = rect.x + rect.width;
        let y1 = rect.y + rect.height;
        self.push_rich_quad(
            [
                mk(x0, y0, 0.0, 0.0),
                mk(x1, y0, 1.0, 0.0),
                mk(x1, y1, 1.0, 1.0),
                mk(x0, y1, 0.0, 1.0),
            ],
            blend_mode,
            scissor_rect,
            address_mode,
            texture_srv_id,
            [None; 2],
        );
    }

    pub fn push_rich_quad(
        &mut self,
        vertices: [UiVertex; 4],
        blend_mode: UiBlendMode,
        scissor_rect: [i32; 4],
        address_mode: TexAddressMode,
        texture_srv_id: Option<u32>,
        masks: [Option<u32>; 2],
    ) {
        let wrap_u = if matches!(address_mode, TexAddressMode::TileU | TexAddressMode::TileUv) {
            TexWrapMode::Repeat
        } else {
            TexWrapMode::Clamp
        };
        let wrap_v = if matches!(address_mode, TexAddressMode::TileV | TexAddressMode::TileUv) {
            TexWrapMode::Repeat
        } else {
            TexWrapMode::Clamp
        };
        self.push_wow_quad(
            vertices,
            blend_mode,
            scissor_rect,
            address_mode,
            texture_srv_id,
            [masks[0], masks[1], None],
            TexFilterMode::Trilinear,
            [wrap_u, wrap_v],
            [[TexWrapMode::ClampToBlackAdditive; 2]; 3],
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_wow_quad(
        &mut self,
        vertices: [UiVertex; 4],
        blend_mode: UiBlendMode,
        scissor_rect: [i32; 4],
        address_mode: TexAddressMode,
        texture_srv_id: Option<u32>,
        masks: [Option<u32>; 3],
        filter_mode: TexFilterMode,
        base_wrap: [TexWrapMode; 2],
        mask_wrap: [[TexWrapMode; 2]; 3],
    ) {
        let base = self.vertices.len() as u32;
        self.vertices.extend(vertices);
        let index_start = self.indices.len() as u32;
        self.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        self.append_run(DrawRun {
            index_start,
            index_count: 6,
            blend_mode,
            scissor_rect,
            address_mode,
            texture_srv_id,
            mask0_srv_id: masks[0],
            mask1_srv_id: masks[1],
            mask2_srv_id: masks[2],
            filter_mode,
            wrap_u: base_wrap[0],
            wrap_v: base_wrap[1],
            mask_wrap,
        });
    }

    pub fn append_run(&mut self, run: DrawRun) {
        let blocked_by_text = self
            .text_runs
            .last()
            .is_some_and(|t| t.before_run == self.runs.len());
        if !blocked_by_text
            && let Some(prev) = self.runs.last_mut()
            && prev.blend_mode == run.blend_mode
            && prev.scissor_rect == run.scissor_rect
            && prev.address_mode == run.address_mode
            && prev.texture_srv_id == run.texture_srv_id
            && prev.mask0_srv_id == run.mask0_srv_id
            && prev.mask1_srv_id == run.mask1_srv_id
            && prev.mask2_srv_id == run.mask2_srv_id
            && prev.filter_mode == run.filter_mode
            && prev.wrap_u == run.wrap_u
            && prev.wrap_v == run.wrap_v
            && prev.mask_wrap == run.mask_wrap
            && prev.index_start + prev.index_count == run.index_start
        {
            prev.index_count += run.index_count;
            return;
        }
        self.runs.push(run);
    }
}

fn default_hit_alpha() -> f32 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HitRegion {
    pub frame_id: u64,
    pub name: Option<String>,
    pub widget_type: String,
    pub rect: UiRect,
    pub scissor_rect: [i32; 4],
    pub strata: u8,
    pub frame_level: i32,
    pub creation_seq: u64,
    pub mouse_enabled: bool,
    pub mouse_wheel_enabled: bool,
    #[serde(default = "default_hit_alpha")]
    pub alpha: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Unsupported3dRegion {
    pub frame_id: u64,
    pub name: Option<String>,
    pub widget_type: String,
    pub rect: UiRect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FocusedEditBoxOverlay {
    pub frame_id: u64,
    pub rect: UiRect,
    pub scissor_rect: [i32; 4],
    pub text: String,
    pub font_key: String,
    pub font_height: f32,
    pub multi_line: bool,
    #[serde(default)]
    pub preedit_text: String,
    #[serde(default)]
    pub preedit_cursor: usize,
    #[serde(default)]
    pub caret_rect: Option<UiRect>,
    pub cursor_char: usize,
    pub highlight_start: usize,
    pub highlight_end: usize,
    pub color: [f32; 4],
}

/// Frozen read-only scene shared identically by headless screenshots and headed window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameScene {
    pub generation: u64,
    pub revision: u64,
    pub physical_viewport: (u32, u32),
    pub ui_scale: f32,
    pub pixel_ratio: f32,
    pub clear_color: [f32; 4],
    /// Deduplicated WoW texture paths referenced by 1-based `DrawRun::texture_srv_id`.
    #[serde(default)]
    pub texture_table: Vec<String>,
    pub strata_batches: Vec<StrataDrawList>,
    pub hit_regions: Vec<HitRegion>,
    pub unsupported_3d: Vec<Unsupported3dRegion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_editbox: Option<FocusedEditBoxOverlay>,
    #[serde(default)]
    pub post_process: PostProcessConfig,
}

impl FrameScene {
    pub fn empty(generation: u64, revision: u64, width: u32, height: u32, ui_scale: f32) -> Self {
        let pixel_ratio = 768.0 / ((height.max(1) as f32) * ui_scale.max(0.1));
        Self {
            generation,
            revision,
            physical_viewport: (width, height),
            ui_scale,
            pixel_ratio,
            clear_color: [0.06, 0.07, 0.09, 1.0],
            texture_table: Vec::new(),
            strata_batches: vec![StrataDrawList::default(); 10],
            hit_regions: Vec::new(),
            unsupported_3d: Vec::new(),
            focused_editbox: None,
            post_process: PostProcessConfig::default(),
        }
    }

    pub fn intern_texture(&mut self, path: &str) -> u32 {
        if let Some(pos) = self.texture_table.iter().position(|p| p == path) {
            return (pos + 1) as u32;
        }
        self.texture_table.push(path.to_owned());
        self.texture_table.len() as u32
    }

    /// Deterministic BLAKE3 digest of the committed scene for headless replay verification.
    pub fn deterministic_hash(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        blake3::hash(&bytes).to_hex().to_string()
    }

    /// Allocation-free visual fingerprint ignoring `revision`, used by the 60 FPS headed loop
    /// to skip GPU redraws when nothing visual changed.
    pub fn visual_fingerprint(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&self.physical_viewport.0.to_le_bytes());
        h.update(&self.physical_viewport.1.to_le_bytes());
        h.update(&self.ui_scale.to_le_bytes());
        for c in self.clear_color {
            h.update(&c.to_le_bytes());
        }
        for f in [
            self.post_process.contrast,
            self.post_process.brightness,
            self.post_process.gamma,
            self.post_process.colorblind_strength,
        ] {
            h.update(&f.to_le_bytes());
        }
        h.update(&[self.post_process.colorblind_mode]);
        for t in &self.texture_table {
            h.update(t.as_bytes());
            h.update(&[0]);
        }
        for batch in &self.strata_batches {
            h.update(&(batch.vertices.len() as u32).to_le_bytes());
            for v in &batch.vertices {
                for f in v
                    .position
                    .into_iter()
                    .chain(v.color)
                    .chain(v.tex_coords)
                    .chain(v.local_uv)
                    .chain(v.mask0_uv)
                    .chain(v.mask1_uv)
                    .chain(v.mask2_uv)
                    .chain(v.desat_and_progress)
                    .chain(v.cell_bounds)
                    .chain([v.texel_snapping_bias])
                {
                    h.update(&f.to_le_bytes());
                }
                h.update(&v.flags.to_le_bytes());
            }
            for index in &batch.indices {
                h.update(&index.to_le_bytes());
            }
            for r in &batch.runs {
                h.update(&r.index_start.to_le_bytes());
                h.update(&r.index_count.to_le_bytes());
                for s in r.scissor_rect {
                    h.update(&s.to_le_bytes());
                }
                h.update(&[
                    r.blend_mode as u8,
                    r.address_mode as u8,
                    r.filter_mode as u8,
                    r.wrap_u as u8,
                    r.wrap_v as u8,
                    r.mask_wrap[0][0] as u8,
                    r.mask_wrap[0][1] as u8,
                    r.mask_wrap[1][0] as u8,
                    r.mask_wrap[1][1] as u8,
                    r.mask_wrap[2][0] as u8,
                    r.mask_wrap[2][1] as u8,
                ]);
                for id in [
                    r.texture_srv_id,
                    r.mask0_srv_id,
                    r.mask1_srv_id,
                    r.mask2_srv_id,
                ] {
                    h.update(&[u8::from(id.is_some())]);
                    h.update(&id.unwrap_or_default().to_le_bytes());
                }
            }
            for tr in &batch.text_runs {
                h.update(&(tr.before_run as u64).to_le_bytes());
                h.update(&tr.rect.x.to_le_bytes());
                h.update(&tr.rect.y.to_le_bytes());
                h.update(&tr.rect.width.to_le_bytes());
                h.update(&tr.rect.height.to_le_bytes());
                for s in tr.scissor_rect {
                    h.update(&s.to_le_bytes());
                }
                for f in tr.color {
                    h.update(&f.to_le_bytes());
                }
                for s in [tr.font_key.as_str(), &tr.justify_h, &tr.justify_v] {
                    h.update(s.as_bytes());
                    h.update(&[0]);
                }
                for f in tr
                    .shadow_color
                    .into_iter()
                    .chain(tr.shadow_offset)
                    .chain([tr.font_height])
                {
                    h.update(&f.to_le_bytes());
                }
                h.update(&[
                    tr.outline as u8,
                    tr.monochrome as u8,
                    tr.word_wrap as u8,
                    tr.truncate_ellipsis as u8,
                ]);
                h.update(&tr.max_lines.to_le_bytes());
                h.update(tr.text.as_bytes());
                h.update(&[0]);
                for span in &tr.color_spans {
                    h.update(&span.start.to_le_bytes());
                    h.update(&span.length.to_le_bytes());
                    for c in span.color {
                        h.update(&c.to_le_bytes());
                    }
                }
                for icon in &tr.inline_icons {
                    for v in icon.uv_rect {
                        h.update(&v.to_le_bytes());
                    }
                    h.update(&icon.utf16_index.to_le_bytes());
                    h.update(&icon.width.to_le_bytes());
                    h.update(&icon.height.to_le_bytes());
                    h.update(&icon.texture_srv_id.to_le_bytes());
                }
            }
        }
        if let Some(ref ov) = self.focused_editbox {
            // Overlay geometry and composition also affect the caret rendered by the host.
            serde_json::to_writer(&mut h, ov).expect("serializable overlay");
        }
        *h.finalize().as_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_run_does_not_merge_same_key_quads_across_text_boundary() {
        let mut list = StrataDrawList::default();
        let scissor = [0, 0, 200, 200];
        list.push_solid_rect(
            UiRect::new(0.0, 0.0, 100.0, 100.0),
            [1.0, 0.0, 0.0, 1.0],
            UiBlendMode::Blend,
            scissor,
        );
        assert_eq!(list.runs.len(), 1);

        let before_run = list.runs.len();
        list.text_runs.push(TextDrawRun {
            line_spacing: 0.,
            before_run,
            color_spans: vec![],
            frame_id: 2,
            rect: UiRect::new(10.0, 10.0, 80.0, 20.0),
            scissor_rect: scissor,
            text: "Between".to_owned(),
            font_key: "default".to_owned(),
            font_height: 14.0,
            color: [1.0, 1.0, 1.0, 1.0],
            shadow_offset: [0.0, 0.0],
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            outline: FontOutlineMode::None,
            monochrome: false,
            justify_h: "LEFT".into(),
            justify_v: "MIDDLE".into(),
            word_wrap: false,
            max_lines: 0,
            truncate_ellipsis: false,
            inline_icons: Vec::new(),
        });

        // Second quad has identical blend/scissor/texture key; must NOT merge into run 0 across text.
        list.push_solid_rect(
            UiRect::new(20.0, 20.0, 60.0, 60.0),
            [0.0, 1.0, 0.0, 1.0],
            UiBlendMode::Blend,
            scissor,
        );
        assert_eq!(list.runs.len(), 2);
        assert_eq!(list.text_runs[0].before_run, 1);
        assert_eq!(list.runs[0].index_count, 6);
        assert_eq!(list.runs[1].index_start, 6);
        assert_eq!(list.runs[1].index_count, 6);
    }
}
