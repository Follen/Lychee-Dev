// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/anima_diversion.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::c_api::set_table_array;
use crate::lua_api::methods::{create_string, create_table, table_set};
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct AnimaDiversionState {
    pub texture_kit: String,
    pub title: String,
    pub map_id: i64,
    pub origin_position: Option<(f64, f64)>,
    pub reinforce_progress: f64,
    pub nodes: Vec<AnimaDiversionNodeInfo>,
    pub last_selected_talent_id: Option<i64>,
    pub last_selected_temporary: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimaDiversionNodeInfo {
    pub talent_id: i64,
    pub name: String,
    pub description: String,
    pub costs: Vec<AnimaDiversionCostInfo>,
    pub currency_id: i64,
    pub icon: i64,
    pub normalized_position_x: f64,
    pub normalized_position_y: f64,
    pub state: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimaDiversionCostInfo {
    pub currency_id: i64,
    pub quantity: i64,
}

fn get_nodes(state: &mut LuaState) -> LuaResult<u32> {
    let nodes = sim(state)?.gameplay.anima_diversion.nodes.clone();
    let array = create_table(state);
    for (index, node) in nodes.into_iter().enumerate() {
        let entry = anima_node_table(state, node);
        set_table_array(state, array, index as i64 + 1, entry);
    }
    state.push(array);
    Ok(1)
}

fn anima_node_table(state: &mut LuaState, node: AnimaDiversionNodeInfo) -> Val {
    let entry = create_table(state);
    let name = create_string(state, &node.name);
    let description = create_string(state, &node.description);
    table_set(state, entry, "talentID", Val::Num(node.talent_id as f64));
    table_set(state, entry, "name", name);
    table_set(state, entry, "description", description);
    table_set(
        state,
        entry,
        "currencyID",
        Val::Num(node.currency_id as f64),
    );
    table_set(state, entry, "icon", Val::Num(node.icon as f64));
    table_set(state, entry, "state", Val::Num(node.state as f64));
    let position = node_position_table(state, &node);
    let costs = node_costs_table(state, node.costs);
    table_set(state, entry, "normalizedPosition", position);
    table_set(state, entry, "costs", costs);
    entry
}

fn node_position_table(state: &mut LuaState, node: &AnimaDiversionNodeInfo) -> Val {
    let position = create_table(state);
    table_set(state, position, "x", Val::Num(node.normalized_position_x));
    table_set(state, position, "y", Val::Num(node.normalized_position_y));
    position
}

fn node_costs_table(state: &mut LuaState, costs: Vec<AnimaDiversionCostInfo>) -> Val {
    let costs_table = create_table(state);
    for (index, cost) in costs.into_iter().enumerate() {
        let cost_entry = node_cost_table(state, cost);
        set_table_array(state, costs_table, index as i64 + 1, cost_entry);
    }
    costs_table
}

fn node_cost_table(state: &mut LuaState, cost: AnimaDiversionCostInfo) -> Val {
    let cost_entry = create_table(state);
    table_set(
        state,
        cost_entry,
        "currencyID",
        Val::Num(cost.currency_id as f64),
    );
    table_set(
        state,
        cost_entry,
        "quantity",
        Val::Num(cost.quantity as f64),
    );
    cost_entry
}

fn get_origin_position(state: &mut LuaState) -> LuaResult<u32> {
    let origin = sim(state)?.gameplay.anima_diversion.origin_position;
    let Some((x, y)) = origin else {
        state.push(Val::Nil);
        return Ok(1);
    };
    let position = create_table(state);
    table_set(state, position, "x", Val::Num(x));
    table_set(state, position, "y", Val::Num(y));
    state.push(position);
    Ok(1)
}

fn get_reinforce_progress(state: &mut LuaState) -> LuaResult<u32> {
    let progress = sim(state)?.gameplay.anima_diversion.reinforce_progress;
    state.push(Val::Num(progress));
    Ok(1)
}

fn get_texture_kit(state: &mut LuaState) -> LuaResult<u32> {
    let kit = sim(state)?.gameplay.anima_diversion.texture_kit.clone();
    let value = create_string(state, &kit);
    state.push(value);
    Ok(1)
}

fn open_ui(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    let texture_kit = sim.gameplay.anima_diversion.texture_kit.clone();
    let title = sim.gameplay.anima_diversion.title.clone();
    let map_id = sim.gameplay.anima_diversion.map_id;
    sim.events.push(Event {
        name: "ANIMA_DIVERSION_OPEN".to_string(),
        args: vec![
            EventArg::String(texture_kit),
            EventArg::String(title),
            EventArg::Number(map_id as f64),
        ],
    });
    Ok(0)
}

fn select_anima_node(state: &mut LuaState) -> LuaResult<u32> {
    let talent_id = i64::from_stack(state, 1)?;
    let temporary = bool::from_stack(state, 2).unwrap_or(false);
    let mut sim = sim_mut(state)?;
    sim.gameplay.anima_diversion.last_selected_talent_id = Some(talent_id);
    sim.gameplay.anima_diversion.last_selected_temporary = Some(temporary);
    sim.events.push(Event {
        name: "ANIMA_DIVERSION_TALENT_UPDATED".to_string(),
        args: vec![
            EventArg::Number(talent_id as f64),
            EventArg::Boolean(temporary),
        ],
    });
    Ok(0)
}

fn close_ui(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.events.push(Event {
        name: "ANIMA_DIVERSION_CLOSE".to_string(),
        args: vec![],
    });
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_AnimaDiversion",
        &[
            ("GetAnimaDiversionNodes", get_nodes),
            ("GetOriginPosition", get_origin_position),
            ("GetReinforceProgress", get_reinforce_progress),
            ("GetTextureKit", get_texture_kit),
            ("OpenAnimaDiversionUI", open_ui),
            ("SelectAnimaNode", select_anima_node),
            ("CloseUI", close_ui),
        ],
    )
}

use crate::event::{Event, EventArg};
