// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_social_contract_glue.rs, GPL-3.0-only).
use crate::lua_api::frame::event;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

fn get_should_show_social_contract(state: &mut LuaState) -> LuaResult<u32> {
    let should_show = !sim(state)?.gameplay.social_contract_accepted;
    event(
        state,
        "SOCIAL_CONTRACT_STATUS_UPDATE",
        &[Val::Bool(should_show)],
    )?;
    Ok(0)
}

fn try_update_social_contract(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.social_contract_accepted = true;
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_SocialContractGlue",
        &[
            (
                "GetShouldShowSocialContract",
                get_should_show_social_contract,
            ),
            ("TryUpdateSocialContract", try_update_social_contract),
        ],
    )
}
