// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_encounter_journal_map.rs, GPL-3.0-only).
use super::*;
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
    lua_values!(
        state,
        lua_array!(state, row in rows.iter() => encounter_map_info(state, row))
    )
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
    lua_values!(state, Val::Bool(completed))
}

fn encounter_map_info(state: &mut LuaState, row: &EncounterJournalMapEncounter) -> Val {
    lua_obj!(state, {
        "encounterID" => Val::Num(f64::from(row.encounter_id)),
        "mapX" => Val::Num(row.map_x),
        "mapY" => Val::Num(row.map_y),
    })
}
