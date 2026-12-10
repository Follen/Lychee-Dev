// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_arrow_callout_manager.rs, GPL-3.0-only).
use crate::bridge::stack_val;
use crate::lua_api::frame::event;
use crate::lua_api::methods::{table_get, val_to_string};
use crate::lua_api::sim_mut;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default, Clone)]
pub struct ArrowCalloutState {
    pub active: BTreeMap<i64, ArrowCalloutInfo>,
    pub acknowledged: BTreeSet<i64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ArrowCalloutInfo {
    pub callout_id: i64,
    pub callout_frame: String,
    pub callout_type: i32,
    pub callout_direction: i32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub callout_text: String,
    pub ui_widget_set_id: Option<u32>,
}

fn show_callout(state: &mut LuaState) -> LuaResult<u32> {
    let payload = stack_val(state, 1);
    let Some(info) = read_callout_info(state, payload) else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let callout_id = info.callout_id;
    sim_mut(state)?
        .gameplay
        .arrow_callouts
        .active
        .insert(callout_id, info);
    event(state, "SHOW_ARROW_CALLOUT", &[payload])?;
    state.push(Val::Bool(true));
    Ok(1)
}

fn hide_callout(state: &mut LuaState) -> LuaResult<u32> {
    let Some(callout_id) = read_callout_id(state, 1) else {
        return Ok(0);
    };
    let was_active = sim_mut(state)?
        .gameplay
        .arrow_callouts
        .active
        .remove(&callout_id)
        .is_some();
    if was_active {
        event(state, "HIDE_ARROW_CALLOUT", &[Val::Num(callout_id as f64)])?;
    }
    Ok(0)
}

fn acknowledge_callout(state: &mut LuaState) -> LuaResult<u32> {
    let Some(callout_id) = read_callout_id(state, 1) else {
        return Ok(0);
    };
    sync_acknowledged_from_cvar(state)?;
    let cvar_value = {
        let mut sim = sim_mut(state)?;
        sim.gameplay.arrow_callouts.acknowledged.insert(callout_id);
        sim.gameplay.arrow_callouts.acknowledged_cvar_value()
    };
    persist_acknowledged_cvar(state, &cvar_value)?;
    let was_active = sim_mut(state)?
        .gameplay
        .arrow_callouts
        .active
        .remove(&callout_id)
        .is_some();
    if was_active {
        event(state, "HIDE_ARROW_CALLOUT", &[Val::Num(callout_id as f64)])?;
    }
    Ok(0)
}

fn is_callout_active(state: &mut LuaState) -> LuaResult<u32> {
    let active = match read_callout_id(state, 1) {
        Some(id) => sim_mut(state)?
            .gameplay
            .arrow_callouts
            .active
            .contains_key(&id),
        None => false,
    };
    state.push(Val::Bool(active));
    Ok(1)
}

fn is_callout_acknowledged(state: &mut LuaState) -> LuaResult<u32> {
    let acknowledged = match read_callout_id(state, 1) {
        Some(id) => {
            sync_acknowledged_from_cvar(state)?;
            sim_mut(state)?
                .gameplay
                .arrow_callouts
                .acknowledged
                .contains(&id)
        }
        None => false,
    };
    state.push(Val::Bool(acknowledged));
    Ok(1)
}

fn sync_acknowledged_from_cvar(state: &mut LuaState) -> LuaResult<()> {
    let mut sim = sim_mut(state)?;
    if let Some(value) = sim
        .cvars
        .get(&sim.world, &*sim.data_provider, "acknowledgedArrowCallouts")
    {
        sim.gameplay
            .arrow_callouts
            .sync_acknowledged_cvar_value(&value);
    }
    Ok(())
}

fn persist_acknowledged_cvar(state: &mut LuaState, value: &str) -> LuaResult<()> {
    let mut host = sim_mut(state)?;
    let host = &mut *host;
    host.cvars.set(
        &mut host.world,
        "acknowledgedArrowCallouts",
        value.to_owned(),
    );
    Ok(())
}

fn read_callout_id(state: &LuaState, index: i32) -> Option<i64> {
    match stack_val(state, index) {
        Val::Num(n) => Some(n as i64),
        _ => None,
    }
}

fn read_callout_info(state: &mut LuaState, payload: Val) -> Option<ArrowCalloutInfo> {
    let Val::Table(_) = payload else { return None };
    let callout_id = match table_get(state, payload, "calloutID") {
        Val::Num(n) => n as i64,
        _ => return None,
    };
    let frame_val = table_get(state, payload, "calloutFrame");
    let callout_frame = val_to_string(state, frame_val).unwrap_or_default();
    let text_val = table_get(state, payload, "calloutText");
    let callout_text = val_to_string(state, text_val).unwrap_or_default();
    let callout_type = read_int_field(state, payload, "calloutType");
    let callout_direction = read_int_field(state, payload, "calloutDirection");
    let offset_x = read_float_field(state, payload, "offsetX");
    let offset_y = read_float_field(state, payload, "offsetY");
    let ui_widget_set_id = match table_get(state, payload, "uiWidgetSetID") {
        Val::Num(n) => Some(n as u32),
        _ => None,
    };
    Some(ArrowCalloutInfo {
        callout_id,
        callout_frame,
        callout_type,
        callout_direction,
        offset_x,
        offset_y,
        callout_text,
        ui_widget_set_id,
    })
}

fn read_int_field(state: &mut LuaState, table: Val, key: &str) -> i32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as i32,
        _ => 0,
    }
}

fn read_float_field(state: &mut LuaState, table: Val, key: &str) -> f32 {
    match table_get(state, table, key) {
        Val::Num(n) => n as f32,
        _ => 0.0,
    }
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ArrowCalloutManager",
        &[
            ("ShowCallout", show_callout),
            ("HideCallout", hide_callout),
            ("AcknowledgeCallout", acknowledge_callout),
            ("IsCalloutActive", is_callout_active),
            ("IsCalloutAcknowledged", is_callout_acknowledged),
        ],
    )
}

impl ArrowCalloutState {
    pub fn sync_acknowledged_cvar_value(&mut self, value: &str) {
        self.acknowledged = parse_acknowledged_callout_ids(value);
    }

    /// Comma-separated list of acknowledged ids in ascending order, used
    /// to round-trip the `acknowledgedArrowCallouts` cvar. An empty set
    /// renders as `"0"` to match the cvar default seeded in
    /// `src/cvars.yaml:2`.
    pub fn acknowledged_cvar_value(&self) -> String {
        if self.acknowledged.is_empty() {
            return "0".to_string();
        }
        self.acknowledged
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn parse_acknowledged_callout_ids(value: &str) -> BTreeSet<i64> {
    value
        .split(',')
        .filter_map(|raw_id| {
            let id = raw_id.trim();
            if id.is_empty() || id == "0" {
                return None;
            }
            id.parse::<i64>().ok()
        })
        .collect()
}
