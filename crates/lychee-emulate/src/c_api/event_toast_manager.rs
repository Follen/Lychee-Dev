// Adapted from Osso/wow-ui-sim@41075c91 (c_api/event_toasts.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::{
    methods::{call_function_state, table_set},
    sim, sim_mut,
};
use lychee_lua_vm::Val;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
#[derive(Debug, Default)]
pub struct ToastSnapshot {
    pub queue: VecDeque<Value>,
    pub levels: BTreeMap<i32, Vec<Value>>,
}
fn next_toast(state: &mut LuaState) -> LuaResult<u32> {
    let next = sim(state)?.gameplay.event_toasts.queue.front().cloned();
    let Some(next) = next else { return Ok(0) };
    let value = toast_table(state, &next)?;
    state.push(value);
    Ok(1)
}

fn remove_toast(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.event_toasts.queue.pop_front();
    Ok(0)
}

fn level_toasts(state: &mut LuaState) -> LuaResult<u32> {
    let level = i32::from_stack(state, 1)?;
    let records = sim(state)?
        .gameplay
        .event_toasts
        .levels
        .get(&level)
        .cloned();
    let table = crate::lua_api::methods::create_table(state);
    state.push(table);
    for (index, record) in (1..).zip(records.into_iter().flatten()) {
        let toast = toast_table(state, &record)?;
        crate::c_api::set_table_array(state, table, index, toast);
    }
    Ok(1)
}

fn toast_table(state: &mut LuaState, record: &Value) -> LuaResult<Val> {
    let mixin = match record.get("colorTint").filter(|tint| !tint.is_null()) {
        Some(tint) => Some(create_tint(state, tint)?),
        None => None,
    };
    let row = crate::lua_api::encoding::json_to_lua_value(state, record.clone());
    if let Some(mixin) = mixin {
        table_set(state, row, "colorTint", mixin);
    }
    Ok(row)
}

fn create_tint(state: &mut LuaState, tint: &Value) -> LuaResult<Val> {
    let factory =
        crate::lua_api::methods::table_get_static(state, Val::Table(state.global), "CreateColor");
    let color = ["r", "g", "b"].map(|key| Val::Num(tint[key].as_f64().unwrap_or(1.0)));
    call_function_state(state, factory, &color)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_EventToastManager",
        &[
            ("GetNextToastToDisplay", next_toast),
            ("RemoveCurrentToast", remove_toast),
            ("GetLevelUpDisplayToastsFromLevel", level_toasts),
        ],
    )
}
