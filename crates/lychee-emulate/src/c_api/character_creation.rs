// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_character_creation.rs and c_character_creation_naming.rs, GPL-3.0-only).
use super::set_table_array;
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, table_set_static};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn get_blocked_races(state: &mut LuaState) -> LuaResult<u32> {
    let races = sim(state)?.gameplay.character_create_blocked_races.clone();
    let result = create_table(state);
    state.push(result);
    for (index, (id, reason)) in races.iter().enumerate() {
        let row = create_table(state);
        table_set_static(state, row, "raceID", Val::Num(*id as f64));
        let reason = create_string(state, reason);
        table_set_static(state, row, "blockReason", reason);
        set_table_array(state, result, index as i64 + 1, row);
    }
    Ok(1)
}
fn background_model(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?.gameplay.character_create_background_model;
    state.push(Val::Num(f64::from(id)));
    Ok(1)
}
fn query_creation_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = sim(state)?.gameplay.character_create_type;
    state.push(Val::Num(kind as f64));
    Ok(1)
}
fn set_creation_type(state: &mut LuaState) -> LuaResult<u32> {
    let kind = Option::<i64>::from_stack(state, 1)?.unwrap_or_default();
    sim_mut(state)?.gameplay.character_create_type = kind;
    Ok(0)
}
fn is_creation_timerunning_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = sim(state)?
        .gameplay
        .character_create_timerunning_season
        .is_some();
    state.push(Val::Bool(enabled));
    Ok(1)
}
fn set_creation_timerunning_season(state: &mut LuaState) -> LuaResult<u32> {
    let season = Option::<i64>::from_stack(state, 1)?;
    sim_mut(state)?.gameplay.character_create_timerunning_season = season;
    Ok(0)
}
fn query_creation_sex(state: &mut LuaState) -> LuaResult<u32> {
    let sex = sim(state)?.gameplay.character_create_selected_sex;
    state.push(Val::Num(sex as f64));
    Ok(1)
}
fn query_creation_race(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?.gameplay.character_create_selected_race_id;
    state.push(Val::Num(id as f64));
    Ok(1)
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
    state.push(Val::Bool(enabled));
    Ok(1)
}
fn template_count(state: &mut LuaState) -> LuaResult<u32> {
    let count = sim(state)?.gameplay.character_create_templates.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}
fn template_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let Some(offset) = index.checked_sub(1) else {
        return Ok(0);
    };
    let template = sim(state)?
        .gameplay
        .character_create_templates
        .get(offset as usize)
        .cloned();
    let Some((name, description)) = template else {
        return Ok(0);
    };
    let name = create_string(state, &name);
    state.push(name);
    let description = create_string(state, &description);
    state.push(description);
    Ok(2)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_CharacterCreation",
        &[
            ("GetBlockedRaces", get_blocked_races),
            ("GetCreateBackgroundModel", background_model),
            ("GetCharacterCreateType", query_creation_type),
            ("SetCharacterCreateType", set_creation_type),
            ("IsTimerunningEnabled", is_creation_timerunning_enabled),
            ("SetTimerunningSeasonID", set_creation_timerunning_season),
            ("GetSelectedRace", query_creation_race),
            ("GetSelectedSex", query_creation_sex),
        ],
    )?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Mainline {
        super::register_namespace(
            state,
            "C_CharacterCreation",
            &[
                ("GetNumCharacterTemplates", template_count),
                ("GetCharacterTemplateInfo", template_info),
                (
                    "GetAlliedRaceAchievementRequirements",
                    get_allied_requirements,
                ),
                ("GetClassAchievementRequirements", get_class_requirements),
            ],
        )?;
    }
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        super::register_namespace(
            state,
            "C_CharacterCreation",
            &[(
                "AreRegionalUniqueNamesEnabled",
                regional_unique_names_enabled,
            )],
        )?;
    }
    Ok(())
}
