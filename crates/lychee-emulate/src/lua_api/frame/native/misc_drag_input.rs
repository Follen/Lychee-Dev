// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/drag_input.rs, GPL-3.0-only).
use super::*;
use crate::ResizeAnchor;
use crate::widget::AnchorPoint;
use crate::widget::clamp_geometry::COORDINATE_ROOT;

pub(super) fn abort_drag(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let mut sim = borrow_state_mut(state)?;
    if sim.active_drag_frame == Some(id) {
        sim.active_drag_frame = None;
    }
    if sim.active_size_frame.is_some_and(|(frame, _)| frame == id) {
        sim.cancel_sizing();
    }
    Ok(0)
}

pub(super) fn intercept_start_drag(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let delegate_val = stack_val(state, 2);
    let delegate_id = extract_frame_id(state, delegate_val);
    let result = resolve_intercept(state, id, delegate_id)?;
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn resolve_intercept(
    state: &mut LuaState,
    id: u64,
    delegate_id: Option<u64>,
) -> LuaResult<bool> {
    let Some(delegate_id) = delegate_id else {
        return Ok(false);
    };
    let mut sim = borrow_state_mut(state)?;
    if sim.active_drag_frame != Some(id) {
        return Ok(false);
    }
    if sim.widgets.get(delegate_id).is_none() {
        return Ok(false);
    }
    sim.active_drag_frame = Some(delegate_id);
    Ok(true)
}

pub(super) fn is_dragging(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let sim = borrow_state(state)?;
    let is_dragging = sim.active_drag_frame == Some(id)
        || sim.active_size_frame.is_some_and(|(frame, _)| frame == id);
    drop(sim);
    state.push(Val::Bool(is_dragging));
    Ok(1)
}

pub(super) fn register_for_drag(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let buttons = collect_string_varargs(state, 2);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.registered_drag_buttons.clear();
        frame.registered_drag_buttons.extend(buttons);
    }
    Ok(0)
}

pub(super) fn collect_string_varargs(state: &mut LuaState, start: i32) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = start;
    loop {
        let value = stack_val(state, index);
        if value == Val::Nil {
            break;
        }
        if let Some(s) = val_to_string(state, value) {
            out.push(s);
        }
        index += 1;
    }
    out
}

pub(super) fn set_movable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let movable = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.movable = movable;
    }
    Ok(0)
}

pub(super) fn is_movable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let movable = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.movable)
        .unwrap_or(false);
    state.push(Val::Bool(movable));
    Ok(1)
}

pub(super) fn set_resizable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let resizable = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.resizable = resizable;
    }
    Ok(0)
}

pub(super) fn is_resizable(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let resizable = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.resizable)
        .unwrap_or(false);
    state.push(Val::Bool(resizable));
    Ok(1)
}

pub(super) fn start_moving(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StartMoving");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if sim.widgets.get(id).is_some_and(|frame| frame.movable) {
        if sim.widgets.retail_clamp {
            anchor_movement_to_coordinate_root(&mut sim, id);
        }
        if let Some(frame) = sim.widgets.get_mut_visual(id) {
            frame.is_moving = true;
        }
        sim.active_drag_frame = Some(id);
    }
    Ok(0)
}

pub(super) fn start_sizing(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StartSizing");
        return Ok(0);
    }
    let point = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    let anchor = ResizeAnchor::from_wow_str(&point);
    let mut sim = borrow_state_mut(state)?;
    if sim.widgets.get(id).is_some_and(|f| f.resizable) {
        sim.cancel_sizing();
        let frame = sim.widgets.get_mut_visual(id).unwrap();
        frame.is_sizing = true;
        frame.sizing_point = anchor.into();
        sim.active_size_frame = Some((id, anchor));
    }
    Ok(0)
}

pub(super) fn stop_moving_or_sizing(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    finish_movement(state, id)?;
    Ok(0)
}

pub(crate) fn finish_movement(state: &mut LuaState, id: u64) -> LuaResult<()> {
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "StopMovingOrSizing");
        let mut sim = borrow_state_mut(state)?;
        if sim.active_size_frame.is_some_and(|(frame, _)| frame == id) {
            sim.cancel_sizing();
        }
        return Ok(());
    }
    let mut sim = borrow_state_mut(state)?;
    let sizing = sim.active_size_frame.is_some_and(|(frame, _)| frame == id);
    if sim.widgets.retail_clamp
        && (sim.active_drag_frame == Some(id) || sizing)
        && sim
            .widgets
            .get(id)
            .is_some_and(|frame| frame.is_moving || frame.is_sizing)
        && !sim.widgets.has_window_movement_context(Some(id))
    {
        anchor_movement_to_coordinate_root(&mut sim, id);
    }
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        if frame.is_moving || frame.is_sizing {
            frame.user_placed = true;
        }
        frame.is_moving = false;
        frame.is_sizing = false;
    }
    if sim.active_drag_frame == Some(id) {
        sim.active_drag_frame = None;
    }
    if sizing {
        sim.cancel_sizing();
    }
    Ok(())
}

