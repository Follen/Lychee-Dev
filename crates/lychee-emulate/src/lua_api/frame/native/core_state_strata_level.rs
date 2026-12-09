// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/strata_level.rs, GPL-3.0-only).
use super::*;
use crate::widget::Frame;

pub(super) fn get_frame_strata(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let strata = frame_strata_name(state, id)?;
    let val = create_string(state, strata);
    state.push(val);
    Ok(1)
}

pub(super) fn frame_strata_name(state: &mut LuaState, id: u64) -> LuaResult<&'static str> {
    let sim = borrow_state(state)?;
    let strata = sim
        .widgets
        .get(id)
        .map(|frame| frame.frame_strata.as_str())
        .unwrap_or("MEDIUM");
    Ok(strata)
}

pub(super) fn set_fixed_frame_strata(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fixed = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetFixedFrameStrata");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.has_fixed_frame_strata = fixed;
    }
    Ok(0)
}

pub(super) fn has_fixed_frame_strata(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.has_fixed_frame_strata)
}

pub(super) fn push_frame_bool(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).map(read).unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn get_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim.widgets.get(id).map(|f| f.frame_level).unwrap_or(0);
    drop(sim);
    state.push(Val::Num(result as f64));
    Ok(1)
}

pub(super) fn set_fixed_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fixed = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetFixedFrameLevel");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.has_fixed_frame_level = fixed;
    }
    Ok(0)
}

pub(super) fn has_fixed_frame_level(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.has_fixed_frame_level)
}

pub(super) fn is_toplevel(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.toplevel)
}
