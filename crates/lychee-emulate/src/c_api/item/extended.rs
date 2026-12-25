use super::{item_id, item_location_bag_slot, item_location_id};
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::event::{Event, EventArg};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{
    create_string, create_table, table_get, table_get_static, table_set, val_to_string,
};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (ch, family) = {
        let s = sim(state)?;
        (s.profile.channel, s.profile.source_family)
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

    install_container(state, is_modern)?;
    install_currency(state, ch, is_modern)?;
    install_player_info(state, ch, is_modern, is_modern_non_beta)?;
    install_item(state, ch, is_modern, is_modern_non_beta)?;
    Ok(())
}

fn install_container(state: &mut LuaState, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_Container", {
        "ContainerRefundItemPurchase" => |_| Ok(0),
        "GetContainerItemDurability" => |s| {
            let bag = Option::<i32>::from_stack(s, 1)?.unwrap_or(0);
            let slot = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let exists = slot
                .checked_sub(1)
                .and_then(|i| sim(s).ok()?.bags.get(&bag)?.get(i as usize).copied().flatten())
                .is_some();
            if exists {
                (100_u32, 100_u32).into_stack(s)
            } else {
                (0_u32, 0_u32).into_stack(s)
            }
        },
        "GetContainerItemPurchaseCurrency" => |s| {
            lua_obj!(s, { "iconFileID" => 0_u32, "currencyCount" => 0_u32, "name" => "" }).into_stack(s)
        },
        "GetContainerItemPurchaseInfo" => |s| {
            lua_obj!(s, { "money" => 0_u32, "itemCount" => 0_u32, "refundSeconds" => 0_u32, "currencyCount" => 0_u32, "hasEnchants" => false }).into_stack(s)
        },
        "GetContainerItemPurchaseItem" => |s| {
            lua_obj!(s, { "iconFileID" => 0_u32, "itemCount" => 0_u32, "hyperlink" => "" }).into_stack(s)
        },
        "GetContainerItemQuestInfo" => |s| {
            lua_obj!(s, { "isQuestItem" => false, "questID" => Val::Nil, "isActive" => false }).into_stack(s)
        },
        "PickupContainerItem" => pickup_container_item,
        "SetBagPortraitTexture" => |s| {
            if let Ok(id) = crate::lua_api::frame::id(s, stack_val(s, 1))
                && let Some(f) = sim_mut(s)?.widgets.get_mut_visual(id)
            {
                f.texture = Some("Interface\\Icons\\INV_Misc_Bag_08".into());
            }
            Ok(0)
        },
        "ShowContainerSellCursor" => |_| Ok(0),
        "SocketContainerItem" => |s| false.into_stack(s),
        "SplitContainerItem" => split_container_item,
        "UseContainerItem" => use_container_item,
    })?;
    if is_modern {
        c_ns!(state, "C_Container", {
            "GetContainerItemEquipmentSetInfo" => |s| (false, "").into_stack(s),
            "GetMaxArenaCurrency" => |s| 0_u32.into_stack(s),
            "IsBattlePayItem" => |s| false.into_stack(s),
            "PlayerHasHearthstone" => |s| {
                let found = sim(s)?
                    .bags
                    .values()
                    .flatten()
                    .flatten()
                    .find_map(|&(id, _)| (id == 6948).then_some(id));
                found.into_stack(s)
            },
            "SortAccountBankBags" => |_| Ok(0),
            "SortBank" => |_| Ok(0),
            "SortBankBags" => |_| Ok(0),
            "UseHearthstone" => |s| {
                let has = !sim(s)?.world.in_combat
                    && sim(s)?
                        .bags
                        .values()
                        .flatten()
                        .flatten()
                        .any(|&(id, _)| id == 6948);
                has.into_stack(s)
            },
        })?;
    } else {
        c_ns!(state, "C_Container", {
            "GetContainerItemGems" => |s| create_table(s).into_stack(s),
            "IsBagSlotFlagEnabledOnOtherBankBags" => |s| false.into_stack(s),
        })?;
    }
    Ok(())
}

fn pickup_container_item(state: &mut LuaState) -> LuaResult<u32> {
    let bag = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let slot = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let item = slot.checked_sub(1).and_then(|i| {
        sim(state)
            .ok()?
            .bags
            .get(&bag)?
            .get(i as usize)
            .copied()
            .flatten()
    });
    if let Some((item_id, stack_count)) = item {
        crate::lua_api::globals::cursor::place(
            state,
            Some(crate::lua_api::globals::cursor::Cursor::Item {
                item_id,
                stack_count,
                origin: crate::lua_api::globals::cursor::ItemOrigin::Bag { bag, slot },
            }),
        )?;
    }
    Ok(0)
}

fn split_container_item(state: &mut LuaState) -> LuaResult<u32> {
    let bag = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let slot = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let amount = Option::<u32>::from_stack(state, 3)?.unwrap_or(0);
    if amount == 0 {
        return Ok(0);
    }
    let split_id = {
        let mut s = sim_mut(state)?;
        let Some(idx) = slot.checked_sub(1) else {
            return Ok(0);
        };
        let Some(entry) = s
            .bags
            .get_mut(&bag)
            .and_then(|slots| slots.get_mut(idx as usize))
            .and_then(|opt| opt.as_mut())
        else {
            return Ok(0);
        };
        if entry.1 <= amount {
            return Ok(0);
        }
        entry.1 -= amount;
        entry.0
    };
    crate::lua_api::globals::cursor::place(
        state,
        Some(crate::lua_api::globals::cursor::Cursor::Item {
            item_id: split_id,
            stack_count: amount,
            origin: crate::lua_api::globals::cursor::ItemOrigin::SplitBag { bag, slot },
        }),
    )?;
    Ok(0)
}

