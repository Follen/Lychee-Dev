// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/round_layout.rs, GPL-3.0-only).
use super::*;

pub(super) fn get_round_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let enabled = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.round_layout_to_nearest_pixel);
    state.push(Val::Bool(enabled));
    Ok(1)
}

pub(super) fn set_round_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let enabled = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetRoundLayoutToNearestPixel");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let Some(frame) = sim.widgets.get_mut_visual(id) else {
        return Ok(0);
    };
    frame.round_layout_to_nearest_pixel = enabled;
    sim.widgets.mark_rect_dirty(id);
    Ok(0)
}
