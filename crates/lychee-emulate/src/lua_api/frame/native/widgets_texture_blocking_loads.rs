// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/texture/blocking_loads.rs, GPL-3.0-only).
use super::*;

pub(super) fn set_blocking_loads_requested(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let blocking = super::widgets_shared::val_to_bool(stack_val(state, 2));
    let mut sim = borrow_state_mut(state)?;
    if let Some(frame) = sim.widgets.get_mut_visual(id) {
        frame.blocking_loads_requested = blocking;
    }
    Ok(0)
}

pub(super) fn is_blocking_load_requested(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let blocking = borrow_state(state)?
        .widgets
        .get(id)
        .map(|frame| frame.blocking_loads_requested)
        .unwrap_or(false);
    state.push(Val::Bool(blocking));
    Ok(1)
}
