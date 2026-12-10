// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/item_spell/c_equipment_set.rs, GPL-3.0-only).
use crate::{
    SimState,
    bridge::{FromStack, stack_val},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use std::collections::{BTreeMap, HashMap, HashSet};
#[derive(Debug, Clone)]
pub struct EquipmentSet {
    /// Stable id assigned by `CreateEquipmentSet` and used as the
    /// `setID` return of `GetEquipmentSetInfo` and the argument to
    /// every `*EquipmentSet*` call. 1-based, monotonically increasing
    /// per `EquipmentManagerState.next_id`.
    pub id: i32,
    pub name: String,
    /// Texture path supplied to `CreateEquipmentSet` / `ModifyEquipmentSet`
    /// (e.g. `Interface\\Icons\\INV_Misc_QuestionMark`). Stored as the
    /// raw input string so we can return it verbatim — `SetTexture`
    /// accepts both string paths and numeric file ids.
    pub icon: String,
    /// 1-based talent spec index assigned via
    /// `AssignSpecToEquipmentSet`; `None` when unassigned.
    pub spec_index: Option<i32>,
    /// Inventory slot ids whose contents should be preserved on save
    /// (`IgnoreSlotForSave`). Stored on the set itself so the saved
    /// mask survives across selections — the global "pending save"
    /// scratch lives separately on `EquipmentManagerState`.
    pub ignored_slots: HashSet<i32>,
    /// Inventory-slot → packed item location for items captured by
    /// `SaveEquipmentSet`. Empty for freshly-created sets that
    /// haven't snapshotted yet.
    pub item_locations: HashMap<i32, i64>,
    /// Inventory-slot → item id snapshot consumed by `GetItemIDs`.
    pub item_ids: HashMap<i32, u32>,
}
#[derive(Debug, Default)]
pub struct EquipmentManagerState {
    pub sets: Vec<EquipmentSet>,
    /// Explicit item-ID observations, shared by saved copies of the same ID.
    /// Absence is unknown, not an implicit unlocked observation.
    pub item_lock_observations: HashMap<u32, bool>,
    /// Next id handed out by `CreateEquipmentSet`. Starts at 1.
    pub next_id: i32,
    /// Slots flagged via `IgnoreSlotForSave` for the *next* save. The
    /// EquipmentManager pane primes this from the selected set's
    /// stored mask via `IgnoreSlotsForSet`, then `SaveEquipmentSet`
    /// folds it back onto the set.
    pub ignored_slots_pending_save: HashSet<i32>,
    /// Last set id passed to `UseEquipmentSet`. Drives the
    /// `isEquipped` flag on `GetEquipmentSetInfo`.
    pub last_used_set_id: Option<i32>,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if crate::lua_api::methods::borrow_state(state)?
        .profile
        .source_family
        .is_classic_family()
    {
        use lychee_lua_vm::LuaApiMut;
        state.set_global_val("MAX_EQUIPMENT_SETS_PER_PLAYER", Val::Num(10.))?;
    }
    c_ns!(state, "C_EquipmentSet", {
        "CanUseEquipmentSets" => sim_const!(true),
        "CreateEquipmentSet" => c_create_equipment_set,
        "DeleteEquipmentSet" => c_delete_equipment_set,
        "ModifyEquipmentSet" => c_modify_equipment_set,
        "SaveEquipmentSet" => c_save_equipment_set,
        "UseEquipmentSet" => lua_get!(|state, set_id: i32| use_equipment_set_by_id(state, set_id)?),
        "PickupEquipmentSet" => c_pickup_equipment_set,
        "GetEquipmentSetID" => c_get_equipment_set_id,
        "GetEquipmentSetIDs" => c_get_equipment_set_ids,
        "GetNumEquipmentSets" => sim_get!(|h| h.gameplay.equipment_manager.sets.len() as f64),
        "GetEquipmentSetInfo" => c_get_equipment_set_info,
        "GetEquipmentSetAssignedSpec" => c_get_equipment_set_assigned_spec,
        "GetEquipmentSetForSpec" => c_get_equipment_set_for_spec,
        "AssignSpecToEquipmentSet" => c_assign_spec_to_equipment_set,
        "UnassignEquipmentSetSpec" => c_unassign_equipment_set_spec,
        "GetIgnoredSlots" => |state| slot_table(state, |set| {
            set.ignored_slots.clone().into_iter().map(|slot| (slot, Val::Bool(true)))
        }),
        "GetItemIDs" => |state| slot_table(state, |set| {
            set.item_ids.clone().into_iter().map(|(slot, id)| (slot, Val::Num(f64::from(id))))
        }),
        "GetItemLocations" => |state| slot_table(state, |set| {
            set.item_locations.clone().into_iter().map(|(slot, location)| (slot, Val::Num(location as f64)))
        }),
        "IgnoreSlotForSave" => sim_set!(|h, slot: i32| {
            h.gameplay
                .equipment_manager
                .ignored_slots_pending_save
                .insert(slot)
        }),
        "UnignoreSlotForSave" => sim_set!(|h, slot: i32| {
            h.gameplay
                .equipment_manager
                .ignored_slots_pending_save
                .remove(&slot)
        }),
        "IsSlotIgnoredForSave" => lua_get!(|state, slot: i32| is_slot_pending_save_ignored(state, slot)?),
        "ClearIgnoredSlotsForSave" => sim_set!(|h| {
            h.gameplay
                .equipment_manager
                .ignored_slots_pending_save
                .clear()
        }),
        "EquipmentSetContainsLockedItems" => sim_get!(|h, set_id: i32| {
            observed_set_contains_locked_items(&h.gameplay.equipment_manager, set_id)?
        }),
    })
}
const EQUIPMENT_SETS_CHANGED: &str = "EQUIPMENT_SETS_CHANGED";
const EQUIPMENT_SWAP_PENDING: &str = "EQUIPMENT_SWAP_PENDING";
const EQUIPMENT_SWAP_FINISHED: &str = "EQUIPMENT_SWAP_FINISHED";

struct EquipmentSetInfo {
    name: String,
    icon: String,
    id: i32,
    is_equipped: bool,
    num_items: i32,
    num_ignored: i32,
    num_equipped: i32,
    num_in_inventory: i32,
    num_lost: i32,
}
fn val_to_optional_string(state: &LuaState, val: Val) -> Option<String> {
    match val {
        Val::Nil => None,
        Val::Str(_) => val_to_string(state, val),
        Val::Num(n) => Some(format!("{}", n as i64)),
        _ => None,
    }
}

fn c_create_equipment_set(state: &mut LuaState) -> LuaResult<u32> {
    let name = match val_to_string(state, stack_val(state, 1)) {
        Some(n) if !n.is_empty() => n,
        _ => return Ok(0),
    };
    let icon = val_to_optional_string(state, stack_val(state, 2)).unwrap_or_default();
    {
        let mut sim = borrow_state_mut(state)?;
        if sim
            .gameplay
            .equipment_manager
            .sets
            .iter()
            .any(|set| set.name == name)
        {
            return Ok(0);
        }
        create_saved_set(&mut sim, name, icon);
    }
    fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    Ok(0)
}

fn create_saved_set(sim: &mut SimState, name: String, icon: String) {
    let saved = snapshot_equipped_items(sim);
    sim.gameplay.equipment_manager.next_id += 1;
    let id = sim.gameplay.equipment_manager.next_id;
    sim.gameplay.equipment_manager.sets.push(EquipmentSet {
        id,
        name,
        icon,
        spec_index: None,
        ignored_slots: HashSet::new(),
        item_locations: saved.keys().map(|slot| (*slot, i64::from(*slot))).collect(),
        item_ids: saved,
    });
}

fn c_modify_equipment_set(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let new_name = match val_to_string(state, stack_val(state, 2)) {
        Some(n) if !n.is_empty() => n,
        _ => return Ok(0),
    };
    let new_icon = val_to_optional_string(state, stack_val(state, 3));
    let mut changed = false;
    {
        let mut sim = borrow_state_mut(state)?;
        if let Some(set) = sim
            .gameplay
            .equipment_manager
            .sets
            .iter_mut()
            .find(|s| s.id == set_id)
        {
            set.name = new_name;
            if let Some(icon) = new_icon {
                set.icon = icon;
            }
            changed = true;
        }
    }
    if changed {
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(0)
}

fn c_delete_equipment_set(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let mut removed = false;
    {
        let mut sim = borrow_state_mut(state)?;
        let before = sim.gameplay.equipment_manager.sets.len();
        sim.gameplay
            .equipment_manager
            .sets
            .retain(|s| s.id != set_id);
        if sim.gameplay.equipment_manager.sets.len() != before {
            removed = true;
            if sim.gameplay.equipment_manager.last_used_set_id == Some(set_id) {
                sim.gameplay.equipment_manager.last_used_set_id = None;
            }
        }
    }
    if removed {
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(0)
}

fn c_save_equipment_set(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let icon = val_to_optional_string(state, stack_val(state, 2));
    let changed = update_saved_set(&mut *borrow_state_mut(state)?, set_id, icon);
    if changed {
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(0)
}

fn update_saved_set(sim: &mut SimState, id: i32, icon: Option<String>) -> bool {
    let saved = snapshot_equipped_items(sim);
    let pending_ignored = sim
        .gameplay
        .equipment_manager
        .ignored_slots_pending_save
        .clone();
    let Some(set) = sim
        .gameplay
        .equipment_manager
        .sets
        .iter_mut()
        .find(|set| set.id == id)
    else {
        return false;
    };
    set.item_locations = saved.keys().map(|slot| (*slot, i64::from(*slot))).collect();
    set.item_ids = saved;
    set.ignored_slots = pending_ignored;
    if let Some(icon) = icon {
        set.icon = icon;
    }
    true
}

pub(crate) fn use_equipment_set_by_id(state: &mut LuaState, set_id: i32) -> LuaResult<bool> {
    let exists = apply_equipment_set(state, set_id)?;
    if exists {
        fire_event(state, EQUIPMENT_SWAP_PENDING, Vec::new())?;
        fire_event(
            state,
            EQUIPMENT_SWAP_FINISHED,
            vec![Val::Bool(true), Val::Num(set_id as f64)],
        )?;
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(exists)
}

fn c_get_equipment_set_id(state: &mut LuaState) -> LuaResult<u32> {
    let name = some_or_return!(val_to_string(state, stack_val(state, 1)), Ok(0));
    let id = borrow_state(state)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.id);
    match id {
        Some(id) => {
            lua_values!(state, Val::Num(id as f64))
        }
        None => Ok(0),
    }
}

fn c_get_equipment_set_ids(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<i32> = borrow_state(state)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .map(|s| s.id)
        .collect();
    lua_values!(
        state,
        lua_array!(state, id in ids.iter() => Val::Num(*id as f64))
    )
}

fn c_get_equipment_set_info(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let info = some_or_return!(find_equipment_set_info(state, set_id)?, Ok(0));
    push_equipment_set_info(state, &info);
    Ok(9)
}

fn find_equipment_set_info(state: &LuaState, set_id: i32) -> LuaResult<Option<EquipmentSetInfo>> {
    let sim = borrow_state(state)?;
    Ok(sim
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|s| s.id == set_id)
        .map(|set| equipment_info(&sim, set)))
}

fn push_equipment_set_info(state: &mut LuaState, info: &EquipmentSetInfo) {
    let name_val = create_string(state, &info.name);
    state.push(name_val);
    if let Ok(parsed) = info.icon.parse::<i64>() {
        state.push(Val::Num(parsed as f64));
    } else if info.icon.is_empty() {
        state.push(Val::Num(0.0));
    } else {
        let icon_val = create_string(state, &info.icon);
        state.push(icon_val);
    }
    state.push(Val::Num(info.id as f64));
    state.push(Val::Bool(info.is_equipped));
    state.push(Val::Num(info.num_items as f64));
    state.push(Val::Num(info.num_equipped as f64));
    state.push(Val::Num(info.num_in_inventory as f64));
    state.push(Val::Num(info.num_lost as f64));
    state.push(Val::Num(info.num_ignored as f64));
}

fn c_get_equipment_set_assigned_spec(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let spec = borrow_state(state)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|s| s.id == set_id)
        .and_then(|s| s.spec_index);
    match spec {
        Some(idx) => {
            lua_values!(state, Val::Num(idx as f64))
        }
        None => Ok(0),
    }
}

fn c_get_equipment_set_for_spec(state: &mut LuaState) -> LuaResult<u32> {
    let spec_index = i32::from_stack(state, 1)?;
    let id = borrow_state(state)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|s| s.spec_index == Some(spec_index))
        .map(|s| s.id);
    match id {
        Some(id) => {
            lua_values!(state, Val::Num(id as f64))
        }
        None => Ok(0),
    }
}

fn c_assign_spec_to_equipment_set(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let spec_index = i32::from_stack(state, 2)?;
    let mut changed = false;
    {
        let mut sim = borrow_state_mut(state)?;
        // Each spec can only own one set — clear conflicts first.
        for s in sim.gameplay.equipment_manager.sets.iter_mut() {
            if s.id != set_id && s.spec_index == Some(spec_index) {
                s.spec_index = None;
                changed = true;
            }
        }
        if let Some(set) = sim
            .gameplay
            .equipment_manager
            .sets
            .iter_mut()
            .find(|s| s.id == set_id)
            && set.spec_index != Some(spec_index)
        {
            set.spec_index = Some(spec_index);
            changed = true;
        }
    }
    if changed {
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(0)
}

fn c_unassign_equipment_set_spec(state: &mut LuaState) -> LuaResult<u32> {
    let set_id = i32::from_stack(state, 1)?;
    let mut changed = false;
    {
        let mut sim = borrow_state_mut(state)?;
        if let Some(set) = sim
            .gameplay
            .equipment_manager
            .sets
            .iter_mut()
            .find(|s| s.id == set_id)
            && set.spec_index.take().is_some()
        {
            changed = true;
        }
    }
    if changed {
        fire_event(state, EQUIPMENT_SETS_CHANGED, Vec::new())?;
    }
    Ok(0)
}

fn slot_table<I>(state: &mut LuaState, entries: impl FnOnce(&EquipmentSet) -> I) -> LuaResult<u32>
where
    I: IntoIterator<Item = (i32, Val)>,
{
    let id = i32::from_stack(state, 1)?;
    let rows = {
        let sim = borrow_state(state)?;
        let sets = &sim.gameplay.equipment_manager.sets;
        let Some(set) = sets.iter().find(|set| set.id == id) else {
            return Ok(0);
        };
        entries(set)
    };
    let table = create_table(state);
    for (slot, value) in rows {
        super::set_table_array(state, table, i64::from(slot), value);
    }
    lua_values!(state, table)
}

fn is_slot_pending_save_ignored(state: &LuaState, slot: i32) -> LuaResult<bool> {
    Ok(borrow_state(state)?
        .gameplay
        .equipment_manager
        .ignored_slots_pending_save
        .contains(&slot))
}

fn snapshot_equipped_items(sim: &SimState) -> HashMap<i32, u32> {
    sim.equipment
        .get("player")
        .into_iter()
        .flatten()
        .map(|(slot, item)| (*slot as i32, *item))
        .collect()
}
fn fire_event(s: &mut LuaState, name: &str, args: Vec<Val>) -> LuaResult<()> {
    crate::lua_api::frame::event(s, name, &args)
}
fn c_pickup_equipment_set(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    if borrow_state(s)?
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .any(|set| set.id == id)
    {
        use crate::lua_api::globals::cursor::{Cursor, place};
        place(s, Some(Cursor::EquipmentSet(id)))?;
    }
    Ok(0)
}
fn equipment_info(sim: &SimState, set: &EquipmentSet) -> EquipmentSetInfo {
    let current = sim.equipment.get("player");
    let mut equipped = 0;
    let mut available = 0;
    let mut owned = BTreeMap::<u32, u32>::new();
    for &id in current.into_iter().flatten().map(|(_, id)| id) {
        *owned.entry(id).or_default() += 1;
    }
    for (id, count) in sim
        .bags
        .iter()
        .filter(|(bag, _)| (0..=4).contains(*bag))
        .flat_map(|(_, slots)| slots.iter().flatten())
    {
        *owned.entry(*id).or_default() += *count;
    }
    let items = set
        .item_ids
        .iter()
        .filter(|(slot, _)| !set.ignored_slots.contains(slot));
    let num_items = items.clone().count() as i32;
    for (&slot, &id) in items {
        if current.and_then(|c| c.get(&(slot as u32))) == Some(&id) {
            equipped += 1;
        }
        if let Some(count) = owned.get_mut(&id).filter(|n| **n > 0) {
            *count -= 1;
            available += 1;
        }
    }
    let exact = equipped == num_items
        && current.into_iter().flatten().all(|(s, _)| {
            set.item_ids.contains_key(&(*s as i32)) || set.ignored_slots.contains(&(*s as i32))
        });
    EquipmentSetInfo {
        name: set.name.clone(),
        icon: set.icon.clone(),
        id: set.id,
        is_equipped: exact,
        num_items,
        num_ignored: set.ignored_slots.len() as i32,
        num_equipped: equipped,
        num_in_inventory: available - equipped,
        num_lost: num_items - available,
    }
}
fn apply_equipment_set(state: &mut LuaState, id: i32) -> LuaResult<bool> {
    let mut s = borrow_state_mut(state)?;
    let Some(set) = s
        .gameplay
        .equipment_manager
        .sets
        .iter()
        .find(|set| set.id == id)
        .cloned()
    else {
        return Ok(false);
    };
    if s.world.in_combat {
        return Ok(false);
    }
    let mut equipment = s.equipment.get("player").cloned().unwrap_or_default();
    let mut bags = s.bags.clone();
    let mut removed = BTreeMap::<u32, u32>::new();
    equipment.retain(|&slot, item| {
        let slot = slot as i32;
        if set.ignored_slots.contains(&slot) || set.item_ids.get(&slot) == Some(item) {
            true
        } else {
            *removed.entry(*item).or_default() += 1;
            false
        }
    });
    for (&slot, &item) in &set.item_ids {
        if set.ignored_slots.contains(&slot) || equipment.contains_key(&(slot as u32)) {
            continue;
        }
        if let Some(count) = removed.get_mut(&item).filter(|x| **x > 0) {
            *count -= 1;
        } else {
            let Some(cell) = bags
                .iter_mut()
                .filter(|(bag, _)| (0..=4).contains(*bag))
                .flat_map(|(_, cells)| cells.iter_mut())
                .find(|c| c.is_some_and(|(id, n)| id == item && n > 0))
            else {
                return Ok(false);
            };
            *cell = cell.and_then(|(id, n)| (n > 1).then(|| (id, n - 1)));
        }
        equipment.insert(slot as u32, item);
    }
    let mut empty = bags
        .iter_mut()
        .filter(|(bag, _)| (0..=4).contains(*bag))
        .flat_map(|(_, cells)| cells.iter_mut())
        .filter(|c| c.is_none());
    for (id, count) in removed {
        for _ in 0..count {
            let Some(cell) = empty.next() else {
                return Ok(false);
            };
            *cell = Some((id, 1));
        }
    }
    s.bags = bags;
    s.equipment.insert("player".into(), equipment);
    s.gameplay.equipment_manager.last_used_set_id = Some(id);
    Ok(true)
}
fn observed_set_contains_locked_items(
    manager: &EquipmentManagerState,
    set_id: i32,
) -> LuaResult<bool> {
    let set = manager.sets.iter().find(|set| set.id == set_id).ok_or_else(|| {
        lychee_lua_vm::runtime_error(format!(
            "native-unknown: C_EquipmentSet.EquipmentSetContainsLockedItems has no saved set for ID {set_id}; native unknown-set policy is not established"
        ))
    })?;
    set.item_ids.values().try_fold(false, |has_locked, item_id| {
        let locked = manager.item_lock_observations.get(item_id).ok_or_else(|| {
            lychee_lua_vm::runtime_error(format!(
                "native-unknown: C_EquipmentSet.EquipmentSetContainsLockedItems has no supplied lock observation for saved item ID {item_id} in set {set_id}"
            ))
        })?;
        Ok(has_locked || *locked)
    })
}
