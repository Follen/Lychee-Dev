// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/map_frames.rs, GPL-3.0-only).
use super::*;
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

pub(super) fn set_blip_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| frame.minimap_blip_texture = texture)
}

pub(super) fn set_minimap_mask_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| frame.minimap_mask_texture = texture)
}

pub(super) fn set_minimap_icon_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| frame.minimap_icon_texture = texture)
}

pub(super) fn set_minimap_player_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| {
        frame.minimap_player_texture = texture
    })
}

pub(super) fn set_poi_arrow_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| {
        frame.minimap_poi_arrow_texture = texture
    })
}

pub(super) fn set_corpse_poi_arrow_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| {
        frame.minimap_corpse_poi_arrow_texture = texture
    })
}

pub(super) fn set_static_poi_arrow_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_minimap_texture_field(state, |frame, texture| {
        frame.minimap_static_poi_arrow_texture = texture
    })
}

pub(super) fn set_quest_blob_inside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.quest_blob_inside.texture = texture
    })
}

pub(super) fn set_quest_blob_inside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.quest_blob_inside.alpha = alpha)
}

pub(super) fn set_quest_blob_outside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.quest_blob_outside.texture = texture
    })
}

pub(super) fn set_quest_blob_outside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.quest_blob_outside.alpha = alpha)
}

pub(super) fn set_quest_blob_ring_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.quest_blob_ring.texture = texture
    })
}

pub(super) fn set_quest_blob_ring_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.quest_blob_ring.alpha = alpha)
}

pub(super) fn set_quest_blob_ring_scalar(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_scalar(state, |frame, scalar| frame.quest_blob_ring.scalar = scalar)
}

pub(super) fn set_task_blob_inside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.task_blob_inside.texture = texture
    })
}

pub(super) fn set_task_blob_inside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.task_blob_inside.alpha = alpha)
}

pub(super) fn set_task_blob_outside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.task_blob_outside.texture = texture
    })
}

pub(super) fn set_task_blob_outside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.task_blob_outside.alpha = alpha)
}

pub(super) fn set_task_blob_ring_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.task_blob_ring.texture = texture
    })
}

pub(super) fn set_task_blob_ring_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.task_blob_ring.alpha = alpha)
}

pub(super) fn set_task_blob_ring_scalar(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_scalar(state, |frame, scalar| frame.task_blob_ring.scalar = scalar)
}

pub(super) fn set_arch_blob_inside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.arch_blob_inside.texture = texture
    })
}

pub(super) fn set_arch_blob_inside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.arch_blob_inside.alpha = alpha)
}

pub(super) fn set_arch_blob_outside_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.arch_blob_outside.texture = texture
    })
}

pub(super) fn set_arch_blob_outside_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.arch_blob_outside.alpha = alpha)
}

pub(super) fn set_arch_blob_ring_texture(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_texture(state, |frame, texture| {
        frame.arch_blob_ring.texture = texture
    })
}

pub(super) fn set_arch_blob_ring_alpha(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_alpha(state, |frame, alpha| frame.arch_blob_ring.alpha = alpha)
}

pub(super) fn set_arch_blob_ring_scalar(state: &mut LuaState) -> LuaResult<u32> {
    set_blob_scalar(state, |frame, scalar| frame.arch_blob_ring.scalar = scalar)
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
