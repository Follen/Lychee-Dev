// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_limited_input.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn allowed(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let kind = match value {
        Val::Num(n) if (0.0..=3.0).contains(&n) && n.fract() == 0.0 => n as usize,
        _ => {
            return Err(lychee_lua_vm::runtime_error(
                "LimitedInputType must be MouseMove (0), MouseDown (1), MouseUp (2), or MouseWheel (3)",
            ));
        }
    };
    let allowed = sim(state)?.gameplay.limited_input_allowed[kind];
    state.push(Val::Bool(allowed));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(state, "C_LimitedInput", &[("LimitedInputAllowed", allowed)])
}
