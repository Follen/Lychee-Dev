// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_log.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::sim_mut};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_Log",
        &[
            ("LogMessage", log_message),
            ("LogErrorMessage", log_message),
        ],
    )
}

fn log_message(s: &mut LuaState) -> LuaResult<u32> {
    let message = String::from_stack(s, 1)?;
    sim_mut(s)?.prints.push(message);
    Ok(0)
}
