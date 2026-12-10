// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_pet_journal/abilities.rs, GPL-3.0-only).
use super::*;
use crate::c_api::set_table_array;
use lychee_core::emulate::PetAbilityCatalog;
use std::sync::Arc;
pub(super) fn catalog(sim: &SimState) -> Option<Arc<PetAbilityCatalog>> {
    match sim.data_provider.pet_abilities() {
        crate::DataLookup::Found { value, .. } => Some(value),
        _ => None,
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_PetJournal",
        &[
            ("GetPetAbilityList", get_ability_list),
            ("GetPetAbilityListTable", get_ability_list_table),
            ("GetPetAbilityInfo", get_ability_info),
        ],
    )
}
fn get_ability_list(state: &mut LuaState) -> LuaResult<u32> {
    let catalog = catalog(&*borrow_state(state)?);
    let species = u32::from_stack(state, 1)?;
    let abilities = catalog
        .as_ref()
        .and_then(|c| c.species.get(&species))
        .map_or(&[][..], Vec::as_slice);
    let supplied_ids = stack_val(state, 2);
    let supplied_levels = stack_val(state, 3);
    let ids = ability_output_table(state, supplied_ids)?;
    state.push(ids);
    let levels = ability_output_table(state, supplied_levels)?;
    state.push(levels);
    fill_array(state, ids, abilities.iter().map(|&(id, _)| id));
    fill_array(state, levels, abilities.iter().map(|&(_, level)| level));
    Ok(2)
}

fn ability_output_table(state: &mut LuaState, value: Val) -> LuaResult<Val> {
    match value {
        table @ Val::Table(_) => Ok(table),
        Val::Nil => Ok(create_table(state)),
        _ => Err(lychee_lua_vm::runtime_error(
            "GetPetAbilityList: expected an output table or nil",
        )),
    }
}

fn fill_array(state: &mut LuaState, table: Val, values: impl ExactSizeIterator<Item = u32>) {
    let Val::Table(table_ref) = table else { return };
    let old_len = state
        .gc
        .tables
        .get(table_ref)
        .map_or(0, |t| t.array_slice().len());
    let new_len = values.len();
    for (index, value) in values.enumerate() {
        set_table_array(state, table, index as i64 + 1, Val::Num(f64::from(value)));
    }
    for index in new_len..old_len {
        set_table_array(state, table, index as i64 + 1, Val::Nil);
    }
}

fn get_ability_list_table(state: &mut LuaState) -> LuaResult<u32> {
    let catalog = catalog(&*borrow_state(state)?);
    let species = u32::from_stack(state, 1)?;
    let abilities = catalog
        .as_ref()
        .and_then(|c| c.species.get(&species))
        .map_or(&[][..], Vec::as_slice);
    let result = create_table(state);
    state.push(result);
    for (index, &(ability_id, level)) in abilities.iter().enumerate() {
        let row = create_table(state);
        state.push(row);
        table_set(state, row, "abilityID", Val::Num(f64::from(ability_id)));
        table_set(state, row, "level", Val::Num(f64::from(level)));
        set_table_array(state, result, index as i64 + 1, row);
        state.pop();
    }
    Ok(1)
}

fn get_ability_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let catalog = catalog(&*borrow_state(state)?);
    let Some(ability) = catalog.as_ref().and_then(|c| c.abilities.get(&id)) else {
        return Ok(0);
    };
    let name = create_string(state, &ability.name);
    state.push(name);
    state.push(Val::Num(f64::from(ability.icon)));
    state.push(Val::Num(f64::from(ability.pet_type)));
    Ok(3)
}
