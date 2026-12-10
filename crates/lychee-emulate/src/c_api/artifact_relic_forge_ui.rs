// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_artifact_relic_forge_ui.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_at_forge(state: &mut LuaState) -> LuaResult<u32> {
    let at_forge = sim(state)?.gameplay.relic_forge_at_forge;
    state.push(Val::Bool(at_forge));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ArtifactRelicForgeUI",
        &[("IsAtForge", is_at_forge)],
    )
}
