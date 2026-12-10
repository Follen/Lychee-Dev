// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_encounter_journal_map.rs, GPL-3.0-only).
use super::*;
use crate::c_api::set_table_array;
#[derive(Clone, Debug)]
pub struct EncounterJournalMapEncounter {
    pub(crate) encounter_id: u32,
    pub(crate) map_x: f64,
    pub(crate) map_y: f64,
    pub(crate) completed: bool,
}
pub(super) fn get_encounters_on_map(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = u32::from_stack(state, 1)?;
    let rows = borrow_state(state)?
        .gameplay
        .encounters
        .map_encounters
        .get(&map_id)
        .cloned()
        .unwrap_or_default();
    let result = create_table(state);
    for (index, row) in rows.iter().enumerate() {
        let info = encounter_map_info(state, row);
        set_table_array(state, result, (index + 1) as i64, info);
    }
    state.push(result);
    Ok(1)
}

pub(super) fn is_encounter_complete(state: &mut LuaState) -> LuaResult<u32> {
    let encounter_id = u32::from_stack(state, 1)?;
    let completed = borrow_state(state)?
        .gameplay
        .encounters
        .map_encounters
        .values()
        .flatten()
        .any(|row| row.encounter_id == encounter_id && row.completed);
    state.push(Val::Bool(completed));
    Ok(1)
}

fn encounter_map_info(state: &mut LuaState, row: &EncounterJournalMapEncounter) -> Val {
    let info = create_table(state);
    table_set_static(
        state,
        info,
        "encounterID",
        Val::Num(f64::from(row.encounter_id)),
    );
    table_set_static(state, info, "mapX", Val::Num(row.map_x));
    table_set_static(state, info, "mapY", Val::Num(row.map_y));
    info
}
