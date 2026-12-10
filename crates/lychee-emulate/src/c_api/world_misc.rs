use crate::{
    bridge::{FromStack, stack_val},
    lua_api::{frame::event, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/presentation.rs, GPL-3.0-only).

fn set_exterior_hidden(state: &mut LuaState) -> LuaResult<u32> {
    let hidden = bool::from_stack(state, 1)?;
    let previous = {
        let mut sim = sim_mut(state)?;
        std::mem::replace(&mut sim.gameplay.housing.exterior_decor_hidden, hidden)
    };

    if previous != hidden {
        event(
            state,
            "HOUSE_EXTERIOR_DECOR_HIDDEN_CHANGED",
            &[Val::Bool(hidden)],
        )?;
    }
    Ok(0)
}
c_ns_fns! { house_exterior, "C_HouseExterior";
    "IsExteriorDecorHidden" => sim_get!(|h| h.gameplay.housing.exterior_decor_hidden),
    "SetExteriorDecorHidden" => set_exterior_hidden,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/exterior.rs, GPL-3.0-only).
c_ns_fns! { housing_customize_mode, "C_HousingCustomizeMode";
    "IsHouseExteriorDoorHovered" => sim_get!(|h| h.gameplay.housing.exterior_door_hovered),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_instance_leaver.rs, GPL-3.0-only).

c_ns_fns! { instance_leaver, "C_InstanceLeaver";
    "IsPlayerLeaver" => sim_get!(|h| h.gameplay.mythic_plus_leaver),
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_neighborhood_initiative.rs, GPL-3.0-only).

fn get_task_reward_scaling(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    let Val::Num(num_items) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "GetInitiativeTaskRewardScaling requires a numeric item count",
        ));
    };
    let scale = sim(state)?
        .gameplay
        .neighborhood_task_reward_scales
        .get(&id)
        .copied()
        .unwrap_or(1.0);
    lua_values!(state, Val::Num((num_items * scale).floor()))
}

fn task_id(state: &LuaState) -> LuaResult<i32> {
    let Val::Num(id) = stack_val(state, 1) else {
        return Err(lychee_lua_vm::runtime_error(
            "Initiative tracking requires a numeric task ID",
        ));
    };
    Ok(id as i32)
}

fn add_tracked_task(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    sim_mut(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .insert(id);
    Ok(0)
}

fn remove_tracked_task(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    sim_mut(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .remove(&id);
    Ok(0)
}

fn get_tracked_tasks(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = sim(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .iter()
        .copied()
        .collect();
    let array = lua_array!(state, id in ids => Val::Num(id as f64));
    lua_values!(state, lua_obj!(state, { "trackedIDs" => array, }))
}
c_ns_fns! { neighborhood_initiative, "C_NeighborhoodInitiative";
    "GetInitiativeTaskRewardScaling" => get_task_reward_scaling,
    "GetTrackedInitiativeTasks" => get_tracked_tasks,
    "AddTrackedInitiativeTask" => add_tracked_task,
    "RemoveTrackedInitiativeTask" => remove_tracked_task,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_quest_hub.rs, GPL-3.0-only).

fn is_quest_currently_related_to_hub(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let quest_id = i32::from_stack(state, 1)?;
    let hub_area_poi_id = i32::from_stack(state, 2)?;
    let related = sim(state)?
        .gameplay
        .quest_hub_related_quests
        .get(&hub_area_poi_id)
        .is_some_and(|quests| quests.contains(&quest_id));
    lua_values!(state, Val::Bool(related))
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
    lua_values!(state, Val::Bool(related))
}

fn get_dragonriding_races_for_area_poi(state: &mut LuaState) -> LuaResult<u32> {
    let area_poi_id = read_authenticated_area_poi_id(state)?;

    let race_ids = sim(state)?
        .gameplay
        .quest_hub_dragonriding_races
        .get(&area_poi_id)
        .cloned()
        .unwrap_or_default();

    lua_values!(
        state,
        lua_array!(state, race_id in race_ids => Val::Num(f64::from(race_id)))
    )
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
c_ns_fns! { quest_hub, "C_QuestHub";
    "IsQuestCurrentlyRelatedToHub" => is_quest_currently_related_to_hub,
    "IsAreaPOICurrentlyRelatedToHub" => is_area_poi_currently_related_to_hub,
    "GetDragonridingRacesForAreaPOI" => get_dragonriding_races_for_area_poi,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_login.rs, GPL-3.0-only).

c_ns_fns! { realm_list, "C_RealmList";
    "ShouldShowRealmsAsCheatButton" => sim_get!(|h| h.gameplay.glue_login.realms_cheat_button_visible),
}
