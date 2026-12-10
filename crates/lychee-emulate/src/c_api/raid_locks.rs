// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_raid_locks.rs, GPL-3.0-only).
use crate::bridge::{FromStack, stack_val};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub struct RaidLockRow {
    pub map_id: u32,
    pub difficulty_id: u32,
    pub completed_encounter_ids: Vec<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DifficultyRedirect {
    pub map_id: u32,
    pub difficulty_id: u32,
    pub redirected_difficulty_id: u32,
}

fn is_encounter_complete(state: &mut LuaState) -> LuaResult<u32> {
    let map_id = u32::from_stack(state, 1)?;
    let encounter_id = u32::from_stack(state, 2)?;
    let difficulty_id = match stack_val(state, 3) {
        Val::Nil => None,
        _ => Some(u32::from_stack(state, 3)?),
    };
    let complete = sim(state)?
        .gameplay
        .completed_encounters
        .iter()
        .find(|row| {
            row.map_id == map_id
                && difficulty_id.is_none_or(|difficulty| row.difficulty_id == difficulty)
        })
        .is_some_and(|row| row.completed_encounter_ids.contains(&encounter_id));
    lua_values!(state, Val::Bool(complete))
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_RaidLocks", { "IsEncounterComplete" => is_encounter_complete })?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        c_ns!(state, "C_RaidLocks", {
            "GetRedirectedDifficultyID" => sim_get!(|h, map_id: u32, difficulty_id: u32| f64::from(h
            .gameplay
            .raid_difficulty_redirects
            .iter()
            .find(|row| row.map_id == map_id && row.difficulty_id == difficulty_id)
            .map_or(difficulty_id, |row| row.redirected_difficulty_id))),
        })?;
    }
    Ok(())
}
