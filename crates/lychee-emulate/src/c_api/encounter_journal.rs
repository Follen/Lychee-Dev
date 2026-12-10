// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/encounter_journal.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val, table_set_rust_fn_static},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, RustFn, Val, vm::state::LuaState};
mod difficulty;
mod map;
mod search;
const ENCOUNTER_JOURNAL_ICON_FLAG_COUNT: u32 = 14;
const FALLBACK_ABILITY_ICON: u32 = 136243;

const ENCOUNTER_JOURNAL_FUNCTIONS: &[(&str, RustFn)] = &[
    ("GetBaseDifficultyID", difficulty::get_base_difficulty_id),
    (
        "InstanceHasDifficultyID",
        difficulty::instance_has_difficulty_id,
    ),
    ("GetEncountersOnMap", map::get_encounters_on_map),
    ("IsEncounterComplete", map::is_encounter_complete),
    ("GetEncounterInfo", get_encounter_info),
    ("GetInstanceInfo", get_instance_info),
    ("GetInstanceForGameMap", get_instance_for_game_map),
    ("GetSectionInfo", get_section_info),
    ("GetLootInfo", loot::get_loot_info),
    ("GetLootInfoByIndex", loot::get_loot_info_by_index),
    ("GetSectionIconFlags", get_section_icon_flags),
    ("InstanceHasLoot", loot::instance_has_loot),
    ("GetSlotFilter", get_slot_filter),
    ("SetSlotFilter", set_slot_filter),
    ("ResetSlotFilter", reset_slot_filter),
    ("SetTab", set_tab),
    ("InitalizeSelectedTier", initialize_selected_tier),
];

const EJ_GLOBAL_FUNCTIONS: &[(&str, RustFn)] = &[
    ("EJ_GetNumTiers", ej_get_num_tiers),
    ("EJ_GetTierInfo", ej_get_tier_info),
    ("EJ_GetCurrentTier", ej_get_current_tier),
    ("EJ_SelectTier", ej_select_tier),
    ("EJ_GetInstanceInfo", ej_get_instance_info),
    ("EJ_GetInstanceByIndex", ej_get_instance_by_index),
    ("EJ_GetEncounterInfo", ej_get_encounter_info),
    ("EJ_GetEncounterInfoByIndex", ej_get_encounter_info_by_index),
    ("EJ_GetCreatureInfo", ej_get_creature_info),
    ("EJ_SelectInstance", ej_select_instance),
    ("EJ_SelectEncounter", ej_select_encounter),
    ("EJ_GetSelectedInstance", ej_get_selected_instance),
    ("EJ_GetSelectedEncounter", ej_get_selected_encounter),
    ("EJ_GetDifficulty", ej_get_difficulty),
    ("EJ_SetDifficulty", ej_set_difficulty),
    ("EJ_InstanceIsRaid", ej_instance_is_raid),
    (
        "EJ_IsValidInstanceDifficulty",
        difficulty::ej_is_valid_instance_difficulty,
    ),
    ("EJ_GetNumLoot", loot::ej_get_num_loot),
    (
        "EJ_GetLootInfoByIndex",
        loot::ej_get_loot_info_by_index_global,
    ),
    ("EJ_GetLootFilter", loot::ej_get_loot_filter),
    ("EJ_SetLootFilter", loot::ej_set_loot_filter),
    ("EJ_ResetLootFilter", loot::ej_reset_loot_filter),
    ("EJ_GetInvTypeSortOrder", loot::ej_get_inv_type_sort_order),
    (
        "EJ_GetNumEncountersForLootByIndex",
        loot::ej_get_num_encounters_for_loot_by_index,
    ),
    ("EJ_IsLootListOutOfDate", loot::ej_is_loot_list_out_of_date),
    ("EJ_SetSearch", search::ej_set_search),
    ("EJ_ClearSearch", search::ej_clear_search),
    ("EJ_EndSearch", search::ej_end_search),
    ("EJ_GetSearchSize", search::ej_get_search_size),
    ("EJ_GetSearchProgress", search::ej_get_search_progress),
    ("EJ_GetNumSearchResults", search::ej_get_num_search_results),
    ("EJ_GetSearchResult", search::ej_get_search_result),
    ("EJ_IsSearchFinished", search::ej_is_search_finished),
    ("EJ_GetSectionPath", ej_get_section_path),
];

