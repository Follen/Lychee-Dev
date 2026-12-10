// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_quest_hub.rs, GPL-3.0-only).
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

use crate::lua_api::methods::{create_table, table_set_num};
use crate::lua_api::sim;

fn is_quest_currently_related_to_hub(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let quest_id = i32::from_stack(state, 1)?;
    let hub_area_poi_id = i32::from_stack(state, 2)?;
    let related = sim(state)?
        .gameplay
        .quest_hub_related_quests
        .get(&hub_area_poi_id)
        .is_some_and(|quests| quests.contains(&quest_id));
    state.push(Val::Bool(related));
    Ok(1)
}

fn is_area_poi_currently_related_to_hub(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let area_poi_id = i32::from_stack(state, 1)?;
    let hub_area_poi_id = i32::from_stack(state, 2)?;

    let related = sim(state)?
        .gameplay
        .quest_hub_related_area_pois
        .get(&hub_area_poi_id)
        .is_some_and(|pois| pois.contains(&area_poi_id));
    state.push(Val::Bool(related));
    Ok(1)
}

fn get_dragonriding_races_for_area_poi(state: &mut LuaState) -> LuaResult<u32> {
    let area_poi_id = read_authenticated_area_poi_id(state)?;

    let race_ids = sim(state)?
        .gameplay
        .quest_hub_dragonriding_races
        .get(&area_poi_id)
        .cloned()
        .unwrap_or_default();

    let races = create_table(state);
    let Val::Table(races_ref) = races else {
        unreachable!("create_table must return a table");
    };
    for (index, race_id) in race_ids.into_iter().enumerate() {
        table_set_num(
            state,
            races_ref,
            (index + 1) as f64,
            Val::Num(f64::from(race_id)),
        );
    }
    state.push(races);
    Ok(1)
}

fn read_authenticated_area_poi_id(state: &LuaState) -> LuaResult<i32> {
    let authenticated = state.stack[state.base..state.top]
        .iter()
        .map(|value| lychee_lua_vm::table_security::unwrap_secret(state, *value))
        .collect::<LuaResult<Vec<_>>>()?;

    match authenticated.first() {
        Some(Val::Num(number))
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= f64::from(i32::MIN)
                && *number <= f64::from(i32::MAX) =>
        {
            Ok(*number as i32)
        }
        _ => Err(lychee_lua_vm::runtime_error(
            "C_QuestHub.GetDragonridingRacesForAreaPOI: areaPoiID must be a finite integral i32 number",
        )),
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_QuestHub",
        &[
            (
                "IsQuestCurrentlyRelatedToHub",
                is_quest_currently_related_to_hub,
            ),
            (
                "IsAreaPOICurrentlyRelatedToHub",
                is_area_poi_currently_related_to_hub,
            ),
            (
                "GetDragonridingRacesForAreaPOI",
                get_dragonriding_races_for_area_poi,
            ),
        ],
    )
}