fn use_container_item(state: &mut LuaState) -> LuaResult<u32> {
    let bag = Option::<i32>::from_stack(state, 1)?.unwrap_or(0);
    let slot = Option::<u32>::from_stack(state, 2)?.unwrap_or(0);
    let item = slot.checked_sub(1).and_then(|i| {
        sim(state)
            .ok()?
            .bags
            .get(&bag)?
            .get(i as usize)
            .copied()
            .flatten()
    });
    if let Some((id, _)) = item {
        let now = sim(state)?.clock.seconds();
        sim_mut(state)?
            .gameplay
            .inventory
            .cooldowns
            .entry(id)
            .or_insert((now, 1.5));
    }
    Ok(0)
}

fn format_coin_text(amount: u64, sep: &str) -> String {
    let gold = amount / 10_000;
    let silver = (amount % 10_000) / 100;
    let copper = amount % 100;
    let mut parts = Vec::new();
    if gold > 0 {
        parts.push(format!("{gold} Gold"));
    }
    if silver > 0 {
        parts.push(format!("{silver} Silver"));
    }
    if copper > 0 || parts.is_empty() {
        parts.push(format!("{copper} Copper"));
    }
    parts.join(sep)
}

fn format_coin_texture(amount: u64, height: u32) -> String {
    let gold = amount / 10_000;
    let silver = (amount % 10_000) / 100;
    let copper = amount % 100;
    let mut parts = Vec::new();
    if gold > 0 {
        parts.push(format!(
            "{gold}|TInterface\\MoneyFrame\\UI-GoldIcon:{height}:{height}:2:0|t"
        ));
    }
    if silver > 0 || gold > 0 {
        parts.push(format!(
            "{silver}|TInterface\\MoneyFrame\\UI-SilverIcon:{height}:{height}:2:0|t"
        ));
    }
    parts.push(format!(
        "{copper}|TInterface\\MoneyFrame\\UI-CopperIcon:{height}:{height}:2:0|t"
    ));
    parts.join(" ")
}

