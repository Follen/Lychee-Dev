// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_collection.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::BTreeMap;
mod appearance_source_info;
pub(super) mod appearance_sources;
pub use appearance_source_info::AppearanceSourceInfo;
mod illusion_info;
pub use illusion_info::IllusionInfo;
mod hyperlinks;
mod illusions;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_TransmogCollection",
        &[
            ("IsSpellItemEnchantmentHiddenVisual", hidden_enchantment),
            ("PlayerCanCollectSource", can_collect_source),
            ("GetInspectItemTransmogInfoList", get_inspect_transmog),
            (
                "AreAllCollectionTypeFiltersChecked",
                collection_filters_checked,
            ),
            ("AreAllSourceTypeFiltersChecked", source_filters_checked),
            ("SetAllCollectionTypeFilters", set_all_collection_filters),
            ("NewCustomSet", new_custom_set),
            ("GetCustomSets", get_custom_sets),
            ("GetCustomSetInfo", get_custom_set_info),
            ("GetCustomSetItemTransmogInfoList", get_custom_set_items),
            ("ModifyCustomSet", modify_custom_set),
            ("RenameCustomSet", rename_custom_set),
            ("DeleteCustomSet", delete_custom_set),
            ("GetNumMaxCustomSets", get_max_custom_sets),
            ("IsValidCustomSetName", is_valid_custom_set_name),
            (
                "GetCustomSetHyperlinkFromItemTransmogInfoList",
                hyperlinks::encode,
            ),
            (
                "GetItemTransmogInfoListFromCustomSetHyperlink",
                hyperlinks::decode,
            ),
            (
                "GetAppearanceSourceInfo",
                appearance_sources::get_appearance_source_info,
            ),
            ("IsNewAppearance", appearance_sources::is_new_appearance),
            ("GetSourceIcon", appearance_sources::source_icon),
            ("GetSourceItemID", appearance_sources::source_item_id),
            (
                "ClearNewAppearance",
                appearance_sources::clear_new_appearance,
            ),
            ("GetIllusions", illusions::get_illusions),
        ],
    )
}
#[derive(Debug)]
pub struct CustomSets {
    pub max_sets: usize,
    last_id: i32,
    records: BTreeMap<i32, CustomSet>,
}

impl Default for CustomSets {
    fn default() -> Self {
        // INFERRED local capacity, not a verified native limit.
        Self {
            max_sets: 30,
            last_id: 0,
            records: BTreeMap::new(),
        }
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    // INFERRED: nonblank names of at most 128 characters, no control characters.
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

#[derive(Debug, Clone)]
struct CustomSet {
    name: String,
    icon: i32,
    items: Vec<ItemTransmogInfo>,
}

#[derive(Debug, Clone)]
pub struct ItemTransmogInfo {
    pub appearance_id: i32,
    pub secondary_appearance_id: i32,
    pub illusion_id: i32,
}

#[derive(Default)]
pub struct TransmogCollection {
    pub sets: CustomSets,
    pub hidden: std::collections::BTreeSet<u32>,
    pub inspected_guid: Option<String>,
    pub inspect_items: BTreeMap<String, Vec<ItemTransmogInfo>>,
    pub sources: BTreeMap<i64, AppearanceSourceInfo>,
    pub collectable: BTreeMap<i64, bool>,
    pub new_sources: std::collections::BTreeSet<i64>,
    pub illusions: Vec<IllusionInfo>,
    pub collected_shown: bool,
    pub uncollected_shown: bool,
    pub source_types: std::collections::BTreeSet<i32>,
}
pub(crate) fn read_source_info(s: &crate::SimState, id: i64) -> Option<AppearanceSourceInfo> {
    s.gameplay.transmog.sources.get(&id).cloned()
}
fn hidden_enchantment(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let hidden = borrow_state(state)?.gameplay.transmog.hidden.contains(&id);
    state.push(Val::Bool(hidden));
    Ok(1)
}

fn get_inspect_transmog(state: &mut LuaState) -> LuaResult<u32> {
    let items = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .transmog
            .inspected_guid
            .as_ref()
            .and_then(|guid| sim.gameplay.transmog.inspect_items.get(guid))
            .cloned()
    };
    let Some(items) = items else { return Ok(0) };
    let list = build_items(state, &items);
    state.push(list);
    Ok(1)
}

fn read_item_id(state: &mut LuaState, row: Val, key: &str) -> LuaResult<i32> {
    let Val::Num(value) = table_get(state, row, key) else {
        return Err(lychee_lua_vm::runtime_error(format!(
            "ItemTransmogInfo.{key} requires a number"
        )));
    };
    Ok(value as i32)
}

fn read_items(state: &mut LuaState, index: i32) -> LuaResult<Vec<ItemTransmogInfo>> {
    let Val::Table(list) = stack_val(state, index) else {
        return Err(lychee_lua_vm::runtime_error(
            "itemTransmogInfoList requires a table",
        ));
    };
    let count = state
        .gc
        .tables
        .get(list)
        .ok_or_else(|| lychee_lua_vm::runtime_error("invalid item list"))?
        .len(&state.gc.string_arena);
    let mut items = Vec::with_capacity(count);
    for index in 1..=count {
        let row = state
            .gc
            .tables
            .get(list)
            .ok_or_else(|| lychee_lua_vm::runtime_error("invalid item list"))?
            .get_int(index as i64);
        if !matches!(row, Val::Table(_)) {
            return Err(lychee_lua_vm::runtime_error(format!(
                "itemTransmogInfoList[{index}] requires a table"
            )));
        }
        items.push(ItemTransmogInfo {
            appearance_id: read_item_id(state, row, "appearanceID")?,
            secondary_appearance_id: read_item_id(state, row, "secondaryAppearanceID")?,
            illusion_id: read_item_id(state, row, "illusionID")?,
        });
    }
    Ok(items)
}

fn new_custom_set(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let icon = i32::from_stack(state, 2)?;
    if !valid_name(&name) {
        return Err(lychee_lua_vm::runtime_error("invalid custom set name"));
    }
    let items = read_items(state, 3)?;
    let id = {
        let mut sim = borrow_state_mut(state)?;
        let sets = &mut sim.gameplay.transmog.sets;
        if sets.records.len() >= sets.max_sets {
            return Err(lychee_lua_vm::runtime_error("custom set capacity reached"));
        }
        let id = sets
            .last_id
            .checked_add(1)
            .ok_or_else(|| lychee_lua_vm::runtime_error("custom set ID space exhausted"))?;
        sets.records.insert(id, CustomSet { name, icon, items });
        sets.last_id = id;
        id
    };
    state.push(Val::Num(id as f64));
    Ok(1)
}

fn get_custom_sets(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = borrow_state(state)?
        .gameplay
        .transmog
        .sets
        .records
        .keys()
        .copied()
        .collect();
    let array = create_table(state);
    let Val::Table(table) = array else {
        unreachable!()
    };
    for (index, id) in ids.into_iter().enumerate() {
        table_set_num(state, table, (index + 1) as f64, Val::Num(id as f64));
    }
    state.push(array);
    Ok(1)
}

fn get_custom_set_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let info = borrow_state(state)?
        .gameplay
        .transmog
        .sets
        .records
        .get(&id)
        .map(|record| (record.name.clone(), record.icon));
    let Some((name, icon)) = info else {
        return Ok(0);
    };
    let name = create_string(state, &name);
    state.push(name);
    state.push(Val::Num(icon as f64));
    Ok(2)
}

