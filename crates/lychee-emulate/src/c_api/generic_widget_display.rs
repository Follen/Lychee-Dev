// Adapted from Osso/wow-ui-sim@41075c91 (c_api/generic_widget_display.rs, GPL-3.0-only).
use crate::lua_api::sim_mut;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Default, Debug)]
pub struct GenericWidgetDisplay {
    pub active: Option<u32>,
    pub last_acknowledged: Option<u32>,
    pub last_closed: Option<u32>,
}

fn acknowledge(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    let display = &mut sim.gameplay.generic_widget_display;
    if let Some(id) = display.active {
        display.last_acknowledged = Some(id);
    }
    Ok(0)
}

fn close(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = sim_mut(state)?;
    let display = &mut sim.gameplay.generic_widget_display;
    if let Some(id) = display.active.take() {
        display.last_closed = Some(id);
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_GenericWidgetDisplay",
        &[("Acknowledge", acknowledge), ("Close", close)],
    )
}
