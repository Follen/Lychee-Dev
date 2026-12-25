// Adapted from Osso/wow-ui-sim@41075c91 (c_api/auction_result_reads.rs and lua_api/globals/missing_surface/auction_house, GPL-3.0-only).
use crate::bridge::FromStack;
use crate::c_api::source_family;
use crate::lua_api::methods::{create_string, create_table};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::HashSet;

#[derive(Clone, Default)]
pub struct ReplicateItem {
    pub name: String,
    pub texture: u32,
    pub count: u32,
    pub quality_id: i32,
    pub usable: bool,
    pub level: i32,
    pub level_type: String,
    pub item_link: Option<String>,
    pub time_left: i32,
    pub battle_pet: Option<(i32, i32)>,
}
#[derive(Clone, Default)]
pub struct OwnedAuction {
    /// Unique auction id assigned by the server. Tests can pass any
    /// non-zero value; the panel uses it as the row key.
    pub auction_id: i32,
    pub item_id: i32,
    pub item_level: i32,
    pub quantity: i32,
    /// Highest bid in copper (0 when no bid has been placed).
    pub bid_amount: i64,
    /// Buyout price in copper (0 when none was set).
    pub buyout_amount: i64,
    /// `Enum.AuctionStatus` (0 = Active, 1 = Sold).
    pub status: i32,
    /// `Enum.AuctionHouseTimeLeftBand` (1 = Short … 4 = VeryLong).
    pub time_left: i32,
    /// Remaining auction duration in seconds.
    pub time_left_seconds: i64,
}
#[derive(Clone, Default)]
pub struct BidAuction {
    pub auction_id: i32,
    pub item_id: i32,
    pub item_level: i32,
    pub quantity: i32,
    pub bid_amount: i64,
    pub buyout_amount: i64,
    /// `Enum.AuctionHouseTimeLeftBand` (1 = Short … 4 = VeryLong).
    pub time_left: i32,
    /// Remaining auction duration in seconds.
    pub time_left_seconds: i64,
    pub bidder: Option<String>,
}
fn replicate_link(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let link = sim(state)?
        .gameplay
        .auction_replicate_items
        .get(index)
        .and_then(|row| row.item_link.clone());
    lua_values!(
        state,
        link.map_or(Val::Nil, |link| create_string(state, &link))
    )
}

fn replicate_time_left(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    lua_values!(
        state,
        sim(state)?
            .gameplay
            .auction_replicate_items
            .get(index)
            .map_or(0, |row| row.time_left)
    )
}

fn replicate_battle_pet(state: &mut LuaState) -> LuaResult<u32> {
    let index = u32::from_stack(state, 1)? as usize;
    let pet = sim(state)?
        .gameplay
        .auction_replicate_items
        .get(index)
        .and_then(|row| row.battle_pet);
    let (creature, display) = some_or_return!(pet, Ok(0));
    lua_values!(state, creature, display)
}

fn item_key(state: &mut LuaState, item: i32, level: i32) -> Val {
    // Same item-key defaults as the existing indexed auction reads.
    lua_record!(state, {
        "itemID" => item,
        "itemLevel" => level,
        "itemSuffix" => 0.0,
        "battlePetSpeciesID" => 0.0,
    })
}

fn owned_row(state: &mut LuaState, row: &OwnedAuction) -> Val {
    let key = item_key(state, row.item_id, row.item_level);
    lua_record!(state, {
        "itemKey" => key,
        "auctionID" => row.auction_id,
        "status" => row.status,
        "quantity" => row.quantity,
        "timeLeft" => row.time_left,
        "timeLeftSeconds" => row.time_left_seconds,
        "bidAmount" => row.bid_amount,
        "buyoutAmount" => row.buyout_amount,
    })
}

fn bid_row(state: &mut LuaState, row: &BidAuction) -> Val {
    let key = item_key(state, row.item_id, row.item_level);
    let bidder = row
        .bidder
        .as_deref()
        .map_or(Val::Nil, |name| create_string(state, name));
    lua_record!(state, {
        "itemKey" => key,
        "auctionID" => row.auction_id,
        "timeLeft" => row.time_left,
        "bidAmount" => row.bid_amount,
        "buyoutAmount" => row.buyout_amount,
        "bidder" => bidder,
    })
}

fn push_results<T>(
    state: &mut LuaState,
    rows: &[T],
    project: fn(&mut LuaState, &T) -> Val,
) -> LuaResult<u32> {
    lua_values!(
        state,
        lua_array!(state, row in rows.iter() => project(state, row))
    )
}