fn parse_currency_id_from_link(link: &str) -> Option<u32> {
    let rest = link.split_once("currency:")?.1;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

fn currency_entry_by_index(
    state: &LuaState,
    idx: u32,
) -> LuaResult<Option<(u32, serde_json::Value)>> {
    let i = some_or_return!(idx.checked_sub(1), Ok(None)) as usize;
    let s = sim(state)?;
    Ok(s.gameplay
        .currency_info
        .iter()
        .nth(i)
        .map(|(&id, v)| (id, v.clone())))
}

fn install_currency(state: &mut LuaState, ch: ChannelId, is_modern: bool) -> LuaResult<()> {
    c_ns!(state, "C_CurrencyInfo", {
        "GetCurrencyListSize" => |s| {
            let n = sim(s)?.gameplay.currency_info.len() as u32;
            n.into_stack(s)
        },
        "GetCoinIcon" => |s| {
            let amt = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0).max(0.0) as u64;
            let icon: u32 = if amt >= 10_000 {
                133784
            } else if amt >= 100 {
                133785
            } else {
                133786
            };
            icon.into_stack(s)
        },
        "GetCoinText" => |s| {
            let amt = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0).max(0.0) as u64;
            let sep = Option::<String>::from_stack(s, 2)?.unwrap_or_else(|| ", ".into());
            format_coin_text(amt, &sep).into_stack(s)
        },
        "GetCoinTextureString" => |s| {
            let amt = Option::<f64>::from_stack(s, 1)?.unwrap_or(0.0).max(0.0) as u64;
            let h = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            format_coin_texture(amt, h).into_stack(s)
        },
        "GetBasicCurrencyInfo" => |s| {
            let id = u32::from_stack(s, 1)?;
            let qty = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
            let row = {
                let h = sim(s)?;
                h.gameplay.currency_info.get(&id).cloned().or_else(|| {
                    match h.data_provider.currency_definition(id) {
                        DataLookup::Found { value, .. } => Some(value),
                        _ => None,
                    }
                })
            };
            let Some(v) = row else {
                return Val::Nil.into_stack(s);
            };
            let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let desc = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let icon = v.get("iconFileID").and_then(|x| x.as_u64()).unwrap_or(134400) as u32;
            let quality = v.get("quality").and_then(|x| x.as_u64()).unwrap_or(1) as u32;
            let display_amt = if qty > 0 {
                qty
            } else {
                v.get("quantity").and_then(|x| x.as_u64()).unwrap_or(0) as u32
            };
            let out = lua_obj!(s, {
                "icon" => icon,
                "quality" => quality,
                "displayAmount" => display_amt,
                "actualAmount" => display_amt,
            });
            let n = create_string(s, &name);
            let d = create_string(s, &desc);
            table_set(s, out, "name", n);
            table_set(s, out, "description", d);
            out.into_stack(s)
        },
        "GetCurrencyContainerInfo" => |s| Val::Nil.into_stack(s),
        "IsCurrencyContainer" => |s| false.into_stack(s),
        "GetCurrencyInfoFromLink" => |s| {
            let link = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            let Some(id) = parse_currency_id_from_link(&link) else {
                return Val::Nil.into_stack(s);
            };
            let row = {
                let h = sim(s)?;
                h.gameplay.currency_info.get(&id).cloned().or_else(|| {
                    match h.data_provider.currency_definition(id) {
                        DataLookup::Found { value, .. } => Some(value),
                        _ => None,
                    }
                })
            };
            row.map_or(Val::Nil, |v| json_to_lua_value(s, v)).into_stack(s)
        },
        "GetCurrencyListLink" => |s| {
            let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let entry = currency_entry_by_index(s, idx)?;
            match entry {
                Some((id, v)) => {
                    let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("Currency");
                    format!("|cffffffff|Hcurrency:{id}|h[{name}]|h|r").into_stack(s)
                }
                None => Val::Nil.into_stack(s),
            }
        },
    })?;

    if is_modern {
        c_ns!(state, "C_CurrencyInfo", {
            "GetAzeriteCurrencyID" => |s| 1553_u32.into_stack(s),
            "GetWarResourcesCurrencyID" => |s| 1560_u32.into_stack(s),
            "GetDragonIslesSuppliesCurrencyID" => |s| 2003_u32.into_stack(s),
            "GetCurrencyIDFromLink" => |s| {
                let link = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                parse_currency_id_from_link(&link).unwrap_or(0).into_stack(s)
            },
            "GetCurrencyLink" => |s| {
                let id = u32::from_stack(s, 1)?;
                let amt = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
                let name = sim(s)?
                    .gameplay
                    .currency_info
                    .get(&id)
                    .and_then(|v| v.get("name").and_then(|x| x.as_str()))
                    .unwrap_or("Currency")
                    .to_string();
                format!("|cffffffff|Hcurrency:{id}:{amt}|h[{name}]|h|r").into_stack(s)
            },
            "GetCurrencyDescription" => |s| {
                let id = u32::from_stack(s, 1)?;
                let desc = sim(s)?
                    .gameplay
                    .currency_info
                    .get(&id)
                    .and_then(|v| v.get("description").and_then(|x| x.as_str()))
                    .unwrap_or("")
                    .to_string();
                desc.into_stack(s)
            },
            "GetCurrencyListInfo" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let row = currency_entry_by_index(s, idx)?.map(|(_, v)| v);
                row.map_or(Val::Nil, |v| json_to_lua_value(s, v)).into_stack(s)
            },
            "GetBackpackCurrencyInfo" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let row = {
                    let h = sim(s)?;
                    idx.checked_sub(1)
                        .and_then(|i| h.gameplay.backpack_currencies.get(i as usize).copied())
                        .map(|id| {
                            let v = h.gameplay.currency_info.get(&id);
                            let name = v.and_then(|x| x.get("name")?.as_str()).unwrap_or("").to_string();
                            let qty = v.and_then(|x| x.get("quantity")?.as_u64()).unwrap_or(0) as u32;
                            let icon = v.and_then(|x| x.get("iconFileID")?.as_u64()).unwrap_or(134400) as u32;
                            (id, name, qty, icon)
                        })
                };
                let Some((id, name, qty, icon)) = row else {
                    return Val::Nil.into_stack(s);
                };
                let out = lua_obj!(s, {
                    "quantity" => qty,
                    "iconFileID" => icon,
                    "currencyTypesID" => id,
                });
                let n = create_string(s, &name);
                table_set(s, out, "name", n);
                out.into_stack(s)
            },
            "SetCurrencyBackpack" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let watch = !matches!(stack_val(s, 2), Val::Nil | Val::Bool(false));
                if let Some((id, _)) = currency_entry_by_index(s, idx)? {
                    let mut h = sim_mut(s)?;
                    let list = &mut h.gameplay.backpack_currencies;
                    if watch {
                        if !list.contains(&id) {
                            list.push(id);
                        }
                    } else {
                        list.retain(|&x| x != id);
                    }
                }
                Ok(0)
            },
            "SetCurrencyBackpackByID" => |s| {
                let id = u32::from_stack(s, 1)?;
                let watch = !matches!(stack_val(s, 2), Val::Nil | Val::Bool(false));
                let mut h = sim_mut(s)?;
                let list = &mut h.gameplay.backpack_currencies;
                if watch {
                    if !list.contains(&id) {
                        list.push(id);
                    }
                } else {
                    list.retain(|&x| x != id);
                }
                Ok(0)
            },
            "GetCurrencyFilter" => sim_get!(gameplay.currency_filter),
            "SetCurrencyFilter" => |s| {
                if sim(s)?.world.in_combat {
                    return Ok(0);
                }
                let f = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                sim_mut(s)?.gameplay.currency_filter = f;
                Ok(0)
            },
            "ExpandCurrencyList" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let expand = !matches!(stack_val(s, 2), Val::Nil | Val::Bool(false));
                let mut h = sim_mut(s)?;
                if expand {
                    h.gameplay.expanded_currency_headers.insert(idx);
                } else {
                    h.gameplay.expanded_currency_headers.remove(&idx);
                }
                Ok(0)
            },
            "SetCurrencyUnused" => |s| {
                let idx = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                let unused = !matches!(stack_val(s, 2), Val::Nil | Val::Bool(false));
                if let Some((id, _)) = currency_entry_by_index(s, idx)? {
                    let mut h = sim_mut(s)?;
                    if unused {
                        h.gameplay.unused_currencies.insert(id);
                    } else {
                        h.gameplay.unused_currencies.remove(&id);
                    }
                }
                Ok(0)
            },
            "PlayerHasMaxQuantity" => |s| {
                let id = u32::from_stack(s, 1)?;
                let maxed = sim(s)?
                    .gameplay
                    .currency_info
                    .get(&id)
                    .is_some_and(|v| {
                        let q = v.get("quantity").and_then(|x| x.as_u64()).unwrap_or(0);
                        let m = v.get("maxQuantity").and_then(|x| x.as_u64()).unwrap_or(0);
                        m > 0 && q >= m
                    });
                maxed.into_stack(s)
            },
            "PlayerHasMaxWeeklyQuantity" => |s| {
                let id = u32::from_stack(s, 1)?;
                let maxed = sim(s)?
                    .gameplay
                    .currency_info
                    .get(&id)
                    .is_some_and(|v| {
                        let q = v.get("quantityEarnedThisWeek").and_then(|x| x.as_u64()).unwrap_or(0);
                        let m = v.get("maxWeeklyQuantity").and_then(|x| x.as_u64()).unwrap_or(0);
                        m > 0 && q >= m
                    });
                maxed.into_stack(s)
            },
            "CanTransferCurrency" => |s| {
                let id = u32::from_stack(s, 1)?;
                let pct = sim(s)?.gameplay.currency_transfer_percent.get(&id).copied().unwrap_or(0.0);
                if pct > 0.0 {
                    (true, Val::Nil).into_stack(s)
                } else {
                    (false, 1_u32).into_stack(s)
                }
            },
            "GetCostToTransferCurrency" => |s| {
                let id = u32::from_stack(s, 1)?;
                let qty = Option::<u32>::from_stack(s, 2)?.unwrap_or(0);
                let pct = sim(s)?.gameplay.currency_transfer_percent.get(&id).copied().unwrap_or(100.0);
                let cost = if pct > 0.0 && pct < 100.0 {
                    ((f64::from(qty) * 100.0) / f64::from(pct)).ceil() as u32
                } else {
                    qty
                };
                cost.into_stack(s)
            },
            "IsAccountTransferableCurrency" => |s| {
                let id = u32::from_stack(s, 1)?;
                let ok = sim(s)?.gameplay.currency_transfer_percent.get(&id).is_some_and(|&p| p > 0.0);
                ok.into_stack(s)
            },
            "IsAccountWideCurrency" => |s| {
                let id = u32::from_stack(s, 1)?;
                let ok = sim(s)?
                    .gameplay
                    .currency_info
                    .get(&id)
                    .and_then(|v| v.get("isAccountWide")?.as_bool())
                    .unwrap_or(false);
                ok.into_stack(s)
            },
            "DoesCurrentFilterRequireAccountCurrencyData" => |s| false.into_stack(s),
            "DoesWarModeBonusApply" => |s| (false, false).into_stack(s),
            "FetchCurrencyDataFromAccountCharacters" => |s| create_table(s).into_stack(s),
            "FetchCurrencyTransferTransactions" => |s| create_table(s).into_stack(s),
            "GetFactionGrantedByCurrency" => |s| Val::Nil.into_stack(s),
            "GetPlayerCurrencyCategoryInfo" => |s| Val::Nil.into_stack(s),
            "IsAccountCharacterCurrencyDataReady" => |s| true.into_stack(s),
            "IsCurrencyTransferInProgress" => |s| false.into_stack(s),
            "IsCurrencyTransferTransactionDataReady" => |s| true.into_stack(s),
            "PickupCurrency" => |_| Ok(0),
            "RequestCurrencyDataForAccountCharacters" => |_| Ok(0),
            "RequestCurrencyFromAccountCharacter" => |_| Ok(0),
        })?;
    }

    if matches!(ch, ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2) {
        c_ns!(state, "C_CurrencyInfo", {
            "GetVcBalanceForTalebound" => |s| 0_u32.into_stack(s),
        })?;
    }
    Ok(())
}

