// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/inspect_mode.rs, GPL-3.0-only).
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default)]
pub struct InspectModeState {
    pub active: bool,
    pub hovered_decor_guid: Option<String>,
}

fn set_active(state: &mut LuaState, active: bool) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    if sim.gameplay.housing.inspect_mode.active != active {
        sim.gameplay.housing.inspect_mode.active = active;
        sim.events.push(Event {
            name: "HOUSING_INSPECT_MODE_STATE_UPDATED".into(),
            args: Vec::new(),
        });
    }
    Ok(0)
}

fn enter_inspect_mode(state: &mut LuaState) -> LuaResult<u32> {
    set_active(state, true)
}

fn exit_inspect_mode(state: &mut LuaState) -> LuaResult<u32> {
    set_active(state, false)
}

fn is_in_inspect_mode(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.housing.inspect_mode.active;
    state.push(Val::Bool(active));
    Ok(1)
}

fn hovered_decor_guid(state: &LuaState) -> LuaResult<Option<String>> {
    let sim = sim(state)?;
    let mode = &sim.gameplay.housing.inspect_mode;
    Ok(mode
        .active
        .then(|| mode.hovered_decor_guid.clone())
        .flatten())
}

fn is_hovering_decor(state: &mut LuaState) -> LuaResult<u32> {
    let hovering = hovered_decor_guid(state)?.is_some();
    state.push(Val::Bool(hovering));
    Ok(1)
}

fn get_hovered_decor_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = hovered_decor_guid(state)?.unwrap_or_default();
    let guid = create_string(state, &guid);
    state.push(guid);
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HousingInspectMode",
        &[
            ("EnterInspectMode", enter_inspect_mode),
            ("ExitInspectMode", exit_inspect_mode),
            ("IsInInspectMode", is_in_inspect_mode),
            ("IsHoveringDecor", is_hovering_decor),
            ("GetHoveredDecorGUID", get_hovered_decor_guid),
        ],
    )
}

use crate::event::Event;
