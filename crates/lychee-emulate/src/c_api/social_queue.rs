// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
use super::set_table_array;
use crate::{
    bridge::FromStack,
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
use serde_json::{Map, Value};
#[derive(Clone, Debug, PartialEq)]
pub struct SocialQueueState {
    pub groups: Vec<Value>,
    pub join_requests: Vec<String>,
    pub displayed_toasts: Vec<(String, i32)>,
    pub config: Value,
    pub system_enabled: bool,
    pub system_supported: bool,
}

impl Default for SocialQueueState {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            join_requests: Vec::new(),
            displayed_toasts: Vec::new(),
            config: Value::Object(Map::new()),
            system_enabled: false,
            system_supported: false,
        }
    }
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    if !borrow_state(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        return Ok(());
    }
    super::register_namespace(
        state,
        "C_SocialQueue",
        &[
            ("GetAllGroups", get_all_groups),
            ("GetConfig", get_config),
            ("GetGroupForPlayer", get_group_for_player),
            ("GetGroupInfo", get_group_info),
            ("GetGroupMembers", get_group_members),
            ("GetGroupQueues", get_group_queues),
            ("IsSystemEnabled", is_system_enabled),
            ("IsSystemSupported", is_system_supported),
            ("RequestToJoin", request_to_join),
            ("SignalToastDisplayed", signal_toast_displayed),
        ],
    )
}
fn get_all_groups(state: &mut LuaState) -> LuaResult<u32> {
    let allow_non_joinable = stack_true(state, 1);
    let allow_non_queued = stack_true(state, 2);
    let groups = borrow_state(state)?.gameplay.social_queue.groups.clone();
    let result = create_table(state);
    let mut index = 0;
    for group in &groups {
        if include_group(group, allow_non_joinable, allow_non_queued) {
            index += 1;
            let value = create_string(state, group["guid"].as_str().unwrap_or_default());
            set_table_array(state, result, index, value);
        }
    }
    state.push(result);
    Ok(1)
}

fn include_group(group: &Value, allow_non_joinable: bool, allow_non_queued: bool) -> bool {
    let info = &group["info"];
    (allow_non_joinable || info["canJoin"].as_bool().unwrap_or(false))
        && (allow_non_queued || info["numQueues"].as_i64().unwrap_or(0) > 0)
}

fn get_config(state: &mut LuaState) -> LuaResult<u32> {
    let config = borrow_state(state)?.gameplay.social_queue.config.clone();
    let value = json_to_lua_value(state, config);
    state.push(value);
    Ok(1)
}

fn get_group_for_player(state: &mut LuaState) -> LuaResult<u32> {
    let player_guid = String::from_stack(state, 1)?;
    let groups = borrow_state(state)?.gameplay.social_queue.groups.clone();
    let found = groups.iter().find_map(|group| {
        let members = group["members"].as_array()?;
        if !members
            .iter()
            .any(|member| member["guid"].as_str() == Some(player_guid.as_str()))
        {
            return None;
        }
        Some((
            group["guid"].as_str()?.to_owned(),
            group["info"]["isSoloQueueParty"].as_bool().unwrap_or(false),
        ))
    });
    let Some((guid, solo)) = found else {
        return Ok(0);
    };
    let guid = create_string(state, &guid);
    state.push(guid);
    state.push(Val::Bool(solo));
    Ok(2)
}

fn get_group_info(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let group = borrow_state(state)?
        .gameplay
        .social_queue
        .groups
        .iter()
        .find(|group| group["guid"].as_str() == Some(guid.as_str()))
        .cloned();
    let Some(group) = group else { return Ok(0) };
    let info = &group["info"];
    let can_join = Val::Bool(info["canJoin"].as_bool().unwrap_or(false));
    let num_queues = Val::Num(info["numQueues"].as_f64().unwrap_or(0.0));
    state.push(can_join);
    state.push(num_queues);
    for field in [
        "needTank",
        "needHealer",
        "needDamage",
        "isSoloQueueParty",
        "questSessionActive",
    ] {
        state.push(Val::Bool(info[field].as_bool().unwrap_or(false)));
    }
    let leader_guid = json_to_lua_value(state, info["leaderGUID"].clone());
    state.push(leader_guid);
    Ok(8)
}

fn get_group_members(state: &mut LuaState) -> LuaResult<u32> {
    push_group_array(state, "members")
}

fn get_group_queues(state: &mut LuaState) -> LuaResult<u32> {
    push_group_array(state, "queues")
}

fn push_group_array(state: &mut LuaState, field: &str) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let group = borrow_state(state)?
        .gameplay
        .social_queue
        .groups
        .iter()
        .find(|group| group["guid"].as_str() == Some(guid.as_str()))
        .cloned();
    let Some(rows) = group.and_then(|group| group[field].as_array().cloned()) else {
        return Ok(0);
    };
    let result = create_table(state);
    for (index, row) in rows.iter().enumerate() {
        let value = json_to_lua_value(state, row.clone());
        set_table_array(state, result, index as i64 + 1, value);
    }
    state.push(result);
    Ok(1)
}

fn is_system_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = borrow_state(state)?.gameplay.social_queue.system_enabled;
    state.push(Val::Bool(enabled));
    Ok(1)
}

fn is_system_supported(state: &mut LuaState) -> LuaResult<u32> {
    let supported = borrow_state(state)?.gameplay.social_queue.system_supported;
    state.push(Val::Bool(supported));
    Ok(1)
}

fn request_to_join(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let can_join = borrow_state(state)?
        .gameplay
        .social_queue
        .groups
        .iter()
        .find(|group| group["guid"].as_str() == Some(guid.as_str()))
        .is_some_and(|group| group["info"]["canJoin"].as_bool().unwrap_or(false));
    if can_join {
        borrow_state_mut(state)?
            .gameplay
            .social_queue
            .join_requests
            .push(guid);
    }
    state.push(Val::Bool(can_join));
    Ok(1)
}

fn signal_toast_displayed(state: &mut LuaState) -> LuaResult<u32> {
    let guid = String::from_stack(state, 1)?;
    let priority = i32::from_stack(state, 2)?;
    borrow_state_mut(state)?
        .gameplay
        .social_queue
        .displayed_toasts
        .push((guid, priority));
    Ok(0)
}

fn stack_true(state: &LuaState, index: i32) -> bool {
    matches!(crate::bridge::stack_val(state, index), Val::Bool(true))
}
