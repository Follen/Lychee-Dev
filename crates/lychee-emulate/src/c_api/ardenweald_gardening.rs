// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_ardenweald_gardening.rs, GPL-3.0-only).
use crate::lua_api::methods::create_table_with_fields;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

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
        create_table_with_fields(
            state,
            &[
                ("active", Val::Num(snapshot.active as f64)),
                ("ready", Val::Num(snapshot.ready as f64)),
                (
                    "remainingSeconds",
                    Val::Num(snapshot.remaining_seconds as f64),
                ),
            ],
        ),
    )
}

c_ns_fns! { install, "C_ArdenwealdGardening";
    "GetGardenData" => get_garden_data,
    "IsGardenAccessible" => sim_get!(|h| h.gameplay.gardenweald.accessible),
}
