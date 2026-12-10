// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal/mutations.rs, GPL-3.0-only).
use super::*;
const LOADOUT_SIZE: usize = 3;
#[derive(Clone)]
pub struct LoadoutPet {
    pub id: String,
    pub abilities: [u32; 3],
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_PetJournal",
        &[
            ("SetPetLoadOutInfo", set_loadout),
            ("GetPetLoadOutInfo", get_loadout),
            ("SetAbility", set_ability),
            ("GetPetTeamAverageLevel", team_average_level),
            ("PetIsSlotted", is_slotted),
            ("ReleasePetByID", release_pet),
        ],
    )
}
fn loadout_slot(state: &LuaState) -> LuaResult<Option<usize>> {
    let slot = u32::from_stack(state, 1)? as usize;
    Ok(slot.checked_sub(1).filter(|&slot| slot < LOADOUT_SIZE))
}

fn set_loadout(state: &mut LuaState) -> LuaResult<u32> {
    let Some(slot) = loadout_slot(state)? else {
        return Ok(0);
    };
    let id = String::from_stack(state, 2)?;
    let Some(pet) = super::find_pet_by_pet_id(state, &id).filter(|p| p.is_collected) else {
        return Ok(0);
    };
    if pet.quality <= 0 {
        return Ok(0);
    }
    let mut sim = borrow_state_mut(state)?;
    let catalog = super::abilities::catalog(&sim);
    let rows = catalog
        .as_ref()
        .and_then(|c| c.species.get(&pet.species_id));
    let loadout = &mut sim.gameplay.pets.loadout;
    if let Some(previous) = loadout
        .iter()
        .position(|p| p.as_ref().is_some_and(|p| p.id == id))
    {
        loadout.swap(slot, previous);
    } else {
        loadout[slot] = Some(LoadoutPet {
            id,
            abilities: std::array::from_fn(|i| {
                rows.and_then(|list| list.get(i)).map_or(0, |&(id, _)| id)
            }),
        });
    }
    drop(sim);
    crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    Ok(0)
}

fn set_ability(state: &mut LuaState) -> LuaResult<u32> {
    let Some(slot) = loadout_slot(state)? else {
        return Ok(0);
    };
    let Some(index) = (u32::from_stack(state, 2)? as usize).checked_sub(1) else {
        return Ok(0);
    };
    let ability = u32::from_stack(state, 3)?;
    if set_unlocked_ability(&mut *borrow_state_mut(state)?, slot, index, ability).is_some() {
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}

fn set_unlocked_ability(sim: &mut SimState, slot: usize, index: usize, ability: u32) -> Option<()> {
    let catalog = super::abilities::catalog(sim)?;
    let loadout = sim.gameplay.pets.loadout[slot].as_mut()?;
    let selected = loadout.abilities.get_mut(index)?;
    if *selected == ability {
        return None;
    }
    let pet = sim
        .gameplay
        .pets
        .entries
        .iter()
        .find(|pet| pet.is_collected && pet.pet_id == loadout.id)?;
    let level = u32::try_from(pet.level).ok()?;
    if !catalog.species.get(&pet.species_id).is_some_and(|rows| {
        [index, index + 3]
            .into_iter()
            .filter_map(|i| rows.get(i))
            .any(|&(id, required)| id == ability && required <= level)
    }) {
        return None;
    }
    *selected = ability;
    Some(())
}

fn get_loadout(state: &mut LuaState) -> LuaResult<u32> {
    let pet = {
        let sim = borrow_state(state)?;
        loadout_slot(state)?.and_then(|slot| sim.gameplay.pets.loadout[slot].clone())
    };
    let (id, abilities) = match pet {
        Some(pet) => (create_string(state, &pet.id), pet.abilities),
        None => (Val::Nil, [0; 3]),
    };
    state.push(id);
    for ability in abilities {
        state.push(Val::Num(f64::from(ability)));
    }
    state.push(Val::Bool(false));
    Ok(5)
}

fn team_average_level(state: &mut LuaState) -> LuaResult<u32> {
    let (total, count) = {
        let sim = borrow_state(state)?;
        sim.gameplay
            .pets
            .loadout
            .iter()
            .flatten()
            .filter_map(|slot| {
                sim.gameplay
                    .pets
                    .entries
                    .iter()
                    .find(|p| p.is_collected && p.pet_id == slot.id)
            })
            .fold((0.0, 0), |(sum, count), p| {
                (sum + f64::from(p.level), count + 1)
            })
    };
    state.push(if count == 0 {
        Val::Nil
    } else {
        Val::Num(total / f64::from(count))
    });
    Ok(1)
}

fn is_slotted(state: &mut LuaState) -> LuaResult<u32> {
    let id = String::from_stack(state, 1)?;
    let slotted = borrow_state(state)?
        .gameplay
        .pets
        .loadout
        .iter()
        .flatten()
        .any(|p| p.id == id);
    slotted.into_stack(state)
}

fn release_pet(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let released = {
        let mut sim = borrow_state_mut(state)?;
        release_owned_pet(&mut sim, &guid)
    };
    if released {
        crate::lua_api::frame::event(state, "PET_JOURNAL_LIST_UPDATE", &[])?;
    }
    Ok(0)
}

fn release_owned_pet(sim: &mut SimState, guid: &str) -> bool {
    if sim
        .gameplay
        .pets
        .loadout
        .iter()
        .flatten()
        .any(|pet| pet.id == guid)
    {
        return false;
    }
    let Some(pet) = super::mutations::owned_pet_mut(sim, guid).filter(|pet| pet.release_allowed)
    else {
        return false;
    };
    pet.is_collected = false;
    pet.pet_id.clear();
    pet.is_favorite = false;
    pet.custom_name = None;
    pet.release_allowed = false;
    sim.gameplay.pets.retired_ids.insert(guid.into());
    if sim.gameplay.pets.summoned.as_deref() == Some(guid) {
        sim.gameplay.pets.summoned = None;
    }
    true
}
