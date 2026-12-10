// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_sets/catalog.rs, GPL-3.0-only).
use crate::c_api::source_family;
use crate::{
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Default)]
pub struct TransmogSets {
    pub entries: Vec<TransmogSetInfo>,
    pub slot_sources: BTreeMap<(i32, i32), Vec<i64>>,
    /// Disabled base filters; absence means checked, separate from outfit filters.
    pub(super) base_filters: BTreeSet<i32>,
    latest_source: Option<i32>,
    new_sources: BTreeSet<i64>,
    pub camera_ids: (Option<u32>, Option<u32>),
    class_filter: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct TransmogSetPrimaryAppearanceInfo {
    pub appearance_id: i32,
    pub collected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TransmogSetItemInfo {
    pub item_id: i32,
    pub item_modified_appearance_id: i32,
    pub inventory_slot: i32,
    pub inventory_type: String,
}

#[derive(Debug, Clone, Default)]
pub struct TransmogSetInfo {
    pub set_id: i32,
    pub name: String,
    pub base_set_id: Option<i32>,
    pub description: Option<String>,
    pub label: Option<String>,
    pub expansion_id: i32,
    pub patch_id: i32,
    pub ui_order: i32,
    pub class_mask: i32,
    pub hidden_until_collected: bool,
    pub required_faction: Option<String>,
    pub collected: bool,
    pub favorite: bool,
    pub limited_time_set: bool,
    pub valid_for_character: bool,
    pub grant_as_preceding_variant: bool,
    /// Host filter classification, not a returned TransmogSetInfo field.
    pub is_pvp: bool,
    pub primary_appearances: Vec<TransmogSetPrimaryAppearanceInfo>,
    pub appearances: Vec<TransmogSetItemInfo>,
}

impl TransmogSets {
    fn entry(&self, id: i32) -> Option<&TransmogSetInfo> {
        self.entries.iter().find(|entry| entry.set_id == id)
    }

    pub(super) fn base_filter(&self, index: i32) -> bool {
        !self.base_filters.contains(&index)
    }

    pub(super) fn set_base_filter(&mut self, index: i32, checked: bool) -> bool {
        if checked {
            self.base_filters.remove(&index)
        } else {
            self.base_filters.insert(index)
        }
    }

    fn visible_base_sets(&self) -> impl Iterator<Item = &TransmogSetInfo> + '_ {
        self.entries.iter().filter(|entry| {
            let collection = if entry.collected { 1 } else { 2 };
            let content = if entry.is_pvp { 4 } else { 3 };
            is_base_set(entry)
                && self.is_visible_for_class(entry)
                && self.base_filter(collection)
                && self.base_filter(content)
        })
    }

    fn is_visible_for_class(&self, entry: &TransmogSetInfo) -> bool {
        let valid = self
            .class_filter
            .map_or(entry.valid_for_character, |class| {
                matches_class(entry, class)
            });
        valid && (!entry.hidden_until_collected || entry.collected)
    }

    /// INFERRED: only collected sources belonging to a set activate its tab indicator.
    pub fn record_collected_source(&mut self, source: i32) {
        if self.contains_source(source) {
            self.latest_source = Some(source);
            self.new_sources.insert(i64::from(source));
        }
    }

    fn contains_source(&self, source: i32) -> bool {
        self.entries
            .iter()
            .any(|entry| self.source_ids(entry).any(|id| id == i64::from(source)))
    }

    pub fn retain_latest_source(&mut self) {
        self.latest_source = self
            .latest_source
            .filter(|&source| self.contains_source(source));
        self.new_sources = self
            .new_sources
            .iter()
            .copied()
            .filter(|&source| {
                self.entries
                    .iter()
                    .any(|entry| self.source_ids(entry).any(|id| id == source))
            })
            .collect();
    }

    fn source_ids<'a>(&'a self, entry: &'a TransmogSetInfo) -> impl Iterator<Item = i64> + 'a {
        let id = entry.set_id;
        let appearance_ids = entry
            .appearances
            .iter()
            .map(|item| i64::from(item.item_modified_appearance_id));
        let slot_ids = self
            .slot_sources
            .range((id, i32::MIN)..=(id, i32::MAX))
            .flat_map(|(_, ids)| ids.iter().copied());
        appearance_ids.chain(slot_ids)
    }
}
pub(super) fn get_camera_ids(state: &mut LuaState) -> LuaResult<u32> {
    let (details, transmog) = super::sets_state(state)?.camera_ids;
    for id in [details, transmog] {
        state.push(id.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    }
    Ok(2)
}

fn new_sources_for_set(state: &LuaState, id: i32) -> LuaResult<Option<BTreeSet<i64>>> {
    let catalog = &*super::sets_state(state)?;
    let Some(entry) = catalog.entry(id) else {
        return Ok(None);
    };
    Ok(Some(
        catalog
            .source_ids(entry)
            .filter(|id| catalog.new_sources.contains(id))
            .collect(),
    ))
}

pub(super) fn get_set_new_sources(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "GetSetNewSources")?;
    let sources = some_or_return!(new_sources_for_set(state, id)?, Ok(0));
    push_relation_ids(state, sources)
}

pub(super) fn set_has_new_sources(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "SetHasNewSources")?;
    lua_values!(
        state,
        new_sources_for_set(state, id)?.is_some_and(|sources| !sources.is_empty())
    )
}

