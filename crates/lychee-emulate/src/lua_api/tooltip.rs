// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/tooltip.rs, GPL-3.0-only).
//! Tooltip state data structures.

use crate::widget::AnchorPoint;

/// Inline texture/atlas icon embedded in a tooltip line.
#[derive(Clone)]
pub enum TooltipTexture {
    FileDataId(u32),
    Path(String),
    Atlas(String),
    /// Retail/PTR images attached to this existing row (WM63 S8L, WM84).
    Attachments(Vec<TooltipAttachment>),
}

/// `Enum.TooltipTextureAnchor.All`: two points span the selected text.
pub const TOOLTIP_TEXTURE_ANCHOR_ALL: i32 = 6;
/// `Enum.TooltipTextureRelativeRegion.RightLine`.
pub const TOOLTIP_TEXTURE_REGION_RIGHT: i32 = 1;

/// One texture or atlas anchored to a row's selected text region.
#[derive(Clone, Debug)]
pub struct TooltipAttachment {
    /// Pooled Texture region that displays this attachment.
    pub texture_id: u64,
    pub width: f32,
    pub height: f32,
    pub vertical_offset: f32,
    /// Left, right, top, bottom; parsed as floats and never clamped (WM84 §2).
    pub margins: [f32; 4],
    /// `Enum.TooltipTextureAnchor` ordinal, 0 through 6.
    pub anchor: i32,
    /// `Enum.TooltipTextureRelativeRegion`: 0 left line, 1 right line.
    pub region: i32,
}

impl TooltipAttachment {
    /// WM63 S8L anchor table: (texture point, text point, x offset) per constraint.
    pub fn anchor_points(&self) -> Vec<(AnchorPoint, AnchorPoint, f32)> {
        use AnchorPoint::*;
        let [left, right, _, _] = self.margins;
        match self.anchor {
            0 => vec![(TopRight, TopLeft, -right)],
            1 => vec![(Right, Left, -right)],
            2 => vec![(BottomRight, BottomLeft, -right)],
            3 => vec![(TopLeft, TopRight, left)],
            4 => vec![(Left, Right, left)],
            5 => vec![(BottomLeft, BottomRight, left)],
            _ => vec![(BottomRight, BottomRight, 0.0), (TopLeft, TopLeft, 0.0)],
        }
    }
}

/// Attachment reservations for one row from one layout pass (WM84 §1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TooltipRowReservation {
    pub outward_left: f32,
    pub inward_left: f32,
    pub inward_right: f32,
    pub outward_right: f32,
    pub top: f32,
    pub bottom: f32,
    /// Assigned text width and measured height from the glyph-backed layout pass.
    pub left_text_size: Option<[f32; 2]>,
}

impl TooltipRowReservation {
    /// Total width reservation: the sum of the four horizontal groups.
    pub fn width(&self) -> f32 {
        self.outward_left + self.inward_left + self.inward_right + self.outward_right
    }
}

/// WM84 §1 horizontal groups. Outward groups take the first candidate, then
/// the maximum. Both inward groups start at zero and share one first-eligible
/// flag, so a negative first inward candidate replaces zero.
pub fn attachment_width_groups(attachments: &[TooltipAttachment]) -> TooltipRowReservation {
    let mut outward: [Option<f32>; 2] = [None; 2];
    let mut inward = [0.0_f32; 2];
    let mut inward_selected = false;
    for attachment in attachments {
        let [left, right, _, _] = attachment.margins;
        let width = attachment.width + left + right;
        let side = usize::from(attachment.region == TOOLTIP_TEXTURE_REGION_RIGHT);
        let (outward_candidate, inward_candidate) =
            attachment_width_candidates(attachment.anchor, side, width, left, right);
        if let Some(candidate) = outward_candidate {
            outward[side] = Some(outward[side].map_or(candidate, |current| current.max(candidate)));
        }
        if let Some(candidate) = inward_candidate {
            if !inward_selected || candidate > inward[side] {
                inward[side] = candidate;
            }
            inward_selected = true;
        }
    }
    TooltipRowReservation {
        outward_left: outward[0].unwrap_or(0.0),
        inward_left: inward[0],
        inward_right: inward[1],
        outward_right: outward[1].unwrap_or(0.0),
        ..Default::default()
    }
}

