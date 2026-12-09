// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/button_anchor_hierarchy/shared.rs, GPL-3.0-only).
use super::*;

pub(super) fn opt_string(state: &LuaState, index: i32) -> Option<String> {
    match stack_val(state, index) {
        Val::Str(_) => String::from_stack(state, index).ok(),
        _ => None,
    }
}

pub(super) fn frame_global_or_ref(state: &mut LuaState, id: u64) -> LuaResult<Val> {
    let frame_name = {
        let sim = borrow_state(state)?;
        sim.widgets.get(id).and_then(|frame| frame.name.clone())
    };
    if let Some(name) = frame_name {
        let key_ref = state.gc.intern_string(name.as_bytes());
        let global = state
            .gc
            .tables
            .get(state.global)
            .map(|table| table.get_str(key_ref, &state.gc.string_arena))
            .unwrap_or(Val::Nil);
        if extract_frame_id(state, global) == Some(id) {
            return Ok(global);
        }
    }
    frame_ref(state, id)
}
