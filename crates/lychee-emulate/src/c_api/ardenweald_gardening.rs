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
    let table = create_table_with_fields(
        state,
        &[
            ("active", Val::Num(snapshot.active as f64)),
            ("ready", Val::Num(snapshot.ready as f64)),
            (
                "remainingSeconds",
                Val::Num(snapshot.remaining_seconds as f64),
            ),
        ],
    );
    state.push(table);
    Ok(1)
}

fn is_garden_accessible(state: &mut LuaState) -> LuaResult<u32> {
    let accessible = sim(state)?.gameplay.gardenweald.accessible;
    state.push(Val::Bool(accessible));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_ArdenwealdGardening",
        &[
            ("GetGardenData", get_garden_data),
            ("IsGardenAccessible", is_garden_accessible),
        ],
    )
}
