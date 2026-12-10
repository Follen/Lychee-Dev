// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_encounter_journal_difficulty.rs, GPL-3.0-only).
use super::*;
pub(crate) fn get_base_difficulty_id(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED (Retail 12.1.5.70688, R88gb): identity mapping outside 233 and 250.
    let difficulty_id = i32::from_stack(state, 1)? as i16;
    let base_difficulty_id = base_difficulty_id(i32::from(difficulty_id));
    state.push(Val::Num(f64::from(base_difficulty_id)));
    Ok(1)
}

pub(super) fn instance_has_difficulty_id(state: &mut LuaState) -> LuaResult<u32> {
    // INFERRED (Retail 12.1.5.70688 / Forever 1.60.1.70707, R88gb): no instance argument.
    let difficulty_id = i32::from_stack(state, 1)?;
    let has_difficulty_id = selected_instance_has_difficulty(state, difficulty_id)?;
    state.push(Val::Bool(has_difficulty_id));
    Ok(1)
}

pub(crate) fn ej_is_valid_instance_difficulty(state: &mut LuaState) -> LuaResult<u32> {
    // UNKNOWN (Retail 12.1.5.70688 / Forever 1.60.1.70707, R88gb): narrowing is not proved.
    // UNKNOWN (same builds, R88gb.1): no mask producer or named DB2 field is identified.
    let difficulty_id = i32::from_stack(state, 1).unwrap_or(0);
    let base_id = base_difficulty_id(difficulty_id);
    let mask = selected_instance_mask(state)?;
    let mask_matches = (1..=63).contains(&base_id) && mask & (1_u64 << (base_id - 1)) != 0;
    let is_valid = mask_matches && selected_instance_has_difficulty(state, difficulty_id)?;
    state.push(Val::Bool(is_valid));
    Ok(1)
}

fn base_difficulty_id(difficulty_id: i32) -> i32 {
    match difficulty_id {
        233 => 16,
        250 => 17,
        other => other,
    }
}

fn selected_instance_mask(state: &LuaState) -> LuaResult<u64> {
    let journal = &borrow_state(state)?.gameplay.encounters;
    Ok(journal
        .difficulty_masks
        .get(&journal.current_instance)
        .copied()
        .unwrap_or(0))
}
fn selected_instance_has_difficulty(state: &LuaState, difficulty: i32) -> LuaResult<bool> {
    let host = borrow_state(state)?;
    let journal = &host.gameplay.encounters;
    let Some(instance) = journal.catalog.instance_by_id(journal.current_instance) else {
        return Ok(false);
    };
    Ok(
        matches!(host.data_provider.map_difficulties(instance.map_id),crate::DataLookup::Found{value,..} if value.contains(&difficulty)),
    )
}
