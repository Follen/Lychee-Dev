// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_swing_timer.rs, GPL-3.0-only).
use crate::{
    bridge::FromStack,
    lua_api::methods::{borrow_state, borrow_state_mut},
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_SwingTimer",
        &[
            ("EnableRangeCheck", enable_check),
            ("IsTargetWithinSwingRange", target_range),
        ],
    )
}
const SWING_TYPES: usize = 3;

#[derive(Debug, Clone, Default)]
pub struct SwingRangeState {
    pub enabled: [bool; SWING_TYPES],
    pub observations: [Option<(String, bool)>; SWING_TYPES],
}

fn read_swing_type(state: &LuaState) -> LuaResult<usize> {
    let swing = u32::from_stack(state, 1)? as usize;
    if swing < SWING_TYPES {
        Ok(swing)
    } else {
        Err(runtime_error("expected a PlayerSwingType (0, 1 or 2)"))
    }
}

fn enable_check(state: &mut LuaState) -> LuaResult<u32> {
    let swing = read_swing_type(state)?;
    let enabled = bool::from_stack(state, 2)?;
    borrow_state_mut(state)?.gameplay.swing_range.enabled[swing] = enabled;
    Ok(0)
}

fn target_range(state: &mut LuaState) -> LuaResult<u32> {
    let swing = read_swing_type(state)?;
    let observed = {
        let sim = borrow_state(state)?;
        sim.world
            .target_guid
            .as_ref()
            .zip(sim.gameplay.swing_range.observations[swing].as_ref())
            .filter(|(target, (guid, _))| *target == guid)
            .map(|(_, (_, in_range))| *in_range)
    };
    state.push(observed.map_or(Val::Nil, Val::Bool));
    Ok(1)
}
