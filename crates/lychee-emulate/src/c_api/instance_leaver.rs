// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_instance_leaver.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_player_leaver(state: &mut LuaState) -> LuaResult<u32> {
    let flagged = sim(state)?.gameplay.mythic_plus_leaver;
    state.push(Val::Bool(flagged));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_InstanceLeaver",
        &[("IsPlayerLeaver", is_player_leaver)],
    )
}