fn player_location_unit_record(state: &mut LuaState) -> Option<crate::UnitRecord> {
    let loc = stack_val(state, 1);
    let guid = if matches!(loc, Val::Table(_)) {
        let g = table_get_static(state, loc, "guid");
        val_to_string(state, g)
    } else {
        val_to_string(state, loc)
    };
    let s = sim(state).ok()?;
    if let Some(g) = guid
        && let Some(u) = s.world.units.values().find(|u| u.guid == g)
    {
        return Some(u.clone());
    }
    s.world.units.get("player").cloned()
}

fn install_player_info(
    state: &mut LuaState,
    ch: ChannelId,
    is_modern: bool,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    c_ns!(state, "C_PlayerInfo", {
        "CanUseItem" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            (id > 0).into_stack(s)
        },
        "GetClass" => |s| {
            let Some(u) = player_location_unit_record(s) else {
                return Ok(0);
            };
            let cid = crate::c_api::specialization::CLASS_FILES
                .iter()
                .position(|&c| c == u.class_file)
                .map_or(1, |i| i as u32 + 1);
            (u.class_file.clone(), u.class_file, cid).into_stack(s)
        },
        "GetName" => |s| {
            player_location_unit_record(s).map(|u| u.name).into_stack(s)
        },
        "GetRace" => |s| {
            let race = player_location_unit_record(s).map(|_| 1_u32);
            race.into_stack(s)
        },
        "GetSex" => |s| {
            let sex = player_location_unit_record(s).map(|_| 2_u32);
            sex.into_stack(s)
        },
        "GetPetStableCreatureDisplayInfoID" => |s| 0_u32.into_stack(s),
        "GetPlayerCharacterData" => |s| {
            let u = sim(s)?.world.units.get("player").cloned();
            let Some(u) = u else {
                return Val::Nil.into_stack(s);
            };
            let out = lua_obj!(s, {
                "sex" => 2_u32,
                "hasHeritageArmor" => false,
            });
            let name = create_string(s, &u.name);
            let cls = create_string(s, &u.class_file);
            table_set(s, out, "name", name);
            table_set(s, out, "fileName", cls);
            out.into_stack(s)
        },
        "HasVisibleInvSlot" => |s| {
            let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            (1..=19).contains(&slot).into_stack(s)
        },
        "IsConnected" => |s| player_location_unit_record(s).is_some().into_stack(s),
        "IsDisplayRaceNative" => |s| true.into_stack(s),
        "IsMirrorImage" => |s| false.into_stack(s),
        "IsPlayerInRPE" => |s| false.into_stack(s),
        "IsSelfFoundActive" => |s| {
            let active = {
                let h = sim(s)?;
                h.gameplay.self_found_units.contains("player")
                    || (h.hardcore_realm && h.gameplay.game_rules.contains_key("22"))
            };
            active.into_stack(s)
        },
        "UnitIsSameServer" => |s| player_location_unit_record(s).is_some().into_stack(s),
    })?;

    if is_modern {
        c_ns!(state, "C_PlayerInfo", {
            "CanPlayerEnterChromieTime" => sim_get!(gameplay.chromie_time_eligible),
            "CanPlayerUseAreaLoot" => |s| true.into_stack(s),
            "CanPlayerUseMountEquipment" => |s| (true, "").into_stack(s),
            "GetContentDifficultyCreatureForPlayer" => |s| 2_u32.into_stack(s),
            "GetContentDifficultyQuestForPlayer" => |s| 2_u32.into_stack(s),
            "GetGlidingInfo" => |s| {
                let (gliding, can_glide, speed) = {
                    let h = sim(s)?;
                    let m = &h.gameplay.movement;
                    (m.flying, m.mounted || m.flying, m.speed)
                };
                (gliding, can_glide, speed).into_stack(s)
            },
            "GetInstancesUnlockedAtLevel" => |s| create_table(s).into_stack(s),
            "HasAccountInventoryLock" => |s| false.into_stack(s),
            "IsAccountBankEnabled" => |s| true.into_stack(s),
            "IsCharacterBankEnabled" => |s| true.into_stack(s),
            "IsPlayerEligibleForNPE" => |s| (false, "").into_stack(s),
            "IsPlayerEligibleForNPEv2" => |s| (false, "").into_stack(s),
            "IsPlayerInChromieTime" => |s| false.into_stack(s),
            "IsPlayerInTimerunningHeroicWorldTier" => |s| false.into_stack(s),
            "IsReturningCharacter" => |s| false.into_stack(s),
            "IsTradingPostAvailable" => |s| true.into_stack(s),
            "IsTravelersLogAvailable" => |s| true.into_stack(s),
        })?;
    } else {
        c_ns!(state, "C_PlayerInfo", {
            "IsXPUserDisabled" => sim_get!(gameplay.xp_user_disabled),
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_PlayerInfo", {
            "IsExpansionLandingPageUnlockedForPlayer" => |s| true.into_stack(s),
        })?;
    }

    if ch == ChannelId::Ptr2 {
        c_ns!(state, "C_PlayerInfo", {
            "IsUnitSelfFound" => |s| {
                let unit = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let found = {
                    let h = sim(s)?;
                    h.gameplay.self_found_units.contains(&unit)
                        || (unit == "player" && h.hardcore_realm && h.gameplay.game_rules.contains_key("22"))
                };
                found.into_stack(s)
            },
        })?;
    }

    Ok(())
}

