// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/font_strings_collection/pet_journal.rs, GPL-3.0-only).
use super::*;
const DEFAULT_PET_CARD_MODEL_SCENE_ID: i32 = 596;
const DEFAULT_PET_LOADOUT_MODEL_SCENE_ID: i32 = 596;
pub(super) fn pet_get_num_pets(state: &mut LuaState) -> LuaResult<u32> {
    let st = borrow_state(state)?;
    let total = displayed_pets(&st).count() as i32;
    let owned = st
        .gameplay
        .pets
        .entries
        .iter()
        .filter(|p| p.is_collected)
        .count() as i32;
    drop(st);
    (total, owned).into_stack(state)
}

pub(super) fn pet_get_num_pet_types(state: &mut LuaState) -> LuaResult<u32> {
    (10i32).into_stack(state)
}

pub(super) fn pet_get_num_pet_sources(state: &mut LuaState) -> LuaResult<u32> {
    (10i32).into_stack(state)
}

pub(super) fn pet_get_num_collected_info(state: &mut LuaState) -> LuaResult<u32> {
    let _ = i32::from_stack(state, 1)?;
    let st = borrow_state(state)?;
    let total = st.gameplay.pets.entries.len() as i32;
    let collected = st
        .gameplay
        .pets
        .entries
        .iter()
        .filter(|pet| pet.is_collected)
        .count() as i32;
    drop(st);
    (collected, total).into_stack(state)
}

fn push_pet_info_by_index(state: &mut LuaState, pet: &PetData) -> u32 {
    let pet_id = if pet.pet_id.is_empty()
        || (borrow_state(state)
            .is_ok_and(|s| s.profile.source_family == crate::SourceFamily::Forever)
            && !pet.is_collected)
    {
        Val::Nil
    } else {
        create_string(state, &pet.pet_id)
    };
    let name = create_string(state, &pet.name);
    let custom_name = custom_name_val(state, pet);
    state.push(pet_id);
    state.push(Val::Num(pet.species_id as f64));
    state.push(Val::Bool(pet.is_collected));
    state.push(custom_name);
    state.push(Val::Num(pet.level as f64));
    state.push(Val::Bool(pet.is_favorite));
    state.push(Val::Bool(false));
    state.push(name);
    state.push(Val::Num(pet.icon as f64));
    state.push(Val::Num(f64::from(pet.pet_type_index())));
    10
}

fn push_pet_info_by_pet_id(state: &mut LuaState, pet: &PetData) -> u32 {
    let name = create_string(state, &pet.name);
    let empty = create_string_static(state, "");
    let custom_name = custom_name_val(state, pet);
    state.push(Val::Num(pet.species_id as f64));
    state.push(custom_name);
    state.push(Val::Num(pet.level as f64));
    state.push(Val::Num(PET_XP));
    state.push(Val::Num(PET_MAX_XP));
    state.push(
        pet.journal_display_id()
            .map_or(Val::Nil, |id| Val::Num(f64::from(id))),
    );
    state.push(Val::Bool(pet.is_favorite));
    state.push(name);
    state.push(Val::Num(pet.icon as f64));
    state.push(Val::Num(f64::from(pet.pet_type_index())));
    state.push(Val::Num(pet.species_id as f64));
    state.push(empty);
    state.push(empty);
    state.push(Val::Bool(false));
    state.push(Val::Bool(pet.quality > 0));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    17
}

fn push_pet_info_by_species_id(state: &mut LuaState, pet: &PetData) -> u32 {
    let name = create_string(state, &pet.name);
    let empty = create_string_static(state, "");
    state.push(name);
    state.push(Val::Num(pet.icon as f64));
    state.push(Val::Num(f64::from(pet.pet_type_index())));
    state.push(Val::Num(pet.species_id as f64));
    state.push(empty);
    state.push(empty);
    state.push(Val::Bool(false));
    state.push(Val::Bool(pet.quality > 0));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    state.push(Val::Bool(true));
    state.push(Val::Num(pet.species_id as f64));
    12
}

fn find_pet_by_index(state: &LuaState, index: i32) -> Option<PetData> {
    let st = borrow_state(state).ok()?;
    let pet_index = usize::try_from(index.checked_sub(1)?).ok()?;
    displayed_pets(&st).nth(pet_index).cloned()
}

pub(super) fn pet_get_info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let Some(index) = pet_index_from_stack(state, 1) else {
        return Ok(0);
    };
    let pet = find_pet_by_index(state, index);
    let Some(pet) = pet else {
        return Ok(0);
    };
    Ok(push_pet_info_by_index(state, &pet))
}

fn pet_index_from_stack(state: &mut LuaState, stack_index: i32) -> Option<i32> {
    let value = stack_val(state, stack_index);
    match value {
        Val::Num(index) => Some(index as i32),
        Val::Str(_) => val_to_string(state, value)?.parse::<i32>().ok(),
        _ => None,
    }
}

pub(super) fn pet_get_info_by_pet_id(state: &mut LuaState) -> LuaResult<u32> {
    let value = stack_val(state, 1);
    let pet = match value {
        Val::Str(_) => {
            let Some(pet_id) = val_to_string(state, value) else {
                return Ok(0);
            };
            let species_id = pet_id.parse::<u32>().ok();
            let pet = find_pet_by_pet_id(state, &pet_id);
            pet.or_else(|| {
                species_id.and_then(|species_id| find_pet_by_species_id(state, species_id))
            })
        }
        Val::Num(species_id) => find_pet_by_species_id(state, species_id as u32),
        _ => return Ok(0),
    };
    let Some(pet) = pet else {
        return Ok(0);
    };
    Ok(push_pet_info_by_pet_id(state, &pet))
}

pub(super) fn pet_get_info_by_species_id(state: &mut LuaState) -> LuaResult<u32> {
    let species_id = u32::from_stack(state, 1)?;
    let pet = find_pet_by_species_id(state, species_id);
    let Some(pet) = pet else {
        return Ok(0);
    };
    Ok(push_pet_info_by_species_id(state, &pet))
}

pub(super) fn pet_get_model_scene_info_by_species_id(state: &mut LuaState) -> LuaResult<u32> {
    let species_id = u32::from_stack(state, 1)?;
    if find_pet_by_species_id(state, species_id).is_none() {
        return Ok(0);
    }

    (
        DEFAULT_PET_CARD_MODEL_SCENE_ID,
        DEFAULT_PET_LOADOUT_MODEL_SCENE_ID,
    )
        .into_stack(state)
}

fn find_pet_by_stack_arg(state: &LuaState, index: i32) -> Option<PetData> {
    match stack_val(state, index) {
        Val::Str(value) => {
            let pet_id = val_to_string(state, Val::Str(value))?;
            let species_id = pet_id.parse::<u32>().ok();
            find_pet_by_pet_id(state, &pet_id).or_else(|| {
                species_id.and_then(|species_id| find_pet_by_species_id(state, species_id))
            })
        }
        Val::Num(species_id) => find_pet_by_species_id(state, species_id as u32),
        _ => None,
    }
}

pub(super) fn pet_get_stats(state: &mut LuaState) -> LuaResult<u32> {
    let Some(pet) = find_pet_by_stack_arg(state, 1) else {
        return Ok(0);
    };

    let (max_health, attack, speed, rarity) = pet_stats(&pet);
    state.push(Val::Num(max_health as f64));
    state.push(Val::Num(max_health as f64));
    state.push(Val::Num(attack as f64));
    state.push(Val::Num(speed as f64));
    state.push(Val::Num(rarity as f64));
    Ok(5)
}