fn attachment_width_candidates(
    anchor: i32,
    side: usize,
    width: f32,
    left: f32,
    right: f32,
) -> (Option<f32>, Option<f32>) {
    match (anchor, side) {
        (0..=2, 0) => (Some(width), None),
        (0..=2, _) => (None, Some(width)),
        (3..=5, 0) => (None, Some(width)),
        (3..=5, _) => (Some(width), None),
        (_, 0) => (Some(left), Some(right)),
        (_, _) => (Some(right), Some(left)),
    }
}

/// WM84 §1 top and bottom overflow, each at least zero. `left_height` and
/// `right_height` are the selected text regions' measured heights; a missing
/// text object contributes zero.
pub fn attachment_overflow(
    attachments: &[TooltipAttachment],
    left_height: f32,
    right_height: f32,
) -> (f32, f32) {
    attachments
        .iter()
        .fold((0.0_f32, 0.0_f32), |(top, bottom), attachment| {
            let [_, _, margin_top, margin_bottom] = attachment.margins;
            let text = if attachment.region == TOOLTIP_TEXTURE_REGION_RIGHT {
                right_height
            } else {
                left_height
            };
            let spare = attachment.height + margin_top + margin_bottom - text;
            let offset = attachment.vertical_offset;
            let (above, below) = match attachment.anchor {
                0 | 3 => (margin_top + offset, spare - offset),
                1 | 4 => (spare / 2.0 + offset, spare / 2.0 - offset),
                2 | 5 => (spare + offset, margin_bottom - offset),
                _ => (margin_top + offset, margin_bottom - offset),
            };
            (top.max(above), bottom.max(below))
        })
}

/// A text segment with its own color inside a tooltip line.
#[derive(Clone)]
pub struct TooltipTextSegment {
    pub text: String,
    pub color: (f32, f32, f32),
}

/// A single line in a tooltip.
#[derive(Clone)]
pub struct TooltipLine {
    pub left_text: String,
    pub left_color: (f32, f32, f32),
    pub left_segments: Vec<TooltipTextSegment>,
    pub right_text: Option<String>,
    pub right_color: (f32, f32, f32),
    pub right_segments: Vec<TooltipTextSegment>,
    pub wrap: bool,
    /// Inline texture icon (from `AddTexture` / `AddAtlas`).
    pub texture: Option<TooltipTexture>,
    /// Stored row inset: explicit row inset plus the tooltip-wide extra inset
    /// at append time (WM84 §3).
    pub inset: f32,
}

impl TooltipLine {
    pub fn attachments(&self) -> &[TooltipAttachment] {
        match &self.texture {
            Some(TooltipTexture::Attachments(attachments)) => attachments,
            _ => &[],
        }
    }
}

