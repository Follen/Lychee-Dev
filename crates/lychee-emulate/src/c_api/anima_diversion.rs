// Adapted from Osso/wow-ui-sim@41075c91 (lua_api/globals/missing_surface/anima_diversion.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::methods::{create_string, create_table};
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
    lua_values!(
        state,
        lua_array!(state, node in nodes => anima_node_table(state, node))
    )
}

fn anima_node_table(state: &mut LuaState, node: AnimaDiversionNodeInfo) -> Val {
    let entry = create_table(state);
    let name = create_string(state, &node.name);
    let description = create_string(state, &node.description);
    lua_fields!(state, entry, {
        "talentID" => Val::Num(node.talent_id as f64),
        "name" => name,
        "description" => description,
        "currencyID" => Val::Num(node.currency_id as f64),
        "icon" => Val::Num(node.icon as f64),
        "state" => Val::Num(node.state as f64),
    });
    let position = node_position_table(state, &node);
    let costs = node_costs_table(state, node.costs);
    lua_fields!(state, entry, {
        "normalizedPosition" => position,
        "costs" => costs,
    });
    entry
}

fn node_position_table(state: &mut LuaState, node: &AnimaDiversionNodeInfo) -> Val {
    lua_obj!(state, {
        "x" => Val::Num(node.normalized_position_x),
        "y" => Val::Num(node.normalized_position_y),
    })
}

fn node_costs_table(state: &mut LuaState, costs: Vec<AnimaDiversionCostInfo>) -> Val {
    lua_array!(state, cost in costs => node_cost_table(state, cost))
}

fn node_cost_table(state: &mut LuaState, cost: AnimaDiversionCostInfo) -> Val {
    lua_obj!(state, {
        "currencyID" => Val::Num(cost.currency_id as f64),
        "quantity" => Val::Num(cost.quantity as f64),
    })
}

fn get_origin_position(state: &mut LuaState) -> LuaResult<u32> {
    let origin = sim(state)?.gameplay.anima_diversion.origin_position;
    let (x, y) = some_or_return!(origin, lua_values!(state, Val::Nil));
    lua_values!(
        state,
        lua_obj!(state, {
            "x" => Val::Num(x),
            "y" => Val::Num(y),
        })
    )
}

fn get_texture_kit(state: &mut LuaState) -> LuaResult<u32> {
    let kit = sim(state)?.gameplay.anima_diversion.texture_kit.clone();
    lua_values!(state, create_string(state, &kit))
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

c_ns_fns! { install, "C_AnimaDiversion";
    "GetAnimaDiversionNodes" => get_nodes,
    "GetOriginPosition" => get_origin_position,
    "GetReinforceProgress" => sim_get!(|h| h.gameplay.anima_diversion.reinforce_progress),
    "GetTextureKit" => get_texture_kit,
    "OpenAnimaDiversionUI" => open_ui,
    "SelectAnimaNode" => select_anima_node,
    "CloseUI" => sim_set!(|h| {
        h.events.push(Event {
            name: "ANIMA_DIVERSION_CLOSE".to_string(),
            args: vec![],
        })
    }),
}

use crate::event::{Event, EventArg};