fn get_custom_set_items(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let items = borrow_state(state)?
        .gameplay
        .transmog
        .sets
        .records
        .get(&id)
        .map(|record| record.items.clone());
    let Some(items) = items else { return Ok(0) };
    let array = build_items(state, &items);
    state.push(array);
    Ok(1)
}

fn build_items(state: &mut LuaState, items: &[ItemTransmogInfo]) -> Val {
    let array = create_table(state);
    let Val::Table(table) = array else {
        unreachable!()
    };
    for (index, item) in items.iter().enumerate() {
        let row = create_table(state);
        table_set(
            state,
            row,
            "appearanceID",
            Val::Num(item.appearance_id as f64),
        );
        table_set(
            state,
            row,
            "secondaryAppearanceID",
            Val::Num(item.secondary_appearance_id as f64),
        );
        table_set(state, row, "illusionID", Val::Num(item.illusion_id as f64));
        table_set_num(state, table, (index + 1) as f64, row);
    }
    array
}

fn get_max_custom_sets(state: &mut LuaState) -> LuaResult<u32> {
    let count = borrow_state(state)?.gameplay.transmog.sets.max_sets;
    state.push(Val::Num(count as f64));
    Ok(1)
}

fn is_valid_custom_set_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    state.push(Val::Bool(valid_name(&name)));
    Ok(1)
}

fn missing_set(id: i32) -> lychee_lua_vm::LuaError {
    lychee_lua_vm::runtime_error(format!("unknown custom set ID {id}"))
}

fn modify_custom_set(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let items = read_items(state, 2)?;
    borrow_state_mut(state)?
        .gameplay
        .transmog
        .sets
        .records
        .get_mut(&id)
        .ok_or_else(|| missing_set(id))?
        .items = items;
    Ok(0)
}

fn rename_custom_set(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let name = String::from_stack(state, 2)?;
    if !valid_name(&name) {
        return Err(lychee_lua_vm::runtime_error("invalid custom set name"));
    }
    borrow_state_mut(state)?
        .gameplay
        .transmog
        .sets
        .records
        .get_mut(&id)
        .ok_or_else(|| missing_set(id))?
        .name = name;
    Ok(0)
}

fn delete_custom_set(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    borrow_state_mut(state)?
        .gameplay
        .transmog
        .sets
        .records
        .remove(&id)
        .ok_or_else(|| missing_set(id))?;
    Ok(0)
}

fn set_all_collection_filters(state: &mut LuaState) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Bool(checked) = value else {
        return Err(lychee_lua_vm::runtime_error(
            "SetAllCollectionTypeFilters requires a boolean",
        ));
    };
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.transmog.collected_shown = checked;
    sim.gameplay.transmog.uncollected_shown = checked;
    Ok(0)
}

fn collection_filters_checked(state: &mut LuaState) -> LuaResult<u32> {
    let checked = {
        let sim = borrow_state(state)?;
        sim.gameplay.transmog.collected_shown && sim.gameplay.transmog.uncollected_shown
    };
    state.push(Val::Bool(checked));
    Ok(1)
}

fn source_filters_checked(state: &mut LuaState) -> LuaResult<u32> {
    // Same supported source range as the existing SetAllSourceTypeFilters.
    let checked = {
        let sim = borrow_state(state)?;
        (1..=7).all(|source| sim.gameplay.transmog.source_types.contains(&source))
    };
    state.push(Val::Bool(checked));
    Ok(1)
}

fn can_collect_source(state: &mut LuaState) -> LuaResult<u32> {
    let id = appearance_sources::read_source_id(state)?;
    let host = borrow_state(state)?;
    let has_data = read_source_info(&host, id).is_some();
    let can_collect = has_data
        && host
            .gameplay
            .transmog
            .collectable
            .get(&id)
            .copied()
            .unwrap_or(false);
    drop(host);
    state.push(Val::Bool(has_data));
    state.push(Val::Bool(can_collect));
    Ok(2)
}
