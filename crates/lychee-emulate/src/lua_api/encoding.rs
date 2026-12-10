// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/missing_surface/encoding_util.rs, GPL-3.0-only).
use crate::lua_api::methods::{
    create_string, create_table, table_set, table_set_num, val_to_string,
};
use lychee_lua_vm::Val;
use lychee_lua_vm::vm::gc::arena::GcRef;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::vm::table::Table;

pub(crate) fn lua_value_to_json(state: &LuaState, value: Val) -> Option<serde_json::Value> {
    json_value_at(state, value, 0)
}
fn json_value_at(state: &LuaState, value: Val, depth: usize) -> Option<serde_json::Value> {
    if depth > 32 || lychee_lua_vm::table_security::is_secret_value(state, value) {
        return None;
    }
    match value {
        Val::Nil => Some(serde_json::Value::Null),
        Val::Bool(flag) => Some(serde_json::Value::Bool(flag)),
        Val::Num(n) if n.fract() == 0. && n.abs() <= 9_007_199_254_740_991. => {
            Some((n as i64).into())
        }
        Val::Num(number) => serde_json::Number::from_f64(number).map(serde_json::Value::Number),
        Val::Str(_) => val_to_string(state, value).map(serde_json::Value::String),
        Val::Table(table_ref) => lua_table_to_json(state, table_ref, depth),
        _ => None,
    }
}

fn lua_table_to_json(
    state: &LuaState,
    table_ref: GcRef<Table>,
    depth: usize,
) -> Option<serde_json::Value> {
    lychee_lua_vm::table_security::check_table_access(
        state,
        table_ref,
        None,
        lychee_lua_vm::table_security::TableAccess::Iterate,
    )
    .ok()?;
    let table = state.gc.tables.get(table_ref)?;
    if !table.array_slice().is_empty() && table.hash_entries().into_iter().next().is_none() {
        let count = table
            .array_slice()
            .iter()
            .rposition(|v| !v.is_nil())
            .map_or(0, |i| i + 1);
        let values = table.array_slice()[..count]
            .iter()
            .map(|v| json_value_at(state, *v, depth + 1))
            .collect::<Option<Vec<_>>>()?;
        return Some(serde_json::Value::Array(values));
    }
    let mut values = serde_json::Map::new();

    for (index, value) in table.array_slice().iter().enumerate() {
        let json = json_value_at(state, *value, depth + 1)?;
        values.insert((index + 1).to_string(), json);
    }

    for (key, value) in table.hash_entries() {
        let key = json_key_from_lua(state, key)?;
        let json = json_value_at(state, value, depth + 1)?;
        values.insert(key, json);
    }

    Some(serde_json::Value::Object(values))
}

fn json_key_from_lua(state: &LuaState, key: Val) -> Option<String> {
    if lychee_lua_vm::table_security::is_secret_value(state, key) {
        return None;
    }
    match key {
        Val::Num(number) if number.fract() == 0.0 => Some((number as i64).to_string()),
        Val::Bool(flag) => Some(flag.to_string()),
        Val::Str(_) => val_to_string(state, key),
        _ => val_to_string(state, key),
    }
}

pub(crate) fn json_to_lua_value(state: &mut LuaState, json: serde_json::Value) -> Val {
    match json {
        serde_json::Value::Null => Val::Nil,
        serde_json::Value::Bool(flag) => Val::Bool(flag),
        serde_json::Value::Number(number) => Val::Num(number.as_f64().unwrap_or(0.0)),
        serde_json::Value::String(text) => create_string(state, &text),
        serde_json::Value::Array(values) => json_array_to_lua_value(state, values),
        serde_json::Value::Object(values) => json_object_to_lua_value(state, values),
    }
}

fn json_array_to_lua_value(state: &mut LuaState, values: Vec<serde_json::Value>) -> Val {
    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        return Val::Nil;
    };
    for (index, value) in values.into_iter().enumerate() {
        let value = json_to_lua_value(state, value);
        table_set_num(state, table_ref, (index + 1) as f64, value);
    }
    Val::Table(table_ref)
}

fn json_object_to_lua_value(
    state: &mut LuaState,
    values: serde_json::Map<String, serde_json::Value>,
) -> Val {
    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        return Val::Nil;
    };
    for (key, value) in values {
        let value = json_to_lua_value(state, value);
        if let Ok(index) = key.parse::<i64>()
            && index > 0
        {
            table_set_num(state, table_ref, index as f64, value);
            continue;
        }
        table_set(state, Val::Table(table_ref), &key, value);
    }
    Val::Table(table_ref)
}
