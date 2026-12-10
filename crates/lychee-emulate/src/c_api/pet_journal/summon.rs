// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal/summon.rs, GPL-3.0-only).
use super::*;
pub(super) fn find_pet_id_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let name = String::from_stack(state, 1)?;
    let matched = {
        let sim = borrow_state(state)?;
        match_pet_name(&sim.gameplay.pets.entries, &name)
    };
    let Some((species, guid)) = matched else {
        return Ok(0);
    };
    state.push(Val::Num(f64::from(species)));
    let value = guid
        .as_deref()
        .map_or(Val::Nil, |guid| create_string(state, guid));
    state.push(value);
    Ok(2)
}

fn match_pet_name(pets: &[PetData], name: &str) -> Option<(u32, Option<String>)> {
    let owned = pets.iter().filter(|pet| pet.is_collected).find(|pet| {
        pet.custom_name
            .as_deref()
            .is_some_and(|custom| custom.eq_ignore_ascii_case(name))
            || pet.name.eq_ignore_ascii_case(name)
    });
    if let Some(pet) = owned {
        return Some((pet.species_id, Some(pet.pet_id.clone())));
    }
    pets.iter()
        .find(|pet| pet.name.eq_ignore_ascii_case(name))
        .map(|pet| (pet.species_id, None))
}

fn owns_pet(state: &LuaState, guid: &str) -> bool {
    super::find_pet_by_pet_id(state, guid).is_some_and(|pet| pet.is_collected)
}

pub(super) fn is_summonable(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let available = owns_pet(state, &guid);
    state.push(Val::Bool(available));
    Ok(1)
}

pub(super) fn summoned_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = borrow_state(state)?.gameplay.pets.summoned.clone();
    let value = guid
        .as_deref()
        .map_or(Val::Nil, |guid| create_string(state, guid));
    state.push(value);
    Ok(1)
}

pub(super) fn summon_pet(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    // INFERRED R88h231: the Retail Journal and dismiss slash command repeat the active GUID.
    let toggle_active = borrow_state(state)?.profile.source_family == crate::SourceFamily::Mainline;
    request_owned_pet(state, guid, toggle_active)?;
    Ok(0)
}

pub(super) fn request_owned_pet(
    state: &mut LuaState,
    guid: String,
    toggle_active: bool,
) -> LuaResult<bool> {
    if !owns_pet(state, &guid) {
        return Ok(false);
    }
    let dismiss = toggle_active
        && borrow_state(state)?.gameplay.pets.summoned.as_deref() == Some(guid.as_str());
    change_pet(state, if dismiss { None } else { Some(guid) })?;
    Ok(true)
}

pub(super) fn summon_random_pet(state: &mut LuaState) -> LuaResult<u32> {
    let favorites = Option::<bool>::from_stack(state, 1)?.unwrap_or(false);
    let candidates: Vec<_> = borrow_state(state)?
        .gameplay
        .pets
        .entries
        .iter()
        .filter(|pet| pet.is_collected && (!favorites || pet.is_favorite))
        .map(|pet| pet.pet_id.clone())
        .collect();
    if let Some(guid) = choose_random_pet(state, &candidates)? {
        change_pet(state, Some(guid))?;
    }
    Ok(0)
}

fn choose_random_pet(state: &mut LuaState, candidates: &[String]) -> LuaResult<Option<String>> {
    use crate::lua_api::methods::{call_function_state, table_get};
    if candidates.is_empty() {
        return Ok(None);
    }
    let math = table_get(state, Val::Table(state.global), "math");
    let random = table_get(state, math, "random");
    let result = call_function_state(state, random, &[Val::Num(candidates.len() as f64)])?;
    let Val::Num(index) = result else {
        return Ok(None);
    };
    Ok(candidates.get((index as usize).saturating_sub(1)).cloned())
}

pub(super) fn dismiss_pet(state: &mut LuaState) -> LuaResult<u32> {
    let guid = Option::<String>::from_stack(state, 1)?;
    let active = borrow_state(state)?.gameplay.pets.summoned.clone();
    if guid.is_none() || guid == active {
        change_pet(state, None)?;
    }
    Ok(0)
}

fn change_pet(state: &mut LuaState, next: Option<String>) -> LuaResult<()> {
    {
        let mut sim = borrow_state_mut(state)?;
        let active = &mut sim.gameplay.pets.summoned;
        if *active == next {
            return Ok(());
        }
        *active = next;
    }
    let companion_type = create_string(state, "CRITTER");
    crate::lua_api::frame::event(state, "COMPANION_UPDATE", &[companion_type])
}
