// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_spectating_ui.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_spectating(state: &mut LuaState) -> LuaResult<u32> {
    let spectating = sim(state)?.gameplay.spectating;
    state.push(Val::Bool(spectating));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_SpectatingUI", &[("IsSpectating", is_spectating)])
}
