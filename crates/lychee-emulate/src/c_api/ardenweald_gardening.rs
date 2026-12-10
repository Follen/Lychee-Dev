// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_ardenweald_gardening.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::LuaResult;
use lychee_lua_vm::vm::state::LuaState;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GardenwealdState {
    pub accessible: bool,
    pub active: i32,
    pub ready: i32,
    pub remaining_seconds: i64,
}

fn get_garden_data(state: &mut LuaState) -> LuaResult<u32> {
    let snapshot = sim(state)?.gameplay.gardenweald;
    lua_values!(
        state,
        lua_record!(state, {
            "active" => snapshot.active,
            "ready" => snapshot.ready,
            "remainingSeconds" => snapshot.remaining_seconds,
        }),
    )
}

c_ns_fns! { install, "C_ArdenwealdGardening";
    "GetGardenData" => get_garden_data,
    "IsGardenAccessible" => sim_get!(gameplay.gardenweald.accessible),
}
