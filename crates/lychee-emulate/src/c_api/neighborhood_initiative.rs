// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_neighborhood_initiative.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::methods::{create_table, table_set, table_set_num};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn get_task_reward_scaling(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    let Val::Num(num_items) = stack_val(state, 2) else {
        return Err(lychee_lua_vm::runtime_error(
            "GetInitiativeTaskRewardScaling requires a numeric item count",
        ));
    };
    let scale = sim(state)?
        .gameplay
        .neighborhood_task_reward_scales
        .get(&id)
        .copied()
        .unwrap_or(1.0);
    state.push(Val::Num((num_items * scale).floor()));
    Ok(1)
}

fn task_id(state: &LuaState) -> LuaResult<i32> {
    let Val::Num(id) = stack_val(state, 1) else {
        return Err(lychee_lua_vm::runtime_error(
            "Initiative tracking requires a numeric task ID",
        ));
    };
    Ok(id as i32)
}

fn add_tracked_task(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    sim_mut(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .insert(id);
    Ok(0)
}

fn remove_tracked_task(state: &mut LuaState) -> LuaResult<u32> {
    let id = task_id(state)?;
    sim_mut(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .remove(&id);
    Ok(0)
}

fn get_tracked_tasks(state: &mut LuaState) -> LuaResult<u32> {
    let ids: Vec<_> = sim(state)?
        .gameplay
        .neighborhood_tracked_tasks
        .iter()
        .copied()
        .collect();
    let array = create_table(state);
    let Val::Table(table) = array else {
        unreachable!()
    };
    for (index, id) in ids.into_iter().enumerate() {
        table_set_num(state, table, (index + 1) as f64, Val::Num(id as f64));
    }
    let result = create_table(state);
    table_set(state, result, "trackedIDs", array);
    state.push(result);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_NeighborhoodInitiative",
        &[
            ("GetInitiativeTaskRewardScaling", get_task_reward_scaling),
            ("GetTrackedInitiativeTasks", get_tracked_tasks),
            ("AddTrackedInitiativeTask", add_tracked_task),
            ("RemoveTrackedInitiativeTask", remove_tracked_task),
        ],
    )
}
