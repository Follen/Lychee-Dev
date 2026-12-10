// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/bank_storage_verbs.rs, lua_api/globals/real/guild_bank_withdrawal.rs, GPL-3.0-only).
use super::*;
use crate::{
    DataLookup,
    bridge::IntoStack,
    lua_api::{
        frame::event,
        globals::cursor::{Cursor, ItemOrigin, place},
    },
    ports::ItemTooltipQuery,
};
const MAX_BANK_BAG_SLOTS: i32 = 7;
fn location(s: &mut LuaState) -> LuaResult<(i32, i32)> {
    Ok((i32::from_stack(s, 1)?, i32::from_stack(s, 2)?))
}
fn tab_index(tab: i32) -> Option<usize> {
    usize::try_from(tab).ok()?.checked_sub(1)
}
fn get_info(s: &mut LuaState) -> LuaResult<u32> {
    let key = location(s)?;
    let host = borrow_state(s)?;
    let Some(&(id, count)) = host.gameplay.guild.bank.items.get(&key) else {
        return Ok(0);
    };
    let icon = match host.data_provider.item_icon(id) {
        DataLookup::Found { value, .. } if value != 0 => value,
        _ => 134400,
    };
    let quality = match host.data_provider.item_vendor_value(id) {
        DataLookup::Found {
            value: (quality, _),
            ..
        } => quality,
        _ => 0,
    };
    let hidden = crate::c_api::container::filtered(&host, id);
    drop(host);
    (icon, count, false, hidden).into_stack(s)?;
    s.push(Val::Num(quality.into()));
    Ok(5)
}
fn get_link(s: &mut LuaState) -> LuaResult<u32> {
    let key = location(s)?;
    let host = borrow_state(s)?;
    let link = host
        .gameplay
        .guild
        .bank
        .items
        .get(&key)
        .and_then(
            |&(id, _)| match host.data_provider.item_tooltip(ItemTooltipQuery::Item(id)) {
                DataLookup::Found { value, .. } => value.link,
                _ => None,
            },
        );
    drop(host);
    link.into_stack(s)
}
fn store(s: &mut LuaState) -> LuaResult<u32> {
    let key = location(s)?;
    let Some(index) = tab_index(key.0) else {
        return Ok(0);
    };
    let mut host = borrow_state_mut(s)?;
    let crate::SimState { gameplay, bags, .. } = &mut *host;
    let bank = &mut gameplay.guild.bank;
    let Some(tab) = bank.tabs.get_mut(index) else {
        return Ok(0);
    };
    if !tab.is_viewable || tab.remaining_withdrawals == 0 {
        return Ok(0);
    }
    let Some(item) = bank.items.get(&key).copied() else {
        return Ok(0);
    };
    let Some((bag, slot)) = bags
        .range_mut(0..=5)
        .filter(|(id, _)| {
            gameplay
                .inventory
                .bag_info
                .get(id)
                .is_none_or(|bag| bag.family == 0)
        })
        .find_map(|(&bag, slots)| {
            slots
                .iter_mut()
                .enumerate()
                .find(|(i, v)| {
                    v.is_none() && !gameplay.inventory.locked_slots.contains(&(bag, i + 1))
                })
                .map(|(_, slot)| (bag, slot))
        })
    else {
        return Ok(0);
    };
    *slot = Some(item);
    bank.items.remove(&key);
    if tab.remaining_withdrawals > 0 {
        tab.remaining_withdrawals -= 1;
    }
    drop(host);
    event(s, "GUILDBANKBAGSLOTS_CHANGED", &[])?;
    event(s, "BAG_UPDATE", &[Val::Num(bag.into())])?;
    event(s, "BAG_UPDATE_DELAYED", &[])?;
    Ok(0)
}
fn split(s: &mut LuaState) -> LuaResult<u32> {
    let key = location(s)?;
    let count = u32::from_stack(s, 3)?;
    let Some(index) = tab_index(key.0).filter(|i| *i < 8) else {
        return Ok(0);
    };
    let mut host = borrow_state_mut(s)?;
    if host.gameplay.cursor.is_some() {
        return Ok(0);
    }
    let bank = &mut host.gameplay.guild.bank;
    if !bank.open || !(1..=98).contains(&key.1) {
        return Ok(0);
    }
    let Some(tab) = bank.tabs.get_mut(index) else {
        return Ok(0);
    };
    if !tab.is_viewable || tab.remaining_withdrawals == 0 {
        return Ok(0);
    }
    let Some((id, stack)) = bank.items.get_mut(&key) else {
        return Ok(0);
    };
    if count == 0 || count >= *stack {
        return Ok(0);
    }
    *stack -= count;
    let item_id = *id;
    if tab.remaining_withdrawals > 0 {
        tab.remaining_withdrawals -= 1;
    }
    drop(host);
    place(
        s,
        Some(Cursor::Item {
            item_id,
            stack_count: count,
            origin: ItemOrigin::GuildBank,
        }),
    )?;
    event(s, "GUILDBANKBAGSLOTS_CHANGED", &[])?;
    Ok(0)
}
fn pickup(s: &mut LuaState) -> LuaResult<u32> {
    let key = location(s)?;
    let Some(index) = tab_index(key.0) else {
        return Ok(0);
    };
    let mut host = borrow_state_mut(s)?;
    if host.profile.source_family != crate::SourceFamily::Mainline {
        return Ok(0);
    }
    let Some(Cursor::Item {
        item_id,
        stack_count,
        origin: ItemOrigin::Bag { .. },
    }) = host.gameplay.cursor
    else {
        return Ok(0);
    };
    let bank = &mut host.gameplay.guild.bank;
    if !bank.open
        || !(1..=98).contains(&key.1)
        || !bank
            .tabs
            .get(index)
            .is_some_and(|t| t.is_viewable && t.can_deposit)
        || bank.items.contains_key(&key)
    {
        return Ok(0);
    }
    bank.items.insert(key, (item_id, stack_count));
    drop(host);
    place(s, None)?;
    event(s, "GUILDBANKBAGSLOTS_CHANGED", &[])?;
    Ok(0)
}
fn get_num_bank_slots(state: &mut LuaState) -> LuaResult<u32> {
    let slots = borrow_state(state)?.gameplay.bank.purchased_bag_slots;
    state.push(Val::Num(slots as f64));
    state.push(Val::Bool(slots >= MAX_BANK_BAG_SLOTS));
    Ok(2)
}

