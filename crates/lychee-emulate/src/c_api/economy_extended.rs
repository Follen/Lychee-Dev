use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::c_api::auction_house::{OwnedAuction, extract_item_search_key};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{create_table, table_get};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone)]
pub struct EconomyState {
    pub next_auction_id: i32,
    pub active_commodity_quote: Option<(u32, u32, f64)>,
    pub sockets: Vec<SocketSlotState>,
    pub socket_item_name: Option<String>,
    pub socket_item_icon: u32,
    pub socket_item_quality: u32,
    pub trade_skill_open: Option<u32>,
    pub trade_skill_child_line: u32,
    pub show_learned: bool,
    pub show_unlearned: bool,
    pub only_available_for_orders: bool,
    pub source_type_filter: u32,
    pub tracked_recipes: BTreeSet<(u32, bool)>,
    pub favorite_order_recipes: BTreeSet<u32>,
    pub crafting_orders: BTreeMap<u64, serde_json::Value>,
    pub claimed_order_id: Option<u64>,
    pub next_order_id: u64,
    pub upgrade_item_link: Option<String>,
    pub high_watermarks: BTreeMap<u32, (u32, u32)>,
    pub bank_money: BTreeMap<u32, u64>,
    pub bank_tabs: BTreeMap<u32, u32>,
    pub mail_opening_all: bool,
    pub buyback_items: Vec<u32>,
}

#[derive(Clone, Default)]
pub struct SocketSlotState {
    pub socket_type: String,
    pub existing_name: Option<String>,
    pub existing_icon: u32,
    pub existing_link: Option<String>,
    pub new_name: Option<String>,
    pub new_icon: u32,
    pub new_link: Option<String>,
    pub matches: bool,
}

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (ch, family) = {
        let h = sim(state)?;
        (h.profile.channel, h.profile.source_family)
    };
    let is_modern = family.is_mainline_family() || family == crate::SourceFamily::Forever;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );

    install_auction_house(state, is_modern_non_beta)?;
    install_item_socket_info(state, is_modern)?;
    install_trade_skill_ui(state, is_modern, is_modern_non_beta)?;
    if is_modern {
        install_crafting_orders(state)?;
    }
    install_item_upgrade(state, is_modern)?;
    install_merchant_bank_mail(state, is_modern, is_modern_non_beta)?;
    Ok(())
}

fn read_item_id_from_location(state: &mut LuaState, idx: i32) -> Option<u32> {
    let v = stack_val(state, idx);
    if let Val::Num(n) = v
        && n.is_finite()
        && n > 0.0
    {
        return Some(n as u32);
    }
    if matches!(v, Val::Table(_)) {
        if let Some(id) = table_get(state, v, "itemID").as_number()
            && id > 0.0
        {
            return Some(id as u32);
        }
        if let (Some(bag), Some(slot)) = (
            table_get(state, v, "bagID").as_number(),
            table_get(state, v, "slotIndex").as_number(),
        ) {
            let h = sim(state).ok()?;
            return h
                .bags
                .get(&(bag as i32))
                .and_then(|slots| slots.get((slot as usize).checked_sub(1)?))
                .and_then(|entry| entry.map(|(id, _)| id));
        }
    }
    None
}

