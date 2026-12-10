// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_debug.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::sim_mut;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn append_debug_output(state: &mut LuaState) -> LuaResult<u32> {
    let nargs = (state.top as i32 - state.base as i32).max(0) as usize;
    let line = (1..=nargs)
        .map(|index| format_stack_value(state, stack_val(state, index as i32)))
        .collect::<Vec<_>>()
        .join("\t");
    sim_mut(state)?.gameplay.console_output.push(line);
    Ok(0)
}

fn format_stack_value(state: &LuaState, value: Val) -> String {
    match value {
        Val::Nil => "nil".to_string(),
        Val::Bool(true) => "true".to_string(),
        Val::Bool(false) => "false".to_string(),
        Val::Num(number) => format_stack_number(number),
        Val::Str(_) => val_to_string(state, value).unwrap_or_default(),
        _ => format!("{value:?}"),
    }
}

fn format_stack_number(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{}", number as i64)
    } else {
        format!("{number}")
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Debug",
        &[
            ("PrintToDebugWindow", append_debug_output),
            ("ViewInDebugWindow", append_debug_output),
        ],
    )
}
