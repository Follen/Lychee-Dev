// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_combat_text.rs, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    event::EventArg,
    lua_api::methods::{borrow_state, borrow_state_mut, create_string},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_CombatText",
        &[
            ("GetCurrentEventInfo", get_current_event_info),
            ("GetActiveUnit", get_active_unit),
            ("SetActiveUnit", set_active_unit),
        ],
    )
}
fn get_active_unit(state: &mut LuaState) -> LuaResult<u32> {
    let unit = borrow_state(state)?
        .gameplay
        .combat_text_active_unit
        .clone();
    let value = match unit {
        Some(unit) => create_string(state, &unit),
        None => Val::Nil,
    };
    state.push(value);
    Ok(1)
}

fn set_active_unit(state: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(state, 1)?;
    borrow_state_mut(state)?.gameplay.combat_text_active_unit = Some(unit);
    Ok(0)
}

fn get_current_event_info(state: &mut LuaState) -> LuaResult<u32> {
    let payload = borrow_state(state)?.gameplay.current_combat_text.clone();
    let count = payload.len() as u32;
    for value in payload {
        let value = match value {
            EventArg::Number(number) => Val::Num(number),
            EventArg::String(text) => create_string(state, &text),
            EventArg::Nil => Val::Nil,
            EventArg::Boolean(value) => Val::Bool(value),
        };
        state.push(value);
    }
    Ok(count)
}