fn get_bank_slot_cost(state: &mut LuaState) -> LuaResult<u32> {
    let purchased_slots = i32::from_stack(state, 1).unwrap_or(0);
    let cost = 1_000 * (i64::from(purchased_slots) + 1);
    state.push(Val::Num(cost as f64));
    Ok(1)
}

fn purchase_slot(state: &mut LuaState) -> LuaResult<u32> {
    let mut sim = borrow_state_mut(state)?;
    sim.gameplay.bank.purchased_bag_slots =
        (sim.gameplay.bank.purchased_bag_slots + 1).min(MAX_BANK_BAG_SLOTS);
    Ok(0)
}

fn bank_button_id_to_inv_slot_id(state: &mut LuaState) -> LuaResult<u32> {
    let button_id = i32::from_stack(state, 1).unwrap_or(0);
    let is_bag = bool::from_stack(state, 2).unwrap_or(false);
    let inv_slot_id = if is_bag {
        bank_bag_inventory_slot_id(button_id)
    } else {
        button_id
    };
    state.push(Val::Num(inv_slot_id as f64));
    Ok(1)
}

fn bank_bag_inventory_slot_id(button_id: i32) -> i32 {
    68i32.saturating_add(button_id)
}

fn get_guild_tabard_files(state: &mut LuaState) -> LuaResult<u32> {
    state.push(Val::Num(180159.0));
    state.push(Val::Num(180158.0));
    state.push(Val::Nil);
    state.push(Val::Nil);
    state.push(Val::Nil);
    state.push(Val::Nil);
    Ok(6)
}
pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    for (name, f) in [
        ("GetGuildBankItemInfo", get_info as RustFn),
        ("GetGuildBankItemLink", get_link),
        ("PickupGuildBankItem", pickup),
        ("GetGuildTabardFiles", get_guild_tabard_files),
        ("GetNumBankSlots", get_num_bank_slots),
        ("GetBankSlotCost", get_bank_slot_cost),
        ("PurchaseSlot", purchase_slot),
        ("BankButtonIDToInvSlotID", bank_button_id_to_inv_slot_id),
    ] {
        s.register_function(name, f)?;
    }
    if borrow_state(s)?.profile.source_family.is_mainline_family() {
        s.register_function("SplitGuildBankItem", split)?;
        s.register_function("AutoStoreGuildBankItem", store)?;
    }
    Ok(())
}