fn install_auction_house(state: &mut LuaState, is_modern_non_beta: bool) -> LuaResult<()> {
    c_ns!(state, "C_AuctionHouse", {
        "CalculateCommodityDeposit" => |s| {
            let _item = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let dur = Option::<u32>::from_stack(s, 2)?.unwrap_or(1).clamp(1, 3);
            let qty = Option::<u32>::from_stack(s, 3)?.unwrap_or(1);
            let deposit = u64::from(dur) * u64::from(qty) * 100;
            (deposit as f64).into_stack(s)
        },
        "CalculateItemDeposit" => |s| {
            let dur = Option::<u32>::from_stack(s, 2)?.unwrap_or(1).clamp(1, 3);
            let qty = Option::<u32>::from_stack(s, 3)?.unwrap_or(1);
            let deposit = u64::from(dur) * u64::from(qty) * 150;
            (deposit as f64).into_stack(s)
        },
        "CanCancelAuction" => |s| {
            let id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let can = sim(s)?
                .gameplay
                .auction_owned
                .iter()
                .any(|a| a.auction_id == id && a.status == 0);
            can.into_stack(s)
        },
        "CancelAuction" => |s| {
            if sim(s)?.world.in_combat {
                return Ok(0);
            }
            let id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let removed = {
                let mut h = sim_mut(s)?;
                let before = h.gameplay.auction_owned.len();
                h.gameplay.auction_owned.retain(|a| a.auction_id != id);
                h.gameplay.auction_owned.len() != before
            };
            if removed {
                crate::lua_api::frame::event(
                    s,
                    "AUCTION_CANCELED",
                    &[Val::Num(f64::from(id))],
                )?;
                crate::lua_api::frame::event(s, "OWNED_AUCTIONS_UPDATED", &[])?;
            }
            Ok(0)
        },
        "GetCancelCost" => |s| {
            let id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let cost = sim(s)?
                .gameplay
                .auction_owned
                .iter()
                .find(|a| a.auction_id == id)
                .map_or(0_i64, |a| a.bid_amount / 20);
            (cost as f64).into_stack(s)
        },
        "CancelSell" => |_| Ok(0),
        "StartCommoditiesPurchase" => |s| {
            let item_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let qty = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            if item_id > 0 && qty > 0 {
                let expires = sim(s)?.clock.seconds() + 60.0;
                sim_mut(s)?.gameplay.economy.active_commodity_quote = Some((item_id, qty, expires));
                crate::lua_api::frame::event(
                    s,
                    "COMMODITY_PRICE_UPDATED",
                    &[Val::Num(100.0), Val::Num(f64::from(qty) * 100.0)],
                )?;
            }
            Ok(0)
        },
        "ConfirmCommoditiesPurchase" => |s| {
            let item_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let qty = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let matched = {
                let mut h = sim_mut(s)?;
                let ok = h
                    .gameplay
                    .economy
                    .active_commodity_quote
                    .is_some_and(|(id, q, _)| id == item_id && q == qty);
                if ok {
                    h.gameplay.economy.active_commodity_quote = None;
                }
                ok
            };
            if matched {
                crate::lua_api::frame::event(s, "COMMODITY_PURCHASE_SUCCEEDED", &[])?;
            }
            Ok(0)
        },
        "CancelCommoditiesPurchase" => |s| {
            sim_mut(s)?.gameplay.economy.active_commodity_quote = None;
            Ok(0)
        },
        "GetQuoteDurationRemaining" => |s| {
            let rem = {
                let h = sim(s)?;
                h.gameplay
                    .economy
                    .active_commodity_quote
                    .map_or(0.0, |(_, _, exp)| (exp - h.clock.seconds()).max(0.0))
            };
            rem.into_stack(s)
        },
        "PostCommodity" => |s| {
            if sim(s)?.world.in_combat {
                return false.into_stack(s);
            }
            let item_id = read_item_id_from_location(s, 1).unwrap_or(0);
            let dur = Option::<i32>::from_stack(s, 2)?.unwrap_or(1);
            let qty = Option::<i32>::from_stack(s, 3)?.unwrap_or(1);
            let unit_price = Option::<f64>::from_stack(s, 4)?.unwrap_or(0.0) as i64;
            if item_id > 0 && qty > 0 && unit_price > 0 {
                let mut h = sim_mut(s)?;
                h.gameplay.economy.next_auction_id += 1;
                let aid = 10_000 + h.gameplay.economy.next_auction_id;
                h.gameplay.auction_owned.push(OwnedAuction {
                    auction_id: aid,
                    item_id: item_id as i32,
                    item_level: 1,
                    quantity: qty,
                    bid_amount: 0,
                    buyout_amount: unit_price,
                    status: 0,
                    time_left: dur.clamp(1, 4),
                    time_left_seconds: 43200,
                });
                drop(h);
                crate::lua_api::frame::event(s, "OWNED_AUCTIONS_UPDATED", &[])?;
            }
            false.into_stack(s)
        },
        "ConfirmPostCommodity" => |_| Ok(0),
        "PostItem" => |s| {
            if sim(s)?.world.in_combat {
                return false.into_stack(s);
            }
            let item_id = read_item_id_from_location(s, 1).unwrap_or(0);
            let dur = Option::<i32>::from_stack(s, 2)?.unwrap_or(1);
            let qty = Option::<i32>::from_stack(s, 3)?.unwrap_or(1);
            let bid = Option::<f64>::from_stack(s, 4)?.unwrap_or(0.0) as i64;
            let buyout = Option::<f64>::from_stack(s, 5)?.unwrap_or(0.0) as i64;
            if item_id > 0 && qty > 0 && (bid > 0 || buyout > 0) {
                let mut h = sim_mut(s)?;
                h.gameplay.economy.next_auction_id += 1;
                let aid = 10_000 + h.gameplay.economy.next_auction_id;
                h.gameplay.auction_owned.push(OwnedAuction {
                    auction_id: aid,
                    item_id: item_id as i32,
                    item_level: 1,
                    quantity: qty,
                    bid_amount: bid,
                    buyout_amount: buyout,
                    status: 0,
                    time_left: dur.clamp(1, 4),
                    time_left_seconds: 43200,
                });
                drop(h);
                crate::lua_api::frame::event(s, "OWNED_AUCTIONS_UPDATED", &[])?;
            }
            false.into_stack(s)
        },
        "ConfirmPostItem" => |_| Ok(0),
        "PlaceBid" => |s| {
            let aid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let amount = Option::<f64>::from_stack(s, 2)?.unwrap_or(0.0) as i64;
            if aid > 0 && amount > 0 {
                let mut h = sim_mut(s)?;
                if let Some(b) = h.gameplay.auction_bids.iter_mut().find(|x| x.auction_id == aid) {
                    b.bid_amount = amount;
                }
                drop(h);
                crate::lua_api::frame::event(s, "BIDS_UPDATED", &[])?;
            }
            Ok(0)
        },
        "GetAuctionInfoByID" => |s| {
            let aid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let row = {
                let h = sim(s)?;
                h.gameplay
                    .auction_owned
                    .iter()
                    .find(|a| a.auction_id == aid)
                    .map(|a| {
                        serde_json::json!({
                            "auctionID": a.auction_id,
                            "itemID": a.item_id,
                            "quantity": a.quantity,
                            "bidAmount": a.bid_amount,
                            "buyoutAmount": a.buyout_amount,
                            "timeLeftSeconds": a.time_left_seconds,
                        })
                    })
            };
            match row {
                Some(v) => json_to_lua_value(s, v).into_stack(s),
                None => Ok(0),
            }
        },
        "GetAvailablePostCount" => |s| {
            let item_id = read_item_id_from_location(s, 1).unwrap_or(0);
            let count: u32 = if item_id == 0 {
                0
            } else {
                sim(s)?
                    .bags
                    .values()
                    .flatten()
                    .flatten()
                    .filter(|&&(id, _)| id == item_id)
                    .map(|&(_, c)| c)
                    .sum()
            };
            count.into_stack(s)
        },
        "IsSellItemValid" => |s| {
            let ok = read_item_id_from_location(s, 1).is_some();
            ok.into_stack(s)
        },
        "GetItemCommodityStatus" => |s| {
            let ok = read_item_id_from_location(s, 1).is_some();
            let status: u32 = if ok { 1 } else { 0 };
            status.into_stack(s)
        },
        "GetItemKeyFromItem" => |s| {
            let item_id = read_item_id_from_location(s, 1).unwrap_or(0);
            lua_obj!(s, {
                "itemID" => item_id,
                "itemLevel" => 0,
                "itemSuffix" => 0,
                "battlePetSpeciesID" => 0,
            })
            .into_stack(s)
        },
        "GetItemKeyInfo" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let Some(k) = key else {
                return Ok(0);
            };
            let item_id = k.0;
            let (name, icon, quality) = {
                let h = sim(s)?;
                let name = h
                    .gameplay
                    .inventory
                    .item_links
                    .get(&(item_id as u32))
                    .cloned()
                    .unwrap_or_else(|| format!("Item {item_id}"));
                let icon = match h.data_provider.item_icon(item_id as u32) {
                    DataLookup::Found { value, .. } => value,
                    _ => 134400,
                };
                let q = h
                    .gameplay
                    .inventory
                    .item_quality
                    .get(&(item_id as u32))
                    .copied()
                    .unwrap_or(1);
                (name, icon, q)
            };
            lua_obj!(s, {
                "itemID" => item_id,
                "itemName" => name,
                "battlePetLink" => "",
                "appearanceLink" => "",
                "quality" => quality,
                "iconFileID" => icon,
                "isPet" => false,
                "isCommodity" => false,
                "isEquipment" => false,
            })
            .into_stack(s)
        },
        "GetItemKeyRequiredLevel" => |s| 0_u32.into_stack(s),
        "GetExtraBrowseInfo" => |s| 0_u32.into_stack(s),
        "GetNumCommoditySearchResults" => |s| {
            let item_id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let n = sim(s)?
                .gameplay
                .auction_browse_results
                .iter()
                .filter(|r| r.item_id == item_id)
                .count() as u32;
            n.into_stack(s)
        },
        "GetCommoditySearchResultInfo" => |s| {
            let item_id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let idx = Option::<u32>::from_stack(s, 2)?.unwrap_or(0) as usize;
            let row = idx.checked_sub(1).and_then(|i| {
                sim(s)
                    .ok()?
                    .gameplay
                    .auction_browse_results
                    .iter()
                    .filter(|r| r.item_id == item_id)
                    .nth(i)
                    .map(|r| {
                        serde_json::json!({
                            "itemID": r.item_id,
                            "quantity": r.total_quantity,
                            "unitPrice": r.min_price,
                            "auctionID": i + 1,
                            "owners": [],
                            "totalNumberOfOwners": 0,
                            "timeLeftSeconds": 43200,
                            "numOwnerItems": 0,
                            "containsOwnerItem": r.contains_owner_item,
                            "containsAccountItem": false,
                        })
                    })
            });
            match row {
                Some(v) => json_to_lua_value(s, v).into_stack(s),
                None => Ok(0),
            }
        },
        "GetCommoditySearchResultsQuantity" => |s| {
            let item_id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let qty: i64 = sim(s)?
                .gameplay
                .auction_browse_results
                .iter()
                .filter(|r| r.item_id == item_id)
                .map(|r| i64::from(r.total_quantity))
                .sum();
            (qty as f64).into_stack(s)
        },
        "GetMaxCommoditySearchResultPrice" => |s| {
            let item_id = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let max = sim(s)?
                .gameplay
                .auction_browse_results
                .iter()
                .filter(|r| r.item_id == item_id)
                .map(|r| r.min_price)
                .max();
            max.map(|v| v as f64).into_stack(s)
        },
        "HasFullCommoditySearchResults" => |s| true.into_stack(s),
        "RequestMoreCommoditySearchResults" => |s| true.into_stack(s),
        "RefreshCommoditySearchResults" => |s| {
            let item_id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            crate::lua_api::frame::event(
                s,
                "COMMODITY_SEARCH_RESULTS_UPDATED",
                &[Val::Num(f64::from(item_id))],
            )?;
            Ok(0)
        },
        "GetNumItemSearchResults" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let n = key.map_or(0_u32, |k| {
                sim(s).ok().map_or(0, |h| {
                    h.gameplay
                        .auction_browse_results
                        .iter()
                        .filter(|r| r.item_id == k.0)
                        .count() as u32
                })
            });
            n.into_stack(s)
        },
        "GetItemSearchResultInfo" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let idx = Option::<u32>::from_stack(s, 2)?.unwrap_or(0) as usize;
            let row = key.and_then(|k| {
                idx.checked_sub(1).and_then(|i| {
                    sim(s)
                        .ok()?
                        .gameplay
                        .auction_browse_results
                        .iter()
                        .filter(|r| r.item_id == k.0)
                        .nth(i)
                        .map(|r| {
                            serde_json::json!({
                                "itemKey": {
                                    "itemID": r.item_id,
                                    "itemLevel": r.item_level,
                                    "itemSuffix": 0,
                                    "battlePetSpeciesID": 0,
                                },
                                "owners": [],
                                "totalNumberOfOwners": 0,
                                "timeLeft": 3,
                                "auctionID": i + 1,
                                "quantity": r.total_quantity,
                                "buyoutAmount": r.min_price,
                                "containsOwnerItem": r.contains_owner_item,
                                "containsAccountItem": false,
                                "containsSocket": false,
                                "hasAllInfo": true,
                            })
                        })
                })
            });
            match row {
                Some(v) => json_to_lua_value(s, v).into_stack(s),
                None => Ok(0),
            }
        },
        "GetItemSearchResultsQuantity" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let qty: i64 = key.map_or(0, |k| {
                sim(s).ok().map_or(0, |h| {
                    h.gameplay
                        .auction_browse_results
                        .iter()
                        .filter(|r| r.item_id == k.0)
                        .map(|r| i64::from(r.total_quantity))
                        .sum()
                })
            });
            (qty as f64).into_stack(s)
        },
        "GetMaxItemSearchResultBid" => |s| 0.0_f64.into_stack(s),
        "GetMaxItemSearchResultBuyout" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let max = key.and_then(|k| {
                sim(s)
                    .ok()?
                    .gameplay
                    .auction_browse_results
                    .iter()
                    .filter(|r| r.item_id == k.0)
                    .map(|r| r.min_price)
                    .max()
            });
            max.map(|v| v as f64).into_stack(s)
        },
        "HasFullItemSearchResults" => |s| true.into_stack(s),
        "HasSearchResults" => |s| {
            let key = extract_item_search_key(s, stack_val(s, 1));
            let has = key.is_some_and(|k| {
                sim(s).ok().is_some_and(|h| {
                    h.gameplay
                        .auction_browse_results
                        .iter()
                        .any(|r| r.item_id == k.0)
                })
            });
            has.into_stack(s)
        },
        "RequestMoreItemSearchResults" => |s| true.into_stack(s),
        "RefreshItemSearchResults" => |s| {
            crate::lua_api::frame::event(s, "ITEM_SEARCH_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
        "GetTimeLeftBandInfo" => |s| {
            let band = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let (min_s, max_s) = match band {
                0 => (0_u32, 1800_u32),
                1 => (1800, 7200),
                2 => (7200, 43200),
                _ => (43200, 172800),
            };
            (min_s, max_s).into_stack(s)
        },
        "IsThrottledMessageSystemReady" => |s| true.into_stack(s),
        "ShouldAutoPopulatePrice" => |s| true.into_stack(s),
        "ReplicateItems" => |s| {
            crate::lua_api::frame::event(s, "REPLICATE_ITEM_LIST_UPDATE", &[])?;
            Ok(0)
        },
        "RequestOwnedAuctionBidderInfo" => |s| {
            let aid = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let bidder = sim(s)?
                .gameplay
                .auction_bids
                .iter()
                .find(|b| b.auction_id == aid)
                .and_then(|b| b.bidder.clone());
            bidder.into_stack(s)
        },
        "SearchForFavorites" => |s| {
            crate::lua_api::frame::event(s, "AUCTION_HOUSE_BROWSE_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
        "SearchForItemKeys" => |s| {
            crate::lua_api::frame::event(s, "AUCTION_HOUSE_BROWSE_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
        "SendBrowseQuery" => |s| {
            crate::lua_api::frame::event(s, "AUCTION_HOUSE_BROWSE_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
        "SendSearchQuery" => |s| {
            crate::lua_api::frame::event(s, "ITEM_SEARCH_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
        "SendSellSearchQuery" => |s| {
            crate::lua_api::frame::event(s, "ITEM_SEARCH_RESULTS_UPDATED", &[])?;
            Ok(0)
        },
    })?;

    if is_modern_non_beta {
        c_ns!(state, "C_AuctionHouse", {
            "GetItemKeySampleLink" => |s| {
                let key = extract_item_search_key(s, stack_val(s, 1));
                let link = key.map(|k| {
                    format!("|cffffffff|Hitem:{}::::::::80:::::|h[Item {}]|h|r", k.0, k.0)
                });
                link.into_stack(s)
            },
        })?;
    }

    Ok(())
}

fn install_item_socket_info(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_ItemSocketInfo", {
        "GetNumSockets" => |s| {
            let n = sim(s)?.gameplay.economy.sockets.len() as u32;
            n.into_stack(s)
        },
        "GetSocketTypes" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let ty = idx
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.gameplay.economy.sockets.get(i).map(|x| x.socket_type.clone()));
            ty.into_stack(s)
        },
        "GetSocketItemInfo" => |s| {
            let (name, icon, quality) = {
                let h = sim(s)?;
                (
                    h.gameplay.economy.socket_item_name.clone(),
                    h.gameplay.economy.socket_item_icon,
                    h.gameplay.economy.socket_item_quality,
                )
            };
            let Some(n) = name else {
                return Ok(0);
            };
            (n, icon, quality).into_stack(s)
        },
        "GetExistingSocketInfo" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let row = idx.checked_sub(1).and_then(|i| {
                let h = sim(s).ok()?;
                let slot = h.gameplay.economy.sockets.get(i)?;
                Some((slot.existing_name.clone()?, slot.existing_icon, slot.matches))
            });
            match row {
                Some((n, i, m)) => (n, i, m).into_stack(s),
                None => Ok(0),
            }
        },
        "GetExistingSocketLink" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let link = idx.checked_sub(1).and_then(|i| {
                sim(s)
                    .ok()?
                    .gameplay
                    .economy
                    .sockets
                    .get(i)?
                    .existing_link
                    .clone()
            });
            link.into_stack(s)
        },
        "GetNewSocketInfo" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let row = idx.checked_sub(1).and_then(|i| {
                let h = sim(s).ok()?;
                let slot = h.gameplay.economy.sockets.get(i)?;
                Some((slot.new_name.clone()?, slot.new_icon, slot.matches))
            });
            match row {
                Some((n, i, m)) => (n, i, m).into_stack(s),
                None => Ok(0),
            }
        },
        "GetNewSocketLink" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let link = idx.checked_sub(1).and_then(|i| {
                sim(s)
                    .ok()?
                    .gameplay
                    .economy
                    .sockets
                    .get(i)?
                    .new_link
                    .clone()
            });
            link.into_stack(s)
        },
        "AcceptSockets" => |s| {
            let mut h = sim_mut(s)?;
            for slot in &mut h.gameplay.economy.sockets {
                if let Some(new_name) = slot.new_name.take() {
                    slot.existing_name = Some(new_name);
                    slot.existing_icon = slot.new_icon;
                    slot.existing_link = slot.new_link.take();
                }
            }
            drop(h);
            crate::lua_api::frame::event(s, "SOCKET_INFO_ACCEPT", &[])?;
            crate::lua_api::frame::event(s, "SOCKET_INFO_SUCCESS", &[])?;
            Ok(0)
        },
        "ClickSocketButton" => |s| {
            let _idx = Option::<u32>::from_stack(s, 1)?;
            crate::lua_api::frame::event(s, "SOCKET_INFO_UPDATE", &[])?;
            Ok(0)
        },
        "CloseSocketInfo" => |s| {
            let mut h = sim_mut(s)?;
            h.gameplay.economy.sockets.clear();
            h.gameplay.economy.socket_item_name = None;
            drop(h);
            crate::lua_api::frame::event(s, "SOCKET_INFO_CLOSE", &[])?;
            Ok(0)
        },
        "CompleteSocketing" => |s| {
            crate::lua_api::frame::event(s, "SOCKET_INFO_SUCCESS", &[])?;
            Ok(0)
        },
        "GetSocketItemBoundTradeable" => |s| false.into_stack(s),
        "GetSocketItemRefundable" => |s| false.into_stack(s),
        "HasBoundGemProposed" => |s| false.into_stack(s),
    })?;

    if is_modern {
        c_ns!(state, "C_ItemSocketInfo", {
            "GetCurrUIType" => |s| 0_u32.into_stack(s),
            "IsArtifactRelicItem" => |s| false.into_stack(s),
        })?;
    }
    Ok(())
}

