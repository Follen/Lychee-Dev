// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_contribution_collector.rs, GPL-3.0-only).
use super::set_table_array;
use crate::bridge::FromStack;
use crate::lua_api::methods::{
    call_function_state, create_string, create_table_with_capacity, table_set_static,
};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::HashMap;
#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct ContributionCollectorState {
    collectors: Vec<Collector>,
    contributions: HashMap<u32, Contribution>,
    active_contributions: Vec<u32>,
    pub last_contribution_request: Option<u32>,
}

#[derive(serde::Deserialize, Clone, Debug)]
struct Collector {
    map_id: i32,
    area_poi_id: u32,
    creature_id: u32,
    name: String,
    atlas_name: String,
    x: f64,
    y: f64,
    contribution_ids: Vec<u32>,
}

#[derive(serde::Deserialize, Clone, Debug)]
struct Contribution {
    name: String,
    state: i32,
    amount: f64,
    next_state_time: Option<f64>,
    start_time: f64,
    details: ContributionDetails,
    appearance: Option<Appearance>,
}

#[derive(serde::Deserialize, Clone, Debug)]
struct ContributionDetails {
    description: String,
    result: i32,
    order_index: i32,

    active: bool,
    required_currency: Option<(i32, f64)>,
    required_item: Option<(i32, i32)>,
    reward_quest_id: i32,
    atlases: Vec<String>,
    buffs: Vec<u32>,
}

#[derive(serde::Deserialize, Clone, Debug)]
struct Appearance {
    state_name: String,
    color: [f64; 4],
    tooltip_line: String,
    use_time_remaining: bool,
    status_bar_atlas: String,
    border_atlas: String,
    banner_atlas: String,
}

fn collectors_for_map(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = i32::from_stack(state, 1)?;
    let records = sim(state)?
        .gameplay
        .contribution_collectors
        .collectors
        .iter()
        .filter(|record| record.map_id == map_id)
        .cloned()
        .collect::<Vec<_>>();
    let result = create_table_with_capacity(state, records.len());
    for (index, record) in records.iter().enumerate() {
        let value = collector_map_info(state, record)?;
        set_table_array(state, result, (index + 1) as i64, value);
    }
    state.push(result);
    Ok(1)
}

fn collector_map_info(state: &mut LuaState, record: &Collector) -> LuaResult<Val> {
    let factory =
        crate::lua_api::methods::table_get(state, Val::Table(state.global), "CreateVector2D");
    let position = call_function_state(state, factory, &[Val::Num(record.x), Val::Num(record.y)])?;
    let info = create_table_with_capacity(state, 5);
    table_set_static(
        state,
        info,
        "areaPoiID",
        Val::Num(f64::from(record.area_poi_id)),
    );
    table_set_static(
        state,
        info,
        "collectorCreatureID",
        Val::Num(f64::from(record.creature_id)),
    );
    let name = create_string(state, &record.name);
    table_set_static(state, info, "name", name);
    let atlas_name = create_string(state, &record.atlas_name);
    table_set_static(state, info, "atlasName", atlas_name);
    table_set_static(state, info, "position", position);
    Ok(info)
}

fn managed_contributions(state: &mut LuaState) -> LuaResult<u32> {
    let creature_id = u32::from_stack(state, 1)?;
    let ids = sim(state)?
        .gameplay
        .contribution_collectors
        .collectors
        .iter()
        .find(|record| record.creature_id == creature_id)
        .map(|record| record.contribution_ids.clone())
        .unwrap_or_default();
    for id in &ids {
        state.push(Val::Num(f64::from(*id)));
    }
    Ok(ids.len() as u32)
}

fn contribution_name(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let name = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map(|value| value.name.clone())
        .unwrap_or_default();
    let name = create_string(state, &name);
    state.push(name);
    Ok(1)
}

fn contribution_description(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let description = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map(|value| value.details.description.clone())
        .unwrap_or_default();
    let description = create_string(state, &description);
    state.push(description);
    Ok(1)
}

fn contribution_result(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let result = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map_or(3, |value| value.details.result);
    state.push(Val::Num(f64::from(result)));
    Ok(1)
}

fn contribution_order_index(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let order = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map_or(0, |value| value.details.order_index);
    state.push(Val::Num(f64::from(order)));
    Ok(1)
}

fn reward_quest_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let quest_id = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map_or(0, |value| value.details.reward_quest_id);
    state.push(Val::Num(f64::from(quest_id)));
    Ok(1)
}

fn active_contributions(state: &mut LuaState) -> LuaResult<u32> {
    let ids = sim(state)?
        .gameplay
        .contribution_collectors
        .active_contributions
        .clone();
    for id in &ids {
        state.push(Val::Num(f64::from(*id)));
    }
    Ok(ids.len() as u32)
}

fn required_currency(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let cost = contribution_cost(state, id, |value| value.required_currency)?;
    if let Some((currency_id, amount)) = cost {
        state.push(Val::Num(f64::from(currency_id)));
        state.push(Val::Num(amount));
        return Ok(2);
    }
    Ok(0)
}

fn required_item(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let cost = contribution_cost(state, id, |value| value.required_item)?;
    if let Some((item_id, count)) = cost {
        state.push(Val::Num(f64::from(item_id)));
        state.push(Val::Num(f64::from(count)));
        return Ok(2);
    }
    Ok(0)
}

