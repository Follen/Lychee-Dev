// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/creature_info.rs and c_api/c_creature_info.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{
    create_string, create_table, create_table_with_capacity, table_set_static,
};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

const CREATURE_CLASS_INFO_HASH_FIELDS: usize = 3;
const CREATURE_RACE_INFO_HASH_FIELDS: usize = 3;
const CREATURE_TYPE_INFO_HASH_FIELDS: usize = 2;
const CREATURE_FACTION_INFO_HASH_FIELDS: usize = 3;

fn c_creature_info_get_class_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1).unwrap_or(1);
    let Some((class_label, class_file, class_id)) =
        class_info(sim(state)?.profile.source_family, index)
    else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let info = create_table_with_capacity(state, CREATURE_CLASS_INFO_HASH_FIELDS);
    let class_name = create_string(state, class_label);
    let class_file = create_string(state, class_file);
    table_set_static(state, info, "className", class_name);
    table_set_static(state, info, "classFile", class_file);
    table_set_static(state, info, "classID", Val::Num(class_id as f64));
    state.push(info);
    Ok(1)
}

fn c_creature_info_get_race_info(state: &mut LuaState) -> LuaResult<u32> {
    let race_id = i32::from_stack(state, 1).unwrap_or(1);
    let (race_name, client_file, race_id) = creature_race_info_by_id(race_id);
    let info = create_table_with_capacity(state, CREATURE_RACE_INFO_HASH_FIELDS);
    let race_name = create_string(state, race_name);
    let client_file = create_string(state, client_file);
    table_set_static(state, info, "raceName", race_name);
    table_set_static(state, info, "clientFileString", client_file);
    table_set_static(state, info, "raceID", Val::Num(race_id as f64));
    state.push(info);
    Ok(1)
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
    state.push(ids);
    Ok(1)
}

fn c_creature_info_get_creature_type_info(state: &mut LuaState) -> LuaResult<u32> {
    let creature_type_id = i32::from_stack(state, 1).unwrap_or(0);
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
        _ => "Unknown",
    };
    let info = create_table_with_capacity(state, CREATURE_TYPE_INFO_HASH_FIELDS);
    let name = create_string(state, creature_type_name);
    table_set_static(state, info, "name", name);
    table_set_static(
        state,
        info,
        "creatureTypeID",
        Val::Num(creature_type_id as f64),
    );
    state.push(info);
    Ok(1)
}

fn c_creature_info_get_creature_family_ids(state: &mut LuaState) -> LuaResult<u32> {
    let ids = create_table(state);
    state.push(ids);
    Ok(1)
}

fn c_creature_info_get_creature_family_info(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}

fn c_creature_info_get_faction_info(state: &mut LuaState) -> LuaResult<u32> {
    let faction_id = i32::from_stack(state, 1).unwrap_or(0);
    let Some((name, group_tag)) = creature_faction_info(faction_id) else {
        return Ok(0);
    };
    let info = create_table_with_capacity(state, CREATURE_FACTION_INFO_HASH_FIELDS);
    let name = create_string(state, name);
    let group_tag = create_string(state, group_tag);
    table_set_static(state, info, "name", name);
    table_set_static(state, info, "groupTag", group_tag);
    table_set_static(state, info, "factionID", Val::Num(faction_id as f64));
    state.push(info);
    Ok(1)
}

fn creature_race_info_by_id(race_id: i32) -> (&'static str, &'static str, i32) {
    match race_id {
        52 | 70 => ("Dracthyr", "Dracthyr", race_id),
        84 | 85 => ("Earthen", "Earthen", race_id),
        1..=15 => {
            let idx = (race_id - 1) as usize;
            let (race_name, client_file, _) = crate::lua_api::globals::languages::RACE_DATA[idx];
            (race_name, client_file, race_id)
        }
        _ => ("Unknown", "Unknown", race_id),
    }
}

fn creature_faction_info(faction_id: i32) -> Option<(&'static str, &'static str)> {
    match faction_id {
        1 => Some(("Alliance", "Alliance")),
        2 => Some(("Horde", "Horde")),
        24 => Some(("Neutral", "Neutral")),
        _ => None,
    }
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
    let result = creature_id_from_guid(&guid).map_or(lychee_lua_vm::Val::Nil, |id| {
        lychee_lua_vm::Val::Num(f64::from(id))
    });
    state.push(result);
    Ok(1)
}
fn class_info(family: crate::SourceFamily, id: i32) -> Option<(&'static str, &'static str, i32)> {
    if matches!(
        family,
        crate::SourceFamily::ClassicEra | crate::SourceFamily::Anniversary
    ) && !super::specialization::selected_classes(family).contains(&(id as u32))
    {
        return None;
    }
    Some(class_info_by_index(id))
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
fn class_info_by_index(class_index: i32) -> (&'static str, &'static str, i32) {
    match usize::try_from(class_index.saturating_sub(1)) {
        Ok(idx) if idx < CLASS_LABELS.len() => (CLASS_LABELS[idx], CLASS_FILES[idx], class_index),
        _ => ("Unknown", "UNKNOWN", class_index.max(1)),
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_CreatureInfo",
        &[
            ("GetClassInfo", c_creature_info_get_class_info),
            ("GetRaceInfo", c_creature_info_get_race_info),
            ("GetCreatureTypeIDs", c_creature_info_get_creature_type_ids),
            (
                "GetCreatureTypeInfo",
                c_creature_info_get_creature_type_info,
            ),
            (
                "GetCreatureFamilyIDs",
                c_creature_info_get_creature_family_ids,
            ),
            (
                "GetCreatureFamilyInfo",
                c_creature_info_get_creature_family_info,
            ),
            ("GetFactionInfo", c_creature_info_get_faction_info),
        ],
    )?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_CreatureInfo",
            &[("GetCreatureID", get_creature_id)],
        )?;
    }
    Ok(())
}
