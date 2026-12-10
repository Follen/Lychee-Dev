// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_black_market.rs, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::lua_api::frame::event;
use crate::lua_api::methods::create_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackMarketItem {
    #[serde(rename = "marketID")]
    pub market_id: u32,
    #[serde(rename = "itemID")]
    pub item_id: u32,
    pub name: String,
    pub texture: String,
    pub quantity: u32,
    pub item_type: String,
    pub usable: bool,
    pub level: u32,
    pub level_type: String,
    pub seller_name: String,
    pub min_bid: u64,
    pub min_increment: u64,
    pub curr_bid: u64,
    pub you_have_high_bid: bool,
    pub num_bids: u32,
    pub time_left: i32,
    pub link: String,
    pub quality: u32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackMarketState {
    pub items: Vec<BlackMarketItem>,
    #[serde(rename = "hotItemMarketID")]
    pub hot_item_market_id: Option<u32>,
    pub view_only: bool,
    #[serde(skip)]
    pub interaction_open: bool,
}

const BID_RESULT_SUCCESS: u32 = 0;

const BID_RESULT_BELOW_MINIMUM: u32 = 1;

const BID_RESULT_MARKET_NOT_FOUND: u32 = 2;

fn close(state: &mut LuaState) -> LuaResult<u32> {
    sim_mut(state)?.gameplay.black_market.interaction_open = false;
    event(state, "BLACK_MARKET_CLOSE", &[])?;
    Ok(0)
}

fn request_items(state: &mut LuaState) -> LuaResult<u32> {
    let interaction_open = sim(state)?.gameplay.black_market.interaction_open;
    if interaction_open {
        event(state, "BLACK_MARKET_ITEM_UPDATE", &[])?;
    }
    Ok(0)
}

fn item_place_bid(state: &mut LuaState) -> LuaResult<u32> {
    let forever = sim(state)?.profile.source_family == crate::SourceFamily::Forever;
    if !accepts_bid_requests(&sim(state)?.gameplay.black_market, forever) {
        return Ok(0);
    }
    let market_id = u32::from_stack(state, 1)?;
    let bid = u64::try_from(i64::from_stack(state, 2)?)
        .map_err(|_| runtime_error("C_BlackMarket.ItemPlaceBid requires a nonnegative bid"))?;
    let result_code = {
        let mut sim = sim_mut(state)?;

        if bid > sim.gameplay.inventory.money {
            return Ok(0);
        }
        place_bid(&mut sim.gameplay.black_market, market_id, bid, forever)
    };
    if let Some(code) = result_code {
        event(
            state,
            "BLACK_MARKET_BID_RESULT",
            &[Val::Num(market_id as f64), Val::Num(code as f64)],
        )?;
    }
    Ok(0)
}

fn accepts_bid_requests(market: &BlackMarketState, forever: bool) -> bool {
    market.interaction_open && !(forever && market.view_only)
}

fn place_bid(
    market: &mut BlackMarketState,
    market_id: u32,
    bid: u64,
    forever: bool,
) -> Option<u32> {
    let Some(item) = market
        .items
        .iter_mut()
        .find(|item| item.market_id == market_id)
    else {
        return Some(BID_RESULT_MARKET_NOT_FOUND);
    };
    if item.time_left <= 0 {
        return Some(BID_RESULT_MARKET_NOT_FOUND);
    }

    if forever && item.you_have_high_bid {
        return None;
    }
    if bid < minimum_accepted_bid(item) {
        return Some(BID_RESULT_BELOW_MINIMUM);
    }
    apply_bid(item, bid);
    Some(BID_RESULT_SUCCESS)
}

fn minimum_accepted_bid(item: &BlackMarketItem) -> u64 {
    item.min_bid
        .max(item.curr_bid.saturating_add(item.min_increment))
}

fn apply_bid(item: &mut BlackMarketItem, bid: u64) {
    item.curr_bid = bid;
    item.you_have_high_bid = true;
    item.num_bids += 1;
}

fn is_view_only(state: &mut LuaState) -> LuaResult<u32> {
    let view_only = {
        let market = &sim(state)?.gameplay.black_market;
        if !market.interaction_open {
            return Ok(0);
        }
        market.view_only
    };
    state.push(Val::Bool(view_only));
    Ok(1)
}

fn get_num_items(state: &mut LuaState) -> LuaResult<u32> {
    let item_count = {
        let market = &sim(state)?.gameplay.black_market;
        if !market.interaction_open {
            return Ok(0);
        }
        market.items.len()
    };
    state.push(Val::Num(item_count as f64));
    Ok(1)
}

fn get_hot_item(state: &mut LuaState) -> LuaResult<u32> {
    let item = {
        let sim = sim(state)?;
        let market = &sim.gameplay.black_market;
        if !market.interaction_open {
            return Ok(0);
        }
        market.hot_item().cloned()
    };
    let Some(item) = item else { return Ok(0) };
    push_item_info(state, &item);
    Ok(17)
}

fn get_item_info_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let market_id = u32::from_stack(state, 1)?;
    let item = {
        let sim = sim(state)?;
        let market = &sim.gameplay.black_market;
        if !market.interaction_open {
            return Ok(0);
        }
        market
            .items
            .iter()
            .find(|item| item.market_id == market_id)
            .cloned()
    };
    push_optional_item_info(state, item)
}

fn get_item_info_by_index(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)?;
    let item = {
        let sim = sim(state)?;
        let market = &sim.gameplay.black_market;
        if !market.interaction_open {
            return Ok(0);
        }
        index
            .checked_sub(1)
            .and_then(|index| market.items.get(index as usize))
            .cloned()
    };
    push_optional_item_info(state, item)
}

fn push_optional_item_info(state: &mut LuaState, item: Option<BlackMarketItem>) -> LuaResult<u32> {
    let Some(item) = item else { return Ok(0) };
    push_item_info(state, &item);
    Ok(17)
}

fn push_item_info(state: &mut LuaState, item: &BlackMarketItem) {
    push_string(state, &item.name);
    push_string(state, &item.texture);
    state.push(Val::Num(item.quantity as f64));
    push_string(state, &item.item_type);
    state.push(Val::Bool(item.usable));
    state.push(Val::Num(item.level as f64));
    push_string(state, &item.level_type);
    push_string(state, &item.seller_name);
    state.push(Val::Num(item.min_bid as f64));
    state.push(Val::Num(item.min_increment as f64));
    state.push(Val::Num(item.curr_bid as f64));
    state.push(Val::Bool(item.you_have_high_bid));
    state.push(Val::Num(item.num_bids as f64));
    state.push(Val::Num(item.time_left as f64));
    push_string(state, &item.link);
    state.push(Val::Num(item.market_id as f64));
    state.push(Val::Num(item.quality as f64));
}

fn push_string(state: &mut LuaState, text: &str) {
    let value = create_string(state, text);
    state.push(value);
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_BlackMarket",
        &[
            ("Close", close),
            ("RequestItems", request_items),
            ("ItemPlaceBid", item_place_bid),
            ("IsViewOnly", is_view_only),
            ("GetNumItems", get_num_items),
            ("GetHotItem", get_hot_item),
            ("GetItemInfoByID", get_item_info_by_id),
            ("GetItemInfoByIndex", get_item_info_by_index),
        ],
    )
}

impl BlackMarketState {
    fn hot_item(&self) -> Option<&BlackMarketItem> {
        let market_id = self.hot_item_market_id?;
        self.items.iter().find(|item| item.market_id == market_id)
    }
}