pub(super) fn set_has_new_sources_for_slot(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "SetHasNewSourcesForSlot")?;
    let slot = i32::from_stack(state, 2)?;
    let result = {
        let catalog = &*super::sets_state(state)?;
        catalog
            .slot_sources
            .get(&(id, slot))
            .is_some_and(|sources| {
                sources
                    .iter()
                    .any(|source| catalog.new_sources.contains(source))
            })
    };
    lua_values!(state, result)
}

pub(super) fn clear_set_new_sources_for_slot(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "ClearSetNewSourcesForSlot")?;
    let slot = i32::from_stack(state, 2)?;
    let catalog = &mut *super::sets_state_mut(state)?;
    if let Some(sources) = catalog.slot_sources.get(&(id, slot)) {
        for source in sources {
            catalog.new_sources.remove(source);
        }
    }
    Ok(0)
}

pub(super) fn get_is_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "GetIsFavorite")?;
    let favorite = {
        let sets = super::sets_state(state)?;
        let entries = &sets.entries;
        let entry = some_or_return!(entries.iter().find(|entry| entry.set_id == id), Ok(0));
        let base = entry.base_set_id.unwrap_or(id);
        let group = entries
            .iter()
            .any(|member| member.base_set_id.unwrap_or(member.set_id) == base && member.favorite);
        (entry.favorite, group)
    };
    lua_values!(state, favorite.0, favorite.1)
}

pub(super) fn set_is_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "SetIsFavorite")?;
    let favorite = bool::from_stack(state, 2)?;
    let mut sets = super::sets_state_mut(state)?;
    let entry = some_or_return!(
        sets.entries.iter_mut().find(|entry| entry.set_id == id),
        Ok(0)
    );
    if entry.favorite != favorite {
        entry.favorite = favorite;
        drop(sets);
        crate::lua_api::frame::event(state, "TRANSMOG_SETS_UPDATE_FAVORITE", &[])?;
    }
    Ok(0)
}

fn matches_class(entry: &TransmogSetInfo, class_id: i32) -> bool {
    let mask = 1_i32
        .checked_shl(class_id.saturating_sub(1) as u32)
        .unwrap_or(0);
    entry.class_mask == 0 || entry.class_mask & mask != 0
}

pub(super) fn get_valid_class_for_set(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "GetValidClassForSet")?;
    let class = {
        let sim = borrow_state(state)?;
        let current = player_class_index(&sim);
        sim.gameplay.wardrobe.sets.entry(id).and_then(|entry| {
            if matches_class(entry, current) {
                Some(current)
            } else {
                [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]
                    .iter()
                    .copied()
                    .find(|&class| matches_class(entry, class))
            }
        })
    };
    lua_values!(state, class)
}

pub(super) fn get_class_filter(state: &mut LuaState) -> LuaResult<u32> {
    let class = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .wardrobe
            .sets
            .class_filter
            .unwrap_or(player_class_index(&sim))
    };
    lua_values!(state, class)
}

