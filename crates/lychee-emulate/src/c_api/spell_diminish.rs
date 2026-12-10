// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_spell_diminish.rs, GPL-3.0-only).
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_system_supported(state: &mut LuaState) -> LuaResult<u32> {
    let supported =
        crate::lua_api::sim(state)?.profile.source_family != crate::SourceFamily::Forever;
    state.push(Val::Bool(supported));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_SpellDiminish",
        &[("IsSystemSupported", is_system_supported)],
    )
}
