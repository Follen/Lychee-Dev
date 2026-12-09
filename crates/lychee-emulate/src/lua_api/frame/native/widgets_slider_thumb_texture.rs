// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/widgets/slider/thumb_texture.rs, GPL-3.0-only).
use super::*;

pub(super) fn get_named_child_texture_id(state: &LuaState, id: u64, key: &str) -> Option<u64> {
    borrow_state(state)
        .ok()?
        .widgets
        .get(id)
        .and_then(|frame| frame.children_keys.get(key).copied())
}

pub(super) fn get_thumb_texture(state: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id_from_stack(state, 1)?;
    match get_named_child_texture_id(state, id, "ThumbTexture") {
        Some(child_id) => {
            let thumb = frame_ref(state, child_id)?;
            state.push(thumb);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}