fn standard_subclass_count(class_id: i32) -> i32 {
    match class_id {
        0 => 12,  // Consumable
        1 => 8,   // Container
        2 => 21,  // Weapon
        3 => 11,  // Gem
        4 => 12,  // Armor
        5 => 5,   // Reagent
        6 => 6,   // Projectile
        7 => 21,  // Tradegoods
        9 => 11,  // Recipe
        12 => 1,  // Quest
        13 => 1,  // Key
        15 => 5,  // Miscellaneous
        16 => 10, // Glyph
        17 => 8,  // Battle Pet
        19 => 1,  // Wow Token
        _ => 0,
    }
}
fn push_distinct_item_key_at_index(
    state: &mut LuaState,
    item_keys: &[(i32, i32)],
    index: i32,
) -> LuaResult<u32> {
    if index < 1 {
        return Ok(0);
    }
    let (item_id, item_level) =
        some_or_return!(item_keys.get((index - 1) as usize).copied(), Ok(0));
    lua_values!(state, item_key(state, item_id, item_level))
}
// Bid and owner rows keep distinct item keys in first-observed order.
macro_rules! auction_keys {
    ($state:ident, $rows:ident) => {{
        let host = sim($state)?;
        let mut seen = HashSet::new();
        host.gameplay
            .$rows
            .iter()
            .map(|row| (row.item_id, row.item_level))
            .filter(|key| seen.insert(*key))
            .collect::<Vec<_>>()
    }};
}

macro_rules! max_auction_price {
    ($rows:ident, $price:ident) => {
        sim_get!(|host| host
            .gameplay
            .$rows
            .iter()
            .map(|row| row.$price)
            .max()
            .unwrap_or(0))
    };
}

