// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/missing_surface/encounter_journal/loot.rs, GPL-3.0-only).
use super::*;
pub(super) fn get_loot_info(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = u32::from_stack(state, 1)?;
    let table = build_loot_table(state, item_id, 0);
    state.push(table);
    Ok(1)
}

pub(super) fn get_loot_info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let loot = selected_loot(state)?;
    let Some(row) = index.checked_sub(1).and_then(|offset| loot.get(offset)) else {
        return Ok(0);
    };
    let table = build_loot_table(state, row.item_id, row.encounter_id);
    state.push(table);
    Ok(1)
}

pub(super) fn instance_has_loot(state: &mut LuaState) -> LuaResult<u32> {
    let instance_id = borrow_state(state)?.gameplay.encounters.current_instance;
    let data = catalog(state)?;
    let has_loot = data
        .encounters_for_instance(instance_id)
        .iter()
        .any(|e| !data.loot_for_encounter(e.id).is_empty());
    state.push(Val::Bool(has_loot));
    Ok(1)
}

pub(super) fn ej_get_num_loot(state: &mut LuaState) -> LuaResult<u32> {
    let count = selected_loot(state)?.len();
    state.push(Val::Num(count as f64));
    Ok(1)
}

pub(super) fn ej_get_loot_info_by_index_global(state: &mut LuaState) -> LuaResult<u32> {
    get_loot_info_by_index(state)
}

pub(super) fn ej_get_loot_filter(state: &mut LuaState) -> LuaResult<u32> {
    let (class_filter, spec_filter) = {
        let sim = borrow_state(state)?;
        (
            sim.gameplay.encounters.class_filter,
            sim.gameplay.encounters.spec_filter,
        )
    };
    state.push(Val::Num(class_filter as f64));
    state.push(Val::Num(spec_filter as f64));
    Ok(2)
}

pub(super) fn ej_set_loot_filter(state: &mut LuaState) -> LuaResult<u32> {
    let class_filter = loot_filter_arg_or_zero(state, 1);
    let spec_filter = loot_filter_arg_or_zero(state, 2);
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.encounters.class_filter = class_filter;
    sim.gameplay.encounters.spec_filter = spec_filter;
    Ok(0)
}

fn loot_filter_arg_or_zero(state: &LuaState, index: i32) -> u32 {
    u32::from_stack(state, index)
        .ok()
        .or_else(|| {
            val_to_string(state, stack_val(state, index))
                .and_then(|value| value.parse::<u32>().ok())
        })
        .unwrap_or(0)
}

pub(super) fn ej_reset_loot_filter(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.encounters.class_filter = 0;
    sim.gameplay.encounters.spec_filter = 0;
    Ok(0)
}

pub(super) fn ej_get_inv_type_sort_order(state: &mut LuaState) -> LuaResult<u32> {
    let inv_type = u32::from_stack(state, 1).unwrap_or(0);
    let order = match inv_type {
        1 => 1,                       // INVTYPE_HEAD
        3 => 2,                       // INVTYPE_SHOULDER
        16 => 3,                      // INVTYPE_CLOAK
        5 | 20 => 4,                  // INVTYPE_CHEST / INVTYPE_ROBE
        4 => 5,                       // INVTYPE_BODY (shirt)
        19 => 6,                      // INVTYPE_TABARD
        9 => 7,                       // INVTYPE_WRIST
        10 => 8,                      // INVTYPE_HAND
        6 => 9,                       // INVTYPE_WAIST
        7 => 10,                      // INVTYPE_LEGS
        8 => 11,                      // INVTYPE_FEET
        2 => 12,                      // INVTYPE_NECK
        11 => 13,                     // INVTYPE_FINGER
        12 => 14,                     // INVTYPE_TRINKET
        13 | 17 | 21 | 22 | 26 => 15, // weapons
        14 => 16,                     // INVTYPE_SHIELD
        15 | 23 | 25 | 28 => 17,      // ranged/holdable/relic
        _ => 99,
    };
    state.push(Val::Num(order as f64));
    Ok(1)
}

pub(super) fn ej_get_num_encounters_for_loot_by_index(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Num(1.0));
    Ok(1)
}

pub(super) fn ej_is_loot_list_out_of_date(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Bool(false));
    Ok(1)
}

