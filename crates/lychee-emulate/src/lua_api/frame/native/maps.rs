use super::*;

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/map_frames.rs, GPL-3.0-only).
const MINIMAP_ZOOM_KEY: &str = "__minimapZoom";
const MINIMAP_ZOOM_LEVELS: i32 = 6;

pub(super) fn set_icon_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = match stack_val(state, 2) {
        Val::Num(value) => value,
        _ => 1.0,
    };
    let fields = get_or_create_frame_fields(state, id);
    table_set(state, fields, "__minimapIconScale", Val::Num(scale));
    Ok(0)
}

pub(super) fn get_icon_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    match table_get(state, fields, "__minimapIconScale") {
        Val::Num(value) => state.push(Val::Num(value)),
        _ => state.push(Val::Num(1.0)),
    }
    Ok(1)
}

macro_rules! map_setters {
    ($($name:ident => $setter:ident($($field:ident).+)),+ $(,)?) => {$(
        pub(super) fn $name(state: &mut LuaState) -> LuaResult<u32> {
            $setter(state, |frame, value| frame.$($field).+ = value)
        }
    )+};
}
map_setters! {
    set_blip_texture => set_minimap_texture_field(minimap_blip_texture),
    set_minimap_mask_texture => set_minimap_texture_field(minimap_mask_texture),
    set_minimap_icon_texture => set_minimap_texture_field(minimap_icon_texture),
    set_minimap_player_texture => set_minimap_texture_field(minimap_player_texture),
    set_poi_arrow_texture => set_minimap_texture_field(minimap_poi_arrow_texture),
    set_corpse_poi_arrow_texture => set_minimap_texture_field(minimap_corpse_poi_arrow_texture),
    set_static_poi_arrow_texture => set_minimap_texture_field(minimap_static_poi_arrow_texture),
    set_quest_blob_inside_texture => set_blob_texture(quest_blob_inside.texture),
    set_quest_blob_inside_alpha => set_blob_alpha(quest_blob_inside.alpha),
    set_quest_blob_outside_texture => set_blob_texture(quest_blob_outside.texture),
    set_quest_blob_outside_alpha => set_blob_alpha(quest_blob_outside.alpha),
    set_quest_blob_ring_texture => set_blob_texture(quest_blob_ring.texture),
    set_quest_blob_ring_alpha => set_blob_alpha(quest_blob_ring.alpha),
    set_quest_blob_ring_scalar => set_blob_scalar(quest_blob_ring.scalar),
    set_task_blob_inside_texture => set_blob_texture(task_blob_inside.texture),
    set_task_blob_inside_alpha => set_blob_alpha(task_blob_inside.alpha),
    set_task_blob_outside_texture => set_blob_texture(task_blob_outside.texture),
    set_task_blob_outside_alpha => set_blob_alpha(task_blob_outside.alpha),
    set_task_blob_ring_texture => set_blob_texture(task_blob_ring.texture),
    set_task_blob_ring_alpha => set_blob_alpha(task_blob_ring.alpha),
    set_task_blob_ring_scalar => set_blob_scalar(task_blob_ring.scalar),
    set_arch_blob_inside_texture => set_blob_texture(arch_blob_inside.texture),
    set_arch_blob_inside_alpha => set_blob_alpha(arch_blob_inside.alpha),
    set_arch_blob_outside_texture => set_blob_texture(arch_blob_outside.texture),
    set_arch_blob_outside_alpha => set_blob_alpha(arch_blob_outside.alpha),
    set_arch_blob_ring_texture => set_blob_texture(arch_blob_ring.texture),
    set_arch_blob_ring_alpha => set_blob_alpha(arch_blob_ring.alpha),
    set_arch_blob_ring_scalar => set_blob_scalar(arch_blob_ring.scalar),
}

pub(super) fn set_blob_texture<F>(state: &mut LuaState, write: F) -> LuaResult<u32>
where
    F: Fn(&mut crate::widget::Frame, Option<String>),
{
    set_frame_texture_field(state, write)
}

pub(super) fn set_blob_alpha<F>(state: &mut LuaState, write: F) -> LuaResult<u32>
where
    F: Fn(&mut crate::widget::Frame, f64),
{
    let id = frame_id_from_stack(state, 1)?;
    let alpha = stack_num(state, 2).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        write(frame, alpha);
    }
    Ok(0)
}

