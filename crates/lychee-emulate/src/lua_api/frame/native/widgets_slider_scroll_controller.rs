// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/scroll_controller.rs, GPL-3.0-only).
use super::*;

pub(super) fn get_scroll_percentage(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let percentage = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.slider_scroll_percentage)
        .unwrap_or(0.0);
    state.push(Val::Num(percentage));
    Ok(1)
}

pub(super) fn set_visible_extent_percentage(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let percentage = super::widgets_shared::val_to_f64(stack_val(state, 2)).clamp(0.0, 1.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.slider_visible_extent_percentage = percentage;
    }
    Ok(0)
}

pub(super) fn get_visible_extent_percentage(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let percentage = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.slider_visible_extent_percentage)
        .unwrap_or(0.0);
    state.push(Val::Num(percentage));
    Ok(1)
}

pub(super) fn set_pan_extent_percentage(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let percentage = super::widgets_shared::val_to_f64(stack_val(state, 2)).clamp(0.0, 1.0);
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.slider_pan_extent_percentage = percentage;
    }
    Ok(0)
}

pub(super) fn get_pan_extent_percentage(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let percentage = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.slider_pan_extent_percentage)
        .unwrap_or(0.0);
    state.push(Val::Num(percentage));
    Ok(1)
}
