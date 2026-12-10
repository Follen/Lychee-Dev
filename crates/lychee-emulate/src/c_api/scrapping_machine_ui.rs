// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_scrapping_machine.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct ScrappingSelection {
    pub spell_id: u32,
    pub eligible: BTreeSet<u32>,
    pub slots: BTreeMap<u32, (i32, i32, u32)>,
    pub active: Option<u32>,
}

fn changed(state: &mut LuaState) -> LuaResult<u32> {
    event(state, "SCRAPPING_MACHINE_PENDING_ITEM_CHANGED", &[])?;
    Ok(0)
}

fn remove_all(state: &mut LuaState) -> LuaResult<u32> {
    let had_items = {
        let mut sim = sim_mut(state)?;
        let selection = &mut sim.gameplay.scrapping_selection;
        let had_items = !selection.slots.is_empty();
        selection.slots.clear();
        selection.active = None;
        had_items
    };
    if had_items { changed(state) } else { Ok(0) }
}

fn has_scrappable_items(state: &mut LuaState) -> LuaResult<u32> {
    let has = !sim(state)?.gameplay.scrapping_selection.slots.is_empty();
    state.push(Val::Bool(has));
    Ok(1)
}

fn pending_item_location(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let location = sim(state)?
        .gameplay
        .scrapping_selection
        .slots
        .get(&index)
        .copied();
    if let Some((bag, slot, _)) = location {
        let location = crate::lua_api::methods::create_table_with_fields(
            state,
            &[
                ("bagID", Val::Num(bag.into())),
                ("slotIndex", Val::Num(slot.into())),
            ],
        );
        state.push(location);
        Ok(1)
    } else {
        Ok(0)
    }
}

fn machine_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = sim(state)?.gameplay.scrapping_machine_name.clone();
    let value = create_string(state, &name);
    state.push(value);
    Ok(1)
}

fn get_spell(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?.gameplay.scrapping_selection.spell_id;
    state.push(Val::Num(id.into()));
    Ok(1)
}

fn remove_slot(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    remove_index(state, index)
}

fn remove_index(state: &mut LuaState, index: u32) -> LuaResult<u32> {
    let removed = {
        let mut sim = sim_mut(state)?;
        let selection = &mut sim.gameplay.scrapping_selection;
        let removed = selection.slots.remove(&index).is_some();
        if selection.active == Some(index) {
            selection.active = selection.slots.keys().next().copied();
        }
        removed
    };
    if removed {
        event(
            state,
            "SCRAPPING_MACHINE_ITEM_REMOVED",
            &[Val::Num(index.into())],
        )?;
        changed(state)
    } else {
        Ok(0)
    }
}

fn scrap_items(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    let selection = &mut sim.gameplay.scrapping_selection;
    if selection.active.is_none() {
        selection.active = selection.slots.keys().next().copied();
    }
    Ok(0)
}

fn remove_current(state: &mut LuaState) -> LuaResult<u32> {
    let index = sim(state)?.gameplay.scrapping_selection.active;
    if let Some(index) = index {
        remove_index(state, index)
    } else {
        Ok(0)
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ScrappingMachineUI",
        &[
            ("CloseScrappingMachine", remove_all),
            ("RemoveAllScrapItems", remove_all),
            ("HasScrappableItems", has_scrappable_items),
            ("GetScrappingMachineName", machine_name),
            (
                "GetCurrentPendingScrapItemLocationByIndex",
                pending_item_location,
            ),
            ("GetScrapSpellID", get_spell),
            ("RemoveItemToScrap", remove_slot),
            ("ScrapItems", scrap_items),
            ("RemoveCurrentScrappingItem", remove_current),
        ],
    )
}
