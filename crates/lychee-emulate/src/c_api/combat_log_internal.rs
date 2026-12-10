// Adapted from Osso/wow-ui-sim@41075c91 (c_api/combat_log_history.rs, GPL-3.0-only).
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_CombatLogInternal",
        &[("GetCurrentEventInfo", super::combat_log::current_info)],
    )
}
