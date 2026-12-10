// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_toy_box_info.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::methods::{borrow_state, borrow_state_mut},
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_ToyBoxInfo",
        &[
            ("NeedsFanfare", needs_fanfare),
            ("ClearFanfare", clear_fanfare),
        ],
    )
}
fn needs_fanfare(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let needs = borrow_state(state)?.gameplay.toy_fanfare.contains(&item_id);
    needs.into_stack(state)
}

fn clear_fanfare(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .toy_fanfare
        .remove(&item_id);
    Ok(0)
}
