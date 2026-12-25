use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::{frame::event, sim},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

#[derive(Default)]
pub struct TokenMarket {
    pub auction_house_feature_enabled: bool,
    pub enabled: bool,
    pub poll_seconds: u32,
    pub balance_enabled: bool,
    pub price: Option<u32>,
    pub guaranteed_price: Option<u32>,
    pub pending_redemption: Option<u32>,
    pub pending_sell_token: Option<String>,
    pub owned: u32,
    pub price_lock_duration: u32,
    pub remaining_game_time: u32,
    pub listings: Vec<(u32, u32)>,
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    c_ns!(s, "C_WowTokenSecure", {
        "CancelRedeem" => |s| {
            if !lychee_lua_vm::api::state_is_secure(s) {
                return Ok(0);
            }
            crate::lua_api::sim_mut(s)?
                .gameplay
                .wow_token
                .pending_redemption = None;
            true.into_stack(s)
        },
        "GetTokenCount" => sim_get!(gameplay.wow_token.owned),
        "GetPriceLockDuration" => sim_get!(gameplay.wow_token.price_lock_duration),
        "GetRemainingGameTime" => sim_get!(gameplay.wow_token.remaining_game_time),
        "IsRedemptionStillValid" => sim_get!(|host| {
            let market = &host.gameplay.wow_token;
            market.pending_redemption.is_some() && market.owned > 0
        }),
    })?;
    c_ns!(s, "C_WowTokenPublic", {
        "GetCommerceSystemStatus" => sim_get!(|g| {
            let t = &g.gameplay.wow_token;
            (t.enabled, t.poll_seconds, t.balance_enabled)
        }),
        "GetCurrentMarketPrice" => |s| {
            let p = sim(s)?.gameplay.wow_token.price;
            (p, p).into_stack(s)
        },
        "GetGuaranteedPrice" => sim_get!(gameplay.wow_token.guaranteed_price),
        "GetNumListedAuctionableTokens" => |s| {
            let n = sim(s)?.gameplay.wow_token.listings.len();
            (n as u32).into_stack(s)
        },
        "GetListedAuctionableTokenInfo" => |s| {
            let i = u32::from_stack(s, 1)?;
            let row = sim(s)?
                .gameplay
                .wow_token
                .listings
                .get(i.wrapping_sub(1) as usize)
                .copied();
            if let Some(row) = row {
                row.into_stack(s)
            } else {
                Ok(0)
            }
        },
        "IsAuctionableWowToken" => lua_get!(|s, id: u32| id == 122270),
        "UpdateMarketPrice" => |s| {
            let enabled = sim(s)?.gameplay.wow_token.enabled;
            if enabled {
                event(s, "TOKEN_MARKET_PRICE_UPDATED", &[Val::Num(0.)])?;
            }
            Ok(0)
        },
    })
}