/// State for a GameTooltip frame.
#[derive(Clone)]
pub struct TooltipData {
    pub item: Option<(String, Option<String>)>,
    pub lines: Vec<TooltipLine>,
    pub owner_id: Option<u64>,
    pub anchor_type: String,
    pub allow_show_with_no_lines: bool,
    pub frame_stack_index: usize,
    pub shrink_to_fit_wrapped: bool,
    pub anchor_x_offset: f32,
    pub anchor_y_offset: f32,
    pub custom_word_wrap_min_width: Option<f32>,
    /// Width supplied with the currently processed tooltip data, not a method override.
    pub data_word_wrap_min_width: Option<f32>,
    pub min_width: f32,
    pub force_min_width: bool,
    /// FontString widget IDs supplied to `GameTooltip:AddFontStrings`.
    /// Lifecycle policies are isolated in the tooltip methods.
    pub font_string_pairs: Vec<(u64, u64)>,
    /// Cleared marker state, indexed by stored FontString pair.
    /// `bool` is the simulator representation; native element type is unknown.
    pub font_string_line_states: Vec<bool>,
    /// Parallel zero-initialized numeric slots, indexed by stored pair.
    /// `f64` is the simulator representation; native element type is unknown.
    pub font_string_numeric_slots: Vec<f64>,
    /// Native AddFontStrings resets this progress count to zero. Its later use is unknown.
    pub font_string_layout_progress: usize,
    /// Right, bottom, left, top, in layout units.
    pub padding: [f32; 4],
    pub anchored_left_lines: usize,
    /// Spell ID set by `SetSpellByID`, returned by `GetSpell`.
    pub spell_id: Option<u32>,
    /// Unit token set by `SetUnit`, returned by `GetUnit`.
    pub unit_token: Option<String>,
    /// Unit display name set by `SetUnit`, returned by `GetUnit`.
    pub unit_name: Option<String>,
    /// Unit GUID set by `SetUnit`, returned by `GetUnit`.
    pub unit_guid: Option<String>,
    /// Custom line spacing set by `SetCustomLineSpacing` (default: 2px).
    pub line_spacing: Option<f32>,
    /// Widget IDs for left-side FontString children (`{Name}TextLeft{N}`).
    pub left_line_ids: Vec<u64>,
    /// Widget IDs for right-side FontString children (`{Name}TextRight{N}`).
    pub right_line_ids: Vec<u64>,
    /// Wrath template texture slots in attachment order: zero-based row, widget ID.
    pub wrath_texture_rows: Vec<(usize, u64)>,
    /// Tooltip-wide extra row inset sampled by each appended row (WM84 §3).
    /// Construction and ClearLines set it to zero. No writer of a nonzero
    /// value is established (WM84 UNKNOWN), so nothing else assigns it.
    pub extra_inset: f32,
    /// Pooled Retail/PTR attachment Texture regions, reused in attachment order.
    pub attachment_texture_ids: Vec<u64>,
    /// Attachment reservations from the latest layout pass, indexed like `lines`.
    pub row_reservations: Vec<TooltipRowReservation>,
}
const EMPTY_TOOLTIP_DATA: TooltipData = TooltipData {
    lines: Vec::new(),
    item: None,
    owner_id: None,
    anchor_type: String::new(),
    allow_show_with_no_lines: false,
    frame_stack_index: 0,
    shrink_to_fit_wrapped: true,
    anchor_x_offset: 0.0,
    anchor_y_offset: 0.0,
    custom_word_wrap_min_width: None,
    data_word_wrap_min_width: None,
    min_width: 0.0,
    force_min_width: false,
    font_string_pairs: Vec::new(),
    font_string_line_states: Vec::new(),
    font_string_numeric_slots: Vec::new(),
    font_string_layout_progress: 0,
    padding: [0.0; 4],
    anchored_left_lines: 0,
    spell_id: None,
    unit_token: None,
    unit_name: None,
    unit_guid: None,
    line_spacing: None,
    left_line_ids: Vec::new(),
    right_line_ids: Vec::new(),
    wrath_texture_rows: Vec::new(),
    extra_inset: 0.0,
    attachment_texture_ids: Vec::new(),
    row_reservations: Vec::new(),
};

impl Default for TooltipData {
    fn default() -> Self {
        Self {
            anchor_type: "ANCHOR_NONE".to_string(),
            ..EMPTY_TOOLTIP_DATA
        }
    }
}

use super::{frame, methods::*, sim_mut};
use crate::bridge::{FromStack, IntoStack, stack_val};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};

mod line_frames;

