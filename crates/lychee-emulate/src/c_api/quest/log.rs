// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/quest_surface/handlers.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{methods::create_string, sim, sim_mut},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, Val, vm::state::LuaState};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Default, Clone)]
pub struct QuestLog {
    pub capacity: Option<u32>,
    pub gossip_pois: BTreeMap<u32, (u32, serde_json::Value)>,
    pub sort_types: Vec<(u32, String)>,
    pub poi_map: Option<u32>,
    pub visible_poi_quests: Vec<i32>,
    pub timers: BTreeMap<u32, f64>,
    pub watches: Vec<u32>,
    pub world_watches: Vec<(u32, u32)>,
    pub auto_popups: Vec<(u32, String)>,
    pub entries: Vec<QuestLogEntry>,
    pub selected: Option<i32>,
    pub abandon_quest_id: Option<i32>,
    pub completed_quests: BTreeSet<u32>,
    pub account_completed_quests: BTreeSet<u32>,
    pub disabled_session_quests: BTreeSet<u32>,
    pub quest_objectives: BTreeMap<i32, Vec<serde_json::Value>>,
    pub portrait_givers: BTreeMap<i32, QuestLogPortrait>,
}
/// Header and campaign rows occupy a display index but have no quest portrait.
#[derive(Default, Clone)]
pub struct QuestLogEntry {
    pub title: String,
    pub level: i32,
    pub is_collapsed: bool,
    pub is_complete: bool,
    pub is_on_map: bool,
    pub has_local_poi: bool,
    pub is_task: bool,
    pub is_bounty: bool,
    pub is_story: bool,

    pub quest_id: Option<i32>,
}
#[derive(Debug, Default, Clone)]
pub struct QuestLogPortrait {
    pub display_id: i32,
    pub text: String,
    pub name: String,
    pub mount_display_id: u32,
    pub model_scene_id: Option<u32>,
}
fn index_arg(s: &LuaState) -> LuaResult<Option<usize>> {
    Ok(Option::<i32>::from_stack(s, 1)?
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| usize::try_from(n).ok()))
}
fn quest_index(log: &QuestLog, id: Option<i32>) -> Option<usize> {
    let id = id?;
    log.entries
        .iter()
        .position(|row| row.quest_id == Some(id))
        .map(|i| i + 1)
}
pub(super) fn count(s: &mut LuaState) -> LuaResult<u32> {
    let state = sim(s)?;
    let entries = &state.gameplay.quest_log.entries;
    let all = entries.len() as u32;
    let quests = entries.iter().filter(|row| row.quest_id.is_some()).count() as u32;
    drop(state);
    all.into_stack(s)?;
    quests.into_stack(s)?;
    Ok(2)
}
fn by_id(s: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<i32>::from_stack(s, 1)?;
    let pos = quest_index(&sim(s)?.gameplay.quest_log, id);
    match pos {
        Some(i) => (i as u32).into_stack(s),
        None => Ok(0),
    }
}
fn select(s: &mut LuaState) -> LuaResult<u32> {
    let index = index_arg(s)?;
    let mut state = sim_mut(s)?;
    let log = &mut state.gameplay.quest_log;
    log.selected = index.and_then(|i| log.entries.get(i)?.quest_id);
    Ok(0)
}
fn title(s: &mut LuaState) -> LuaResult<u32> {
    let index = index_arg(s)?;
    let state = sim(s)?;
    let row = index
        .and_then(|i| state.gameplay.quest_log.entries.get(i))
        .cloned();
    drop(state);
    let Some(row) = row else { return Ok(0) };
    let is_header = row.quest_id.is_none();
    push_legacy_quest_log_title(s, &row, is_header)
}
fn push_legacy_quest_log_title(
    state: &mut LuaState,
    row: &QuestLogEntry,
    is_header: bool,
) -> LuaResult<u32> {
    let title = create_string(state, &row.title);
    state.push(title);
    state.push(Val::Num(row.level as f64));
    state.push(Val::Nil);
    state.push(Val::Bool(is_header));
    state.push(Val::Bool(row.is_collapsed));
    push_legacy_completion_flag(state, row.is_complete);
    state.push(Val::Num(0.0));
    push_optional_number(state, row.quest_id);
    state.push(Val::Bool(false));
    push_optional_number(state, row.quest_id);
    state.push(Val::Bool(row.is_on_map));
    state.push(Val::Bool(row.has_local_poi));
    state.push(Val::Bool(row.is_task));
    state.push(Val::Bool(row.is_bounty));
    state.push(Val::Bool(row.is_story));
    state.push(Val::Bool(false));
    state.push(Val::Bool(false));
    Ok(17)
}
fn push_optional_number(state: &mut LuaState, value: Option<i32>) {
    match value {
        Some(value) => state.push(Val::Num(value as f64)),
        None => state.push(Val::Nil),
    }
}

fn push_legacy_completion_flag(state: &mut LuaState, is_complete: bool) {
    if is_complete {
        state.push(Val::Num(1.0));
    } else {
        state.push(Val::Nil);
    }
}
pub(crate) fn install_legacy(lua: &mut Lua) -> LuaResult<()> {
    for &(name, function) in c_methods! {
        "GetNumQuestLogEntries" => count,
        "GetQuestLogTitle" => title,
        "GetQuestLogSelection" => sim_get!(|state| {
            let log = &state.gameplay.quest_log;
            quest_index(log, log.selected).unwrap_or(0) as u32
        }),
        "GetQuestLogSelectedID" => sim_get!(gameplay.quest_log.selected.unwrap_or(0)),
        "GetQuestLogIndexByID" => by_id,
        "SelectQuestLogEntry" => select,
    } {
        lua.register_function(name, function)?;
    }
    Ok(())
}