pub(super) fn set_class_filter(state: &mut LuaState) -> LuaResult<u32> {
    let class = i32::from_stack(state, 1)?;
    if ![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13].contains(&class) {
        return Err(lychee_lua_vm::runtime_error(
            "invalid transmog set class ID",
        ));
    }
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let previous = sim.gameplay.wardrobe.sets.class_filter.replace(class);
        previous.unwrap_or(player_class_index(&sim)) != class
    };
    if changed && source_family(state)? == crate::SourceFamily::Mainline {
        // INFERRED R88h243: the original Wardrobe invalidates its set list on this event.
        // TransmogSharedDocumentation.lua:72–81 defines TransmogSearchType.BaseSets.
        const BASE_SETS: f64 = 2.0;
        crate::lua_api::frame::event(state, "TRANSMOG_SEARCH_UPDATED", &[Val::Num(BASE_SETS)])?;
    }
    Ok(0)
}

pub(super) fn get_latest_source(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, super::sets_state(state)?.latest_source.unwrap_or(0))
}

pub(super) fn clear_latest_source(state: &mut LuaState) -> LuaResult<u32> {
    super::sets_state_mut(state)?.latest_source = None;
    Ok(0)
}

fn read_relation_id(state: &LuaState, api: &str) -> LuaResult<i32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    if let Val::Num(n) = value
        && n.fract() == 0.0
        && (i32::MIN as f64..=i32::MAX as f64).contains(&n)
    {
        return Ok(n as i32);
    }
    Err(lychee_lua_vm::runtime_error(format!(
        "{api} requires a signed 32-bit ID"
    )))
}

fn read_wardrobe_set_id(state: &LuaState, api: &str) -> LuaResult<i32> {
    if source_family(state)? == crate::SourceFamily::Mainline {
        return read_relation_id(state, api);
    }
    i32::from_stack(state, 1)
}

fn push_relation_ids(state: &mut LuaState, ids: impl IntoIterator<Item = i64>) -> LuaResult<u32> {
    lua_values!(state, lua_array!(state, id in ids => Val::Num(id as f64)))
}

pub(super) fn all_source_ids(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "GetAllSourceIDs")?;
    let sources = {
        let catalog = &*super::sets_state(state)?;
        let entry = some_or_return!(catalog.entry(id), Ok(0));
        catalog
            .source_ids(entry)
            .collect::<std::collections::BTreeSet<_>>()
    };
    push_relation_ids(state, sources)
}

pub(super) fn sets_containing_source(state: &mut LuaState) -> LuaResult<u32> {
    let source = i64::from(read_relation_id(state, "GetSetsContainingSourceID")?);
    let sets = {
        let catalog = &*super::sets_state(state)?;
        catalog
            .entries
            .iter()
            .filter(|entry| catalog.source_ids(entry).any(|id| id == source))
            .map(|entry| i64::from(entry.set_id))
            .collect::<Vec<_>>()
    };
    if sets.is_empty() {
        return Ok(0);
    }
    push_relation_ids(state, sets)
}

fn set_array(state: &mut LuaState, entries: &[TransmogSetInfo]) -> Val {
    lua_array!(state, entry in entries => build_set_info(state, entry))
}

pub(super) fn get_all_sets(state: &mut LuaState) -> LuaResult<u32> {
    let entries = super::sets_state(state)?.entries.clone();
    lua_values!(state, set_array(state, &entries))
}

pub(super) fn get_base_sets(state: &mut LuaState) -> LuaResult<u32> {
    let entries = {
        let sets = super::sets_state(state)?;
        sets.visible_base_sets().cloned().collect::<Vec<_>>()
    };
    lua_values!(state, set_array(state, &entries))
}

pub(super) fn get_usable_sets(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED (R88cs pending): the shared UI defines usable sets as complete sets.
    let entries = super::sets_state(state)?
        .entries
        .iter()
        .filter(|entry| is_usable_set(entry))
        .cloned()
        .collect::<Vec<_>>();
    lua_values!(state, set_array(state, &entries))
}

pub(super) fn get_base_set_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_wardrobe_set_id(state, "GetBaseSetID")?;
    lua_values!(
        state,
        super::sets_state(state)?
            .entry(id)
            .map(|entry| entry.base_set_id.unwrap_or(entry.set_id))
            .unwrap_or(0)
    )
}