pub(super) fn set_blob_scalar<F>(state: &mut LuaState, write: F) -> LuaResult<u32>
where
    F: Fn(&mut crate::widget::Frame, f64),
{
    let id = frame_id_from_stack(state, 1)?;
    let scalar = stack_num(state, 2).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        write(frame, scalar);
    }
    Ok(0)
}

pub(super) fn set_minimap_texture_field<F>(state: &mut LuaState, write: F) -> LuaResult<u32>
where
    F: Fn(&mut crate::widget::Frame, Option<String>),
{
    set_frame_texture_field(state, write)
}

pub(super) fn set_frame_texture_field<F>(state: &mut LuaState, write: F) -> LuaResult<u32>
where
    F: Fn(&mut crate::widget::Frame, Option<String>),
{
    let id = frame_id_from_stack(state, 1)?;
    let texture = val_to_string(state, stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        write(frame, texture);
    }
    Ok(0)
}

pub(super) fn get_zoom(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let zoom = match table_get(state, fields, MINIMAP_ZOOM_KEY) {
        Val::Num(value) => value as i32,
        _ => 0,
    };
    state.push(Val::Num(zoom as f64));
    Ok(1)
}

pub(super) fn get_zoom_levels(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Num(MINIMAP_ZOOM_LEVELS as f64));
    Ok(1)
}

pub(super) fn get_ping_position(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let (x, y) = {
        let sim = borrow_state(state)?;
        sim.widgets
            .get(id)
            .and_then(|frame| frame.minimap_ping_position)
            .unwrap_or((0.0, 0.0))
    };
    state.push(Val::Num(x as f64));
    state.push(Val::Num(y as f64));
    Ok(2)
}

pub(super) fn update_blips(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.minimap_blip_update_revision = frame.minimap_blip_update_revision.saturating_add(1);
    }
    Ok(0)
}

pub(super) fn set_to_defaults(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    super::super::properties::require_aspect_absent(
        state,
        id,
        1 | super::super::properties::REMOVE_SECRET_ASPECTS,
        "SetToDefaults",
    )?;
    if !super::can_change_protected_state_for(state, id) {
        super::emit_addon_action_blocked(state, id, "SetToDefaults");
        return Ok(0);
    }
    {
        // Real WoW's FrameCompositor:SetToDefaults clears anchors and resets size
        // to 0,0 (see BlizzardUI Compositor.lua). The menu element pool relies on
        // this — without it, MeasureFrameExtents reads a stale GetSize() from a
        // previously reused frame and inflates the menu width.
        let mut sim = borrow_state_mut(state)?;
        sim.widgets.remove_all_anchor_dependents_for(id);
        if let Some(frame) = sim.widgets.get_mut_visual(id) {
            frame.clear_all_points();
            frame.set_size(0.0, 0.0);
            frame.width_is_text_auto = false;
            frame.layout_rect = None;
            frame.rect_valid = false;
            frame.anchor_invalidated = false;
            frame.minimap_blip_texture = None;
            frame.minimap_mask_texture = None;
            frame.minimap_icon_texture = None;
            frame.minimap_player_texture = None;
            frame.minimap_poi_arrow_texture = None;
            frame.minimap_corpse_poi_arrow_texture = None;
            frame.minimap_static_poi_arrow_texture = None;
            frame.minimap_ping_position = None;
            frame.minimap_blip_update_revision = 0;
            frame.quest_blob_inside = Default::default();
            frame.quest_blob_outside = Default::default();
            frame.quest_blob_ring = Default::default();
            frame.task_blob_inside = Default::default();
            frame.task_blob_outside = Default::default();
            frame.task_blob_ring = Default::default();
            frame.arch_blob_inside = Default::default();
            frame.arch_blob_outside = Default::default();
            frame.arch_blob_ring = Default::default();
        }
        sim.widgets.mark_rect_dirty(id);
    }
    let fields = get_or_create_frame_fields(state, id);
    table_set(state, fields, MINIMAP_ZOOM_KEY, Val::Num(0.0));
    Ok(0)
}

pub(super) fn stack_num(state: &LuaState, index: i32) -> Option<f64> {
    match stack_val(state, index) {
        Val::Num(value) => Some(value),
        _ => None,
    }
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (map_frames and frame_substates, GPL-3.0-only).
pub(super) fn set_fill_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_quest_poi_texture(state, BlobTextureField::Fill)
}

pub(super) fn set_fill_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_quest_poi_alpha(state, BlobAlphaField::Fill)
}

pub(super) fn set_border_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_quest_poi_texture(state, BlobTextureField::Border)
}

