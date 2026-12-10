// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_housing, GPL-3.0-only).
use super::{
    HousingCatalogEntryID,
    input::{read_entry_id, read_public_integer, read_selector, read_variant_id},
    snapshot,
};
use crate::{bridge::FromStack, lua_api::methods::borrow_state};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
pub(super) fn destroyable_instance_count(state: &mut LuaState) -> LuaResult<u32> {
    let selector = read_selector(state)?;
    let id = read_variant_id(state, selector)?;
    let count = borrow_state(state)?
        .gameplay
        .housing
        .catalog
        .variants
        .get(&id)
        .map_or(0, |record| record.destroyable_instance_count);
    state.push(Val::Num(f64::from(count)));
    Ok(1)
}

pub(super) fn entry_info_by_item(state: &mut LuaState) -> LuaResult<u32> {
    let selector = Val::from_stack(state, 1)?;
    // Inspect only public scalars. The shared parser never receives a secret value.
    if !matches!(selector, Val::Num(_) | Val::Str(_)) {
        return Err(lychee_lua_vm::runtime_error(
            "housing catalog item selector must be a public number or string; secret access is not modeled",
        ));
    }
    let Some(item_id) =
        crate::c_api::item::item_id(state).and_then(|item_id| i32::try_from(item_id).ok())
    else {
        // Item names have no resolver; catalog display names are not item names.
        state.push(Val::Nil);
        return Ok(1);
    };
    let id = {
        let sim = borrow_state(state)?;
        let mut matches = sim
            .gameplay
            .housing
            .catalog
            .entries
            .iter()
            .filter(|(_, record)| record.item_id == Some(item_id));
        let id = matches.next().map(|(id, _)| *id);
        // No native winner is known: reject ambiguous input, not a hash-order winner.
        if matches.next().is_some() {
            return Err(lychee_lua_vm::runtime_error(
                "ambiguous explicit housing catalog item ID",
            ));
        }
        id
    };
    match id {
        Some(id) => push_entry_info(state, id),
        None => {
            state.push(Val::Nil);
            Ok(1)
        }
    }
}

pub(super) fn entry_info_by_record_id(state: &mut LuaState) -> LuaResult<u32> {
    let entry_type = read_public_integer(Val::from_stack(state, 1)?, "entryType")?;
    let record_id = read_public_integer(Val::from_stack(state, 2)?, "recordID")?;
    push_entry_info(
        state,
        HousingCatalogEntryID {
            record_id,
            entry_type,
        },
    )
}

pub(super) fn entry_info(state: &mut LuaState) -> LuaResult<u32> {
    let selector = read_selector(state)?;
    let id = read_entry_id(state, selector)?;
    push_entry_info(state, id)
}

fn push_entry_info(state: &mut LuaState, id: HousingCatalogEntryID) -> LuaResult<u32> {
    let (record, presentation) = {
        let sim = borrow_state(state)?;
        let catalog = &sim.gameplay.housing.catalog;
        (
            catalog.entries.get(&id).cloned(),
            catalog.presentations.get(&id).cloned(),
        )
    };
    match record {
        Some(record) => {
            let row = snapshot::push_entry(state, &id, &record);
            if let Some(presentation) = &presentation {
                snapshot::add_entry_presentation(state, row, presentation);
            }
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn variant_info(state: &mut LuaState) -> LuaResult<u32> {
    let selector = read_selector(state)?;
    let id = read_variant_id(state, selector)?;
    let record = borrow_state(state)?
        .gameplay
        .housing
        .catalog
        .variants
        .get(&id)
        .cloned();
    match record {
        Some(record) => {
            snapshot::push_variant(state, &(id, record));
        }
        None => state.push(Val::Nil),
    }
    Ok(1)
}

pub(super) fn variant_infos(state: &mut LuaState) -> LuaResult<u32> {
    let selector = read_selector(state)?;
    let entry = read_entry_id(state, selector)?;
    let records: Vec<_> = borrow_state(state)?
        .gameplay
        .housing
        .catalog
        .variants
        .iter()
        .filter(|(id, _)| id.record_id == entry.record_id && id.entry_type == entry.entry_type)
        .map(|(id, record)| (*id, record.clone()))
        .collect();
    snapshot::push_variants(state, &records);
    Ok(1)
}