pub(super) fn get_primary_appearances(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_wardrobe_set_id(state, "GetSetPrimaryAppearances")?;
    let appearances = super::sets_state(state)?
        .entry(id)
        .map(|entry| entry.primary_appearances.clone())
        .unwrap_or_default();
    lua_values!(
        state,
        lua_array!(state, appearance in appearances.iter() => lua_obj!(state, {
            "appearanceID" => appearance.appearance_id,
            "collected" => appearance.collected,
        }))
    )
}

pub(super) fn is_base_set_collected(state: &mut LuaState) -> LuaResult<u32> {
    let id: i32 = crate::bridge::FromStack::from_stack(state, 1)?;
    lua_values!(
        state,
        super::sets_state(state)?
            .entries
            .iter()
            .any(|entry| (entry.set_id == id || entry.base_set_id == Some(id)) && entry.collected)
    )
}

pub(super) fn get_sources_for_slot(state: &mut LuaState) -> LuaResult<u32> {
    lua_args!(state; set_id: i32, slot: i32);
    let ids = super::sets_state(state)?
        .slot_sources
        .get(&(set_id, slot))
        .cloned()
        .unwrap_or_default();
    let sources = {
        let sim = borrow_state(state)?;
        ids.iter()
            .filter_map(|&id| {
                crate::c_api::transmog_collection::read_source_info(&sim, id)
                    .map(|source| (id, source))
            })
            .collect::<Vec<_>>()
    };
    lua_values!(
        state,
        lua_array!(state, (id, source) in sources.iter() => build_slot_source(state, *id, source))
    )
}

fn build_slot_source(
    state: &mut LuaState,
    id: i64,
    source: &crate::c_api::transmog_collection::AppearanceSourceInfo,
) -> Val {
    let row =
        crate::c_api::transmog_collection::appearance_sources::build_source_table(state, source);
    // AppearanceSourceDocumentation.lua declares both selectors for this array.
    lua_fields!(state, row, { "sourceID" => id, "visualID" => source.item_appearance_id });
    row
}