fn install_trade_skill_ui(
    state: &mut LuaState,
    is_modern: bool,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    c_ns!(state, "C_TradeSkillUI", {
        "GetItemReagentQualityInfo" => |_| Ok(0),
        "GetTradeSkillDisplayName" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let name = match id {
                164 => "Blacksmithing",
                165 => "Leatherworking",
                171 => "Alchemy",
                182 => "Herbalism",
                185 => "Cooking",
                186 => "Mining",
                197 => "Tailoring",
                202 => "Engineering",
                333 => "Enchanting",
                356 => "Fishing",
                393 => "Skinning",
                755 => "Jewelcrafting",
                773 => "Inscription",
                _ => "",
            };
            name.into_stack(s)
        },
        "IsGuildTradeSkillsEnabled" => |s| true.into_stack(s),
    })?;

    if is_modern {
        c_ns!(state, "C_TradeSkillUI", {
            "OpenTradeSkill" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if id == 0 {
                    return false.into_stack(s);
                }
                sim_mut(s)?.gameplay.economy.trade_skill_open = Some(id);
                crate::lua_api::frame::event(s, "TRADE_SKILL_SHOW", &[])?;
                true.into_stack(s)
            },
            "CloseTradeSkill" => |s| {
                let was_open = sim_mut(s)?.gameplay.economy.trade_skill_open.take().is_some();
                if was_open {
                    crate::lua_api::frame::event(s, "TRADE_SKILL_CLOSE", &[])?;
                }
                Ok(0)
            },
            "OpenRecipe" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if id > 0 {
                    crate::lua_api::frame::event(s, "TRADE_SKILL_SHOW", &[])?;
                }
                Ok(0)
            },
            "GetShowLearned" => |s| {
                let v = sim(s)?.gameplay.economy.show_learned;
                v.into_stack(s)
            },
            "SetShowLearned" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.economy.show_learned = v;
                Ok(0)
            },
            "GetShowUnlearned" => |s| {
                let v = sim(s)?.gameplay.economy.show_unlearned;
                v.into_stack(s)
            },
            "SetShowUnlearned" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.economy.show_unlearned = v;
                Ok(0)
            },
            "SetOnlyShowAvailableForOrders" => |s| {
                let v = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.economy.only_available_for_orders = v;
                Ok(0)
            },
            "GetSourceTypeFilter" => |s| {
                let v = sim(s)?.gameplay.economy.source_type_filter;
                v.into_stack(s)
            },
            "SetSourceTypeFilter" => |s| {
                let v = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                sim_mut(s)?.gameplay.economy.source_type_filter = v;
                Ok(0)
            },
            "GetProfessionChildSkillLineID" => |s| {
                let v = sim(s)?.gameplay.economy.trade_skill_child_line;
                v.into_stack(s)
            },
            "SetProfessionChildSkillLineID" => |s| {
                let v = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                sim_mut(s)?.gameplay.economy.trade_skill_child_line = v;
                Ok(0)
            },
            "SetRecipeTracked" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let tracked = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
                let is_recraft = Option::<bool>::from_stack(s, 3)?.unwrap_or(false);
                if rid > 0 {
                    let mut h = sim_mut(s)?;
                    if tracked {
                        h.gameplay.economy.tracked_recipes.insert((rid, is_recraft));
                    } else {
                        h.gameplay.economy.tracked_recipes.remove(&(rid, is_recraft));
                    }
                    drop(h);
                    crate::lua_api::frame::event(
                        s,
                        "TRACKED_RECIPE_UPDATE",
                        &[Val::Num(f64::from(rid)), Val::Bool(tracked)],
                    )?;
                }
                Ok(0)
            },
            "IsRecipeTracked" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let is_recraft = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
                let ok = sim(s)?
                    .gameplay
                    .economy
                    .tracked_recipes
                    .contains(&(rid, is_recraft));
                ok.into_stack(s)
            },
            "GetRecipesTracked" => |s| {
                let is_recraft = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                let ids: Vec<u32> = sim(s)?
                    .gameplay
                    .economy
                    .tracked_recipes
                    .iter()
                    .filter_map(|&(rid, rc)| (rc == is_recraft).then_some(rid))
                    .collect();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            },
            "HasFavoriteOrderRecipes" => |s| {
                let has = !sim(s)?.gameplay.economy.favorite_order_recipes.is_empty();
                has.into_stack(s)
            },
            "GetBaseProfessionInfo" => |s| {
                let id = sim(s)?.gameplay.economy.trade_skill_open.unwrap_or(0);
                profession_info_table(s, id)
            },
            "GetChildProfessionInfo" => |s| {
                let id = sim(s)?.gameplay.economy.trade_skill_child_line;
                profession_info_table(s, id)
            },
            "GetProfessionInfoBySkillLineID" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                profession_info_table(s, id)
            },
            "GetProfessionInfoByRecipeID" => |s| {
                let _rid = Option::<u32>::from_stack(s, 1)?;
                let id = sim(s)?.gameplay.economy.trade_skill_open.unwrap_or(0);
                profession_info_table(s, id)
            },
            "GetChildProfessionInfos" => |s| create_table(s).into_stack(s),
            "GetAllProfessionTradeSkillLines" => |s| {
                json_to_lua_value(s, serde_json::json!([164, 165, 171, 182, 185, 186, 197, 202, 333, 356, 393, 755, 773]))
                    .into_stack(s)
            },
            "GetConcentrationCurrencyID" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let cid = if rid > 0 { 3040_u32 } else { 0_u32 };
                cid.into_stack(s)
            },
            "GetCraftableCount" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let learned = sim(s)?.gameplay.known_spells.contains_key(&rid);
                let count = if learned { 1_u32 } else { 0_u32 };
                count.into_stack(s)
            },
            "GetRemainingRecasts" => |s| 0_u32.into_stack(s),
            "GetRecipeInfo" => get_recipe_info,
            "GetRecipeInfoForSkillLineAbility" => get_recipe_info,
            "GetRecipeSchematic" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let is_recraft = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
                if rid == 0 {
                    return Ok(0);
                }
                lua_obj!(s, {
                    "recipeID" => rid,
                    "icon" => 134400,
                    "quantityMin" => 1,
                    "quantityMax" => 1,
                    "name" => format!("Recipe {rid}"),
                    "recipeType" => 1,
                    "isRecraft" => is_recraft,
                    "hasCraftingOperationInfo" => false,
                })
                .into_stack(s)
            },
            "GetRecipeOutputItemData" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                lua_obj!(s, {
                    "hyperlink" => format!("|cffffffff|Hitem:{rid}::::::::80:::::|h[Crafted {rid}]|h|r"),
                    "itemID" => rid,
                    "icon" => 134400,
                })
                .into_stack(s)
            },
            "GetRecipeDescription" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let desc = match sim(s)?.data_provider.spell_name(rid) {
                    DataLookup::Found { value, .. } => value.to_string(),
                    _ => String::new(),
                };
                desc.into_stack(s)
            },
            "GetRecipeRequirements" => |s| create_table(s).into_stack(s),
            "GetRecipeQualityItemIDs" => |s| create_table(s).into_stack(s),
            "GetRecipeQualityReagentLink" => |_| Ok(0),
            "GetRecipeItemQualityInfo" => |_| Ok(0),
            "GetQualitiesForRecipe" => |s| create_table(s).into_stack(s),
            "GetCraftingOperationInfo" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if rid == 0 {
                    return Ok(0);
                }
                lua_obj!(s, {
                    "recipeID" => rid,
                    "baseDifficulty" => 100,
                    "bonusDifficulty" => 0,
                    "baseSkill" => 100,
                    "bonusSkill" => 0,
                    "isQualityCraft" => false,
                    "quality" => 1,
                    "craftingQuality" => 1,
                    "craftingQualityID" => 1,
                    "craftingDataID" => rid,
                    "lowerSkillThreshold" => 0,
                    "upperSkillTreshold" => 100,
                    "guaranteedCraftingQualityID" => 1,
                    "bonusStats" => create_table(s),
                })
                .into_stack(s)
            },
            "GetCraftingOperationInfoForOrder" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if rid == 0 {
                    return Ok(0);
                }
                lua_obj!(s, {
                    "recipeID" => rid,
                    "baseDifficulty" => 100,
                    "bonusDifficulty" => 0,
                    "baseSkill" => 100,
                    "bonusSkill" => 0,
                    "isQualityCraft" => false,
                    "quality" => 1,
                    "craftingQuality" => 1,
                    "craftingQualityID" => 1,
                    "craftingDataID" => rid,
                    "lowerSkillThreshold" => 0,
                    "upperSkillTreshold" => 100,
                    "guaranteedCraftingQualityID" => 1,
                    "bonusStats" => create_table(s),
                })
                .into_stack(s)
            },
            "GetCraftingReagentBonusText" => |s| create_table(s).into_stack(s),
            "GetCraftingTargetItems" => |s| create_table(s).into_stack(s),
            "GetDependentReagents" => |s| create_table(s).into_stack(s),
            "GetEnchantItems" => |s| create_table(s).into_stack(s),
            "GetFactionSpecificOutputItem" => |_| Ok(0),
            "GetGatheringOperationInfo" => |_| Ok(0),
            "GetHideUnownedFlags" => |s| (false, false).into_stack(s),
            "GetItemCraftedQualityByItemInfo" => |_| Ok(0),
            "GetItemCraftedQualityInfo" => |_| Ok(0),
            "GetItemReagentQualityByItemInfo" => |_| Ok(0),
            "GetItemSlotModifications" => |s| create_table(s).into_stack(s),
            "GetItemSlotModificationsForOrder" => |s| create_table(s).into_stack(s),
            "GetOriginalCraftRecipeID" => |_| Ok(0),
            "GetProfessionByInventorySlot" => |_| Ok(0),
            "GetProfessionForCursorItem" => |_| Ok(0),
            "GetProfessionInventorySlots" => |s| create_table(s).into_stack(s),
            "GetProfessionNameForSkillLineAbility" => |s| "".into_stack(s),
            "GetProfessionSlots" => |s| {
                let prof = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let slots = if prof > 0 { vec![20_u32, 21, 22] } else { vec![] };
                json_to_lua_value(s, serde_json::json!(slots)).into_stack(s)
            },
            "GetProfessionSpells" => |s| {
                let spells: Vec<u32> = sim(s)?.gameplay.known_spells.keys().copied().collect();
                json_to_lua_value(s, serde_json::json!(spells)).into_stack(s)
            },
            "GetReagentDifficultyText" => |s| "".into_stack(s),
            "GetReagentSlotStatus" => |s| (false, "").into_stack(s),
            "GetRecraftItems" => |s| create_table(s).into_stack(s),
            "GetRecraftRemovalWarnings" => |s| create_table(s).into_stack(s),
            "GetSalvagableItemIDs" => |s| create_table(s).into_stack(s),
            "GetSkillLineForGear" => |s| 0_u32.into_stack(s),
            "CanStoreEnchantInItem" => |s| false.into_stack(s),
            "CancelProfessionRespec" => |_| Ok(0),
            "CheckRespecNPC" => |s| false.into_stack(s),
            "ConfirmProfessionRespec" => |_| Ok(0),
            "CraftEnchant" => |_| Ok(0),
            "CraftRecipe" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if rid > 0 {
                    crate::lua_api::frame::event(
                        s,
                        "TRADE_SKILL_ITEM_CRAFTED_RESULT",
                        &[Val::Num(f64::from(rid))],
                    )?;
                }
                Ok(0)
            },
            "CraftSalvage" => |_| Ok(0),
            "DoesRecraftingRecipeAcceptItem" => |s| false.into_stack(s),
            "IsEnchantTargetValid" => |s| false.into_stack(s),
            "IsNPCCrafting" => |s| false.into_stack(s),
            "IsNearProfessionSpellFocus" => |s| false.into_stack(s),
            "IsOriginalCraftRecipeLearned" => |s| false.into_stack(s),
            "IsRecipeFirstCraft" => |s| false.into_stack(s),
            "IsRecipeInBaseSkillLine" => |s| false.into_stack(s),
            "IsRecipeInSkillLine" => |s| false.into_stack(s),
            "IsRecipeProfessionLearned" => |s| {
                let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let learned = sim(s)?.gameplay.known_spells.contains_key(&rid);
                learned.into_stack(s)
            },
            "IsRecraftItemEquipped" => |s| false.into_stack(s),
            "IsRecraftReagentValid" => |s| false.into_stack(s),
            "IsRuneforging" => |s| false.into_stack(s),
            "RecraftLimitCategoryValid" => |s| false.into_stack(s),
            "RecraftRecipe" => |s| false.into_stack(s),
            "RecraftRecipeForOrder" => |s| false.into_stack(s),
        })?;
    } else {
        c_ns!(state, "C_TradeSkillUI", {
            "GetTradeSkillTexture" => |s| 134400_u32.into_stack(s),
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_TradeSkillUI", {
            "CanTradeSkillShowCraftingUI" => |s| true.into_stack(s),
            "HasNoReagentCost" => |s| false.into_stack(s),
        })?;
    }
    Ok(())
}

