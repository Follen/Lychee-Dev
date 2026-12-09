// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/core_state/visibility.rs, GPL-3.0-only).
use super::*;

pub(super) fn set_collapses_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let val = arg_bool(state, 2);
    if !can_change_protected_state_for(state, id) {
        emit_addon_action_blocked(state, id, "SetCollapsesLayout");
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.collapses_layout = val;
    }
    Ok(0)
}

pub(super) fn collapses_layout(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = sim
        .widgets
        .get(id)
        .map(|f| f.collapses_layout)
        .unwrap_or(false);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_collapsed(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let sim = borrow_state(state)?;
    let result = is_collapsed_impl(&sim, id);
    drop(sim);
    state.push(Val::Bool(result));
    Ok(1)
}

pub(super) fn is_menu_open(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(state, 1)?;
    let fields = get_or_create_frame_fields(state, id);
    let has_menu = crate::lua_api::methods::table_get(state, fields, "menu") != Val::Nil;
    state.push(Val::Bool(has_menu));
    Ok(1)
}

pub(super) fn is_collapsed_impl(state: &crate::lua_api::SimState, id: u64) -> bool {
    let frame = match state.widgets.get(id) {
        Some(f) => f,
        None => return false,
    };
    if !frame.collapses_layout {
        return false;
    }
    let mut visible = frame.visible;
    let mut cur_parent = frame.parent_id;
    while visible {
        match cur_parent.and_then(|pid| state.widgets.get(pid)) {
            Some(p) if p.visible => cur_parent = p.parent_id,
            Some(_) => {
                visible = false;
            }
            None => break,
        }
    }
    !visible
}
