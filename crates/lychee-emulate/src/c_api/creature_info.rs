// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/creature_info.rs and c_api/c_creature_info.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table, create_table_with_capacity};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

const CREATURE_CLASS_INFO_HASH_FIELDS: usize = 3;
const CREATURE_RACE_INFO_HASH_FIELDS: usize = 3;
const CREATURE_TYPE_INFO_HASH_FIELDS: usize = 3;
const CREATURE_FACTION_INFO_HASH_FIELDS: usize = 2;

fn c_creature_info_get_class_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let (class_label, class_file, class_id) = some_or_return!(
        class_info(sim(state)?.profile.source_family, index),
        lua_values!(state, Val::Nil)
    );
    let info = create_table_with_capacity(state, CREATURE_CLASS_INFO_HASH_FIELDS);
    let class_name = create_string(state, class_label);
    let class_file = create_string(state, class_file);
    lua_fields!(state, info, {
        "className" => class_name,
        "classFile" => class_file,
        "classID" => Val::Num(class_id as f64),
    });
    lua_values!(state, info)
}

fn c_creature_info_get_race_info(state: &mut LuaState) -> LuaResult<u32> {
    let race_id = i32::from_stack(state, 1)?;
    let (race_name, client_file, _) =
        some_or_return!(race_details(race_id), lua_values!(state, Val::Nil));
    let localized = sim(state)?
        .data_provider
        .global_string(&format!("RACE_{}", client_file.to_ascii_uppercase()));
    let info = create_table_with_capacity(state, CREATURE_RACE_INFO_HASH_FIELDS);
    let race_name = match localized {
        crate::DataLookup::Found { value, .. } => create_string(state, &value),
        _ => create_string(state, race_name),
    };
    let client_file = create_string(state, client_file);
    lua_fields!(state, info, {
        "raceName" => race_name,
        "clientFileString" => client_file,
        "raceID" => Val::Num(race_id as f64),
    });
    lua_values!(state, info)
}

fn c_creature_info_get_creature_type_ids(state: &mut LuaState) -> LuaResult<u32> {
    let ids = create_table(state);
    if let Val::Table(table_ref) = &ids {
        for (index, value) in (1_i32..=10).enumerate() {
            if let Some(table) = state.gc.tables.get_mut(*table_ref) {
                let _ = table.raw_set(
                    Val::Num((index + 1) as f64),
                    Val::Num(value as f64),
                    &state.gc.string_arena,
                );
            }
        }
    }
    lua_values!(state, ids)
}

fn c_creature_info_get_creature_type_info(state: &mut LuaState) -> LuaResult<u32> {
    let creature_type_id = i32::from_stack(state, 1)?;
    let creature_type_name = match creature_type_id {
        1 => "Beast",
        2 => "Dragonkin",
        3 => "Demon",
        4 => "Elemental",
        5 => "Undead",
        6 => "Critter",
        7 => "Humanoid",
        8 => "Mechanical",
        9 => "Not specified",
        10 => "Other",
        _ => {
            state.push(Val::Nil);
            return Ok(1);
        }
    };
    let info = create_table_with_capacity(state, CREATURE_TYPE_INFO_HASH_FIELDS);
    lua_fields!(state, info, {
        "name" => create_string(state, creature_type_name),
        "id" => Val::Num(f64::from(creature_type_id)),
        "creatureTypeID" => Val::Num(creature_type_id as f64),
    });
    lua_values!(state, info)
}

fn c_creature_info_get_faction_info(state: &mut LuaState) -> LuaResult<u32> {
    let race_id = i32::from_stack(state, 1)?;
    let (_, _, faction) = some_or_return!(race_details(race_id), lua_values!(state, Val::Nil));
    let info = create_table_with_capacity(state, CREATURE_FACTION_INFO_HASH_FIELDS);
    let group_tag = create_string(state, faction);
    lua_fields!(state, info, {
        "name" => group_tag,
        "groupTag" => group_tag,
    });
    lua_values!(state, info)
}

fn race_details(race_id: i32) -> Option<(&'static str, &'static str, &'static str)> {
    // UnitRace and the language tables index by player race selection, not by DB2 ID.
    const PLAYER_RACE_IDS: [i32; 15] = [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 22, 9, 24, 52, 84];
    let base_id = match race_id {
        25 | 26 => 24,
        70 => 52,
        85 => 84,
        id => id,
    };
    let index = PLAYER_RACE_IDS.iter().position(|&id| id == base_id)?;
    let (name, file, faction) = crate::lua_api::globals::languages::RACE_DATA[index];
    let faction = match race_id {
        25 | 52 | 85 => "Alliance",
        26 | 70 | 84 => "Horde",
        _ => faction,
    };
    Some((name, file, faction))
}
pub(crate) fn creature_id_from_guid(guid: &str) -> Option<i32> {
    let mut parts = guid.split('-');
    if parts.next()? != "Creature" {
        return None;
    }
    parts.nth(4)?.parse().ok()
}
pub(crate) fn get_creature_id(
    state: &mut lychee_lua_vm::vm::state::LuaState,
) -> lychee_lua_vm::LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    lua_values!(
        state,
        creature_id_from_guid(&guid).map_or(lychee_lua_vm::Val::Nil, |id| {
            lychee_lua_vm::Val::Num(f64::from(id))
        }),
    )
}
fn class_info(family: crate::SourceFamily, id: i32) -> Option<(&'static str, &'static str, i32)> {
    let class = u32::try_from(id).ok()?;
    if !super::specialization::selected_classes(family).contains(&class) {
        return None;
    }
    let index = usize::try_from(class.checked_sub(1)?).ok()?;
    Some((*CLASS_LABELS.get(index)?, *CLASS_FILES.get(index)?, id))
}
use super::specialization::CLASS_FILES;
pub const CLASS_LABELS: &[&str] = &[
    "Warrior",
    "Paladin",
    "Hunter",
    "Rogue",
    "Priest",
    "Death Knight",
    "Shaman",
    "Mage",
    "Warlock",
    "Monk",
    "Druid",
    "Demon Hunter",
    "Evoker",
];
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_CreatureInfo", {
        "GetClassInfo" => c_creature_info_get_class_info,
        "GetRaceInfo" => c_creature_info_get_race_info,
        "GetCreatureTypeIDs" => c_creature_info_get_creature_type_ids,
        "GetCreatureTypeInfo" => c_creature_info_get_creature_type_info,
        "GetCreatureFamilyIDs" => sim_empty_table!(),
        "GetCreatureFamilyInfo" => sim_noop!(),
        "GetFactionInfo" => c_creature_info_get_faction_info,
    })?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        c_ns!(state, "C_CreatureInfo", { "GetCreatureID" => get_creature_id })?;
    }
    Ok(())
}