// ---------------------------------------------------------------------------
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let records = borrow_state(state)?.data_provider.encounter_journal();
    if let crate::DataLookup::Found { value, .. } = records {
        borrow_state_mut(state)?.gameplay.encounters.catalog = value;
    }
    for &(name, function) in EJ_GLOBAL_FUNCTIONS {
        table_set_rust_fn_static(state, state.global, name, function)?;
    }
    super::register_namespace(state, "C_EncounterJournal", ENCOUNTER_JOURNAL_FUNCTIONS)
}
use lychee_core::emulate::journal as catalog;
mod loot;
#[derive(Debug)]
pub struct EncounterJournal {
    pub catalog: std::sync::Arc<catalog::Catalog>,
    pub map_encounters: std::collections::BTreeMap<u32, Vec<map::EncounterJournalMapEncounter>>,
    pub search_text: String,
    pub search_results: Vec<search::SearchResult>,
    pub search_finished: bool,
    pub current_tier: u32,
    pub current_instance: u32,
    pub current_encounter: u32,
    pub difficulty: u32,
    pub slot_filter: i32,
    pub class_filter: u32,
    pub spec_filter: u32,
    pub is_raid: bool,
    pub current_tab: u32,
    pub loot_slots: std::collections::BTreeMap<u32, i32>,
    pub difficulty_masks: std::collections::BTreeMap<u32, u64>,
}
impl Default for EncounterJournal {
    fn default() -> Self {
        Self {
            catalog: Default::default(),
            map_encounters: Default::default(),
            search_text: String::new(),
            search_results: Vec::new(),
            search_finished: true,
            current_tier: 1,
            current_instance: 0,
            current_encounter: 0,
            difficulty: 14,
            slot_filter: -1,
            class_filter: 0,
            spec_filter: 0,
            is_raid: false,
            current_tab: 1,
            loot_slots: Default::default(),
            difficulty_masks: Default::default(),
        }
    }
}
fn catalog(state: &LuaState) -> LuaResult<std::sync::Arc<catalog::Catalog>> {
    Ok(borrow_state(state)?.gameplay.encounters.catalog.clone())
}