pub(super) fn set_border_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_quest_poi_alpha(state, BlobAlphaField::Border)
}

enum BlobTextureField {
    Fill,
    Border,
}

enum BlobAlphaField {
    Fill,
    Border,
}

fn set_quest_poi_texture(state: &mut LuaState, field: BlobTextureField) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let texture = val_to_string(state, stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    let blob = sim.gameplay.quest_blobs.entry(id).or_default();
    match field {
        BlobTextureField::Fill => blob.fill_texture = texture,
        BlobTextureField::Border => blob.border_texture = texture,
    }
    Ok(0)
}

fn set_quest_poi_alpha(state: &mut LuaState, field: BlobAlphaField) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let alpha = match stack_val(state, 2) {
        Val::Num(value) => Some(value),
        _ => None,
    };
    let mut sim = borrow_state_mut(state)?;
    let blob = sim.gameplay.quest_blobs.entry(id).or_default();
    match field {
        BlobAlphaField::Fill => blob.fill_alpha = alpha,
        BlobAlphaField::Border => blob.border_alpha = alpha,
    }
    Ok(0)
}

pub(super) fn set_border_scalar(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scalar = match stack_val(state, 2) {
        Val::Num(value) => Some(value),
        _ => None,
    };
    borrow_state_mut(state)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .border_scalar = scalar;
    Ok(0)
}

pub(super) fn set_quest_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = u32::from_stack(s, 2)?;
    borrow_state_mut(s)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .map_id = map;
    Ok(0)
}
pub(super) fn get_quest_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = borrow_state(s)?
        .gameplay
        .quest_blobs
        .get(&id)
        .map_or(0, |b| b.map_id);
    map.into_stack(s)
}
pub(super) fn draw_none(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    borrow_state_mut(s)?
        .gameplay
        .quest_blobs
        .entry(id)
        .or_default()
        .active
        .clear();
    Ok(0)
}
pub(super) fn draw_all(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let mut h = borrow_state_mut(s)?;
    let blob = h.gameplay.quest_blobs.entry(id).or_default();
    blob.active = blob.polygons.keys().copied().collect();
    Ok(0)
}
pub(super) fn draw_blob(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let quest = u32::from_stack(s, 2)?;
    let draw = arg_bool(s, 3);
    let mut h = borrow_state_mut(s)?;
    let active = &mut h.gameplay.quest_blobs.entry(id).or_default().active;
    if draw {
        active.insert(quest);
    } else {
        active.remove(&quest);
    }
    Ok(0)
}
fn contains(polygon: &[(f64, f64)], x: f64, y: f64) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &(px, py) in polygon {
        let (qx, qy) = previous;
        if (py > y) != (qy > y) && x < (qx - px) * (y - py) / (qy - py) + px {
            inside = !inside;
        }
        previous = (px, py);
    }
    inside
}
pub(super) fn mouse_over(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let x = f64::from_stack(s, 2)?;
    let y = f64::from_stack(s, 3)?;
    let host = borrow_state(s)?;
    let Some(blob) = host.gameplay.quest_blobs.get(&id) else {
        return Ok(0);
    };
    let mut hits = blob.active.iter().filter(|id| {
        blob.polygons
            .get(id)
            .is_some_and(|poly| contains(poly, x, y))
    });
    let Some(&quest) = hits.next() else {
        return Ok(0);
    };
    let count = 1 + hits.count() as u32;
    drop(host);
    (quest, count).into_stack(s)
}

// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (map_frames and frame_substates, GPL-3.0-only).
pub(super) fn clear_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.units.clear();
    unit_state.unit_colors.clear();
    unit_state.mouse_over_units.clear();
    unit_state.is_finalized = false;
    Ok(0)
}

pub(super) fn add_unit(state: &mut LuaState) -> LuaResult<u32> {
    use crate::c_api::map::overlays::UnitPositionUnit;

    let id = frame_id_from_stack(state, 1)?;
    let Some(unit) = stack_string(state, 2) else {
        return Ok(0);
    };
    let asset = val_to_string(state, stack_val(state, 3));
    let width = position_number(state, 4);
    let height = position_number(state, 5);
    let color = stack_color(state, 6);
    let sublevel = stack_i32(state, 10);
    let show_facing = stack_bool(state, 11);

    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.units.push(UnitPositionUnit {
        unit,
        asset,
        width,
        height,
        color,
        sublevel,
        show_facing,
    });
    unit_state.is_finalized = false;
    Ok(0)
}