fn profession_info_table(state: &mut LuaState, skill_line_id: u32) -> LuaResult<u32> {
    lua_obj!(state, {
        "professionID" => skill_line_id,
        "professionName" => "",
        "expansionName" => "",
        "skillLevel" => 0,
        "maxSkillLevel" => 100,
        "skillModifier" => 0,
        "isPrimaryProfession" => skill_line_id > 0,
        "parentProfessionID" => skill_line_id,
        "parentProfessionName" => "",
    })
    .into_stack(state)
}

fn get_recipe_info(state: &mut LuaState) -> LuaResult<u32> {
    let rid = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    if rid == 0 {
        return Ok(0);
    }
    let (learned, name) = {
        let h = sim(state)?;
        let learned = h.gameplay.known_spells.contains_key(&rid);
        let name = match h.data_provider.spell_name(rid) {
            DataLookup::Found { value, .. } => value.to_string(),
            _ => format!("Recipe {rid}"),
        };
        (learned, name)
    };
    lua_obj!(state, {
        "recipeID" => rid,
        "name" => name,
        "learned" => learned,
        "icon" => 134400,
        "numAvailable" => 0,
        "favorite" => false,
        "disabled" => false,
        "supportsQualities" => false,
        "supportsCraftingStats" => false,
        "isRecraft" => false,
    })
    .into_stack(state)
}

