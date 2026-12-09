// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/propagation.rs, GPL-3.0-only).
use super::*;
use crate::widget::Frame;

pub(super) fn push_frame_bool(
    state: &mut LuaState,
    read: impl FnOnce(&Frame) -> bool,
) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let val = borrow_state(state)?
        .widgets
        .get(id)
        .map(read)
        .unwrap_or(false);
    state.push(Val::Bool(val));
    Ok(1)
}

pub(super) fn does_hyperlink_propagate_to_parent(state: &mut LuaState) -> LuaResult<u32> {
    push_frame_bool(state, |frame| frame.propagate_hyperlinks_to_parent)
}
