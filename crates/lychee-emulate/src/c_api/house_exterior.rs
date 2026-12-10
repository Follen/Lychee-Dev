// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_housing/presentation.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn is_exterior_hidden(state: &mut LuaState) -> LuaResult<u32> {
    let hidden = sim(state)?.gameplay.housing.exterior_decor_hidden;
    state.push(Val::Bool(hidden));
    Ok(1)
}

fn set_exterior_hidden(state: &mut LuaState) -> LuaResult<u32> {
    let hidden = bool::from_stack(state, 1)?;
    let previous = {
        let mut sim = sim_mut(state)?;
        std::mem::replace(&mut sim.gameplay.housing.exterior_decor_hidden, hidden)
    };

    if previous != hidden {
        event(
            state,
            "HOUSE_EXTERIOR_DECOR_HIDDEN_CHANGED",
            &[Val::Bool(hidden)],
        )?;
    }
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_HouseExterior",
        &[
            ("IsExteriorDecorHidden", is_exterior_hidden),
            ("SetExteriorDecorHidden", set_exterior_hidden),
        ],
    )
}
