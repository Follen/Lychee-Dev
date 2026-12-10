// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_transmog_sets.rs, GPL-3.0-only).
mod catalog;
use crate::{bridge::stack_val, lua_api::methods::*};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
#[derive(Default)]
pub struct Wardrobe {
    pub sets: catalog::TransmogSets,
    pub filters: std::collections::BTreeMap<i32, bool>,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Transmog",
        &[("GetAllSetAppearancesByID", catalog::get_all_set_appearances)],
    )?;
    if borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        super::register_namespace(
            state,
            "C_Transmog",
            &[
                ("GetSlotForInventoryType", slot_for_inventory_type),
                ("GetItemIDForSource", item_id_for_source),
            ],
        )?;
    }
    super::register_namespace(
        state,
        "C_TransmogSets",
        &[
            ("HasAnyValidSets", catalog::has_any_valid),
            ("GetSetInfo", catalog::get_info),
            ("HasAvailableSets", catalog::has_available),
            ("GetVariantSets", catalog::get_variants),
            ("GetAvailableSets", catalog::get_available),
            ("GetSetsFilter", get_sets_filter),
            ("SetSetsFilter", set_sets_filter),
            ("IsUsingDefaultSetsFilters", is_using_defaults),
            ("SetDefaultSetsFilters", set_defaults),
            ("GetBaseSetID", catalog::get_base_set_id),
            ("GetSetPrimaryAppearances", catalog::get_primary_appearances),
            ("GetBaseSets", catalog::get_base_sets),
            ("GetAllSets", catalog::get_all_sets),
            ("GetUsableSets", catalog::get_usable_sets),
            ("IsBaseSetCollected", catalog::is_base_set_collected),
            ("GetSourcesForSlot", catalog::get_sources_for_slot),
            ("HasUsableSets", catalog::has_usable_sets),
            ("GetFullBaseSetsCounts", catalog::full_base_set_counts),
            (
                "GetValidBaseSetsCountsForCharacter",
                catalog::valid_base_set_counts,
            ),
            ("GetLatestSource", catalog::get_latest_source),
            ("ClearLatestSource", catalog::clear_latest_source),
            ("GetAllSourceIDs", catalog::all_source_ids),
            ("GetSetsContainingSourceID", catalog::sets_containing_source),
            ("GetCameraIDs", catalog::get_camera_ids),
            ("GetSetNewSources", catalog::get_set_new_sources),
            ("SetHasNewSources", catalog::set_has_new_sources),
            (
                "SetHasNewSourcesForSlot",
                catalog::set_has_new_sources_for_slot,
            ),
            (
                "ClearSetNewSourcesForSlot",
                catalog::clear_set_new_sources_for_slot,
            ),
            ("GetIsFavorite", catalog::get_is_favorite),
            ("SetIsFavorite", catalog::set_is_favorite),
            ("GetValidClassForSet", catalog::get_valid_class_for_set),
            ("GetTransmogSetsClassFilter", catalog::get_class_filter),
            ("SetTransmogSetsClassFilter", catalog::set_class_filter),
            ("GetBaseSetsFilter", get_filter),
            ("SetBaseSetsFilter", set_filter),
            ("IsUsingDefaultBaseSetsFilters", is_default),
            ("SetDefaultBaseSetsFilters", reset),
            (
                "GetFilteredBaseSetsCounts",
                catalog::filtered_base_set_counts,
            ),
            ("IsSetVisible", catalog::is_set_visible),
        ],
    )
}
fn is_using_defaults(state: &mut LuaState) -> LuaResult<u32> {
    let defaults = borrow_state(state)?
        .gameplay
        .wardrobe
        .filters
        .values()
        .all(|value| *value);
    state.push(Val::Bool(defaults));
    Ok(1)
}

fn set_defaults(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.wardrobe.filters.clear();
    Ok(0)
}

fn filter_index(state: &LuaState) -> LuaResult<i32> {
    let Val::Num(index) = stack_val(state, 1) else {
        return Err(lychee_lua_vm::runtime_error(
            "SetsFilter requires a numeric index",
        ));
    };
    Ok(index as i32)
}

