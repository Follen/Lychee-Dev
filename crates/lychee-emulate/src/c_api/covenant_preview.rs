// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_player_interaction_manager.rs, GPL-3.0-only).
use crate::lua_api::{frame::event, sim_mut};
use lychee_lua_vm::Val;
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_CovenantPreview",
        &[("CloseFromUI", |s| {
            const COVENANT_PREVIEW: i32 = 46;
            if sim_mut(s)?
                .gameplay
                .active_player_interactions
                .remove(&COVENANT_PREVIEW)
            {
                event(
                    s,
                    "PLAYER_INTERACTION_MANAGER_FRAME_HIDE",
                    &[Val::Num(COVENANT_PREVIEW.into())],
                )?;
            }
            Ok(0)
        })],
    )
}
