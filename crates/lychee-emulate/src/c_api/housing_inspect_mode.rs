// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/inspect_mode.rs, GPL-3.0-only).
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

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

fn hovered_decor_guid(state: &LuaState) -> LuaResult<Option<String>> {
    let sim = sim(state)?;
    let mode = &sim.gameplay.housing.inspect_mode;
    Ok(mode
        .active
        .then(|| mode.hovered_decor_guid.clone())
        .flatten())
}

fn get_hovered_decor_guid(state: &mut LuaState) -> LuaResult<u32> {
    let guid = hovered_decor_guid(state)?.unwrap_or_default();
    lua_values!(state, create_string(state, &guid))
}
c_ns_fns! { install, "C_HousingInspectMode";
    "EnterInspectMode" => |state| set_active(state, true),
    "ExitInspectMode" => |state| set_active(state, false),
    "IsInInspectMode" => sim_get!(|h| h.gameplay.housing.inspect_mode.active),
    "IsHoveringDecor" => lua_get!(|state| hovered_decor_guid(state)?.is_some()),
    "GetHoveredDecorGUID" => get_hovered_decor_guid,
}

use crate::event::Event;
