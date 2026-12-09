// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/misc/attribute_stubs.rs, GPL-3.0-only).
use super::*;

pub(super) fn can_change_attribute(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    let allowed = can_change_protected_state_for(state, id);
    state.push(Val::Bool(allowed));
    Ok(1)
}
