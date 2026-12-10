// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_islands_queue.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_table, create_table_with_fields};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use serde::Deserialize;
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Difficulty {
    pub difficulty_id: u32,
    pub preview_reward_quest_id: u32,
}

#[derive(Debug)]
pub struct IslandsQueueState {
    pub max_group_size: u32,
    pub weekly_quest_id: Option<u32>,
    pub difficulties: Vec<Difficulty>,
    pub requested_rewards: Vec<u32>,
    pub queue_requests: Vec<u32>,
}

impl Default for IslandsQueueState {
    fn default() -> Self {
        // INFERRED scenario: historical Island Expeditions use three players;
        // the weekly rotation and real difficulty records remain unknown.
        Self {
            max_group_size: 3,
            weekly_quest_id: None,
            difficulties: Vec::new(),
            requested_rewards: Vec::new(),
            queue_requests: Vec::new(),
        }
    }
}

fn read_difficulties(state: &mut LuaState) -> LuaResult<u32> {
    let rows = sim(state)?.gameplay.islands_queue.difficulties.clone();
    let list = create_table(state);
    for (index, row) in rows.iter().enumerate() {
        let info = create_table_with_fields(
            state,
            &[
                ("difficultyId", Val::Num(f64::from(row.difficulty_id))),
                (
                    "previewRewardQuestId",
                    Val::Num(f64::from(row.preview_reward_quest_id)),
                ),
            ],
        );
        super::set_table_array(state, list, index as i64 + 1, info);
    }
    state.push(list);
    Ok(1)
}

fn read_max_group_size(state: &mut LuaState) -> LuaResult<u32> {
    let value = sim(state)?.gameplay.islands_queue.max_group_size;
    state.push(Val::Num(f64::from(value)));
    Ok(1)
}

fn read_weekly_quest(state: &mut LuaState) -> LuaResult<u32> {
    let id = sim(state)?.gameplay.islands_queue.weekly_quest_id;
    state.push(id.map_or(Val::Nil, |id| Val::Num(f64::from(id))));
    Ok(1)
}

fn request_reward(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    sim_mut(state)?
        .gameplay
        .islands_queue
        .requested_rewards
        .push(id);
    Ok(0)
}

// INFERRED (IslandsQueueUIDocumentation.lua:42): retain only supplied difficulty requests.
fn queue_for_island(state: &mut LuaState) -> LuaResult<u32> {
    let difficulty = u32::from_stack(state, 1)?;
    let mut sim = sim_mut(state)?;
    let island = &mut sim.gameplay.islands_queue;
    if island
        .difficulties
        .iter()
        .any(|row| row.difficulty_id == difficulty)
    {
        island.queue_requests.push(difficulty);
    }
    Ok(0)
}

fn close_screen(state: &mut LuaState) -> LuaResult<u32> {
    super::player_interaction_manager::close(state, 43)?;
    Ok(0)
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_IslandsQueue",
        &[
            ("GetIslandDifficultyInfo", read_difficulties),
            ("GetIslandsMaxGroupSize", read_max_group_size),
            ("GetIslandsWeeklyQuestID", read_weekly_quest),
            ("RequestPreloadRewardData", request_reward),
            ("CloseIslandsQueueScreen", close_screen),
        ],
    )?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Mainline {
        super::register_namespace(
            state,
            "C_IslandsQueue",
            &[("QueueForIsland", queue_for_island)],
        )?;
    }
    Ok(())
}
