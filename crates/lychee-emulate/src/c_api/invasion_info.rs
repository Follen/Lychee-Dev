// Adapted from Osso/wow-ui-sim@41075c91 (c_api/quest_map_observations/invasion.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{call_function_state, create_string, create_table_with_fields};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use serde::Deserialize;
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvasionDetails {
    name: String,
    x: f64,
    y: f64,
    atlas_name: String,
    #[serde(rename = "rewardQuestID")]
    reward_quest_id: Option<i32>,
    seconds_left: Option<u32>,
}

fn invasion_for_map(state: &mut LuaState) -> LuaResult<u32> {
    let map = i32::from_stack(state, 1)?;
    let id = sim(state)?.gameplay.invasions.get(&map).copied();
    state.push(optional_id(id));
    Ok(1)
}

fn optional_id(id: Option<i32>) -> Val {
    id.map_or(Val::Nil, |id| Val::Num(f64::from(id)))
}

fn invasion_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let details = sim(state)?.gameplay.invasion_details.get(&id).cloned();
    let Some(details) = details else {
        return Ok(0);
    };
    let factory =
        crate::lua_api::methods::table_get(state, Val::Table(state.global), "CreateVector2D");
    let position =
        call_function_state(state, factory, &[Val::Num(details.x), Val::Num(details.y)])?;
    let name = create_string(state, &details.name);
    let atlas = create_string(state, &details.atlas_name);
    let reward = optional_id(details.reward_quest_id);
    let info = create_table_with_fields(
        state,
        &[
            ("invasionID", Val::Num(f64::from(id))),
            ("name", name),
            ("position", position),
            ("atlasName", atlas),
            ("rewardQuestID", reward),
        ],
    );
    state.push(info);
    Ok(1)
}

fn invasion_time_left(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let seconds = sim(state)?
        .gameplay
        .invasion_details
        .get(&id)
        .and_then(|row| row.seconds_left);
    // R88h146: the native timer truncates whole seconds to minutes.
    let minutes = seconds.map_or(Val::Nil, |seconds| Val::Num(f64::from(seconds / 60)));
    state.push(minutes);
    Ok(1)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_InvasionInfo",
        &[
            ("GetInvasionForUiMapID", invasion_for_map),
            ("GetInvasionInfo", invasion_info),
            ("GetInvasionTimeLeft", invasion_time_left),
        ],
    )
}