fn parse_item_guid(guid: &str) -> Option<(i32, usize, u32)> {
    // Format: Item-0-0-<bag>-<slot>-<item_id>
    let mut parts = guid.strip_prefix("Item-")?.split('-');
    let _r = parts.next()?;
    let _s = parts.next()?;
    let bag: i32 = parts.next()?.parse().ok()?;
    let slot: usize = parts.next()?.parse().ok()?;
    let id: u32 = parts.next()?.parse().ok()?;
    Some((bag, slot, id))
}

fn format_item_guid(bag: i32, slot: usize, id: u32) -> String {
    format!("Item-0-0-{bag}-{slot}-{id}")
}

fn install_item(
    state: &mut LuaState,
    ch: ChannelId,
    is_modern: bool,
    is_modern_non_beta: bool,
) -> LuaResult<()> {
    c_ns!(state, "C_Item", {
        "ActionBindsItem" => |_| Ok(0),
        "BindEnchant" => |_| Ok(0),
        "ConfirmBindOnUse" => |_| Ok(0),
        "ConfirmNoRefundOnUse" => |_| Ok(0),
        "ConfirmOnUse" => |_| Ok(0),
        "DropItemOnUnit" => |_| Ok(0),
        "EndBoundTradeable" => |_| Ok(0),
        "EndRefund" => |_| Ok(0),
        "ReplaceEnchant" => |_| Ok(0),
        "ReplaceTradeEnchant" => |_| Ok(0),
        "CanBeRefunded" => |s| false.into_stack(s),
        "CanItemTransmogAppearance" => |s| (item_location_id(s, 1).is_some(), Val::Nil).into_stack(s),
        "DoesItemContainSpec" => |s| item_id(s).is_some().into_stack(s),
        "EquipItemByName" => equip_item_by_name,
        "UseItemByName" => |_| Ok(0),
        "PickupItem" => |s| {
            if let Some(id) = item_id(s) {
                crate::lua_api::globals::cursor::place(
                    s,
                    Some(crate::lua_api::globals::cursor::Cursor::Item {
                        item_id: id,
                        stack_count: 1,
                        origin: crate::lua_api::globals::cursor::ItemOrigin::Bag { bag: 0, slot: 1 },
                    }),
                )?;
            }
            Ok(0)
        },
        "GetAppliedItemTransmogInfo" => item_transmog_info,
        "GetBaseItemTransmogInfo" => item_transmog_info,
        "GetCurrentItemTransmogInfo" => item_transmog_info,
        "GetItemChildInfo" => |s| create_table(s).into_stack(s),
        "GetItemCreationContext" => |s| {
            match item_id(s) {
                Some(id) => (id, "").into_stack(s),
                None => Ok(0),
            }
        },
        "GetItemGUID" => |s| {
            let guid = if let Some((bag, slot)) = item_location_bag_slot(s, 1) {
                item_location_id(s, 1).map(|id| format_item_guid(bag, slot, id))
            } else {
                item_location_id(s, 1).map(|id| format_item_guid(-1, 0, id))
            };
            guid.into_stack(s)
        },
        "GetItemGemID" => |s| Val::Nil.into_stack(s),
        "GetItemID" => |s| item_location_id(s, 1).into_stack(s),
        "GetItemIDForItemInfo" => |s| item_id(s).into_stack(s),
        "GetItemIcon" => |s| {
            let Some(id) = item_location_id(s, 1) else {
                return Val::Nil.into_stack(s);
            };
            let icon = match sim(s)?.data_provider.item_icon(id) {
                DataLookup::Found { value, .. } => Some(value),
                _ => Some(134400),
            };
            icon.into_stack(s)
        },
        "GetItemInventorySlotInfo" => |s| {
            let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            inv_type_name(slot).into_stack(s)
        },
        "GetItemInventorySlotKey" => |s| {
            let slot = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            inv_type_key(slot).into_stack(s)
        },
        "GetItemInventoryType" => |s| {
            let Some(id) = item_location_id(s, 1) else {
                return Val::Nil.into_stack(s);
            };
            let inv_t = match sim(s)?.data_provider.instant_item(id) {
                DataLookup::Found { value, .. } => Some(u32::from(value.inventory_type)),
                _ => Some(0),
            };
            inv_t.into_stack(s)
        },
        "GetItemMaxStackSize" => |s| item_location_id(s, 1).map(|_| 1_u32).into_stack(s),
        "GetItemName" => |s| {
            let Some(id) = item_location_id(s, 1) else {
                return Val::Nil.into_stack(s);
            };
            let name = match sim(s)?.data_provider.item_tooltip(crate::ItemTooltipQuery::Item(id)) {
                DataLookup::Found { value, .. } => Some(value.name),
                _ => Some(format!("Item {id}")),
            };
            name.into_stack(s)
        },
        "GetItemNumAddedSockets" => |s| 0_u32.into_stack(s),
        "GetItemNumSockets" => |s| 0_u32.into_stack(s),
        "GetItemSetInfo" => |s| {
            let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
            let name = sim(s)?
                .gameplay
                .item_set_catalog
                .sets
                .iter()
                .find(|set| set.set_id == id)
                .map(|set| set.name.clone());
            name.into_stack(s)
        },
        "GetItemSpecInfo" => |s| create_table(s).into_stack(s),
        "GetItemUniqueness" => |s| (Val::Nil, Val::Nil).into_stack(s),
        "GetItemUniquenessByID" => |s| (false, Val::Nil, 0_u32, 0_u32).into_stack(s),
        "GetStackCount" => |s| {
            let count = if let Some((bag, slot)) = item_location_bag_slot(s, 1) {
                sim(s)?
                    .bags
                    .get(&bag)
                    .and_then(|slots| slots.get(slot.checked_sub(1)?).copied().flatten())
                    .map_or(0, |(_, cnt)| cnt)
            } else {
                u32::from(item_location_id(s, 1).is_some())
            };
            count.into_stack(s)
        },
        "IsArtifactPowerItem" => |s| false.into_stack(s),
        "IsBound" => |s| {
            let is_equip = matches!(stack_val(s, 1), Val::Table(t) if table_get(s, Val::Table(t), "equipmentSlotIndex").as_number().is_some());
            is_equip.into_stack(s)
        },
        "IsConsumableItem" => |s| false.into_stack(s),
        "IsCurrentItem" => |s| false.into_stack(s),
        "IsEquippableItem" => |s| {
            let eq = item_id(s).is_some_and(|id| {
                matches!(
                    sim(s).ok().map(|h| h.data_provider.instant_item(id)),
                    Some(DataLookup::Found { value, .. }) if value.inventory_type > 0
                )
            });
            eq.into_stack(s)
        },
        "IsEquippedItem" => |s| {
            let eq = item_id(s).is_some_and(|id| {
                sim(s)
                    .ok()
                    .and_then(|h| h.equipment.get("player").map(|m| m.values().any(|&v| v == id)))
                    .unwrap_or(false)
            });
            eq.into_stack(s)
        },
        "IsEquippedItemType" => |s| false.into_stack(s),
        "IsHarmfulItem" => |s| false.into_stack(s),
        "IsHelpfulItem" => |s| false.into_stack(s),
        "IsItemDataCached" => |s| item_location_id(s, 1).is_some().into_stack(s),
        "LockItem" => |s| {
            if let Some((bag, slot)) = item_location_bag_slot(s, 1) {
                sim_mut(s)?.gameplay.inventory.locked_slots.insert((bag, slot));
            }
            Ok(0)
        },
        "UnlockItem" => |s| {
            if let Some((bag, slot)) = item_location_bag_slot(s, 1) {
                sim_mut(s)?.gameplay.inventory.locked_slots.remove(&(bag, slot));
            }
            Ok(0)
        },
        "LockItemByGUID" => |s| {
            let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            if let Some((bag, slot, _)) = parse_item_guid(&guid) {
                sim_mut(s)?.gameplay.inventory.locked_slots.insert((bag, slot));
            }
            if !guid.is_empty() {
                sim_mut(s)?.gameplay.locked_item_guids.insert(guid);
            }
            Ok(0)
        },
        "UnlockItemByGUID" => |s| {
            let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
            if let Some((bag, slot, _)) = parse_item_guid(&guid) {
                sim_mut(s)?.gameplay.inventory.locked_slots.remove(&(bag, slot));
            }
            sim_mut(s)?.gameplay.locked_item_guids.remove(&guid);
            Ok(0)
        },
        "RequestLoadItemData" => |s| {
            if let Some(id) = item_location_id(s, 1) {
                sim_mut(s)?.events.push(Event {
                    name: "ITEM_DATA_LOAD_RESULT".into(),
                    args: vec![EventArg::Number(id.into()), EventArg::Boolean(true)],
                });
            }
            Ok(0)
        },
    })?;

    if is_modern {
        c_ns!(state, "C_Item", {
            "CanScrapItem" => |s| false.into_stack(s),
            "CanViewItemPowers" => |s| false.into_stack(s),
            "DoesItemMatchBonusTreeReplacement" => |s| false.into_stack(s),
            "DoesItemMatchTargetEnchantingSpell" => |s| false.into_stack(s),
            "DoesItemMatchTrackJump" => |s| false.into_stack(s),
            "GetDelvePreviewItemLink" => |s| {
                let id = Option::<u32>::from_stack(s, 1)?.unwrap_or(0);
                if id == 0 {
                    return Val::Nil.into_stack(s);
                }
                format!("|cffa335ee|Hitem:{id}::::::::80:::::|h[Delve Item {id}]|h|r").into_stack(s)
            },
            "GetDelvePreviewItemQuality" => |s| 4_u32.into_stack(s),
            "GetFirstTriggeredSpellForItem" => |s| Val::Nil.into_stack(s),
            "GetItemConversionOutputIcon" => |s| Val::Nil.into_stack(s),
            "GetItemIDByGUID" => |s| {
                let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                parse_item_guid(&guid).map(|(_, _, id)| id).into_stack(s)
            },
            "GetItemLearnTransmogSet" => |s| Val::Nil.into_stack(s),
            "GetItemLocation" => |s| {
                let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let Some((bag, slot, _)) = parse_item_guid(&guid) else {
                    return Val::Nil.into_stack(s);
                };
                if bag >= 0 && slot >= 1 {
                    lua_obj!(s, { "bagID" => bag, "slotIndex" => slot as u32 }).into_stack(s)
                } else {
                    Val::Nil.into_stack(s)
                }
            },
            "GetItemStatDelta" => |s| create_table(s).into_stack(s),
            "GetLimitedCurrencyItemInfo" => |_| Ok(0),
            "GetSetBonusesForSpecializationByItemID" => |s| create_table(s).into_stack(s),
            "IsAnimaItemByID" => |s| false.into_stack(s),
            "IsCorruptedItem" => |s| false.into_stack(s),
            "IsCosmeticItem" => |s| false.into_stack(s),
            "IsCurioItem" => |s| false.into_stack(s),
            "IsDecorItem" => |s| false.into_stack(s),
            "IsDressableItemByID" => |s| item_id(s).is_some().into_stack(s),
            "IsItemBindToAccount" => |s| false.into_stack(s),
            "IsItemConduit" => |s| false.into_stack(s),
            "IsItemConvertibleAndValidForPlayer" => |s| false.into_stack(s),
            "IsItemCorrupted" => |s| false.into_stack(s),
            "IsItemCorruptionRelated" => |s| false.into_stack(s),
            "IsItemCorruptionResistant" => |s| false.into_stack(s),
            "IsItemGUIDInInventory" => |s| {
                let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let valid = parse_item_guid(&guid).is_some_and(|(bag, slot, id)| {
                    slot >= 1
                        && sim(s)
                            .ok()
                            .and_then(|h| h.bags.get(&bag)?.get(slot - 1).copied().flatten())
                            .is_some_and(|(found, _)| found == id)
                });
                valid.into_stack(s)
            },
            "IsItemSpecificToPlayerClass" => |s| false.into_stack(s),
            "IsRelicItem" => |s| false.into_stack(s),
            "ReplaceTradeskillEnchant" => |_| Ok(0),
        })?;
    } else {
        c_ns!(state, "C_Item", {
            "IsDressableItem" => |s| item_id(s).is_some().into_stack(s),
        })?;
    }

    if is_modern_non_beta {
        c_ns!(state, "C_Item", {
            "ConfirmDeleteItem" => |_| Ok(0),
            "DeleteItem" => |s| {
                if sim(s)?.world.in_combat {
                    return Ok(0);
                }
                let guid = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                if let Some((bag, slot, id)) = parse_item_guid(&guid)
                    && slot >= 1
                {
                    let mut h = sim_mut(s)?;
                    if let Some(entry) = h.bags.get_mut(&bag).and_then(|v| v.get_mut(slot - 1))
                        && entry.is_some_and(|(found, _)| found == id)
                    {
                        *entry = None;
                    }
                }
                Ok(0)
            },
            "DoesItemMatchSpellItemCondition" => |s| {
                let matched = sim(s)?
                    .gameplay
                    .pending_spell
                    .as_ref()
                    .is_some_and(|p| p.item_condition);
                matched.into_stack(s)
            },
        })?;
    }

    if ch == ChannelId::Ptr2 {
        c_ns!(state, "C_Item", {
            "GetItemSetFlags" => |s| 0_u32.into_stack(s),
        })?;
    }

    Ok(())
}

