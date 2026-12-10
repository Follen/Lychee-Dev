// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_skill_info.rs, GPL-3.0-only).
use crate::{
    SimState,
    bridge::FromStack,
    lua_api::{frame::event as dispatch_event_now, methods::*},
};
use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};
mod legacy;
#[derive(Debug, Default, Clone)]
pub struct SkillLine {
    pub id: i32,
    pub name: String,
    pub header: bool,
    pub collapsed: bool,
    pub rank: i32,
    pub temp_points: i32,
    pub modifier: i32,
    pub max_rank: i32,
    pub abandonable: bool,
    pub step_cost: i32,
    pub rank_cost: i32,
    pub min_level: i32,
    pub cost_type: i32,
    pub parent_id: i32,
    pub category_id: i32,
    pub description: String,
}
#[derive(Debug, Default)]
pub struct SkillInfoState {
    pub legacy: Vec<legacy::Skill>,
    pub selected_legacy: usize,
    pub lines: Vec<SkillLine>,
    pub selected_id: Option<i32>,
}
fn skill_rows(host: &SimState) -> &[SkillLine] {
    &host.gameplay.skills.lines
}
fn visible_rows(host: &SimState) -> Vec<SkillLine> {
    let rows = skill_rows(host);
    rows.iter()
        .filter(|row| {
            !rows.iter().any(|header| {
                header.header
                    && header.collapsed
                    && header.id != row.id
                    && (header.id == row.parent_id || header.id == row.category_id)
            })
        })
        .cloned()
        .collect()
}

fn find_index(host: &SimState, index: usize) -> Option<SkillLine> {
    index
        .checked_sub(1)
        .and_then(|i| visible_rows(host).into_iter().nth(i))
}

fn count(state: &mut LuaState) -> LuaResult<u32> {
    let n = visible_rows(&*borrow_state(state)?).len();
    state.push(Val::Num(n as f64));
    Ok(1)
}

fn selected(state: &mut LuaState) -> LuaResult<u32> {
    let host = borrow_state(state)?;
    let index = visible_rows(&host)
        .iter()
        .position(|row| Some(row.id) == host.gameplay.skills.selected_id);
    drop(host);
    state.push(Val::Num(index.map_or(0, |i| i + 1) as f64));
    Ok(1)
}

fn select(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let mut host = borrow_state_mut(state)?;
    host.gameplay.skills.selected_id = find_index(&host, index)
        .filter(|row| !row.header)
        .map(|row| row.id);
    Ok(0)
}

fn by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let row = find_index(&*borrow_state(state)?, index);
    push_row(state, row)
}

fn by_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let row = skill_rows(&*borrow_state(state)?)
        .iter()
        .find(|row| row.id == id)
        .cloned();
    push_row(state, row)
}

fn push_row(state: &mut LuaState, row: Option<SkillLine>) -> LuaResult<u32> {
    let Some(row) = row else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let table = create_table(state);
    for (key, value) in [
        ("name", row.name.as_str()),
        ("description", row.description.as_str()),
    ] {
        let text = create_string(state, value);
        table_set_static(state, table, key, text);
    }
    for (key, value) in [
        ("isHeader", row.header),
        ("isCollapsed", row.collapsed),
        ("isAbandonable", row.abandonable),
    ] {
        table_set_static(state, table, key, Val::Bool(value));
    }
    set_numbers(state, table, &row);
    state.push(table);
    Ok(1)
}

fn set_numbers(state: &mut LuaState, table: Val, row: &SkillLine) {
    for (key, value) in [
        ("skillID", row.id),
        ("rank", row.rank),
        ("tempPoints", row.temp_points),
        ("modifier", row.modifier),
        ("maxRank", row.max_rank),
        ("stepCost", row.step_cost),
        ("rankCost", row.rank_cost),
        ("minLevel", row.min_level),
        ("costType", row.cost_type),
        ("parentSkillLineID", row.parent_id),
        ("skillLineCategoryID", row.category_id),
    ] {
        table_set_static(state, table, key, Val::Num(f64::from(value)));
    }
}

fn collapse(state: &mut LuaState) -> LuaResult<u32> {
    set_collapsed(state, true)
}

fn expand(state: &mut LuaState) -> LuaResult<u32> {
    set_collapsed(state, false)
}

fn set_collapsed(state: &mut LuaState, collapsed: bool) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let mut host = borrow_state_mut(state)?;
    let Some(row) = find_index(&host, index).filter(|row| row.header) else {
        return Ok(0);
    };
    let Some(header) = host
        .gameplay
        .skills
        .lines
        .iter_mut()
        .find(|entry| entry.id == row.id)
    else {
        return Ok(0);
    };
    header.collapsed = collapsed;
    drop(host);
    dispatch_event_now(state, "SKILL_LINES_CHANGED", &[])?;
    Ok(0)
}

fn abandon(state: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(state, 1)?;
    let can_abandon = skill_rows(&*borrow_state(state)?)
        .iter()
        .any(|row| row.id == id && row.abandonable);
    if can_abandon {
        let mut host = borrow_state_mut(state)?;
        host.gameplay.skills.lines.retain(|r| r.id != id);
        if host.gameplay.skills.selected_id == Some(id) {
            host.gameplay.skills.selected_id = None;
        }
        drop(host);
        dispatch_event_now(state, "SKILL_LINES_CHANGED", &[])?;
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    legacy::install(state)?;
    super::register_namespace(
        state,
        "C_SkillInfo",
        &[
            ("AbandonSkill", abandon),
            ("CollapseSkillHeader", collapse),
            ("ExpandSkillHeader", expand),
            ("GetNumSkillLines", count),
            ("GetSelectedSkill", selected),
            ("GetSkillLineInfo", by_index),
            ("GetSkillLineInfoByID", by_id),
            ("SetSelectedSkill", select),
        ],
    )
}
