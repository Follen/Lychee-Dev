// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (vignette_info, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
#[derive(Clone, Default)]
pub struct Vignette {
    pub map_id: i32,
    pub x: f64,
    pub y: f64,
    pub facing: Option<f64>,
    pub health: Option<f64>,
    pub group_size: Option<(f64, f64)>,
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        s,
        "C_VignetteInfo",
        &[
            ("GetVignettes", get_vignettes),
            ("GetVignetteInfo", get_vignette_info),
            ("GetVignettePosition", get_vignette_position),
            ("FindBestUniqueVignette", find_best_unique),
            ("GetHealthPercent", get_health),
            ("GetRecommendedGroupSize", get_group_size),
        ],
    )
}
fn get_vignettes(state: &mut LuaState) -> LuaResult<u32> {
    let guids = borrow_state(state)?
        .gameplay
        .vignettes
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    json_to_lua_value(state, serde_json::json!(guids)).into_stack(state)
}

fn get_vignette_info(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let record = borrow_state(state)?.gameplay.vignettes.get(&guid).cloned();
    let Some(record) = record else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let mut object = serde_json::json!(record.fields);
    object["vignetteGUID"] = guid.into();
    json_to_lua_value(state, object).into_stack(state)
}

fn get_vignette_position(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let map_id = i32::from_stack(state, 2)?;
    let record = borrow_state(state)?.gameplay.vignettes.get(&guid).cloned();
    let Some(record) = record.filter(|record| record.map_id == map_id) else {
        return Ok(0);
    };
    let factory = state.get_global_val("CreateVector2D");
    let vector = call_function_state(state, factory, &[Val::Num(record.x), Val::Num(record.y)])?;
    state.push(vector);
    state.push(record.facing.map_or(Val::Nil, Val::Num));
    Ok(2)
}

fn find_best_unique(state: &mut LuaState) -> LuaResult<u32> {
    let Val::Table(table) = stack_val(state, 1) else {
        state.push(Val::Nil);
        return Ok(1);
    };
    lychee_lua_vm::table_security::check_table_access(
        state,
        table,
        None,
        lychee_lua_vm::table_security::TableAccess::Index,
    )?;
    let ids = state
        .gc
        .tables
        .get(table)
        .map(|table| table.array_slice().to_vec())
        .unwrap_or_default();
    for (index, id) in ids.iter().enumerate() {
        let Some(guid) = val_to_string(state, *id) else {
            continue;
        };
        if borrow_state(state)?.gameplay.vignettes.contains_key(&guid) {
            state.push(Val::Num((index + 1) as f64));
            return Ok(1);
        }
    }
    state.push(Val::Nil);
    Ok(1)
}

fn get_health(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let health = borrow_state(state)?
        .gameplay
        .vignettes
        .get(&guid)
        .and_then(|record| record.health);
    state.push(health.map_or(Val::Nil, Val::Num));
    Ok(1)
}

fn get_group_size(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let pair = borrow_state(state)?
        .gameplay
        .vignettes
        .get(&guid)
        .and_then(|record| record.group_size);
    if let Some((min, max)) = pair {
        state.push(Val::Num(min));
        state.push(Val::Num(max));
        Ok(2)
    } else {
        Ok(0)
    }
}