impl From<ResizeAnchor> for AnchorPoint {
    fn from(value: ResizeAnchor) -> Self {
        match value {
            ResizeAnchor::TopLeft => Self::TopLeft,
            ResizeAnchor::Top => Self::Top,
            ResizeAnchor::TopRight => Self::TopRight,
            ResizeAnchor::Right => Self::Right,
            ResizeAnchor::BottomRight => Self::BottomRight,
            ResizeAnchor::Bottom => Self::Bottom,
            ResizeAnchor::BottomLeft => Self::BottomLeft,
            ResizeAnchor::Left => Self::Left,
        }
    }
}

pub(super) fn anchor_movement_to_coordinate_root(sim: &mut crate::lua_api::SimState, id: u64) {
    // Read layout without an eager script/rect notification. Retain its
    // position and size when replacing any opposing anchors with one point.
    let mut cache = crate::layout::LayoutCache::default();
    let layout = crate::layout::compute_frame_rect_cached(
        &sim.widgets,
        id,
        sim.viewport.width,
        sim.viewport.height,
        &mut cache,
    );
    reanchor_resolved_movement(sim, id, layout);
    // Also covers an accepted movement with no resolved geometry. This equal
    // request cannot repeat the suppression write on an already false frame.
    sim.widgets.request_anchor_propagation(id, false);
}

pub(super) fn reanchor_resolved_movement(
    sim: &mut crate::lua_api::SimState,
    id: u64,
    layout: crate::layout::CachedFrameLayout,
) {
    if layout.rect_valid
        && layout.eff_scale.is_finite()
        && layout.eff_scale > 0.0
        && let Some(frame) = sim.widgets.get_mut_for_anchor_edit(id)
    {
        let scale = layout.eff_scale;
        frame.clear_all_points();
        frame.set_size(layout.rect.width / scale, layout.rect.height / scale);
        frame.set_point(
            AnchorPoint::TopLeft,
            Some(COORDINATE_ROOT),
            AnchorPoint::TopLeft,
            layout.rect.x / scale,
            -layout.rect.y / scale,
        );
        sim.widgets.resolve_named_anchor_targets_for_frame(id);
        sim.widgets.mark_anchor_rect_dirty(id);
    }
}

pub(super) fn set_user_placed(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let user_placed = bool::from_stack(state, 2)?;
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.user_placed = user_placed;
    }
    Ok(0)
}

pub(super) fn is_user_placed(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let user_placed = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.user_placed)
        .unwrap_or(false);
    state.push(Val::Bool(user_placed));
    Ok(1)
}

pub(super) fn set_clamped_to_screen(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let retail = borrow_state(state)?.widgets.retail_clamp;
    let clamped = clamp_enable_argument(state, retail)?;
    if retail {
        return set_retail_clamp_enabled(state, id, clamped);
    }
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetClampedToScreen");
        return Ok(0);
    }

    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.clamped_to_screen = clamped;
    }
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}

pub(super) fn set_retail_clamp_enabled(state: &LuaState, id: u64, clamped: bool) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get(id) else {
        return Ok(0);
    };
    if frame.effective_screen_clamp(true) == clamped {
        return Ok(0);
    }
    // Q4.5 identifies the Frame-carrier policy state as geometry propagation.
    // It is not suppression, enablement, combat, protection or forbidden state.
    if clamped && frame.anchor_propagation && frame.has_frame_carrier() {
        return Err(clamp_method_error(
            state,
            frame,
            "SetClampedToScreen",
            "ClampedToScreen",
            "Can't clamp restricted regions",
        ));
    }
    sim.widgets.set_screen_clamp_enabled(id, clamped);
    Ok(0)
}

pub(super) fn clamp_method_error(
    state: &LuaState,
    frame: &crate::widget::Frame,
    method: &str,
    action: &str,
    reason: &str,
) -> lychee_lua_vm::LuaError {
    let frame_type = frame.widget_type.as_str();
    let name = frame.name.as_deref().unwrap_or(frame_type);
    let origin = lychee_lua_vm::api::stack_taint_origin(state)
        .map(|source| format!("Lua Taint: {source}"))
        .unwrap_or_else(|| "No Lua Taint".to_owned());
    lychee_lua_vm::runtime_error(format!(
        "{name}:{method}(): Action[{action}] failed because[{reason}]: attempted from: {frame_type}:{method}.\n{origin}",
    ))
}

pub(super) fn clamp_enable_argument(state: &LuaState, retail: bool) -> LuaResult<bool> {
    let value = if retail {
        lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?
    } else {
        stack_val(state, 2)
    };
    if retail && value.is_nil() {
        return Err(lychee_lua_vm::runtime_error(
            "Usage: self:SetClampedToScreen(clampedToScreen)",
        ));
    }
    Ok(!matches!(value, Val::Nil | Val::Bool(false)))
}

pub(super) fn is_clamped_to_screen(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let retail = borrow_state(state)?.widgets.retail_clamp;
    let clamped = borrow_state(state)?
        .widgets
        .get(id)
        .map(|f| f.effective_screen_clamp(retail))
        .unwrap_or(false);
    state.push(Val::Bool(clamped));
    Ok(1)
}
