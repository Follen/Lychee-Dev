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

fn cold_swap(state: &mut LuaState) -> LuaResult<u32> {
    let sim = sim(state)?;
    let session = &sim.gameplay.blizzcon;
    let enabled = session.active && session.cold_swap;
    drop(sim);
    lua_values!(state, Val::Bool(enabled))
}
c_ns_fns! { install, "C_BlizzCon2026";
    "IsActive" => sim_get!(|h| h.gameplay.blizzcon.active),
    "GetExperience" => sim_get!(|h| f64::from(h.gameplay.blizzcon.experience)),
    "IsColdSwapFeatureEnabled" => cold_swap,
}
