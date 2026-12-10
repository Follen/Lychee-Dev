// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_key_bindings.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::methods::{borrow_state, borrow_state_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_KeyBindings",
        &[
            ("ActivateBindingContext", activate),
            ("DeactivateBindingContext", deactivate),
            ("IsBindingContextActive", is_active),
            ("GetBindingContextForAction", action_context),
        ],
    )
}
fn read_context(state: &LuaState) -> LuaResult<i32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    match value {
        Val::Num(value) if (0.0..=9.0).contains(&value) && value.fract() == 0.0 => Ok(value as i32),
        _ => Err(lychee_lua_vm::runtime_error(
            "binding context must be an integer in 0..9",
        )),
    }
}

fn activate(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    // Cached Basic/Expert modes activate both a specific and a shared context.
    // INFERRED: repeated activation is idempotent; this is not a routing-priority model.
    borrow_state_mut(state)?
        .gameplay
        .active_binding_contexts
        .insert(context);
    Ok(0)
}

fn deactivate(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    borrow_state_mut(state)?
        .gameplay
        .active_binding_contexts
        .remove(&context);
    Ok(0)
}

fn is_active(state: &mut LuaState) -> LuaResult<u32> {
    let context = read_context(state)?;
    let active = borrow_state(state)?
        .gameplay
        .active_binding_contexts
        .contains(&context);
    state.push(Val::Bool(active));
    Ok(1)
}

fn action_context(s: &mut LuaState) -> LuaResult<u32> {
    let action = String::from_stack(s, 1)?;
    let context = borrow_state(s)?
        .gameplay
        .binding_contexts
        .get(&action)
        .copied();
    context.into_stack(s)
}
