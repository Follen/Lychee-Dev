// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_character_creation.rs and c_character_creation_naming.rs, GPL-3.0-only).
use super::set_table_array;
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn get_blocked_races(state: &mut LuaState) -> LuaResult<u32> {
    let races = sim(state)?.gameplay.character_create_blocked_races.clone();
    let result = create_table(state);
    state.push(result);
    for (index, (id, reason)) in races.iter().enumerate() {
        let row = lua_obj!(state, {
            "raceID" => Val::Num(*id as f64),
            "blockReason" => create_string(state, reason),
        });
        set_table_array(state, result, index as i64 + 1, row);
    }
    Ok(1)
}
fn set_creation_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = Option::<i64>::from_stack(state, 1)?.unwrap_or_default();
    sim_mut(state)?.gameplay.character_create_type = kind;
    Ok(0)
}
fn get_class_requirements(state: &mut LuaState) -> LuaResult<u32> {
    let race_id = i64::from_stack(state, 1)?;
    let class_id = i64::from_stack(state, 2)?;
    let requirements = sim(state)?
        .gameplay
        .character_create_class_requirements
        .get(&(race_id, class_id))
        .cloned()
        .unwrap_or_default();
    let result = create_table(state);
    state.push(result);
    for (index, requirement) in requirements.iter().enumerate() {
        let text = create_string(state, requirement);
        set_table_array(state, result, index as i64 + 1, text);
    }
    Ok(1)
}
fn get_allied_requirements(state: &mut LuaState) -> LuaResult<u32> {
    let race = i64::from_stack(state, 1)?;
    let requirements = sim(state)?
        .gameplay
        .character_create_allied_race_requirements
        .get(&race)
        .cloned()
        .unwrap_or_default();
    let result = create_table(state);
    state.push(result);
    for (index, requirement) in requirements.iter().enumerate() {
        let text = create_string(state, requirement);
        set_table_array(state, result, index as i64 + 1, text);
    }
    Ok(1)
}
fn regional_unique_names_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = sim(state)?.gameplay.regional_unique_names_enabled;
    lua_values!(state, Val::Bool(enabled))
}
fn template_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let offset = some_or_return!(index.checked_sub(1), Ok(0));
    let template = sim(state)?
        .gameplay
        .character_create_templates
        .get(offset as usize)
        .cloned();
    let (name, description) = some_or_return!(template, Ok(0));
    let name = create_string(state, &name);
    state.push(name);
    let description = create_string(state, &description);
    state.push(description);
    Ok(2)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_CharacterCreation", {
        "GetBlockedRaces" => get_blocked_races,
        "GetCreateBackgroundModel" => sim_get!(|h| {
            f64::from(h.gameplay.character_create_background_model)
        }),
        "GetCharacterCreateType" => sim_get!(|h| h.gameplay.character_create_type as f64),
        "SetCharacterCreateType" => set_creation_type,
        "IsTimerunningEnabled" => sim_get!(|h| h.gameplay.character_create_timerunning_season.is_some()),
        "SetTimerunningSeasonID" => lua_action!(|state, season: Option<i64>| {
            sim_mut(state)?.gameplay.character_create_timerunning_season = season
        }),
        "GetSelectedRace" => sim_get!(|h| h.gameplay.character_create_selected_race_id as f64),
        "GetSelectedSex" => sim_get!(|h| h.gameplay.character_create_selected_sex as f64),
    })?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Mainline {
        c_ns!(state, "C_CharacterCreation", {
            "GetNumCharacterTemplates" => sim_get!(|h| h.gameplay.character_create_templates.len() as f64),
            "GetCharacterTemplateInfo" => template_info,
            "GetAlliedRaceAchievementRequirements" => get_allied_requirements,
            "GetClassAchievementRequirements" => get_class_requirements,
        })?;
    }
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        c_ns!(state, "C_CharacterCreation", {
            "AreRegionalUniqueNamesEnabled" => regional_unique_names_enabled,
        })?;
    }
    Ok(())
}