fn publish_loot_display_flags(state: &mut LuaState, table: Val) {
    table_set(state, table, "displayAsPerPlayerLoot", Val::Bool(false));
    table_set(state, table, "displayAsExtremelyRare", Val::Bool(false));
    table_set(state, table, "displayAsVeryRare", Val::Bool(false));
    table_set(state, table, "handError", Val::Bool(false));
    table_set(state, table, "weaponTypeError", Val::Bool(false));
    table_set(state, table, "displaySeasonID", Val::Nil);
}
#[repr(i32)]
enum SlotFilter {
    Head = 0,
    Neck = 1,
    Shoulder = 2,
    Cloak = 3,
    Chest = 4,
    Wrist = 5,
    Hand = 6,
    Waist = 7,
    Legs = 8,
    Feet = 9,
    MainHand = 10,
    OffHand = 11,
    Finger = 12,
    Trinket = 13,
    Other = 14,
    NoFilter = 15,
}
fn classify_inventory_type(inventory_type: u8) -> SlotFilter {
    // VERIFIED R88h243: Head, Wrist, Trinket, Main Hand, Off Hand and type 0.
    // INFERRED: unmeasured known types follow the original menu's slot labels.
    match inventory_type {
        1 => SlotFilter::Head,
        2 => SlotFilter::Neck,
        3 => SlotFilter::Shoulder,
        5 | 20 => SlotFilter::Chest, // chest and robe
        6 => SlotFilter::Waist,
        7 => SlotFilter::Legs,
        8 => SlotFilter::Feet,
        9 => SlotFilter::Wrist,
        10 => SlotFilter::Hand,
        11 => SlotFilter::Finger,
        12 => SlotFilter::Trinket,
        16 => SlotFilter::Cloak,
        13 | 15 | 17 | 21 | 26 => SlotFilter::MainHand,
        14 | 22 | 23 => SlotFilter::OffHand, // shield, off-hand weapon and held item
        _ => SlotFilter::Other,
    }
}
fn loot_slot(sim: &crate::SimState, id: u32) -> Option<i32> {
    sim.gameplay
        .encounters
        .loot_slots
        .get(&id)
        .copied()
        .or_else(|| match sim.data_provider.instant_item(id) {
            crate::DataLookup::Found { value, .. } => {
                Some(classify_inventory_type(value.inventory_type) as i32)
            }
            _ => None,
        })
}
fn selected_loot(s: &LuaState) -> LuaResult<Vec<catalog::Loot>> {
    let host = borrow_state(s)?;
    let j = &host.gameplay.encounters;
    let mut rows = Vec::new();
    for item in &j.catalog.loot {
        let encounter = j.catalog.encounter_by_id(item.encounter_id);
        if j.current_encounter != 0 && item.encounter_id != j.current_encounter {
            continue;
        }
        if j.current_encounter == 0
            && !encounter.is_some_and(|e| e.instance_id == j.current_instance)
        {
            continue;
        }
        if j.difficulty != 0
            && item.difficulty_mask != 0
            && 1u32
                .checked_shl(j.difficulty - 1)
                .is_none_or(|bit| item.difficulty_mask & bit == 0)
        {
            continue;
        }
        if host.profile.source_family == crate::SourceFamily::Mainline
            && j.slot_filter >= 0
            && j.slot_filter != SlotFilter::NoFilter as i32
            && loot_slot(&host, item.item_id) != Some(j.slot_filter)
        {
            continue;
        }
        rows.push(item.clone());
    }
    Ok(rows)
}
fn build_loot_table(s: &mut LuaState, item: u32, encounter: u32) -> Val {
    let row = create_table(s);
    let link = create_string(s, &format!("item:{item}"));
    table_set(s, row, "link", link);
    table_set(s, row, "itemID", Val::Num(item.into()));
    table_set(s, row, "encounterID", Val::Num(encounter.into()));
    let metadata = borrow_state(s)
        .ok()
        .map(|host| (host.data_provider.clone(), loot_slot(&host, item)));
    if let Some((data, slot)) = metadata {
        if let Some(slot) = slot {
            table_set(s, row, "filterType", Val::Num(slot.into()));
        }
        if let crate::DataLookup::Found { value, .. } = data.instant_item(item) {
            let localized = crate::c_api::item::inventory_token(value.inventory_type).and_then(
                |name| match data.global_string(name) {
                    crate::DataLookup::Found { value, .. } => Some(value),
                    _ => None,
                },
            );
            let label = create_string(
                s,
                localized
                    .as_deref()
                    .unwrap_or_else(|| inv_type_slot(value.inventory_type)),
            );
            table_set(s, row, "slot", label);
            table_set(
                s,
                row,
                "inventoryType",
                Val::Num(value.inventory_type.into()),
            );
            let armor = create_string(s, &value.subclass_name);
            if value.class_id == 4 {
                table_set(s, row, "armorType", armor);
            }
        }
        if let crate::DataLookup::Found { value, .. } =
            data.item_tooltip(crate::ItemTooltipQuery::Item(item))
        {
            let name = create_string(s, &value.name);
            table_set(s, row, "name", name);
            if let Some(link) = value.link {
                let link = create_string(s, &link);
                table_set(s, row, "link", link);
            }
        }
        if let crate::DataLookup::Found { value, .. } = data.item_icon(item) {
            table_set(s, row, "icon", Val::Num(value.into()));
        }
        if let crate::DataLookup::Found {
            value: (quality, _),
            ..
        } = data.item_vendor_value(item)
            && let Ok(quality) = i32::try_from(quality)
        {
            let packed = crate::c_api::color::quality(s, quality);
            let color = create_string(s, &format!("{packed:08x}"));
            table_set(s, row, "itemQuality", color);
        }
    }
    publish_loot_display_flags(s, row);
    row
}
const INVENTORY_TYPE_SLOTS: &[(u8, &str)] = &[
    (1, "Head"),
    (2, "Neck"),
    (3, "Shoulder"),
    (4, "Shirt"),
    (5, "Chest"),
    (6, "Waist"),
    (7, "Legs"),
    (8, "Feet"),
    (9, "Wrist"),
    (10, "Hands"),
    (11, "Finger"),
    (12, "Trinket"),
    (13, "One-Hand"),
    (14, "Off Hand"),
    (15, "Ranged"),
    (16, "Back"),
    (17, "Two-Hand"),
    (20, "Chest"),
    (21, "Main Hand"),
    (22, "Off Hand"),
    (23, "Held In Off-hand"),
    (25, "Thrown"),
    (26, "Ranged"),
    (28, "Relic"),
];
fn inv_type_slot(inv_type: u8) -> &'static str {
    INVENTORY_TYPE_SLOTS
        .iter()
        .find_map(|(id, name)| (*id == inv_type).then_some(*name))
        .unwrap_or("")
}
