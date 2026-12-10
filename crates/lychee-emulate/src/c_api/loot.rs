// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_loot.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn legacy_loot_mode(state: &mut LuaState) -> LuaResult<u32> {
    let enabled = sim(state)?.gameplay.legacy_loot_mode;
    state.push(Val::Bool(enabled));
    Ok(1)
}
fn roll_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    // INFERRED: refresh keeps the original timer maximum, not its current value.
    let duration = sim(state)?.gameplay.loot_rolls.get(&id).copied();
    state.push(duration.map_or(Val::Nil, Val::Num));
    Ok(1)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Loot",
        &[
            ("GetLootRollDuration", roll_duration),
            ("IsLegacyLootModeEnabled", legacy_loot_mode),
        ],
    )
}
