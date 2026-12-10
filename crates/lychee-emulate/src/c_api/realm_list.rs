// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_login.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn query_realms_button(state: &mut LuaState) -> LuaResult<u32> {
    let visible = sim(state)?.gameplay.glue_login.realms_cheat_button_visible;
    state.push(Val::Bool(visible));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_RealmList",
        &[("ShouldShowRealmsAsCheatButton", query_realms_button)],
    )
}
