// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_trade_info.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::{
        frame::event,
        globals::cursor::{self, Cursor},
        sim, sim_mut,
    },
};
use lychee_lua_vm::{LuaResult, vm::state::LuaState};
use lychee_lua_vm::{Val, runtime_error};
#[derive(Default)]
pub struct TradeOffer {
    pub money: u64,
    pub deposited: u64,
}
fn set_money(s: &mut LuaState) -> LuaResult<u32> {
    let Some(money) = stack_u64(s, 1) else {
        return Ok(0);
    };
    let mut host = sim_mut(s)?;
    if let Some(trade) = &mut host.gameplay.trade_offer {
        trade.money = money;
        let refund = trade.deposited.saturating_sub(money);
        trade.deposited -= refund;
        host.gameplay.inventory.money = host.gameplay.inventory.money.saturating_add(refund);
    }
    Ok(0)
}
fn add_money(s: &mut LuaState) -> LuaResult<u32> {
    {
        let mut host = sim_mut(s)?;
        let Some(Cursor::Money(amount)) = host.gameplay.cursor else {
            return Ok(0);
        };
        let Some(trade) = &mut host.gameplay.trade_offer else {
            return Ok(0);
        };
        trade.money = trade.money.saturating_add(amount);
        trade.deposited = trade.deposited.saturating_add(amount);
    }
    cursor::place(s, None)?;
    event(s, "PLAYER_TRADE_MONEY", &[])?;
    Ok(0)
}
fn pickup(s: &mut LuaState) -> LuaResult<u32> {
    if sim(s)?.gameplay.pickup_trade_money_restricted {
        return Ok(0);
    }
    let amount = read_money_amount(s, "PickupTradeMoney")?;
    {
        let mut h = sim_mut(s)?;
        let Some(offer) = h.gameplay.trade_offer.as_mut() else {
            return Ok(0);
        };
        if amount > offer.money {
            return Ok(0);
        }
        offer.money -= amount;
        if amount < CURSOR_MONEY_LIMIT {
            offer.deposited = offer.deposited.saturating_sub(amount);
        }
    }
    if (1..CURSOR_MONEY_LIMIT).contains(&amount) {
        cursor::place(s, Some(Cursor::Money(amount)))?
    }
    Ok(0)
}
fn stack_u64(state: &mut LuaState, index: i32) -> Option<u64> {
    match stack_val(state, index) {
        Val::Num(n) if n >= 0.0 => Some(n as u64),
        _ => None,
    }
}
const CURSOR_MONEY_LIMIT: u64 = 100_000_000_000;
const MAX_MONEY_AMOUNT: f64 = 9_007_199_254_740_991.;
fn read_money_amount(state: &LuaState, api: &str) -> LuaResult<u64> {
    let Some(amount) = Option::<f64>::from_stack(state, 1)? else {
        // VERIFIED — the native parser has a required-argument error path;
        // exact error details are unknown.
        return Err(runtime_error(format!("{api} requires a money amount")));
    };
    if !amount.is_finite() || !(0.0..=MAX_MONEY_AMOUNT).contains(&amount) {
        // VERIFIED — the converter rejects this numeric range.
        // INFERRED — this simulator surfaces conversion failure as a Lua error.
        return Err(runtime_error(format!(
            "{api} amount is outside the supported money range"
        )));
    }
    // VERIFIED — check the range first, then truncate toward zero.
    Ok(amount.trunc() as u64)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_TradeInfo",
        &[("SetTradeMoney", set_money), ("AddTradeMoney", add_money)],
    )?;
    if sim(state)?.profile.source_family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_TradeInfo",
            &[
                ("PickupTradeMoney", pickup),
                ("ShouldShowTradeOfferWarning", |s| {
                    let v = sim(s)?.gameplay.show_trade_warning;
                    v.into_stack(s)
                }),
            ],
        )?;
    }
    Ok(())
}