pub(super) fn finalize_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).is_finalized = true;
    Ok(0)
}

pub(super) fn set_unit_color(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(unit) = stack_string(state, 2) else {
        return Ok(0);
    };
    let Some(color) = stack_color(state, 3) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.unit_colors.insert(unit.clone(), color);
    for pin in &mut unit_state.units {
        if pin.unit == unit {
            pin.color = Some(color);
        }
    }
    Ok(0)
}

pub(super) fn get_mouse_over_units(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let units = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .unit_position_frames
            .get(&id)
            .map(|unit_state| unit_state.mouse_over_units.clone())
            .unwrap_or_default()
    };
    let count = units.len() as u32;
    for unit in units {
        let unit = crate::lua_api::methods::create_string(state, &unit);
        state.push(unit);
    }
    Ok(count)
}

pub(super) fn get_player_ping_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .unit_position_frames
            .get(&id)
            .map(|unit_state| unit_state.player_ping_scale)
            .unwrap_or(1.0)
    };
    state.push(Val::Num(scale));
    Ok(1)
}

pub(super) fn set_player_ping_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let Some(texture_type) = stack_i32(state, 2) else {
        return Ok(0);
    };
    let asset = val_to_string(state, stack_val(state, 3));
    let width = position_number(state, 4).unwrap_or(0.0);
    let height = position_number(state, 5).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id)
        .player_ping_textures
        .insert(
            texture_type,
            crate::c_api::map::overlays::UnitPositionPlayerPingTexture {
                asset,
                width,
                height,
            },
        );
    Ok(0)
}

pub(super) fn set_player_ping_scale(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let scale = position_number(state, 2).unwrap_or(1.0);
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).player_ping_scale = scale;
    Ok(0)
}

pub(super) fn start_player_ping(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let duration = position_number(state, 2).unwrap_or(0.0);
    let fade_duration = position_number(state, 3).unwrap_or(0.0);
    let mut sim = borrow_state_mut(state)?;
    let unit_state = unit_position_state_mut(&mut sim, id);
    unit_state.player_ping_active = true;
    unit_state.player_ping_duration = Some(duration);
    unit_state.player_ping_fade_duration = Some(fade_duration);
    Ok(0)
}

pub(super) fn stop_player_ping(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    unit_position_state_mut(&mut sim, id).player_ping_active = false;
    Ok(0)
}

fn unit_position_state_mut(
    sim: &mut crate::SimState,
    id: u64,
) -> &mut crate::c_api::map::overlays::UnitPositionFrameState {
    sim.gameplay
        .unit_position_frames
        .entry(id)
        .or_insert_with(|| crate::c_api::map::overlays::UnitPositionFrameState {
            ui_map_id: None,
            units: Vec::new(),
            unit_colors: std::collections::HashMap::new(),
            mouse_over_units: Vec::new(),
            player_ping_scale: 1.0,
            player_ping_textures: std::collections::HashMap::new(),
            player_ping_active: false,
            player_ping_duration: None,
            player_ping_fade_duration: None,
            is_finalized: false,
        })
}

fn stack_string(state: &LuaState, index: i32) -> Option<String> {
    val_to_string(state, stack_val(state, index))
}

fn position_number(state: &LuaState, index: i32) -> Option<f64> {
    match stack_val(state, index) {
        Val::Num(value) => Some(value),
        _ => None,
    }
}

fn stack_i32(state: &LuaState, index: i32) -> Option<i32> {
    position_number(state, index).map(|value| value as i32)
}

fn stack_bool(state: &LuaState, index: i32) -> Option<bool> {
    match stack_val(state, index) {
        Val::Bool(value) => Some(value),
        _ => None,
    }
}

fn stack_color(state: &LuaState, start_index: i32) -> Option<(f64, f64, f64, f64)> {
    Some((
        position_number(state, start_index)?,
        position_number(state, start_index + 1)?,
        position_number(state, start_index + 2)?,
        position_number(state, start_index + 3)?,
    ))
}

pub(super) fn set_unit_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = i32::from_stack(s, 2)?;
    unit_position_state_mut(&mut *borrow_state_mut(s)?, id).ui_map_id = Some(map);
    Ok(0)
}
pub(super) fn get_unit_map_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(s, 1)?;
    let map = borrow_state(s)?
        .gameplay
        .unit_position_frames
        .get(&id)
        .and_then(|r| r.ui_map_id)
        .unwrap_or(0);
    map.into_stack(s)
}
