// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_timerunning_ui.rs, GPL-3.0-only).
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn get_active_timerunning_season_id(state: &mut LuaState) -> LuaResult<u32> {
    let season_id = sim(state)?.gameplay.active_timerunning_season_id;
    state.push(Val::Num(f64::from(season_id)));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_TimerunningUI",
        &[(
            "GetActiveTimerunningSeasonID",
            get_active_timerunning_season_id,
        )],
    )
}