pub(super) fn get_available(state: &mut LuaState) -> LuaResult<u32> {
    let entries = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .wardrobe
            .sets
            .entries
            .iter()
            .filter(|entry| {
                let collection_filter = if entry.collected { 1 } else { 2 };
                let content_filter = if entry.is_pvp { 4 } else { 3 };
                let checked = |index| {
                    sim.gameplay
                        .wardrobe
                        .filters
                        .get(&index)
                        .copied()
                        .unwrap_or(true)
                };
                is_available(entry) && checked(collection_filter) && checked(content_filter)
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    lua_values!(
        state,
        lua_array!(state, entry in entries.iter() => build_set_info(state, entry))
    )
}

fn is_available(entry: &TransmogSetInfo) -> bool {
    entry.valid_for_character && (!entry.hidden_until_collected || entry.collected)
}

pub(super) fn has_any_valid(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        super::sets_state(state)?
            .entries
            .iter()
            .any(|entry| entry.valid_for_character)
    )
}

pub(super) fn has_available(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED: availability ignores UI filters, so a zero-result filter does
    // not hide the controls needed to recover the player's available sets.
    lua_values!(
        state,
        super::sets_state(state)?.entries.iter().any(is_available)
    )
}

fn build_set_info(state: &mut LuaState, entry: &TransmogSetInfo) -> Val {
    let row = create_table(state);
    lua_fields!(state, row, table_set; {
        "setID" => entry.set_id,
        "expansionID" => entry.expansion_id,
        "patchID" => entry.patch_id,
        "uiOrder" => entry.ui_order,
        "classMask" => entry.class_mask,
        "hiddenUntilCollected" => entry.hidden_until_collected,
        "collected" => entry.collected,
        "favorite" => entry.favorite,
        "limitedTimeSet" => entry.limited_time_set,
        "validForCharacter" => entry.valid_for_character,
        "grantAsPrecedingVariant" => entry.grant_as_preceding_variant,
    });
    let name = create_string(state, &entry.name);
    table_set(state, row, "name", name);
    if let Some(id) = entry.base_set_id {
        table_set(state, row, "baseSetID", Val::Num(id as f64));
    }
    lua_fields!(state, row, optional table_set; {
        "description" => &entry.description,
        "label" => &entry.label,
        "requiredFaction" => &entry.required_faction,
    });
    row
}

pub(super) fn get_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_wardrobe_set_id(state, "GetSetInfo")?;
    let entry = super::sets_state(state)?.entry(id).cloned();
    match entry {
        Some(entry) => {
            let row = build_set_info(state, &entry);
            state.push(row);
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn get_variants(state: &mut LuaState) -> LuaResult<u32> {
    let id: i32 = crate::bridge::FromStack::from_stack(state, 1)?;
    let entries: Vec<_> = super::sets_state(state)?
        .entries
        .iter()
        .filter(|e| e.base_set_id == Some(id) && e.set_id != id)
        .cloned()
        .collect();
    let array = create_table(state);
    state.push(array);
    lua_fill_array!(state, array, entry in entries.iter() => build_set_info(state, entry));
    Ok(1)
}

fn is_base_set(entry: &TransmogSetInfo) -> bool {
    entry
        .base_set_id
        .is_none_or(|base_id| base_id == entry.set_id)
}

fn is_usable_set(entry: &TransmogSetInfo) -> bool {
    entry.valid_for_character && entry.collected
}

pub(super) fn has_usable_sets(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(
        state,
        super::sets_state(state)?.entries.iter().any(is_usable_set)
    )
}

pub(super) fn filtered_base_set_counts(state: &mut LuaState) -> LuaResult<u32> {
    let (collected, total) = {
        let sets = super::sets_state(state)?;
        sets.visible_base_sets()
            .fold((0, 0), |(collected, total), entry| {
                (collected + usize::from(entry.collected), total + 1)
            })
    };
    lua_values!(state, collected, total)
}

pub(super) fn is_set_visible(state: &mut LuaState) -> LuaResult<u32> {
    let id = read_relation_id(state, "IsSetVisible")?;
    let visible = {
        let catalog = &*super::sets_state(state)?;
        catalog.entry(id).is_some_and(|entry| {
            let base = entry.base_set_id.unwrap_or(entry.set_id);
            catalog.is_visible_for_class(entry)
                && catalog.visible_base_sets().any(|row| row.set_id == base)
        })
    };
    lua_values!(state, visible)
}

pub(super) fn full_base_set_counts(state: &mut LuaState) -> LuaResult<u32> {
    base_set_counts(state, false)
}

pub(super) fn valid_base_set_counts(state: &mut LuaState) -> LuaResult<u32> {
    base_set_counts(state, true)
}

fn base_set_counts(state: &mut LuaState, valid_only: bool) -> LuaResult<u32> {
    let (collected, total) = {
        let sets = super::sets_state(state)?;
        sets.entries
            .iter()
            .filter(|entry| is_base_set(entry) && (!valid_only || entry.valid_for_character))
            .fold((0, 0), |(collected, total), entry| {
                (collected + usize::from(entry.collected), total + 1)
            })
    };
    lua_values!(state, collected, total)
}
fn player_class_index(sim: &crate::SimState) -> i32 {
    const CLASSES: [&str; 13] = [
        "WARRIOR",
        "PALADIN",
        "HUNTER",
        "ROGUE",
        "PRIEST",
        "DEATHKNIGHT",
        "SHAMAN",
        "MAGE",
        "WARLOCK",
        "MONK",
        "DRUID",
        "DEMONHUNTER",
        "EVOKER",
    ];
    sim.world
        .units
        .get("player")
        .and_then(|u| CLASSES.iter().position(|class| *class == u.class_file))
        .map_or(0, |index| index as i32 + 1)
}

pub(super) fn get_all_set_appearances(state: &mut LuaState) -> LuaResult<u32> {
    let id: i32 = crate::bridge::FromStack::from_stack(state, 1)?;
    let items = super::sets_state(state)?
        .entry(id)
        .map(|entry| entry.appearances.clone())
        .unwrap_or_default();
    lua_values!(
        state,
        lua_array!(state, item in items.iter() => lua_obj!(state, {
            "itemID" => item.item_id,
            "itemModifiedAppearanceID" => item.item_modified_appearance_id,
            "invSlot" => item.inventory_slot,
            "invType" => &item.inventory_type,
        }))
    )
}
