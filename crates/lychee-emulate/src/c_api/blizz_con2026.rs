// Adapted from Osso/wow-ui-sim@41075c91 (c_api/kiosk/blizzcon.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub active: bool,
    pub experience: u32,
    pub cold_swap: bool,
    pub session_active: bool,
}

fn is_active(state: &mut LuaState) -> LuaResult<u32> {
    let active = sim(state)?.gameplay.blizzcon.active;
    state.push(Val::Bool(active));
    Ok(1)
}

fn get_experience(state: &mut LuaState) -> LuaResult<u32> {
    let experience = sim(state)?.gameplay.blizzcon.experience;
    state.push(Val::Num(f64::from(experience)));
    Ok(1)
}

fn cold_swap(state: &mut LuaState) -> LuaResult<u32> {
    let sim = sim(state)?;
    let session = &sim.gameplay.blizzcon;
    let enabled = session.active && session.cold_swap;
    drop(sim);
    state.push(Val::Bool(enabled));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_BlizzCon2026",
        &[
            ("IsActive", is_active),
            ("GetExperience", get_experience),
            ("IsColdSwapFeatureEnabled", cold_swap),
        ],
    )
}
