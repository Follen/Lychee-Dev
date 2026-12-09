use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ports::{TextMeasureRequest, TextMeasurer};
use crate::scene::{
    FontOutlineMode, FrameScene, HitRegion, TexAddressMode, TextDrawRun, UiBlendMode, UiRect,
    Unsupported3dRegion,
};

/// WoW 9-point anchor enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum AnchorPoint {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl AnchorPoint {
    pub fn from_wow_token(token: &str) -> Self {
        match token.to_ascii_uppercase().as_str() {
            "TOPLEFT" => Self::TopLeft,
            "TOP" => Self::Top,
            "TOPRIGHT" => Self::TopRight,
            "LEFT" => Self::Left,
            "RIGHT" => Self::Right,
            "BOTTOMLEFT" => Self::BottomLeft,
            "BOTTOM" => Self::Bottom,
            "BOTTOMRIGHT" => Self::BottomRight,
            _ => Self::Center,
        }
    }

    pub const fn wow_name(self) -> &'static str {
        match self {
            Self::TopLeft => "TOPLEFT",
            Self::Top => "TOP",
            Self::TopRight => "TOPRIGHT",
            Self::Left => "LEFT",
            Self::Center => "CENTER",
            Self::Right => "RIGHT",
            Self::BottomLeft => "BOTTOMLEFT",
            Self::Bottom => "BOTTOM",
            Self::BottomRight => "BOTTOMRIGHT",
        }
    }

    pub const fn horizontal_fraction(self) -> f32 {
        match self {
            Self::TopLeft | Self::Left | Self::BottomLeft => 0.0,
            Self::Top | Self::Center | Self::Bottom => 0.5,
            Self::TopRight | Self::Right | Self::BottomRight => 1.0,
        }
    }

    /// Fraction in WoW `+Y`-up space: 0.0 = bottom, 0.5 = center, 1.0 = top.
    pub const fn vertical_fraction_wow(self) -> f32 {
        match self {
            Self::BottomLeft | Self::Bottom | Self::BottomRight => 0.0,
            Self::Left | Self::Center | Self::Right => 0.5,
            Self::TopLeft | Self::Top | Self::TopRight => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Anchor {
    pub point: AnchorPoint,
    pub relative_to: Option<u64>,
    pub relative_point: AnchorPoint,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(u8)]
pub enum FrameStrata {
    World = 0,
    Background = 1,
    Low = 2,
    Medium = 3,
    High = 4,
    Dialog = 5,
    Fullscreen = 6,
    FullscreenDialog = 7,
    Tooltip = 8,
    Blizzard = 9,
}

impl FrameStrata {
    pub fn from_wow_token(token: &str) -> Self {
        match token.to_ascii_uppercase().as_str() {
            "WORLD" => Self::World,
            "BACKGROUND" => Self::Background,
            "LOW" => Self::Low,
            "HIGH" => Self::High,
            "DIALOG" => Self::Dialog,
            "FULLSCREEN" => Self::Fullscreen,
            "FULLSCREEN_DIALOG" => Self::FullscreenDialog,
            "TOOLTIP" => Self::Tooltip,
            "BLIZZARD" => Self::Blizzard,
            _ => Self::Medium,
        }
    }

    pub const fn wow_name(self) -> &'static str {
        match self {
            Self::World => "WORLD",
            Self::Background => "BACKGROUND",
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
            Self::Dialog => "DIALOG",
            Self::Fullscreen => "FULLSCREEN",
            Self::FullscreenDialog => "FULLSCREEN_DIALOG",
            Self::Tooltip => "TOOLTIP",
            Self::Blizzard => "BLIZZARD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(u8)]
pub enum DrawLayer {
    Background = 0,
    Border = 1,
    Artwork = 2,
    Overlay = 3,
    Highlight = 4,
}

impl DrawLayer {
    pub fn from_wow_token(token: &str) -> Self {
        match token.to_ascii_uppercase().as_str() {
            "BACKGROUND" => Self::Background,
            "BORDER" => Self::Border,
            "OVERLAY" => Self::Overlay,
            "HIGHLIGHT" => Self::Highlight,
            _ => Self::Artwork,
        }
    }

    pub const fn wow_name(self) -> &'static str {
        match self {
            Self::Background => "BACKGROUND",
            Self::Border => "BORDER",
            Self::Artwork => "ARTWORK",
            Self::Overlay => "OVERLAY",
            Self::Highlight => "HIGHLIGHT",
        }
    }
}

/// Complete deterministic node state for WoW Frames, Buttons, EditBoxes, Sliders,
/// ScrollFrames, StatusBars, Cooldowns, 3D placeholders, Textures, and FontStrings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameNode {
    pub id: u64,
    pub creation_seq: u64,
    pub widget_type: String,
    pub name: Option<String>,
    pub parent: Option<u64>,
    pub children: Vec<u64>,
    pub regions: Vec<u64>,
    pub is_region: bool,
    pub shown: bool,
    pub alpha: f32,
    pub scale: f32,
    pub strata: FrameStrata,
    pub strata_explicit: bool,
    pub frame_level: i32,
    pub frame_level_explicit: bool,
    pub draw_layer: DrawLayer,
    pub draw_sublevel: i8,
    pub explicit_width: Option<f32>,
    pub explicit_height: Option<f32>,
    pub anchors: Vec<Anchor>,
    pub clips_children: bool,
    pub clamped_to_screen: bool,
    pub movable: bool,
    pub enabled: bool,
    pub mouse_enabled: bool,
    pub mouse_wheel_enabled: bool,
    pub keyboard_enabled: bool,
    pub propagate_keyboard_input: bool,
    pub hit_rect_insets: [f32; 4],
    pub drag_buttons: Vec<String>,
    pub registered_clicks: Vec<String>,
    pub registered_events: Vec<String>,
    pub registered_all_events: bool,

    // Texture properties
    pub texture_path: Option<String>,
    pub atlas_name: Option<String>,
    pub color_texture: Option<[f32; 4]>,
    pub vertex_color: [f32; 4],
    pub tex_coords: [f32; 4],
    pub blend_mode: UiBlendMode,
    pub address_mode: TexAddressMode,
    pub rotation: f32,
    pub desaturated: bool,
    pub mask_textures: Vec<u64>,

    // FontString / EditBox properties
    pub text: String,
    pub preedit_text: String,
    pub preedit_cursor: usize,
    pub cursor_position: usize,
    pub highlight_start: usize,
    pub highlight_end: usize,
    pub font_key: String,
    pub font_height: f32,
    pub font_outline: FontOutlineMode,
    pub font_monochrome: bool,
    pub text_color: [f32; 4],
    pub shadow_offset: [f32; 2],
    pub shadow_color: [f32; 4],
    pub justify_h: String,
    pub justify_v: String,
    pub word_wrap: bool,
    pub multi_line: bool,
    pub auto_focus: bool,
    pub text_insets: [f32; 4],

    // Slider / StatusBar properties
    pub orientation: String,
    pub min_value: f32,
    pub max_value: f32,
    pub value: f32,
    pub value_step: f32,
    pub obey_step_on_drag: bool,
    pub thumb_texture: Option<u64>,
    pub statusbar_texture: Option<String>,
    pub statusbar_color: [f32; 4],

    // Button state textures
    pub button_normal_tex: Option<u64>,
    pub button_pushed_tex: Option<u64>,
    pub button_highlight_tex: Option<u64>,

    // ScrollFrame properties
    pub scroll_child: Option<u64>,
    pub horizontal_scroll: f32,
    pub vertical_scroll: f32,

    // Backdrop properties
    pub backdrop_bg: Option<[f32; 4]>,
    pub backdrop_border: Option<[f32; 4]>,
    pub backdrop_edge_size: f32,

    // Cooldown properties
    pub cooldown_start: f64,
    pub cooldown_duration: f64,
    pub cooldown_reverse: bool,

    // Active AnimationGroup runtime transforms (reset cleanly on Stop/Finish)
    pub anim_alpha: f32,
    pub anim_offset: [f32; 2],
    pub anim_scale: [f32; 2],
    pub anim_rotation: f32,
}

impl FrameNode {
    pub fn new(id: u64, creation_seq: u64, widget_type: &str, name: Option<String>, parent: Option<u64>) -> Self {
        let is_region = matches!(widget_type, "Texture" | "MaskTexture" | "FontString");
        let mouse_enabled = matches!(widget_type, "Button" | "EditBox" | "Slider" | "CheckButton");
        Self {
            id,
            creation_seq,
            widget_type: widget_type.to_owned(),
            name,
            parent,
            children: Vec::new(),
            regions: Vec::new(),
            is_region,
            shown: true,
            alpha: 1.0,
            scale: 1.0,
            strata: FrameStrata::Medium,
            strata_explicit: false,
            frame_level: 1,
            frame_level_explicit: false,
            draw_layer: DrawLayer::Artwork,
            draw_sublevel: 0,
            explicit_width: None,
            explicit_height: None,
            anchors: Vec::new(),
            clips_children: widget_type == "ScrollFrame",
            clamped_to_screen: false,
            movable: false,
            enabled: true,
            mouse_enabled,
            mouse_wheel_enabled: false,
            keyboard_enabled: widget_type == "EditBox",
            propagate_keyboard_input: false,
            hit_rect_insets: [0.0; 4],
            drag_buttons: Vec::new(),
            registered_clicks: Vec::new(),
            registered_events: Vec::new(),
            registered_all_events: false,

            texture_path: None,
            atlas_name: None,
            color_texture: None,
            vertex_color: [1.0, 1.0, 1.0, 1.0],
            tex_coords: [0.0, 1.0, 0.0, 1.0],
            blend_mode: UiBlendMode::Blend,
            address_mode: TexAddressMode::Clamp,
            rotation: 0.0,
            desaturated: false,
            mask_textures: Vec::new(),

            text: String::new(),
            preedit_text: String::new(),
            preedit_cursor: 0,
            cursor_position: 0,
            highlight_start: 0,
            highlight_end: 0,
            font_key: "Fonts\\FRIZQT__.TTF".to_owned(),
            font_height: 14.0,
            font_outline: FontOutlineMode::None,
            font_monochrome: false,
            text_color: [1.0, 1.0, 1.0, 1.0],
            shadow_offset: [0.0, 0.0],
            shadow_color: [0.0, 0.0, 0.0, 1.0],
            justify_h: "CENTER".to_owned(),
            justify_v: "MIDDLE".to_owned(),
            word_wrap: true,
            multi_line: false,
            auto_focus: false,
            text_insets: [0.0; 4],

            orientation: "HORIZONTAL".to_owned(),
            min_value: 0.0,
            max_value: 1.0,
            value: 0.0,
            value_step: 0.0,
            obey_step_on_drag: false,
            thumb_texture: None,
            statusbar_texture: None,
            statusbar_color: [0.25, 0.72, 0.35, 1.0],
            button_normal_tex: None,
            button_pushed_tex: None,
            button_highlight_tex: None,

            scroll_child: None,
            horizontal_scroll: 0.0,
            vertical_scroll: 0.0,

            backdrop_bg: None,
            backdrop_border: None,
            backdrop_edge_size: 1.0,

            cooldown_start: 0.0,
            cooldown_duration: 0.0,
            cooldown_reverse: false,

            anim_alpha: 1.0,
            anim_offset: [0.0, 0.0],
            anim_scale: [1.0, 1.0],
            anim_rotation: 0.0,
        }
    }

    pub fn is_3d_unsupported(&self) -> bool {
        matches!(
            self.widget_type.as_str(),
            "Model" | "PlayerModel" | "DressUpModel" | "ModelScene" | "CinematicModel"
        )
    }
}

/// Resolved WoW-space rectangle (`+Y` up, bottom-left origin).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WowRect {
    pub left: f32,
    pub bottom: f32,
    pub width: f32,
    pub height: f32,
}

impl WowRect {
    pub fn right(self) -> f32 {
        self.left + self.width
    }

    pub fn top(self) -> f32 {
        self.bottom + self.height
    }

    pub fn point(self, anchor: AnchorPoint) -> (f32, f32) {
        (
            self.left + self.width * anchor.horizontal_fraction(),
            self.bottom + self.height * anchor.vertical_fraction_wow(),
        )
    }

    pub fn to_screen_rect(self, ui_height: f32, ui_scale: f32, snap_pixels: bool) -> UiRect {
        let mut x = self.left * ui_scale;
        let mut y = (ui_height - self.top()) * ui_scale;
        let mut width = self.width.max(0.0) * ui_scale;
        let mut height = self.height.max(0.0) * ui_scale;
        if snap_pixels {
            let x2 = (x + width).round();
            let y2 = (y + height).round();
            x = x.round();
            y = y.round();
            width = (x2 - x).max(0.0);
            height = (y2 - y).max(0.0);
        }
        UiRect::new(x, y, width, height)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ComputedFrame {
    pub wow_rect: WowRect,
    pub screen_rect: UiRect,
    pub scissor_rect: [i32; 4],
    pub visible: bool,
    pub effective_alpha: f32,
    pub effective_scale: f32,
    pub effective_strata: FrameStrata,
    pub effective_level: i32,
}

pub fn is_node_visible(nodes: &BTreeMap<u64, FrameNode>, id: u64) -> bool {
    let mut cur = Some(id);
    let mut depth = 0u32;
    while let Some(nid) = cur {
        depth += 1;
        if depth > 256 {
            return false;
        }
        let Some(node) = nodes.get(&nid) else {
            return false;
        };
        if !node.shown {
            return false;
        }
        cur = node.parent;
    }
    true
}

pub fn effective_alpha(nodes: &BTreeMap<u64, FrameNode>, id: u64) -> f32 {
    let mut cur = Some(id);
    let mut alpha = 1.0f32;
    let mut depth = 0u32;
    while let Some(nid) = cur {
        depth += 1;
        if depth > 256 {
            break;
        }
        let Some(node) = nodes.get(&nid) else {
            break;
        };
        alpha *= (node.alpha * node.anim_alpha).clamp(0.0, 1.0);
        cur = node.parent;
    }
    alpha
}

pub fn effective_scale(nodes: &BTreeMap<u64, FrameNode>, id: u64, root_ui_scale: f32) -> f32 {
    let mut cur = Some(id);
    let mut scale = root_ui_scale;
    let mut depth = 0u32;
    while let Some(nid) = cur {
        depth += 1;
        if depth > 256 {
            break;
        }
        let Some(node) = nodes.get(&nid) else {
            break;
        };
        if node.parent.is_some() {
            scale *= node.scale;
        }
        cur = node.parent;
    }
    scale
}

pub fn effective_strata(nodes: &BTreeMap<u64, FrameNode>, id: u64) -> FrameStrata {
    let mut cur = Some(id);
    let mut depth = 0u32;
    while let Some(nid) = cur {
        depth += 1;
        if depth > 256 {
            break;
        }
        let Some(node) = nodes.get(&nid) else {
            break;
        };
        if node.strata_explicit || node.parent.is_none() {
            return node.strata;
        }
        cur = node.parent;
    }
    FrameStrata::Medium
}

pub fn effective_level(nodes: &BTreeMap<u64, FrameNode>, id: u64) -> i32 {
    let mut chain = Vec::new();
    let mut cur = Some(id);
    while let Some(nid) = cur {
        if chain.len() > 256 {
            break;
        }
        let Some(node) = nodes.get(&nid) else {
            break;
        };
        chain.push(node);
        if node.frame_level_explicit || node.parent.is_none() {
            break;
        }
        cur = node.parent;
    }
    let mut level = chain.last().map(|n| n.frame_level).unwrap_or(1);
    for node in chain.iter().rev().skip(1) {
        if node.frame_level_explicit {
            level = node.frame_level;
        } else if !node.is_region {
            level += 1;
        }
    }
    level
}

/// WoW UI coordinate scale: `UIParent` virtual height is always `768 / uiScale`.
/// At `2560x1440` with `uiScale = 1.0`, one WoW UI unit is `1440 / 768 = 1.875` physical pixels.
pub fn wow_pixels_per_unit(physical_height: u32, ui_scale: f32) -> f32 {
    (physical_height.max(1) as f32 * ui_scale.max(0.1)) / 768.0
}

/// Solve deterministic WoW-space layout rects for every frame and region.
pub fn solve_layout(
    nodes: &BTreeMap<u64, FrameNode>,
    ui_parent_id: u64,
    physical_viewport: (u32, u32),
    ui_scale: f32,
    snap_pixels: bool,
    measurer: &dyn TextMeasurer,
) -> BTreeMap<u64, ComputedFrame> {
    let ppu = wow_pixels_per_unit(physical_viewport.1, ui_scale);
    let ui_width = physical_viewport.0 as f32 / ppu;
    let ui_height = physical_viewport.1 as f32 / ppu;
    let root_rect = WowRect {
        left: 0.0,
        bottom: 0.0,
        width: ui_width,
        height: ui_height,
    };

    let mut wow_rects: BTreeMap<u64, WowRect> = BTreeMap::new();
    wow_rects.insert(ui_parent_id, root_rect);

    let mut resolving = Vec::new();
    for &id in nodes.keys() {
        resolve_wow_rect(id, ui_parent_id, nodes, &mut wow_rects, &mut resolving, root_rect, measurer);
    }

    // Second pass: compute clipped scissor rectangles from parent -> child.
    let full_scissor = [0i32, 0i32, physical_viewport.0 as i32, physical_viewport.1 as i32];
    let mut scissors: BTreeMap<u64, [i32; 4]> = BTreeMap::new();
    let mut scissor_visiting = Vec::new();
    for &id in nodes.keys() {
        resolve_scissor(
            id,
            nodes,
            &wow_rects,
            &mut scissors,
            &mut scissor_visiting,
            full_scissor,
            ui_height,
            ppu,
            snap_pixels,
        );
    }

    let mut out = BTreeMap::new();
    for &id in nodes.keys() {
        let wow_rect = wow_rects.get(&id).copied().unwrap_or_default();
        let screen_rect = wow_rect.to_screen_rect(ui_height, ppu, snap_pixels);
        let scissor_rect = scissors.get(&id).copied().unwrap_or(full_scissor);
        out.insert(
            id,
            ComputedFrame {
                wow_rect,
                screen_rect,
                scissor_rect,
                visible: is_node_visible(nodes, id),
                effective_alpha: effective_alpha(nodes, id),
                effective_scale: effective_scale(nodes, id, ui_scale),
                effective_strata: effective_strata(nodes, id),
                effective_level: effective_level(nodes, id),
            },
        );
    }
    out
}

fn resolve_wow_rect(
    id: u64,
    ui_parent_id: u64,
    nodes: &BTreeMap<u64, FrameNode>,
    cache: &mut BTreeMap<u64, WowRect>,
    visiting: &mut Vec<u64>,
    root_rect: WowRect,
    measurer: &dyn TextMeasurer,
) -> WowRect {
    if let Some(&rect) = cache.get(&id) {
        return rect;
    }
    if visiting.contains(&id) {
        return root_rect;
    }
    let Some(node) = nodes.get(&id) else {
        return root_rect;
    };
    visiting.push(id);

    let parent_rect = node
        .parent
        .map(|pid| resolve_wow_rect(pid, ui_parent_id, nodes, cache, visiting, root_rect, measurer))
        .unwrap_or(root_rect);

    let intrinsic_size = if node.widget_type == "FontString" {
        let m = measurer.measure(&TextMeasureRequest {
            text: &node.text,
            font_key: &node.font_key,
            font_height: node.font_height,
            max_width: node.explicit_width,
            word_wrap: node.word_wrap,
        });
        (m.width, m.height)
    } else if node.widget_type == "EditBox" && node.multi_line {
        let m = measurer.measure(&TextMeasureRequest {
            text: &node.text,
            font_key: &node.font_key,
            font_height: node.font_height,
            max_width: node.explicit_width,
            word_wrap: true,
        });
        (m.width.max(1.0), m.height.max(node.font_height * 1.25))
    } else {
        (0.0, 0.0)
    };

    let mut left_edge: Option<f32> = None;
    let mut right_edge: Option<f32> = None;
    let mut center_x: Option<f32> = None;
    let mut bottom_edge: Option<f32> = None;
    let mut top_edge: Option<f32> = None;
    let mut center_y: Option<f32> = None;

    for anchor in &node.anchors {
        let rel_id = anchor.relative_to.or(node.parent).unwrap_or(ui_parent_id);
        let rel_rect = if rel_id == id {
            parent_rect
        } else {
            resolve_wow_rect(rel_id, ui_parent_id, nodes, cache, visiting, root_rect, measurer)
        };
        let (rx, ry) = rel_rect.point(anchor.relative_point);
        let px = rx + anchor.x;
        let py = ry + anchor.y;

        match anchor.point {
            AnchorPoint::TopLeft | AnchorPoint::Left | AnchorPoint::BottomLeft => {
                left_edge = Some(px);
            }
            AnchorPoint::TopRight | AnchorPoint::Right | AnchorPoint::BottomRight => {
                right_edge = Some(px);
            }
            AnchorPoint::Top | AnchorPoint::Center | AnchorPoint::Bottom => {
                if center_x.is_none() {
                    center_x = Some(px);
                }
            }
        }
        match anchor.point {
            AnchorPoint::BottomLeft | AnchorPoint::Bottom | AnchorPoint::BottomRight => {
                bottom_edge = Some(py);
            }
            AnchorPoint::TopLeft | AnchorPoint::Top | AnchorPoint::TopRight => {
                top_edge = Some(py);
            }
            AnchorPoint::Left | AnchorPoint::Center | AnchorPoint::Right => {
                if center_y.is_none() {
                    center_y = Some(py);
                }
            }
        }
    }

    let (left, width) = match (left_edge, right_edge, center_x) {
        (Some(l), Some(r), _) => (l, (r - l).max(0.0)),
        (Some(l), None, _) => {
            let w = node.explicit_width.unwrap_or(intrinsic_size.0);
            (l, w.max(0.0))
        }
        (None, Some(r), _) => {
            let w = node.explicit_width.unwrap_or(intrinsic_size.0);
            (r - w, w.max(0.0))
        }
        (None, None, Some(cx)) => {
            let w = node.explicit_width.unwrap_or(intrinsic_size.0);
            (cx - w * 0.5, w.max(0.0))
        }
        (None, None, None) => {
            let w = node.explicit_width.unwrap_or_else(|| {
                if node.anchors.is_empty() && node.parent.is_some() {
                    parent_rect.width
                } else {
                    intrinsic_size.0
                }
            });
            (parent_rect.left, w.max(0.0))
        }
    };

    let (bottom, height) = match (bottom_edge, top_edge, center_y) {
        (Some(b), Some(t), _) => (b, (t - b).max(0.0)),
        (Some(b), None, _) => {
            let h = node.explicit_height.unwrap_or(intrinsic_size.1);
            (b, h.max(0.0))
        }
        (None, Some(t), _) => {
            let h = node.explicit_height.unwrap_or(intrinsic_size.1);
            (t - h, h.max(0.0))
        }
        (None, None, Some(cy)) => {
            let h = node.explicit_height.unwrap_or(intrinsic_size.1);
            (cy - h * 0.5, h.max(0.0))
        }
        (None, None, None) => {
            let h = node.explicit_height.unwrap_or_else(|| {
                if node.anchors.is_empty() && node.parent.is_some() {
                    parent_rect.height
                } else {
                    intrinsic_size.1
                }
            });
            (parent_rect.top() - h, h.max(0.0))
        }
    };

    let mut rect = WowRect {
        left,
        bottom,
        width,
        height,
    };

    // Apply native ScrollFrame scroll offset when this node is its parent's scrollChild.
    if let Some(pid) = node.parent
        && let Some(parent) = nodes.get(&pid)
        && parent.widget_type == "ScrollFrame"
        && parent.scroll_child == Some(id)
    {
        rect.left -= parent.horizontal_scroll;
        rect.bottom += parent.vertical_scroll;
    }

    // Apply active AnimationGroup translation & scale transforms around node center.
    if node.anim_offset[0] != 0.0 || node.anim_offset[1] != 0.0 {
        rect.left += node.anim_offset[0];
        rect.bottom += node.anim_offset[1];
    }
    if (node.anim_scale[0] - 1.0).abs() > 1e-5 || (node.anim_scale[1] - 1.0).abs() > 1e-5 {
        let cx = rect.left + rect.width * 0.5;
        let cy = rect.bottom + rect.height * 0.5;
        let nw = (rect.width * node.anim_scale[0]).max(0.0);
        let nh = (rect.height * node.anim_scale[1]).max(0.0);
        rect.left = cx - nw * 0.5;
        rect.bottom = cy - nh * 0.5;
        rect.width = nw;
        rect.height = nh;
    }

    visiting.pop();
    cache.insert(id, rect);
    rect
}

#[allow(clippy::too_many_arguments)]
fn resolve_scissor(
    id: u64,
    nodes: &BTreeMap<u64, FrameNode>,
    wow_rects: &BTreeMap<u64, WowRect>,
    cache: &mut BTreeMap<u64, [i32; 4]>,
    visiting: &mut Vec<u64>,
    full_scissor: [i32; 4],
    ui_height: f32,
    ui_scale: f32,
    snap_pixels: bool,
) -> [i32; 4] {
    if let Some(&sc) = cache.get(&id) {
        return sc;
    }
    if visiting.contains(&id) {
        return full_scissor;
    }
    let Some(node) = nodes.get(&id) else {
        return full_scissor;
    };
    visiting.push(id);

    let mut scissor = full_scissor;
    if let Some(pid) = node.parent {
        scissor = resolve_scissor(
            pid,
            nodes,
            wow_rects,
            cache,
            visiting,
            full_scissor,
            ui_height,
            ui_scale,
            snap_pixels,
        );
        if let Some(parent) = nodes.get(&pid)
            && (parent.clips_children || parent.widget_type == "ScrollFrame")
            && let Some(p_wow) = wow_rects.get(&pid)
        {
            let p_screen = p_wow.to_screen_rect(ui_height, ui_scale, snap_pixels);
            let p_sc = rect_to_scissor(p_screen);
            scissor = intersect_scissor(scissor, p_sc);
        }
    }

    visiting.pop();
    cache.insert(id, scissor);
    scissor
}

fn rect_to_scissor(r: UiRect) -> [i32; 4] {
    let x0 = r.x.floor() as i32;
    let y0 = r.y.floor() as i32;
    let x1 = (r.x + r.width).ceil() as i32;
    let y1 = (r.y + r.height).ceil() as i32;
    [x0, y0, x1.max(x0), y1.max(y0)]
}

pub fn intersect_scissor(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = a[2].min(b[2]).max(left);
    let bottom = a[3].min(b[3]).max(top);
    [left, top, right, bottom]
}

/// Emit a frozen, deterministic `FrameScene` from solved layout nodes.
#[allow(clippy::too_many_arguments)]
pub fn build_frame_scene(
    generation: u64,
    revision: u64,
    physical_viewport: (u32, u32),
    ui_scale: f32,
    nodes: &BTreeMap<u64, FrameNode>,
    computed: &BTreeMap<u64, ComputedFrame>,
    focused_editbox: Option<u64>,
    hovered_frame: Option<u64>,
    pressed_frame: Option<u64>,
) -> FrameScene {
    let ppu = wow_pixels_per_unit(physical_viewport.1, ui_scale);
    let mut scene = FrameScene::empty(
        generation,
        revision,
        physical_viewport.0,
        physical_viewport.1,
        ui_scale,
    );

    // Collect visible non-region frames in deterministic WoW draw order:
    // (strata, frame_level, creation_seq).
    let mut ordered_frames: Vec<&FrameNode> = nodes
        .values()
        .filter(|n| !n.is_region && computed.get(&n.id).is_some_and(|c| c.visible))
        .collect();

    ordered_frames.sort_by_key(|n| {
        let c = computed[&n.id];
        (c.effective_strata, c.effective_level, n.creation_seq)
    });

    for frame in ordered_frames {
        let cf = computed[&frame.id];
        let strata_idx = (cf.effective_strata as usize).min(scene.strata_batches.len() - 1);

        if frame.is_3d_unsupported() {
            scene.unsupported_3d.push(Unsupported3dRegion {
                frame_id: frame.id,
                name: frame.name.clone(),
                widget_type: frame.widget_type.clone(),
                rect: cf.screen_rect,
            });
            // Render a subtle deterministic placeholder border so 3D holes are visible in captures.
            if cf.effective_alpha > 0.001 {
                scene.strata_batches[strata_idx].push_solid_rect(
                    cf.screen_rect,
                    [0.14, 0.10, 0.18, 0.65 * cf.effective_alpha],
                    UiBlendMode::Blend,
                    cf.scissor_rect,
                );
            }
        }

        if frame.mouse_enabled || frame.mouse_wheel_enabled {
            let [l, r, t, b] = frame.hit_rect_insets;
            let hit_rect = UiRect::new(
                cf.screen_rect.x + l * ppu,
                cf.screen_rect.y + t * ppu,
                (cf.screen_rect.width - (l + r) * ppu).max(0.0),
                (cf.screen_rect.height - (t + b) * ppu).max(0.0),
            );
            scene.hit_regions.push(HitRegion {
                frame_id: frame.id,
                name: frame.name.clone(),
                widget_type: frame.widget_type.clone(),
                rect: hit_rect,
                scissor_rect: cf.scissor_rect,
                strata: cf.effective_strata as u8,
                frame_level: cf.effective_level,
                creation_seq: frame.creation_seq,
                mouse_enabled: frame.mouse_enabled,
                mouse_wheel_enabled: frame.mouse_wheel_enabled,
            });
        }

        if cf.effective_alpha <= 0.001 {
            continue;
        }

        // Emit optional BackdropTemplate background & 1px border.
        if let Some(bg) = frame.backdrop_bg {
            let color = [bg[0], bg[1], bg[2], bg[3] * cf.effective_alpha];
            if color[3] > 0.001 {
                scene.strata_batches[strata_idx].push_solid_rect(
                    cf.screen_rect,
                    color,
                    UiBlendMode::Blend,
                    cf.scissor_rect,
                );
            }
        }
        if let Some(border) = frame.backdrop_border {
            let color = [border[0], border[1], border[2], border[3] * cf.effective_alpha];
            let edge = (frame.backdrop_edge_size * ppu).max(1.0);
            if color[3] > 0.001 && cf.screen_rect.width > 0.0 && cf.screen_rect.height > 0.0 {
                let r = cf.screen_rect;
                let batch = &mut scene.strata_batches[strata_idx];
                batch.push_solid_rect(UiRect::new(r.x, r.y, r.width, edge), color, UiBlendMode::Blend, cf.scissor_rect);
                batch.push_solid_rect(UiRect::new(r.x, r.y + r.height - edge, r.width, edge), color, UiBlendMode::Blend, cf.scissor_rect);
                batch.push_solid_rect(UiRect::new(r.x, r.y, edge, r.height), color, UiBlendMode::Blend, cf.scissor_rect);
                batch.push_solid_rect(UiRect::new(r.x + r.width - edge, r.y, edge, r.height), color, UiBlendMode::Blend, cf.scissor_rect);
            }
        }

        // Emit StatusBar proportional fill bar when configured.
        if frame.widget_type == "StatusBar" {
            let span = (frame.max_value - frame.min_value).max(f32::EPSILON);
            let frac = ((frame.value - frame.min_value) / span).clamp(0.0, 1.0);
            if frac > 0.0 && cf.screen_rect.width > 0.0 && cf.screen_rect.height > 0.0 {
                let fill_rect = if frame.orientation.eq_ignore_ascii_case("VERTICAL") {
                    let h = cf.screen_rect.height * frac;
                    UiRect::new(
                        cf.screen_rect.x,
                        cf.screen_rect.y + cf.screen_rect.height - h,
                        cf.screen_rect.width,
                        h,
                    )
                } else {
                    UiRect::new(
                        cf.screen_rect.x,
                        cf.screen_rect.y,
                        cf.screen_rect.width * frac,
                        cf.screen_rect.height,
                    )
                };
                let color = [
                    frame.statusbar_color[0],
                    frame.statusbar_color[1],
                    frame.statusbar_color[2],
                    frame.statusbar_color[3] * cf.effective_alpha,
                ];
                if color[3] > 0.001 {
                    let tex_srv = frame
                        .statusbar_texture
                        .as_deref()
                        .map(|p| scene.intern_texture(p));
                    scene.strata_batches[strata_idx].push_quad(
                        fill_rect,
                        color,
                        UiBlendMode::Blend,
                        cf.scissor_rect,
                        tex_srv,
                        [0.0, 1.0, 0.0, 1.0],
                        0.0,
                        TexAddressMode::Clamp,
                        false,
                    );
                }
            }
        }

        // Emit frame regions ordered by (draw_layer, draw_sublevel, creation_seq).
        let is_hovered = hovered_frame == Some(frame.id);
        let is_pressed = pressed_frame == Some(frame.id);
        let mut frame_regions: Vec<&FrameNode> = frame
            .regions
            .iter()
            .filter_map(|rid| nodes.get(rid))
            .filter(|r| {
                if frame.button_highlight_tex == Some(r.id) && !is_hovered {
                    return false;
                }
                if frame.button_pushed_tex == Some(r.id) && !is_pressed {
                    return false;
                }
                if frame.button_normal_tex == Some(r.id)
                    && is_pressed
                    && frame.button_pushed_tex.is_some()
                {
                    return false;
                }
                computed
                    .get(&r.id)
                    .is_some_and(|c| c.visible && c.effective_alpha > 0.001)
            })
            .collect();
        frame_regions.sort_by_key(|r| (r.draw_layer, r.draw_sublevel, r.creation_seq));

        for region in frame_regions {
            let cr = computed[&region.id];
            if region.widget_type == "Texture" {
                let (tex_srv_id, base_color) = if let Some(c) = region.color_texture {
                    (None, c)
                } else if let Some(ref path) = region.texture_path {
                    (Some(scene.intern_texture(path)), region.vertex_color)
                } else {
                    (None, region.vertex_color)
                };
                let color = [
                    base_color[0],
                    base_color[1],
                    base_color[2],
                    base_color[3] * cr.effective_alpha,
                ];
                if color[3] > 0.001 || region.blend_mode == UiBlendMode::Disable {
                    scene.strata_batches[strata_idx].push_quad(
                        cr.screen_rect,
                        color,
                        region.blend_mode,
                        cr.scissor_rect,
                        tex_srv_id,
                        region.tex_coords,
                        region.rotation + region.anim_rotation,
                        region.address_mode,
                        region.desaturated,
                    );
                }
            } else if region.widget_type == "FontString" && !region.text.is_empty() {
                let color = [
                    region.text_color[0],
                    region.text_color[1],
                    region.text_color[2],
                    region.text_color[3] * cr.effective_alpha,
                ];
                if color[3] <= 0.001 {
                    continue;
                }
                let has_shadow =
                    region.shadow_offset[0].abs() > 1e-4 || region.shadow_offset[1].abs() > 1e-4;
                let shadow_color = if has_shadow {
                    [
                        region.shadow_color[0],
                        region.shadow_color[1],
                        region.shadow_color[2],
                        region.shadow_color[3] * cr.effective_alpha,
                    ]
                } else {
                    [0.0, 0.0, 0.0, 0.0]
                };
                let shadow_offset = [region.shadow_offset[0] * ppu, -region.shadow_offset[1] * ppu];
                let has_left = region.anchors.iter().any(|a| {
                    matches!(
                        a.point,
                        AnchorPoint::TopLeft | AnchorPoint::Left | AnchorPoint::BottomLeft
                    )
                });
                let has_right = region.anchors.iter().any(|a| {
                    matches!(
                        a.point,
                        AnchorPoint::TopRight | AnchorPoint::Right | AnchorPoint::BottomRight
                    )
                });
                let constrained_width = region.explicit_width.is_some() || (has_left && has_right);
                let effective_justify_h = if !constrained_width {
                    if has_left && !has_right {
                        "LEFT".to_owned()
                    } else if has_right && !has_left {
                        "RIGHT".to_owned()
                    } else {
                        region.justify_h.clone()
                    }
                } else {
                    region.justify_h.clone()
                };
                let mut text_scissor = cr.scissor_rect;
                if constrained_width && cr.screen_rect.width > 0.0 {
                    let clip_left = cr.screen_rect.x.floor() as i32;
                    let clip_right = (cr.screen_rect.x + cr.screen_rect.width).ceil() as i32;
                    text_scissor[0] = text_scissor[0].max(clip_left);
                    text_scissor[2] = text_scissor[2].min(clip_right).max(text_scissor[0]);
                }
                let before_run = scene.strata_batches[strata_idx].runs.len();
                scene.strata_batches[strata_idx].text_runs.push(TextDrawRun {
                    color_spans: Vec::new(),
                    before_run,
                    frame_id: region.id,
                    rect: cr.screen_rect,
                    scissor_rect: text_scissor,
                    text: region.text.clone(),
                    font_key: region.font_key.clone(),
                    font_height: region.font_height * ppu,
                    color,
                    shadow_offset,
                    shadow_color,
                    outline: region.font_outline,
                    monochrome: region.font_monochrome,
                    justify_h: effective_justify_h,
                    justify_v: region.justify_v.clone(),
                    word_wrap: region.word_wrap && constrained_width,
                    inline_icons: Vec::new(),
                });
            }
        }

        // Emit EditBox text (including live IME preedit composition if active) and focused caret overlay.
        if frame.widget_type == "EditBox" {
            let is_focused = focused_editbox == Some(frame.id);
            let displayed = if frame.preedit_text.is_empty() {
                frame.text.clone()
            } else {
                let byte_idx = char_to_byte_index(&frame.text, frame.cursor_position);
                let mut combined = String::with_capacity(frame.text.len() + frame.preedit_text.len());
                combined.push_str(&frame.text[..byte_idx]);
                combined.push_str(&frame.preedit_text);
                combined.push_str(&frame.text[byte_idx..]);
                combined
            };
            let [l, r, t, b] = frame.text_insets;
            let text_rect = UiRect::new(
                cf.screen_rect.x + l * ppu,
                cf.screen_rect.y + t * ppu,
                (cf.screen_rect.width - (l + r) * ppu).max(0.0),
                (cf.screen_rect.height - (t + b) * ppu).max(0.0),
            );
            let mut edit_scissor = cf.scissor_rect;
            if text_rect.width > 0.0 && text_rect.height > 0.0 {
                edit_scissor[0] = edit_scissor[0].max(text_rect.x.floor() as i32);
                edit_scissor[1] = edit_scissor[1].max(text_rect.y.floor() as i32);
                edit_scissor[2] = edit_scissor[2]
                    .min((text_rect.x + text_rect.width).ceil() as i32)
                    .max(edit_scissor[0]);
                edit_scissor[3] = edit_scissor[3]
                    .min((text_rect.y + text_rect.height).ceil() as i32)
                    .max(edit_scissor[1]);
            }
            let color = [
                frame.text_color[0],
                frame.text_color[1],
                frame.text_color[2],
                frame.text_color[3] * cf.effective_alpha,
            ];
            if is_focused && color[3] > 0.001 {
                let cursor_char = frame.cursor_position + frame.preedit_text.chars().count();
                scene.focused_editbox = Some(crate::scene::FocusedEditBoxOverlay {
                    preedit_text: frame.preedit_text.clone(),
                    preedit_cursor: frame.preedit_text.chars().count(),
                    caret_rect: None,
                    frame_id: frame.id,
                    rect: text_rect,
                    scissor_rect: edit_scissor,
                    text: displayed.clone(),
                    font_key: frame.font_key.clone(),
                    font_height: frame.font_height * ppu,
                    multi_line: frame.multi_line,
                    cursor_char,
                    highlight_start: frame.highlight_start,
                    highlight_end: frame.highlight_end,
                    color,
                });
            }
            if (!frame.text.is_empty() || !frame.preedit_text.is_empty()) && color[3] > 0.001 {
                let before_run = scene.strata_batches[strata_idx].runs.len();
                scene.strata_batches[strata_idx].text_runs.push(TextDrawRun {
                    color_spans: Vec::new(),
                    before_run,
                    frame_id: frame.id,
                    rect: text_rect,
                    scissor_rect: edit_scissor,
                    text: displayed,
                    font_key: frame.font_key.clone(),
                    font_height: frame.font_height * ppu,
                    color,
                    shadow_offset: [0.0, 0.0],
                    shadow_color: [0.0, 0.0, 0.0, 0.0],
                    outline: frame.font_outline,
                    monochrome: frame.font_monochrome,
                    justify_h: "LEFT".to_owned(),
                    justify_v: if frame.multi_line { "TOP" } else { "MIDDLE" }.to_owned(),
                    word_wrap: frame.multi_line,
                    inline_icons: Vec::new(),
                });
            }
        }
    }

    scene
}

pub fn char_to_byte_index(s: &str, char_pos: usize) -> usize {
    s.char_indices()
        .nth(char_pos)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}