fn contribution_cost<T: Copy>(
    state: &mut LuaState,
    id: u32,
    select: impl FnOnce(&ContributionDetails) -> Option<T>,
) -> LuaResult<Option<T>> {
    Ok(sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .and_then(|value| select(&value.details)))
}

fn contribution_atlases(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let atlases = contribution_values(state, id, |value| value.atlases.clone())?;
    let table = create_table_with_capacity(state, atlases.len());
    for (index, atlas) in atlases.iter().enumerate() {
        let atlas = create_string(state, atlas);
        set_table_array(state, table, (index + 1) as i64, atlas);
    }
    state.push(table);
    Ok(1)
}

fn contribution_buffs(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let buffs = contribution_values(state, id, |value| value.buffs.clone())?;
    for spell_id in &buffs {
        state.push(Val::Num(f64::from(*spell_id)));
    }
    Ok(buffs.len() as u32)
}

fn contribution_values<T>(
    state: &mut LuaState,
    id: u32,
    select: impl FnOnce(&ContributionDetails) -> T,
) -> LuaResult<T>
where
    T: Default,
{
    Ok(sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .map(|value| select(&value.details))
        .unwrap_or_default())
}

fn contribution_state(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let value = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .cloned();
    if let Some(value) = value {
        state.push(Val::Num(f64::from(value.state)));
        state.push(Val::Num(value.amount));
        state.push(value.next_state_time.map(Val::Num).unwrap_or(Val::Nil));
        state.push(Val::Num(value.start_time));
        Ok(4)
    } else {
        state.push(Val::Num(0.0));
        state.push(Val::Num(0.0));
        state.push(Val::Nil);
        state.push(Val::Num(0.0));
        Ok(4)
    }
}

fn contribution_appearance(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let appearance = sim(state)?
        .gameplay
        .contribution_collectors
        .contributions
        .get(&id)
        .and_then(|value| value.appearance.clone());
    let result = appearance
        .map(|appearance| build_appearance_table(state, &appearance))
        .unwrap_or(Val::Nil);
    state.push(result);
    Ok(1)
}

fn build_appearance_table(state: &mut LuaState, appearance: &Appearance) -> Val {
    let table = create_table_with_capacity(state, 7);
    set_appearance_name(state, table, appearance);
    set_appearance_color(state, table, appearance);
    set_appearance_details(state, table, appearance);
    table
}

fn set_appearance_name(state: &mut LuaState, table: Val, appearance: &Appearance) {
    let state_name = create_string(state, &appearance.state_name);
    table_set_static(state, table, "stateName", state_name);
}

fn set_appearance_color(state: &mut LuaState, table: Val, appearance: &Appearance) {
    let color = super::allied_races::create_color_mixin(
        state,
        appearance.color[0],
        appearance.color[1],
        appearance.color[2],
    );
    table_set_static(state, table, "stateColor", color);
}

fn set_appearance_details(state: &mut LuaState, table: Val, appearance: &Appearance) {
    let tooltip_line = create_string(state, &appearance.tooltip_line);
    table_set_static(state, table, "tooltipLine", tooltip_line);
    table_set_static(
        state,
        table,
        "tooltipUseTimeRemaining",
        Val::Bool(appearance.use_time_remaining),
    );
    set_appearance_atlas(state, table, "statusBarAtlas", &appearance.status_bar_atlas);
    set_appearance_atlas(state, table, "borderAtlas", &appearance.border_atlas);
    set_appearance_atlas(state, table, "bannerAtlas", &appearance.banner_atlas);
}

fn set_appearance_atlas(state: &mut LuaState, table: Val, key: &'static str, name: &str) {
    let name = create_string(state, name);
    table_set_static(state, table, key, name);
}

// Both profiles: ContributionCollectorDocumentation.lua:15,323 (Success = 0).
const CONTRIBUTION_SUCCESS: i32 = 0;

fn contribute(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let mut sim = sim_mut(state)?;
    let collectors = &mut sim.gameplay.contribution_collectors;
    let can_contribute = collectors
        .contributions
        .get(&id)
        .is_some_and(|row| row.details.active && row.details.result == CONTRIBUTION_SUCCESS);
    if can_contribute {
        collectors.last_contribution_request = Some(id);
    }
    Ok(0)
}

fn close_contribution_collector(state: &mut LuaState) -> LuaResult<u32> {
    super::player_interaction_manager::close(state, 41)?;
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ContributionCollector",
        &[
            ("Contribute", contribute),
            ("Close", close_contribution_collector),
            ("GetContributionCollectorsForMap", collectors_for_map),
            (
                "GetManagedContributionsForCreatureID",
                managed_contributions,
            ),
            ("GetName", contribution_name),
            ("GetDescription", contribution_description),
            ("GetState", contribution_state),
            ("GetContributionResult", contribution_result),
            ("GetOrderIndex", contribution_order_index),
            ("GetRequiredContributionCurrency", required_currency),
            ("GetRequiredContributionItem", required_item),
            ("GetRewardQuestID", reward_quest_id),
            ("GetActive", active_contributions),
            ("GetAtlases", contribution_atlases),
            ("GetBuffs", contribution_buffs),
            ("GetContributionAppearance", contribution_appearance),
        ],
    )
}
