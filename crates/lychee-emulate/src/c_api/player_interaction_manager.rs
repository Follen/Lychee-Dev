// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_player_interaction_manager.rs, GPL-3.0-only).
use crate::{bridge::FromStack, lua_api::methods::borrow_state};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        s,
        "C_PlayerInteractionManager",
        &[(
            "IsInteractingWithNpcOfType",
            is_interacting_with_npc_of_type,
        )],
    )
}
fn is_interacting_with_npc_of_type(state: &mut LuaState) -> LuaResult<u32> {
    let interaction_type = i32::from_stack(state, 1)?;
    let is_interacting = borrow_state(state)?
        .gameplay
        .active_player_interactions
        .contains(&interaction_type);
    state.push(lychee_lua_vm::Val::Bool(is_interacting));
    Ok(1)
}
pub(super) fn close(state: &mut LuaState, id: i32) -> LuaResult<()> {
    let active = crate::lua_api::sim_mut(state)?
        .gameplay
        .active_player_interactions
        .remove(&id);
    if active {
        crate::lua_api::frame::event(
            state,
            "PLAYER_INTERACTION_MANAGER_FRAME_HIDE",
            &[lychee_lua_vm::Val::Num(f64::from(id))],
        )?;
    }
    Ok(())
}