fn install_crafting_orders(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_CraftingOrders", {
        "AreOrderNotesDisabled" => |s| false.into_stack(s),
        "CalculateCraftingOrderPostingFee" => |s| {
            let dur = Option::<u32>::from_stack(s, 3)?.unwrap_or(1);
            (f64::from(dur) * 50000.0).into_stack(s)
        },
        "CanOrderSkillAbility" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            (id > 0).into_stack(s)
        },
        "SetCustomerOptionFavorited" => |s| {
            let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let fav = Option::<bool>::from_stack(s, 2)?.unwrap_or(false);
            if rid > 0 {
                let mut h = sim_mut(s)?;
                if fav {
                    h.gameplay.economy.favorite_order_recipes.insert(rid);
                } else {
                    h.gameplay.economy.favorite_order_recipes.remove(&rid);
                }
            }
            Ok(0)
        },
        "IsCustomerOptionFavorited" => |s| {
            let rid = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let fav = sim(s)?.gameplay.economy.favorite_order_recipes.contains(&rid);
            fav.into_stack(s)
        },
        "HasFavoriteCustomerOptions" => |s| {
            let has = !sim(s)?.gameplay.economy.favorite_order_recipes.is_empty();
            has.into_stack(s)
        },
        "GetNumFavoriteCustomerOptions" => |s| {
            let n = sim(s)?.gameplay.economy.favorite_order_recipes.len() as f64;
            n.into_stack(s)
        },
        "PlaceNewOrder" => |s| {
            if sim(s)?.world.in_combat {
                return Ok(0);
            }
            let mut h = sim_mut(s)?;
            h.gameplay.economy.next_order_id += 1;
            let oid = h.gameplay.economy.next_order_id;
            h.gameplay.economy.crafting_orders.insert(
                oid,
                serde_json::json!({ "orderID": oid, "orderState": 1, "orderType": 0 }),
            );
            drop(h);
            crate::lua_api::frame::event(
                s,
                "CRAFTINGORDERS_ORDER_PLACEMENT_RESPONSE",
                &[Val::Num(0.0)],
            )?;
            Ok(0)
        },
        "CancelOrder" => |s| {
            let oid = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as u64;
            sim_mut(s)?.gameplay.economy.crafting_orders.remove(&oid);
            crate::lua_api::frame::event(
                s,
                "CRAFTINGORDERS_ORDER_CANCEL_RESPONSE",
                &[Val::Num(0.0)],
            )?;
            Ok(0)
        },
        "ClaimOrder" => |s| {
            let oid = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as u64;
            if oid > 0 {
                sim_mut(s)?.gameplay.economy.claimed_order_id = Some(oid);
                crate::lua_api::frame::event(
                    s,
                    "CRAFTINGORDERS_CLAIM_ORDER_RESPONSE",
                    &[Val::Num(0.0), Val::Num(oid as f64)],
                )?;
            }
            Ok(0)
        },
        "ReleaseOrder" => |s| {
            let oid = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as u64;
            let mut h = sim_mut(s)?;
            if h.gameplay.economy.claimed_order_id == Some(oid) {
                h.gameplay.economy.claimed_order_id = None;
            }
            drop(h);
            crate::lua_api::frame::event(
                s,
                "CRAFTINGORDERS_RELEASE_ORDER_RESPONSE",
                &[Val::Num(0.0), Val::Num(oid as f64)],
            )?;
            Ok(0)
        },
        "FulfillOrder" => |s| {
            let oid = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as u64;
            let mut h = sim_mut(s)?;
            h.gameplay.economy.crafting_orders.remove(&oid);
            if h.gameplay.economy.claimed_order_id == Some(oid) {
                h.gameplay.economy.claimed_order_id = None;
            }
            drop(h);
            crate::lua_api::frame::event(
                s,
                "CRAFTINGORDERS_FULFILL_ORDER_RESPONSE",
                &[Val::Num(0.0), Val::Num(oid as f64)],
            )?;
            Ok(0)
        },
        "RejectOrder" => |s| {
            let oid = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0) as u64;
            sim_mut(s)?.gameplay.economy.crafting_orders.remove(&oid);
            Ok(0)
        },
        "GetClaimedOrder" => |s| {
            let order = {
                let h = sim(s)?;
                h.gameplay
                    .economy
                    .claimed_order_id
                    .and_then(|oid| h.gameplay.economy.crafting_orders.get(&oid).cloned())
            };
            match order {
                Some(v) => json_to_lua_value(s, v).into_stack(s),
                None => Ok(0),
            }
        },
        "GetCrafterOrders" => |s| {
            let rows: Vec<serde_json::Value> = sim(s)?
                .gameplay
                .economy
                .crafting_orders
                .values()
                .cloned()
                .collect();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetCustomerOrders" => |s| {
            let rows: Vec<serde_json::Value> = sim(s)?
                .gameplay
                .economy
                .crafting_orders
                .values()
                .cloned()
                .collect();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetMyOrders" => |s| {
            let rows: Vec<serde_json::Value> = sim(s)?
                .gameplay
                .economy
                .crafting_orders
                .values()
                .cloned()
                .collect();
            json_to_lua_value(s, serde_json::Value::Array(rows)).into_stack(s)
        },
        "GetCrafterBuckets" => |s| create_table(s).into_stack(s),
        "GetCustomerCategories" => |s| create_table(s).into_stack(s),
        "GetCustomerOptions" => |s| {
            lua_obj!(s, { "options" => create_table(s) }).into_stack(s)
        },
        "GetCraftingOrderTime" => |s| {
            let t = sim(s)?.clock.seconds();
            t.into_stack(s)
        },
        "GetDefaultOrdersSkillLine" => |_| Ok(0),
        "GetOrderClaimInfo" => |s| {
            lua_obj!(s, {
                "claimsRemaining" => 4,
                "secondsToRecharge" => 0,
            })
            .into_stack(s)
        },
        "ListMyOrders" => |_| Ok(0),
        "OpenCrafterCraftingOrders" => |_| Ok(0),
        "OpenCustomerCraftingOrders" => |_| Ok(0),
        "CloseCrafterCraftingOrders" => |_| Ok(0),
        "CloseCustomerCraftingOrders" => |_| Ok(0),
        "OrderCanBeRecrafted" => |s| false.into_stack(s),
        "ParseCustomerOptions" => |_| Ok(0),
        "RequestCrafterOrders" => |_| Ok(0),
        "RequestCustomerOrders" => |_| Ok(0),
        "ShouldShowCraftingOrderTab" => |s| true.into_stack(s),
        "SkillLineHasOrders" => |s| {
            let has = !sim(s)?.gameplay.economy.crafting_orders.is_empty();
            has.into_stack(s)
        },
        "UpdateIgnoreList" => |_| Ok(0),
    })?;
    Ok(())
}