fn get_sets_filter(state: &mut LuaState) -> LuaResult<u32> {
    let index = filter_index(state)?;
    let value = borrow_state(state)?
        .gameplay
        .wardrobe
        .filters
        .get(&index)
        .copied();
    // INFERRED: collected/uncollected/PvE/PvP filters default checked.
    let value = match value {
        Some(value) => value,
        None if (1..=4).contains(&index) => true,
        None => return Ok(0),
    };
    state.push(Val::Bool(value));
    Ok(1)
}

fn set_sets_filter(state: &mut LuaState) -> LuaResult<u32> {
    let index = filter_index(state)?;
    let Val::Bool(value) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "SetSetsFilter requires a boolean",
        ));
    };
    borrow_state_mut(state)?
        .gameplay
        .wardrobe
        .filters
        .insert(index, value);
    Ok(0)
}
fn get_filter(state: &mut LuaState) -> LuaResult<u32> {
    let index = filter_index(state)?;
    if !(1..=4).contains(&index) {
        return Ok(0);
    }
    let checked = borrow_state(state)?
        .gameplay
        .wardrobe
        .sets
        .base_filter(index);
    state.push(Val::Bool(checked));
    Ok(1)
}

fn set_filter(state: &mut LuaState) -> LuaResult<u32> {
    let index = filter_index(state)?;
    let Val::Bool(checked) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "SetBaseSetsFilter requires a boolean",
        ));
    };
    if !(1..=4).contains(&index) {
        return Err(lychee_lua_vm::runtime_error(
            "invalid base set filter index",
        ));
    }
    let changed = borrow_state_mut(state)?
        .gameplay
        .wardrobe
        .sets
        .set_base_filter(index, checked);
    notify_change(state, changed)
}

fn is_default(state: &mut LuaState) -> LuaResult<u32> {
    let default = borrow_state(state)?
        .gameplay
        .wardrobe
        .sets
        .base_filters
        .is_empty();
    state.push(Val::Bool(default));
    Ok(1)
}

fn reset(state: &mut LuaState) -> LuaResult<u32> {
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let changed = !sim.gameplay.wardrobe.sets.base_filters.is_empty();
        sim.gameplay.wardrobe.sets.base_filters.clear();
        changed
    };
    notify_change(state, changed)
}

fn notify_change(state: &mut LuaState, changed: bool) -> LuaResult<u32> {
    if changed {
        // The original collection consumer invalidates its provider on this event.
        crate::lua_api::frame::event(state, "TRANSMOG_COLLECTION_UPDATED", &[])?;
    }
    Ok(0)
}

fn slot_for_inventory_type(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let inv = i32::from_stack(state, 1)?;
    let Some(slot) = transmog_slot_for_inventory_type(
        inv,
        borrow_state(state)?.profile.source_family == crate::SourceFamily::Forever,
    ) else {
        return Ok(0);
    };
    state.push(Val::Num(f64::from(slot)));
    Ok(1)
}
pub(crate) fn transmog_slot_for_inventory_type(inv: i32, forever: bool) -> Option<i32> {
    let zero_based = match inv {
        1 => 0,                            // Head
        3 => 1,                            // Shoulder
        16 => 2,                           // Back
        5 | 20 => 3,                       // Chest / robe
        4 => 4,                            // Body
        19 => 5,                           // Tabard
        9 => 6,                            // Wrist
        10 => 7,                           // Hand
        6 => 8,                            // Waist
        7 => 9,                            // Legs
        8 => 10,                           // Feet
        15 | 25 | 26 if forever => 13,     // Ranged
        13 | 15 | 17 | 21 | 25 | 26 => 11, // Mainhand
        14 | 22 | 23 => 12,                // Offhand
        _ => return None,
    };
    Some(zero_based + 1)
}
fn item_id_for_source(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::transmog_collection::appearance_sources::read_source_id(state)?;
    let host = borrow_state(state)?;
    let item = super::transmog_collection::read_source_info(&host, id).and_then(|v| {
        v.item_link
            .split_once("item:")?
            .1
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    });
    drop(host);
    state.push(item.map_or(Val::Nil, |i| Val::Num(i.into())));
    Ok(1)
}