fn c_auction_house_get_replicate_item_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    let entry = {
        let sim = sim(state)?;
        // Retail uses 0-based indexing here (unlike most Blizzard APIs).
        usize::try_from(index)
            .ok()
            .and_then(|idx| sim.gameplay.auction_replicate_items.get(idx).cloned())
    };
    let item = some_or_return!(entry, Ok(0));

    let name = create_string(state, &item.name);
    let level_type = create_string(state, &item.level_type);
    lua_values!(
        state,
        name,
        item.texture,
        item.count,
        item.quality_id,
        item.usable,
        item.level,
        level_type,
    )
}
fn c_auction_house_get_bid_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    if index < 1 {
        return Ok(0);
    }
    let entry = sim(state)?
        .gameplay
        .auction_bids
        .get((index - 1) as usize)
        .cloned();
    let Some(entry) = entry else { return Ok(0) };
    lua_values!(state, bid_row(state, &entry))
}
fn c_auction_house_query_owned_auctions(_state: &mut LuaState) -> LuaResult<u32> {
    // Real WoW would fire OWNED_AUCTIONS_UPDATED; the sim has no
    // back-end query, so it's a no-op — `auction_owned` is whatever
    // `A_Admin.AddOwnedAuction` (or seeded defaults) put there.
    Ok(0)
}
fn c_auction_house_get_owned_auction_info(state: &mut LuaState) -> LuaResult<u32> {
    let index = i32::from_stack(state, 1)?;
    if index < 1 {
        return Ok(0);
    }
    let entry = sim(state)?
        .gameplay
        .auction_owned
        .get((index - 1) as usize)
        .cloned();
    let Some(entry) = entry else { return Ok(0) };
    lua_values!(state, owned_row(state, &entry))
}
#[derive(Clone, Default)]
pub struct AuctionBrowseResult {
    pub auction_id: Option<i64>,
    pub item_id: i32,
    pub item_level: i32,
    /// Seller-posted minimum price in copper.
    pub min_price: i64,
    pub total_quantity: i32,
    pub contains_owner_item: bool,
}
pub type ItemSearchKey = (i32, i32, i32, i32);
pub(crate) fn extract_item_search_key(state: &mut LuaState, value: Val) -> Option<ItemSearchKey> {
    if !matches!(value, Val::Table(_)) {
        return None;
    }
    let mut number = |field| match crate::lua_api::methods::table_get(state, value, field) {
        Val::Num(n) => n as i32,
        _ => 0,
    };
    let id = number("itemID");
    (id > 0).then(|| {
        (
            id,
            number("itemLevel"),
            number("itemSuffix"),
            number("battlePetSpeciesID"),
        )
    })
}
fn push_browse_result_table(state: &mut LuaState, row: &AuctionBrowseResult) -> Val {
    let t = create_table(state);
    lua_fields!(state, t, {
        "itemKey" => lua_obj!(state, {
            "itemID" => row.item_id,
            "itemLevel" => row.item_level,
            "itemSuffix" => 0.0,
            "battlePetSpeciesID" => 0.0,
        }),
        "minPrice" => row.min_price,
        "totalQuantity" => row.total_quantity,
        "containsOwnerItem" => row.contains_owner_item,
        "appearanceLink" => Val::Nil,
    });
    t
}
fn optional_int_arg(state: &mut LuaState, slot: i32) -> LuaResult<i32> {
    match Val::from_stack(state, slot)? {
        Val::Num(n) => Ok(n as i32),
        _ => Ok(0),
    }
}
fn c_auction_house_make_item_key(state: &mut LuaState) -> LuaResult<u32> {
    let item_id = i32::from_stack(state, 1)?;
    let item_level = optional_int_arg(state, 2)?;
    let item_suffix = optional_int_arg(state, 3)?;
    let battle_pet_species_id = optional_int_arg(state, 4)?;
    lua_values!(
        state,
        lua_obj!(state, {
            "itemID" => item_id,
            "itemLevel" => item_level,
            "itemSuffix" => item_suffix,
            "battlePetSpeciesID" => battle_pet_species_id,
        }),
    )
}
fn c_auction_house_set_favorite_item(state: &mut LuaState) -> LuaResult<u32> {
    if !source_family(state)?.is_mainline_family() {
        return Ok(0);
    }
    let key = some_or_return!(
        extract_item_search_key(state, Val::from_stack(state, 1)?),
        Ok(0)
    );
    let favorite = bool::from_stack(state, 2)?;
    let changed = {
        let mut sim = crate::lua_api::sim_mut(state)?;
        if favorite {
            sim.gameplay.auction_favorites.insert(key)
        } else {
            sim.gameplay.auction_favorites.remove(&key)
        }
    };
    if changed {
        crate::lua_api::frame::event(state, "AUCTION_HOUSE_FAVORITES_UPDATED", &[])?;
    }
    Ok(0)
}
fn c_auction_house_is_favorite_item(state: &mut LuaState) -> LuaResult<u32> {
    let key = extract_item_search_key(state, Val::from_stack(state, 1)?);
    let favorite = if let Some(key) = key {
        sim(state)?.gameplay.auction_favorites.contains(&key)
    } else {
        false
    };
    lua_values!(state, favorite)
}
c_ns_fns! { install, "C_AuctionHouse";
    "GetBrowseResults" => |state| {
        let rows = sim(state)?.gameplay.auction_browse_results.clone();
        push_results(state, &rows, push_browse_result_table)
    },
    "MakeItemKey" => c_auction_house_make_item_key,
    "SetFavoriteItem" => c_auction_house_set_favorite_item,
    "IsFavoriteItem" => c_auction_house_is_favorite_item,
    "HasFavorites" => sim_get!(|h| !h.gameplay.auction_favorites.is_empty()),
    "GetAuctionItemSubClasses" => lua_values!(|state, class_id: i32|
        lua_array!(state, subclass in 0..standard_subclass_count(class_id) => subclass)
    ),
    "GetReplicateItemInfo" => c_auction_house_get_replicate_item_info,
    "HasFullBrowseResults" => sim_const!(true),
    "RequestMoreBrowseResults" => sim_const!(true),
    "SupportsCopperValues" => sim_const!(true),
    "FavoritesAreAvailable" => sim_const!(true),
    "HasMaxFavorites" => sim_const!(false),
    "GetFilterGroups" => sim_empty_table!(),
    "CloseAuctionHouse" => sim_noop!(),
    "QueryBids" => sim_noop!(),
    "GetNumBids" => sim_get!(gameplay.auction_bids.len() as f64),
    "GetBidInfo" => c_auction_house_get_bid_info,
    "HasFullBidResults" => sim_const!(true),
    "GetNumBidTypes" => lua_get!(|state| Val::Num(auction_keys!(state, auction_bids).len() as f64)),
    "GetBidType" => lua_call!(|state, index: i32| {
        let item_keys = auction_keys!(state, auction_bids);
        push_distinct_item_key_at_index(state, &item_keys, index)
    }),
    "GetMaxBidItemBid" => max_auction_price!(auction_bids, bid_amount),
    "GetMaxBidItemBuyout" => max_auction_price!(auction_bids, buyout_amount),
    "QueryOwnedAuctions" => c_auction_house_query_owned_auctions,
    "GetNumOwnedAuctions" => sim_get!(gameplay.auction_owned.len() as f64),
    "GetOwnedAuctionInfo" => c_auction_house_get_owned_auction_info,
    "HasFullOwnedAuctionResults" => sim_const!(true),
    "GetNumOwnedAuctionTypes" => lua_get!(|state| Val::Num(auction_keys!(state, auction_owned).len() as f64)),
    "GetOwnedAuctionType" => lua_call!(|state, index: i32| {
        let item_keys = auction_keys!(state, auction_owned);
        push_distinct_item_key_at_index(state, &item_keys, index)
    }),
    "GetMaxOwnedAuctionBid" => max_auction_price!(auction_owned, bid_amount),
    "GetMaxOwnedAuctionBuyout" => max_auction_price!(auction_owned, buyout_amount),
    "GetNumReplicateItems" => sim_get!(gameplay.auction_replicate_items.len() as f64),
    "GetOwnedAuctions" => |state| {
        let rows = sim(state)?.gameplay.auction_owned.clone();
        push_results(state, &rows, owned_row)
    },
    "GetReplicateItemLink" => replicate_link,
    "GetReplicateItemTimeLeft" => replicate_time_left,
    "GetReplicateItemBattlePetInfo" => replicate_battle_pet,
    "GetBids" => |state| {
        let rows = sim(state)?.gameplay.auction_bids.clone();
        push_results(state, &rows, bid_row)
    },
}
