// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/region.rs, GPL-3.0-only).
use super::*;

pub(super) fn is_rect_valid(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).is_some_and(|frame| frame.rect_valid);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_object_loaded(state: &mut LuaState) -> LuaResult<u32> {
    let _id = frame_id(state, 1)?;
    state.push(Val::Bool(true));
    Ok(1)
}

pub(super) fn stop_animating(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    crate::lua_api::animation_runtime::stop_owner(state, id)?;
    Ok(0)
}

pub(super) fn intersects(state: &mut LuaState) -> LuaResult<u32> {
    let this_id = frame_id(state, 1)?;
    let other_val = stack_val(state, 2);
    let Some(other_id) = extract_frame_id(state, other_val) else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    {
        let mut sim = borrow_state_mut(state)?;
        sim.resolve_rect_if_dirty(this_id);
        sim.resolve_rect_if_dirty(other_id);
    }
    let sim = borrow_state(state)?;
    let Some(this_rect) = sim.widgets.get(this_id).and_then(|f| f.layout_rect) else {
        drop(sim);
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let Some(other_rect) = sim.widgets.get(other_id).and_then(|f| f.layout_rect) else {
        drop(sim);
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let result = layout_rects_intersect(this_rect, other_rect);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn layout_rects_intersect(a: crate::UiRect, b: crate::UiRect) -> bool {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    right > left && bottom > top
}

pub(super) fn is_draw_layer_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let layer_name = String::from_stack(state, 2)?;
    let Some(layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|frame| frame.is_draw_layer_enabled(layer))
        .unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn set_draw_layer_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let layer_name = String::from_stack(state, 2)?;
    let enabled = arg_bool(state, 3);
    let Some(layer) = crate::widget::DrawLayer::from_str(&layer_name) else {
        return Ok(0);
    };
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.set_draw_layer_enabled(layer, enabled);
    }
    Ok(0)
}