fn install_item_upgrade(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_ItemUpgrade", {
        "GetItemHyperlink" => |s| {
            let link = sim(s)?
                .gameplay
                .economy
                .upgrade_item_link
                .clone()
                .unwrap_or_default();
            link.into_stack(s)
        },
        "SetItemUpgradeFromCursorItem" => |s| {
            let item_id = match sim(s)?.gameplay.cursor {
                Some(crate::lua_api::globals::cursor::Cursor::Item { item_id, .. }) => Some(item_id),
                _ => None,
            };
            if let Some(id) = item_id {
                sim_mut(s)?.gameplay.economy.upgrade_item_link = Some(format!(
                    "|cffffffff|Hitem:{id}::::::::80:::::|h[Item {id}]|h|r"
                ));
                crate::lua_api::frame::event(s, "ITEM_UPGRADE_MASTER_SET_ITEM", &[])?;
            }
            Ok(0)
        },
        "UpgradeItem" => |s| {
            let _num = Option::<u32>::from_stack(s, 1)?;
            Ok(0)
        },
    })?;

    if is_modern {
        c_ns!(state, "C_ItemUpgrade", {
            "CloseItemUpgrade" => |s| {
                sim_mut(s)?.gameplay.economy.upgrade_item_link = None;
                Ok(0)
            },
            "GetHighWatermarkForItem" => |s| (0_u32, 0_u32).into_stack(s),
            "GetHighWatermarkForSlot" => |s| {
                let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let (c, a) = sim(s)?
                    .gameplay
                    .economy
                    .high_watermarks
                    .get(&slot)
                    .copied()
                    .unwrap_or((0, 0));
                (c, a).into_stack(s)
            },
            "GetHighWatermarkSlotForItem" => |s| 0_u32.into_stack(s),
            "GetItemUpgradeEffect" => |s| ("", "").into_stack(s),
            "GetItemUpgradeItemInfo" => |_| Ok(0),
            "GetNumItemUpgradeEffects" => |s| 0_u32.into_stack(s),
        })?;
    }
    Ok(())
}

