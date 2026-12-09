// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/rolesets.rs, GPL-3.0-only).
use super::*;

pub(super) fn is_roleset_filtered(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let filtered = borrow_state(state)?
        .widgets
        .get(id)
        .is_some_and(|frame| frame.roleset_filtered);
    state.push(Val::Bool(filtered));
    Ok(1)
}
