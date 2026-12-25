use crate::{
    bridge::FromStack,
    lua_api::{frame::event, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_loot.rs, GPL-3.0-only).

fn legacy_loot_mode(state: &mut LuaState) -> LuaResult<u32> {
    lua_values!(state, sim(state)?.gameplay.legacy_loot_mode)
}
fn roll_duration(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    // INFERRED: refresh keeps the original timer maximum, not its current value.
    let duration = sim(state)?.gameplay.loot_rolls.get(&id).copied();
    lua_values!(state, duration.map_or(Val::Nil, Val::Num))
}
c_ns_fns! { loot, "C_Loot";
    "GetLootRollDuration" => roll_duration,
    "IsLegacyLootModeEnabled" => legacy_loot_mode,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/c_loot.rs, GPL-3.0-only).

fn auto_loot(s: &mut LuaState) -> LuaResult<u32> {
    let slots = sim(s)?
        .gameplay
        .pending_loot
        .as_ref()
        .map(Vec::len)
        .unwrap_or_default();
    for slot in 0..slots {
        let bag_id = {
            let mut host = sim_mut(s)?;
            let Some(item) = host
                .gameplay
                .pending_loot
                .as_ref()
                .and_then(|loot| loot.get(slot))
                .copied()
                .flatten()
            else {
                continue;
            };
            let Some((bag, index, empty)) = host
                .bags
                .iter_mut()
                .filter(|(id, _)| (0..=4).contains(*id))
                .find_map(|(id, slots)| {
                    slots
                        .iter_mut()
                        .enumerate()
                        .find(|(_, place)| place.is_none())
                        .map(|(index, place)| (*id, index, place))
                })
            else {
                break;
            };
            *empty = Some(item);
            host.gameplay
                .new_bag_items
                .insert((bag, index as i32 + 1), item.0);
            host.gameplay.pending_loot.as_mut().unwrap()[slot] = None;
            bag
        };
        event(s, "LOOT_SLOT_CLEARED", &[Val::Num((slot + 1) as f64)])?;
        event(s, "BAG_UPDATE", &[Val::Num(bag_id.into())])?;
    }
    let closed = sim(s)?
        .gameplay
        .pending_loot
        .as_ref()
        .is_some_and(|loot| loot.iter().all(Option::is_none));
    if closed {
        sim_mut(s)?.gameplay.pending_loot = None;
        event(s, "LOOT_CLOSED", &[])?;
    }
    Ok(0)
}
c_ns_fns! { loot_frame, "C_LootFrame";
    "TryAutoLoot" => auto_loot,
}

// Adapted from Osso/wow-ui-sim@41075c91 (c_api/new_items.rs, GPL-3.0-only).

fn read_slot(state: &mut LuaState) -> LuaResult<(i32, i32)> {
    Ok((i32::from_stack(state, 1)?, i32::from_stack(state, 2)?))
}

fn is_new_item(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_slot(state)?;
    let is_new = {
        let sim = sim(state)?;
        let item = slot
            .1
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| sim.bags.get(&slot.0)?.get(i))
            .and_then(|row| row.map(|(id, _)| id));
        item.is_some_and(|id| sim.gameplay.new_bag_items.get(&slot) == Some(&id))
    };
    lua_values!(state, is_new)
}

fn remove_new_item(state: &mut LuaState) -> LuaResult<u32> {
    let slot = read_slot(state)?;
    sim_mut(state)?.gameplay.new_bag_items.remove(&slot);
    Ok(0)
}

c_ns_fns! { new_items, "C_NewItems";
    "IsNewItem" => is_new_item,
    "RemoveNewItem" => remove_new_item,
    "ClearAll" => sim_set!(|h| h.gameplay.new_bag_items.clear()),
}

// Adapted from Osso/wow-ui-sim@38bd13b44 (c_api/c_wow_token_ui.rs, GPL-3.0-only).
pub(super) fn wow_token_ui(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_WowTokenUI", {
        "StartTokenSell" => |s| {
            let guid = String::from_stack(s, 1)?;
            if guid.starts_with("Item-") {
                crate::lua_api::sim_mut(s)?
                    .gameplay
                    .wow_token
                    .pending_sell_token = Some(guid);
            }
            Ok(0)
        },
    })?;
    let channel = crate::lua_api::sim(state)?.profile.channel;
    if matches!(
        channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Forever
            | lychee_core::ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_WowTokenUI", {
            "ShouldDisplayInAuctionHouse" => sim_get!(|h| {
                matches!(
                    h.profile.channel,
                    lychee_core::ChannelId::Ptr | lychee_core::ChannelId::Ptr2
                ) || h.gameplay.wow_token.auction_house_feature_enabled
            }),
        })?;
    }
    Ok(())
}