fn install_merchant_bank_mail(
    state: &mut LuaState,
    is_modern: bool,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    c_ns!(state, "C_MerchantFrame", {
        "GetBuybackItemID" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let id = idx
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.gameplay.economy.buyback_items.get(i).copied())
                .unwrap_or(0);
            id.into_stack(s)
        },
    })?;
    if is_modern {
        c_ns!(state, "C_MerchantFrame", {
            "GetNumJunkItems" => |s| {
                let count = {
                    let h = sim(s)?;
                    h.bags
                        .values()
                        .flatten()
                        .flatten()
                        .filter(|&&(id, _)| h.gameplay.inventory.item_quality.get(&id) == Some(&0))
                        .count() as u32
                };
                count.into_stack(s)
            },
            "IsMerchantItemRefundable" => |s| false.into_stack(s),
            "IsSellAllJunkEnabled" => |s| true.into_stack(s),
        })?;
        c_ns!(state, "C_Bank", {
            "AutoDepositItemsIntoBank" => |_| Ok(0),
            "FetchDepositedMoney" => |s| {
                let bt = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let amt = sim(s)?
                    .gameplay
                    .economy
                    .bank_money
                    .get(&bt)
                    .copied()
                    .unwrap_or(0);
                (amt as f64).into_stack(s)
            },
            "FetchNumPurchasedBankTabs" => |s| {
                let bt = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let n = sim(s)?
                    .gameplay
                    .economy
                    .bank_tabs
                    .get(&bt)
                    .copied()
                    .unwrap_or(0);
                n.into_stack(s)
            },
            "FetchViewableBankTypes" => |s| {
                json_to_lua_value(s, serde_json::json!([0, 2])).into_stack(s)
            },
        })?;
    }
    if is_modern_non_beta {
        c_ns!(state, "C_MerchantFrame", {
            "GetMerchantCurrencies" => |s| create_table(s).into_stack(s),
        })?;
    }

    c_ns!(state, "C_Mail", {
        "HasInboxMoney" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0) as usize;
            let has = idx
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.gameplay.inbox.get(i).map(|m| m.money > 0))
                .unwrap_or(false);
            has.into_stack(s)
        },
        "IsCommandPending" => |s| {
            let v = sim(s)?.gameplay.mail_command_pending;
            v.into_stack(s)
        },
    })?;
    if is_modern {
        c_ns!(state, "C_Mail", {
            "CanCheckInbox" => |s| (true, 0.0_f64).into_stack(s),
            "GetCraftingOrderMailInfo" => |_| Ok(0),
            "SetOpeningAll" => |s| {
                let flag = Option::<bool>::from_stack(s, 1)?.unwrap_or(false);
                sim_mut(s)?.gameplay.economy.mail_opening_all = flag;
                Ok(0)
            },
        })?;
    }
    if is_modern_non_beta {
        c_ns!(state, "C_Mail", {
            "IsCODEnabled" => |s| true.into_stack(s),
        })?;
    }
    Ok(())
}