fn get_encounter_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let encounter_id = u32::from_stack(state, 1)?;
    let Some(row) = data.encounter_by_id(encounter_id) else {
        return Ok(0);
    };
    push_encounter_tuple(state, row);
    Ok(8)
}
fn get_instance_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let instance_id = u32::from_stack(state, 1)?;
    let Some(row) = data.instance_by_id(instance_id) else {
        return Ok(0);
    };
    push_instance_tuple(state, row);
    Ok(9)
}
fn get_section_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let section_id = u32::from_stack(state, 1)?;
    let Some(row) = data.section_by_id(section_id) else {
        return Ok(0);
    };
    let table = build_section_info_table(state, row);
    state.push(table);
    Ok(1)
}
fn build_section_info_table(state: &mut LuaState, row: &catalog::Section) -> Val {
    let table = create_table(state);
    set_section_text_fields(state, table, row);
    set_section_relationship_fields(state, table, row);
    set_section_visual_fields(state, table, row);
    table_set(state, table, "filteredByDifficulty", Val::Bool(false));
    table_set(state, table, "startsOpen", Val::Bool(false));
    table
}
fn set_section_text_fields(state: &mut LuaState, table: Val, row: &catalog::Section) {
    let title = create_string(state, &row.title);
    let body = create_string(state, &row.body);
    let empty_link = create_string(state, "");

    table_set(state, table, "spellID", Val::Num(row.spell_id as f64));
    table_set(state, table, "headerType", Val::Num(row.kind as f64));
    table_set(state, table, "title", title);
    table_set(state, table, "description", body);
    table_set(state, table, "link", empty_link);
}
fn set_section_relationship_fields(state: &mut LuaState, table: Val, row: &catalog::Section) {
    table_set(
        state,
        table,
        "siblingSectionID",
        Val::Num(row.next_sibling_id as f64),
    );
    table_set(
        state,
        table,
        "firstChildSectionID",
        Val::Num(row.first_child_id as f64),
    );
    table_set(
        state,
        table,
        "parentSectionID",
        Val::Num(row.parent_id as f64),
    );
}
fn set_section_visual_fields(state: &mut LuaState, table: Val, row: &catalog::Section) {
    table_set(
        state,
        table,
        "creatureDisplayID",
        Val::Num(row.icon_creature_display_id as f64),
    );
    table_set(
        state,
        table,
        "uiModelSceneID",
        Val::Num(row.model_scene_id as f64),
    );
    if let Some(ability_icon) = ability_icon_for_section(state, row) {
        table_set(state, table, "abilityIcon", Val::Num(ability_icon as f64));
    }
}
fn ability_icon_for_section(state: &LuaState, row: &catalog::Section) -> Option<u32> {
    if row.icon_file_id != 0 {
        return Some(row.icon_file_id);
    }

    if row.spell_id == 0 {
        return None;
    }

    Some(
        match borrow_state(state)
            .ok()?
            .data_provider
            .spell_icon(row.spell_id)
        {
            crate::DataLookup::Found { value, .. } => value,
            _ => FALLBACK_ABILITY_ICON,
        },
    )
}
fn get_section_icon_flags(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let section_id = u32::from_stack(state, 1)?;
    let Some(section) = data.section_by_id(section_id) else {
        return Ok(0);
    };
    let Some(icon_indices) = section_icon_indices_table(state, section.icon_flags) else {
        return Ok(0);
    };
    state.push(icon_indices);
    Ok(1)
}
fn section_icon_indices_table(state: &mut LuaState, icon_flags: u32) -> Option<Val> {
    if icon_flags == 0 {
        return None;
    }

    let table = create_table(state);
    let Val::Table(table_ref) = table else {
        return None;
    };

    let mut lua_index = 1.0;
    for icon_index in 0..ENCOUNTER_JOURNAL_ICON_FLAG_COUNT {
        let flag = 1_u32 << icon_index;
        if icon_flags & flag != 0 {
            table_set_num(state, table_ref, lua_index, Val::Num(icon_index as f64));
            lua_index += 1.0;
        }
    }

    Some(table)
}
fn get_slot_filter(state: &mut LuaState) -> LuaResult<u32> {
    let slot = borrow_state(state)?.gameplay.encounters.slot_filter;
    state.push(Val::Num(slot as f64));
    Ok(1)
}
fn set_slot_filter(state: &mut LuaState) -> LuaResult<u32> {
    let slot = i32::from_stack(state, 1).unwrap_or(-1);
    borrow_state_mut(state)?.gameplay.encounters.slot_filter = slot;
    Ok(0)
}
fn reset_slot_filter(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.encounters.slot_filter = -1;
    Ok(0)
}
fn get_instance_for_game_map(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let map_id = u32::from_stack(state, 1)?;
    let instance_id = data
        .instances
        .iter()
        .filter(|row| map_id != 0 && row.map_id == map_id)
        .map(|row| row.id)
        .min();
    state.push(instance_id.map_or(Val::Nil, |id| Val::Num(id as f64)));
    Ok(1)
}
fn set_tab(state: &mut LuaState) -> LuaResult<u32> {
    let tab = u32::from_stack(state, 1).unwrap_or(0);
    borrow_state_mut(state)?.gameplay.encounters.current_tab = tab;
    Ok(0)
}
fn initialize_selected_tier(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let mut sim = borrow_state_mut(state)?;
    // InitalizeSelectedTier resets to the Dragonflight tier -- the first expansion
    // with Journeys content (EJ_JOURNEYS_MIN_TIER in the Lua layer).  Tier 10 is
    // Dragonflight (expansion 1000).  If absent, fall back to the smallest tier.
    let df_order = data
        .tiers
        .iter()
        .find(|t| t.expansion == 1000)
        .map(|t| t.order)
        .unwrap_or_else(|| data.tiers.iter().map(|t| t.order).min().unwrap_or(1));
    sim.gameplay.encounters.current_tier = df_order;
    Ok(0)
}
fn ej_get_num_tiers(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    state.push(Val::Num(data.tiers.len() as f64));
    Ok(1)
}
fn ej_get_tier_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let tier_order = u32::from_stack(state, 1).unwrap_or(0);
    let Some(tier) = data.tier_by_order(tier_order) else {
        let empty = create_string(state, "");
        state.push(empty);
        return Ok(1);
    };
    let name = create_string(state, &tier.name);
    state.push(name);
    Ok(1)
}
fn ej_get_current_tier(state: &mut LuaState) -> LuaResult<u32> {
    let tier = borrow_state(state)?.gameplay.encounters.current_tier;
    state.push(Val::Num(tier as f64));
    Ok(1)
}
fn ej_select_tier(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let tier = u32::from_stack(state, 1).unwrap_or(0);
    if data.tier_by_order(tier).is_some() {
        borrow_state_mut(state)?.gameplay.encounters.current_tier = tier;
    }
    Ok(0)
}
fn ej_get_instance_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let arg_present = !matches!(stack_val(state, 1), Val::Nil);
    let instance_id = if arg_present {
        u32::from_stack(state, 1).unwrap_or(0)
    } else {
        borrow_state(state)?.gameplay.encounters.current_instance
    };
    let Some(row) = data.instance_by_id(instance_id) else {
        return Ok(0);
    };
    push_instance_legacy_tuple(state, row);
    Ok(12)
}
fn ej_get_instance_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let index = u32::from_stack(state, 1).unwrap_or(0) as usize;
    let is_raid = bool::from_stack(state, 2).unwrap_or(true);
    let tier_order = borrow_state(state)?.gameplay.encounters.current_tier;
    let instances = data.instances_for_tier(tier_order, is_raid);
    if index == 0 || index > instances.len() {
        return Ok(0);
    }
    let inst = instances[index - 1];
    state.push(Val::Num(inst.id as f64));
    push_instance_legacy_tuple(state, inst);
    Ok(13)
}
fn ej_get_encounter_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let encounter_id = u32::from_stack(state, 1)?;
    let Some(row) = data.encounter_by_id(encounter_id) else {
        return Ok(0);
    };
    push_encounter_tuple(state, row);
    Ok(8)
}
fn ej_get_encounter_info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let index = u32::from_stack(state, 1).unwrap_or(0) as usize;
    let arg2_present = !matches!(stack_val(state, 2), Val::Nil);
    let instance_id = if arg2_present {
        u32::from_stack(state, 2).unwrap_or(0)
    } else {
        borrow_state(state)?.gameplay.encounters.current_instance
    };
    let encounters = data.encounters_for_instance(instance_id);
    if index == 0 || index > encounters.len() {
        return Ok(0);
    }
    push_encounter_tuple(state, encounters[index - 1]);
    Ok(8)
}
fn ej_get_creature_info(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let index = u32::from_stack(state, 1).unwrap_or(0) as usize;
    let arg2_present = !matches!(stack_val(state, 2), Val::Nil);
    let encounter_id = if arg2_present {
        u32::from_stack(state, 2).unwrap_or(0)
    } else {
        borrow_state(state)?.gameplay.encounters.current_encounter
    };
    let creatures = data.creatures_for_encounter(encounter_id);
    if index == 0 || index > creatures.len() {
        return Ok(0);
    }
    let c = creatures[index - 1];
    let name = create_string(state, &c.name);
    let description = create_string(state, &c.description);
    state.push(Val::Num(c.id as f64));
    state.push(name);
    state.push(description);
    state.push(Val::Num(c.display_id as f64));
    state.push(optional_file_data_id(c.icon_file_id));
    state.push(Val::Num(c.model_scene_id as f64));
    Ok(6)
}
fn optional_file_data_id(file_data_id: u32) -> Val {
    if file_data_id == 0 {
        Val::Nil
    } else {
        Val::Num(file_data_id as f64)
    }
}
fn ej_select_instance(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let instance_id = u32::from_stack(state, 1).unwrap_or(0);
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.encounters.current_instance = instance_id;
    sim.gameplay.encounters.current_encounter = 0;
    if let Some(inst) = data.instance_by_id(instance_id) {
        sim.gameplay.encounters.is_raid = inst.is_raid;
    }
    Ok(0)
}
fn ej_select_encounter(state: &mut LuaState) -> LuaResult<u32> {
    let encounter_id = u32::from_stack(state, 1).unwrap_or(0);
    borrow_state_mut(state)?
        .gameplay
        .encounters
        .current_encounter = encounter_id;
    Ok(0)
}
fn ej_get_selected_instance(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.encounters.current_instance;
    if id == 0 {
        return Ok(0);
    }
    state.push(Val::Num(id as f64));
    Ok(1)
}
fn ej_get_selected_encounter(state: &mut LuaState) -> LuaResult<u32> {
    let id = borrow_state(state)?.gameplay.encounters.current_encounter;
    if id == 0 {
        return Ok(0);
    }
    state.push(Val::Num(id as f64));
    Ok(1)
}
fn ej_get_difficulty(state: &mut LuaState) -> LuaResult<u32> {
    let difficulty = borrow_state(state)?.gameplay.encounters.difficulty;
    state.push(Val::Num(difficulty as f64));
    Ok(1)
}
fn ej_set_difficulty(state: &mut LuaState) -> LuaResult<u32> {
    let difficulty = u32::from_stack(state, 1).unwrap_or(0);
    borrow_state_mut(state)?.gameplay.encounters.difficulty = difficulty;
    Ok(0)
}
fn ej_instance_is_raid(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let is_raid = {
        let sim = borrow_state(state)?;
        let id = sim.gameplay.encounters.current_instance;
        data.instance_by_id(id)
            .map(|i| i.is_raid)
            .unwrap_or(sim.gameplay.encounters.is_raid)
    };
    state.push(Val::Bool(is_raid));
    Ok(1)
}
fn ej_get_section_path(state: &mut LuaState) -> LuaResult<u32> {
    let data = catalog(state)?;
    let section_id = u32::from_stack(state, 1).unwrap_or(0);
    let mut path: Vec<&str> = Vec::new();
    let mut cursor = section_id;
    while cursor != 0 {
        let Some(row) = data.section_by_id(cursor) else {
            break;
        };
        path.push(&row.title);
        cursor = row.parent_id;
        if path.len() >= 16 {
            break;
        }
    }
    path.reverse();
    let joined = path.join(" > ");
    let s = create_string(state, &joined);
    state.push(s);
    Ok(1)
}
fn push_encounter_tuple(state: &mut LuaState, row: &catalog::Encounter) {
    let name = create_string(state, &row.name);
    let description = create_string(state, &row.description);
    let link = create_string(state, "");
    state.push(name);
    state.push(description);
    state.push(Val::Num(row.id as f64));
    state.push(Val::Num(row.first_section_id as f64));
    state.push(link);
    state.push(Val::Num(row.instance_id as f64));
    state.push(Val::Num(row.dungeon_encounter_id as f64));
    state.push(Val::Num(row.ui_map_id as f64));
}
fn push_instance_tuple(state: &mut LuaState, row: &catalog::Instance) {
    push_instance_base_tuple(state, row);
}
fn push_instance_legacy_tuple(state: &mut LuaState, row: &catalog::Instance) {
    let name = create_string(state, &row.name);
    let description = create_string(state, &row.description);
    state.push(name);
    state.push(description);
    state.push(Val::Num(row.bg_file_id as f64));
    state.push(Val::Num(row.button_file_id as f64));
    state.push(Val::Num(row.lore_file_id as f64));
    state.push(Val::Num(row.button_small_file_id as f64));
    state.push(Val::Num(row.area_id as f64));
    state.push(Val::Num(if row.is_raid { row.id as f64 } else { 0.0 }));
    state.push(Val::Bool(row.is_raid));
    state.push(Val::Num(row.map_id as f64));
    state.push(Val::Num(0.0));
    state.push(Val::Bool(row.is_raid));
}
fn push_instance_base_tuple(state: &mut LuaState, row: &catalog::Instance) {
    let name = create_string(state, &row.name);
    let description = create_string(state, &row.description);
    let link_dungeon_id = linked_lfd_dungeon_id(row);
    state.push(name);
    state.push(description);
    state.push(Val::Num(row.bg_file_id as f64));
    state.push(Val::Num(row.button_file_id as f64));
    state.push(Val::Num(row.lore_file_id as f64));
    state.push(Val::Num(row.button_small_file_id as f64));
    state.push(Val::Num(row.area_id as f64));
    state.push(Val::Num(if row.is_raid { row.id as f64 } else { 0.0 }));
    state.push(Val::Num(link_dungeon_id as f64));
}
fn linked_lfd_dungeon_id(row: &catalog::Instance) -> u32 {
    if row.is_raid {
        return 0;
    }
    match row.name.as_str() {
        "Ara-Kara, City of Echoes" => 1201,
        "City of Threads" => 1202,
        "Mists of Tirna Scithe" => 1203,
        "The Stonevault" => 1204,
        "Grim Batol" => 1205,
        "The Dawnbreaker" => 1206,
        "Darkflame Cleft" => 1207,
        "The Rookery" => 1208,
        _ => row.id,
    }
}