pub(crate) fn method(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let op = String::from_stack(state, 2)?;
    let arg = stack_val(state, 3);
    let mut sim = sim_mut(state)?;
    let unit = if op == "SetUnit" {
        val_to_string(state, arg).and_then(|k| sim.world.units.get(&k).map(|u| (k, u.clone())))
    } else {
        None
    };
    let spell = if op == "SetSpellByID" {
        let id = u32::from_stack(state, 3)?;
        match sim.data_provider.spell_name(id) {
            crate::DataLookup::Found { value, .. } => Some((id, value)),
            _ => None,
        }
    } else {
        None
    };
    let item_query = match op.as_str() {
        "SetBagItem" => {
            let bag = i32::from_stack(state, 3)?;
            let slot = u32::from_stack(state, 4)? as usize;
            slot.checked_sub(1)
                .and_then(|n| sim.bags.get(&bag)?.get(n)?.as_ref())
                .map(|&(id, _)| crate::ItemTooltipQuery::Item(id))
        }
        "SetInventoryItem" => {
            let unit = String::from_stack(state, 3)?;
            let slot = u32::from_stack(state, 4)?;
            sim.equipment
                .get(&unit)
                .and_then(|slots| slots.get(&slot))
                .copied()
                .map(crate::ItemTooltipQuery::Item)
        }
        "SetItemByID" => Some(crate::ItemTooltipQuery::Item(u32::from_stack(state, 3)?)),
        "SetToyByItemID" => Some(crate::ItemTooltipQuery::Toy(u32::from_stack(state, 3)?)),
        "SetHeirloomByItemID" => Some(crate::ItemTooltipQuery::Heirloom(u32::from_stack(
            state, 3,
        )?)),
        "SetTradeSkillItem" => Some(crate::ItemTooltipQuery::TradeSkill {
            recipe: u32::from_stack(state, 3)?,
            reagent: Option::<u32>::from_stack(state, 4)?,
        }),
        _ => None,
    };
    if item_query.is_some() || matches!(op.as_str(), "SetBagItem" | "SetInventoryItem") {
        let result = item_query.map(|query| sim.data_provider.item_tooltip(query));
        let data = sim.tooltips.entry(id).or_default();
        data.lines.clear();
        data.item = None;
        data.spell_id = None;
        data.unit_token = None;
        data.unit_name = None;
        data.unit_guid = None;
        let mut populated = false;
        if let Some(crate::DataLookup::Found { value, .. }) = result {
            data.item = Some((value.name, value.link));
            data.lines = value
                .lines
                .into_iter()
                .map(|(left, right)| line(left, right))
                .collect();
            populated = !data.lines.is_empty();
        }
        drop(sim);
        if populated && op != "SetInventoryItem" {
            super::frame::fire(state, id, "OnTooltipSetItem", &[])?;
        }
        return match op.as_str() {
            "SetBagItem" => (false, Val::Nil).into_stack(state),
            "SetInventoryItem" => populated.into_stack(state),
            _ => Ok(0),
        };
    }
    let data = sim.tooltips.entry(id).or_default();
    match op.as_str() {
        // The comparison provider has no secondary comparison entries in this world.
        "SetCompareItem" => {
            drop(sim);
            return (false, false).into_stack(state);
        }
        "GetItem" => {
            let item = data.item.clone();
            drop(sim);
            let (name, link) = item.map(|(n, l)| (Some(n), l)).unwrap_or_default();
            return (name, link).into_stack(state);
        }
        "ClearLines" => {
            data.item = None;
            data.lines.clear();
            data.spell_id = None;
            data.unit_token = None;
            data.unit_name = None;
            data.unit_guid = None;
        }
        "NumLines" => {
            let n = data.lines.len();
            drop(sim);
            return (n as f64).into_stack(state);
        }
        "GetAnchorType" => {
            let anchor = data.anchor_type.clone();
            drop(sim);
            return anchor.into_stack(state);
        }
        "SetAnchorType" => {
            data.anchor_type = String::from_stack(state, 3)?;
            data.anchor_x_offset = Option::<f32>::from_stack(state, 4)?.unwrap_or(0.);
            data.anchor_y_offset = Option::<f32>::from_stack(state, 5)?.unwrap_or(0.);
        }
        "SetMinimumWidth" => data.min_width = f32::from_stack(state, 3)?,
        "GetMinimumWidth" => {
            let v = data.min_width;
            drop(sim);
            return v.into_stack(state);
        }
        "SetCustomLineSpacing" => data.line_spacing = Option::<f32>::from_stack(state, 3)?,
        "GetCustomLineSpacing" => {
            let v = data.line_spacing;
            drop(sim);
            return v.into_stack(state);
        }
        "SetAllowShowWithNoLines" => data.allow_show_with_no_lines = bool::from_stack(state, 3)?,
        "SetCustomWordWrapMinWidth" => {
            data.custom_word_wrap_min_width = Option::<f32>::from_stack(state, 3)?
        }
        "SetShrinkToFitWrapped" => data.shrink_to_fit_wrapped = bool::from_stack(state, 3)?,
        "SetPadding" => {
            for (i, v) in data.padding.iter_mut().enumerate() {
                *v = Option::<f32>::from_stack(state, i as i32 + 3)?.unwrap_or(0.);
            }
        }
        "GetPadding" => {
            let v = data.padding;
            drop(sim);
            for v in v {
                state.push(Val::Num(v.into()));
            }
            return Ok(4);
        }
        "ClearPadding" => data.padding = [0.; 4],
        "AppendText" => {
            let t = String::from_stack(state, 3)?;
            if let Some(line) = data.lines.last_mut() {
                line.left_text.push_str(&t);
            }
        }
        "AddFontStrings" => {
            let left = frame::id(state, stack_val(state, 3))?;
            let right = frame::id(state, stack_val(state, 4))?;
            data.font_string_pairs.push((left, right));
        }
        "GetLeftLine" | "GetRightLine" => {
            let index = u32::from_stack(state, 3)?;
            drop(sim);
            return line_frames::get(state, id, index, op == "GetRightLine")?.into_stack(state);
        }
        "GetSpell" => {
            let id = data.spell_id;
            let name = id.and_then(|i| match sim.data_provider.spell_name(i) {
                crate::DataLookup::Found { value, .. } => Some(value.to_string()),
                _ => None,
            });
            drop(sim);
            return (name, id).into_stack(state);
        }
        "GetUnit" => {
            let v = (data.unit_name.clone(), data.unit_token.clone());
            drop(sim);
            return v.into_stack(state);
        }
        "SetUnit" => {
            data.item = None;
            data.spell_id = None;
            data.unit_name = unit.as_ref().map(|(_, u)| u.name.clone());
            data.unit_guid = unit.as_ref().map(|(_, u)| u.guid.clone());
            data.unit_token = unit.as_ref().map(|(k, _)| k.clone());
            data.lines.clear();
            if let Some((_, u)) = unit {
                data.lines.push(line(u.name, None));
                drop(sim);
                frame::fire(state, id, "OnTooltipSetUnit", &[])?;
            }
        }
        "SetSpellByID" => {
            data.item = None;
            data.unit_token = None;
            data.unit_name = None;
            data.unit_guid = None;
            data.lines.clear();
            data.spell_id = spell.as_ref().map(|v| v.0);
            if let Some((_, name)) = spell {
                data.lines.push(line(name.to_string(), None));
                drop(sim);
                frame::fire(state, id, "OnTooltipSetSpell", &[])?;
            }
        }
        "AddLine" | "AddDoubleLine" => {
            let left = String::from_stack(state, 3)?;
            let double = op == "AddDoubleLine";
            let right = if double {
                Some(String::from_stack(state, 4)?)
            } else {
                None
            };
            let rgb = |pos| -> LuaResult<_> {
                Ok((
                    Option::<f32>::from_stack(state, pos)?.unwrap_or(1.),
                    Option::<f32>::from_stack(state, pos + 1)?.unwrap_or(1.),
                    Option::<f32>::from_stack(state, pos + 2)?.unwrap_or(1.),
                ))
            };
            let mut item = line(left, right);
            item.left_color = rgb(if double { 5 } else { 4 })?;
            if double {
                item.right_color = rgb(8)?;
            } else {
                item.wrap = Option::<bool>::from_stack(state, 7)?.unwrap_or(false);
            }
            data.lines.push(item);
        }
        _ => return Err(runtime_error("unknown tooltip method")),
    }
    Ok(0)
}
fn line(left_text: String, right_text: Option<String>) -> TooltipLine {
    TooltipLine {
        left_text,
        right_text,
        left_color: (1., 1., 1.),
        right_color: (1., 1., 1.),
        left_segments: vec![],
        right_segments: vec![],
        wrap: false,
        texture: None,
        inset: 0.,
    }
}
