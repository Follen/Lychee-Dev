// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal/mutations.rs, GPL-3.0-only).
use super::*;
pub(super) fn owned_pet_mut<'a>(sim: &'a mut SimState, id: &str) -> Option<&'a mut PetData> {
    sim.gameplay
        .pets
        .entries
        .iter_mut()
        .find(|p| p.is_collected && p.pet_id == id)
}

pub(super) fn set_custom_name(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let name = String::from_stack(state, 2)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let Some(pet) = owned_pet_mut(&mut sim, &id) else {
            return Ok(0);
        };
        let new_name = (!name.is_empty()).then_some(name);
        let changed = pet.custom_name != new_name;
        pet.custom_name = new_name;
        changed
    };
    if changed {
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}

pub(super) fn set_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let favorite = favorite_flag(state)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let Some(pet) = owned_pet_mut(&mut sim, &id) else {
            return Ok(0);
        };
        let changed = pet.is_favorite != favorite;
        pet.is_favorite = favorite;
        changed
    };
    if changed {
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}

fn favorite_flag(state: &LuaState) -> LuaResult<bool> {
    match stack_val(state, 2) {
        Val::Num(0.0) => Ok(false),
        Val::Num(1.0) => Ok(true),
        Val::Bool(value) => Ok(value),
        _ => Err(lychee_lua_vm::runtime_error(
            "SetFavorite expects 0, 1 or a boolean",
        )),
    }
}

pub(super) fn is_favorite(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let favorite =
        super::find_pet_by_pet_id(state, &id).is_some_and(|p| p.is_collected && p.is_favorite);
    favorite.into_stack(state)
}

pub(super) fn has_favorites(state: &mut LuaState) -> LuaResult<u32> {
    let favorite = borrow_state(state)?
        .gameplay
        .pets
        .entries
        .iter()
        .any(|p| p.is_collected && p.is_favorite);
    favorite.into_stack(state)
}

fn filter_slot(state: &LuaState) -> LuaResult<Option<usize>> {
    let index = u32::from_stack(state, 1)? as usize;
    Ok(index.checked_sub(1).filter(|&index| index < 4))
}

pub(super) fn is_filter_checked(state: &mut LuaState) -> LuaResult<u32> {
    let sim = borrow_state(state)?;
    let selected = filter_slot(state)?.is_some_and(|i| sim.gameplay.pets.filters.collection[i]);
    drop(sim);
    selected.into_stack(state)
}

pub(super) fn set_filter(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = filter_slot(state)? else {
        return Ok(0);
    };
    let selected = bool::from_stack(state, 2)?;
    let changed = {
        let mut sim = borrow_state_mut(state)?;
        let flags = &mut sim.gameplay.pets.filters.collection;
        let changed = flags[index] != selected;
        flags[index] = selected;
        changed
    };
    if changed {
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}

pub(super) fn reset_filters(state: &mut LuaState) -> LuaResult<u32> {
    borrow_state_mut(state)?.gameplay.pets.filters = PetFilters::default();
    crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    Ok(0)
}

pub(super) fn uses_default_filters(state: &mut LuaState) -> LuaResult<u32> {
    let default = borrow_state(state)?.gameplay.pets.filters == PetFilters::default();
    default.into_stack(state)
}

pub(super) fn selected(flags: &[bool], index: i32) -> bool {
    index
        .checked_sub(1)
        .and_then(|i| flags.get(i as usize))
        .copied()
        .unwrap_or(false)
}

pub(super) fn is_family(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let value = selected(&borrow_state(state)?.gameplay.pets.filters.families, index);
    value.into_stack(state)
}

pub(super) fn is_source(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let value = selected(&borrow_state(state)?.gameplay.pets.filters.sources, index);
    value.into_stack(state)
}

fn update_filter_group(state: &mut LuaState, family: bool, all: bool) -> LuaResult<u32> {
    let index = if all {
        None
    } else {
        Some(i32::from_stack(state, 1)?)
    };
    let checked = bool::from_stack(state, if all { 1 } else { 2 })?;
    {
        let mut sim = borrow_state_mut(state)?;
        let filters = &mut sim.gameplay.pets.filters;
        let flags = if family {
            &mut filters.families
        } else {
            &mut filters.sources
        };
        match index {
            None => flags.fill(checked),
            Some(index) => {
                if let Some(flag) = index.checked_sub(1).and_then(|i| flags.get_mut(i as usize)) {
                    *flag = checked;
                }
            }
        }
    }
    crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    Ok(0)
}

pub(super) fn set_family(state: &mut LuaState) -> LuaResult<u32> {
    update_filter_group(state, true, false)
}

pub(super) fn set_source(state: &mut LuaState) -> LuaResult<u32> {
    update_filter_group(state, false, false)
}

pub(super) fn set_all_families(state: &mut LuaState) -> LuaResult<u32> {
    update_filter_group(state, true, true)
}

pub(super) fn set_all_sources(state: &mut LuaState) -> LuaResult<u32> {
    update_filter_group(state, false, true)
}

pub(super) fn get_sort(state: &mut LuaState) -> LuaResult<u32> {
    let parameter = borrow_state(state)?.gameplay.pets.sort_parameter;
    parameter.into_stack(state)
}

pub(super) fn set_sort(state: &mut LuaState) -> LuaResult<u32> {
    let parameter = i32::from_stack(state, 1)?;
    if (0..=4).contains(&parameter) {
        borrow_state_mut(state)?.gameplay.pets.sort_parameter = parameter;
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}
