// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_wow_token_ui.rs, GPL-3.0-only).
use crate::{bridge::IntoStack, lua_api::sim};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_WowTokenUI",
        &[("ShouldDisplayInAuctionHouse", |s| {
            let value = {
                let host = sim(s)?;
                matches!(
                    host.profile.channel,
                    lychee_core::ChannelId::Ptr | lychee_core::ChannelId::Ptr2
                ) || host.gameplay.wow_token.auction_house_feature_enabled
            };
            value.into_stack(s)
        })],
    )
}
