// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/spell_macro_verbs.rs; Blizzard_ChatFrameBase/Shared/MacroExecutionManager.lua, GPL-3.0-only).
use super::mutations::resolve_macro_slot;
use super::*;
use crate::{
    bridge::FromStack,
    lua_api::globals::cursor::{Cursor, place},
};

const CALLBACK: &str = "macros.execute_line";
fn set_callback(s: &mut LuaState) -> LuaResult<u32> {
    let callback = unwrap_secret(s, stack_val(s, 1))?;
    if !matches!(callback, Val::Function(_)) {
        return Err(runtime_error(
            "SetMacroExecuteLineCallback expects a function",
        ));
    }
    registry_set(s, CALLBACK, callback);
    Ok(0)
}
fn pickup_macro(s: &mut LuaState) -> LuaResult<u32> {
    if let Some(id) = Option::<u32>::from_stack(s, 1)? {
        place(s, Some(Cursor::Macro(id)))?;
    }
    Ok(0)
}
fn run_text(s: &mut LuaState) -> LuaResult<u32> {
    let text = read_authenticated_macro_text(s)?;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let callback = registry_get(s, CALLBACK);
        if matches!(callback, Val::Function(_)) {
            let line = create_string(s, line);
            call_function_state(s, callback, &[line])?;
        } else if let Some((command, argument)) = line.split_once(char::is_whitespace) {
            let arg = argument.trim();
            let name = match command.to_ascii_lowercase().as_str() {
                "/target" | "/tar" => "TargetUnit",
                "/focus" => "FocusUnit",
                "/cast" | "/spell" => "CastSpellByName",
                _ => continue,
            };
            if !arg.is_empty() {
                call_named_global(s, name, arg)?;
            }
        }
    }
    Ok(0)
}
fn read_authenticated_macro_text(state: &LuaState) -> LuaResult<String> {
    // Authenticate all declared inputs and extras before validating text.
    for value in state.stack.iter().take(state.top).skip(state.base) {
        lychee_lua_vm::table_security::unwrap_secret(state, *value)?;
    }
    let text = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let button = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 2))?;
    // INFERRED: nil button remains accepted for existing cached/host callers.
    if !matches!(button, Val::Nil) {
        read_macro_string(state, button)?;
    }
    read_macro_string(state, text)
}

fn read_macro_string(state: &LuaState, value: Val) -> LuaResult<String> {
    if !matches!(value, Val::Str(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "C_Macro.RunMacroText: expected string",
        ));
    }
    crate::lua_api::methods::val_to_string(state, value)
        .ok_or_else(|| lychee_lua_vm::runtime_error("C_Macro.RunMacroText: expected UTF-8 string"))
}

fn call_named_global(state: &mut LuaState, name: &str, argument: &str) -> LuaResult<()> {
    let function = LuaApiMut::get_global_val(state, name);
    if !matches!(function, Val::Function(_)) {
        return Ok(());
    }
    let argument = create_string(state, argument);
    call_function_state(state, function, &[argument])?;
    Ok(())
}

fn run_macro(state: &mut LuaState) -> LuaResult<u32> {
    let macros = borrow_state(state)?.gameplay.macros.clone();
    let Some(zero_based) = resolve_macro_slot(state, 1, &macros) else {
        return Ok(0);
    };
    if zero_based >= macros.len() {
        return Ok(0);
    }
    borrow_state_mut(state)?.gameplay.running_macro = Some((zero_based + 1) as u32);
    Ok(0)
}

fn stop_macro(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.running_macro = None;
    Ok(0)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    for (name, f) in [
        ("RunMacro", run_macro as RustFn),
        ("StopMacro", stop_macro),
        ("PickupMacro", pickup_macro),
    ] {
        s.register_function(name, f)?;
    }
    crate::c_api::register_namespace(
        s,
        "C_Macro",
        &[
            ("SetMacroExecuteLineCallback", set_callback),
            ("RunMacroText", run_text),
        ],
    )
}