fn item_transmog_info(state: &mut LuaState) -> LuaResult<u32> {
    if item_location_id(state, 1).is_none() {
        return Val::Nil.into_stack(state);
    }
    lua_obj!(state, {
        "appearanceID" => 0_u32,
        "secondaryAppearanceID" => 0_u32,
        "illusionID" => 0_u32,
    })
    .into_stack(state)
}

fn equip_item_by_name(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = item_id(state) else {
        return Ok(0);
    };
    let slot = Option::<u32>::from_stack(state, 2)?.unwrap_or(16);
    if sim(state)?.world.in_combat {
        return Ok(0);
    }
    sim_mut(state)?
        .equipment
        .entry("player".into())
        .or_default()
        .insert(slot, id);
    crate::lua_api::frame::event(
        state,
        "PLAYER_EQUIPMENT_CHANGED",
        &[Val::Num(f64::from(slot)), Val::Bool(true)],
    )?;
    Ok(0)
}

fn inv_type_name(slot: u32) -> &'static str {
    match slot {
        1 => "Head",
        2 => "Neck",
        3 => "Shoulder",
        4 => "Shirt",
        5 | 20 => "Chest",
        6 => "Waist",
        7 => "Legs",
        8 => "Feet",
        9 => "Wrist",
        10 => "Hands",
        11 => "Finger",
        12 => "Trinket",
        13 => "One-Hand",
        14 => "Off Hand",
        15 | 26 => "Ranged",
        16 => "Back",
        17 => "Two-Hand",
        18 => "Bag",
        19 => "Tabard",
        21 => "Main Hand",
        22 | 23 => "Off Hand",
        _ => "",
    }
}

fn inv_type_key(slot: u32) -> &'static str {
    match slot {
        1 => "INVTYPE_HEAD",
        2 => "INVTYPE_NECK",
        3 => "INVTYPE_SHOULDER",
        4 => "INVTYPE_BODY",
        5 => "INVTYPE_CHEST",
        6 => "INVTYPE_WAIST",
        7 => "INVTYPE_LEGS",
        8 => "INVTYPE_FEET",
        9 => "INVTYPE_WRIST",
        10 => "INVTYPE_HAND",
        11 => "INVTYPE_FINGER",
        12 => "INVTYPE_TRINKET",
        13 => "INVTYPE_WEAPON",
        14 => "INVTYPE_SHIELD",
        15 => "INVTYPE_RANGED",
        16 => "INVTYPE_CLOAK",
        17 => "INVTYPE_2HWEAPON",
        18 => "INVTYPE_BAG",
        19 => "INVTYPE_TABARD",
        20 => "INVTYPE_ROBE",
        21 => "INVTYPE_WEAPONMAINHAND",
        22 => "INVTYPE_WEAPONOFFHAND",
        23 => "INVTYPE_HOLDABLE",
        26 => "INVTYPE_RANGEDRIGHT",
        _ => "",
    }
}
