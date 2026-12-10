// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/item_spell/c_container.rs and c_api/container_preferences.rs, GPL-3.0-only).
use crate::{
    DataLookup, SimState,
    bridge::{FromStack, IntoStack, stack_val},
    lua_api::methods::*,
    ports::ItemTooltipQuery,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
type Field = fn(&mut SimState) -> &mut bool;
pub struct BagInfo {
    pub name: String,
    pub family: u32,
    pub inventory_slot: Option<u32>,
}
const BACKPACK_BAG_INDEX: i32 = 0;
const BAG_SLOT_FLAG_DISABLE_AUTO_SORT: i32 = 1;
const BAG_SLOT_FLAG_EXCLUDE_JUNK_SELL: i32 = 64;
fn bag_slot_flag_is_set(s: &LuaState, bag: i32, flag: i32) -> LuaResult<bool> {
    let host = borrow_state(s)?;
    let inv = &host.gameplay.inventory;
    Ok(match flag {
        1 => inv.bag_sort_disabled.contains(&bag),
        64 => inv.junk_sale_disabled.contains(&bag),
        _ => inv.bag_slot_flags.contains(&(bag, flag)),
    })
}
fn set_bag_slot_flag(s: &LuaState, bag: i32, flag: i32, value: bool) -> LuaResult<()> {
    let mut host = borrow_state_mut(s)?;
    let inv = &mut host.gameplay.inventory;
    if flag == 1 || flag == 64 {
        let set = if flag == 1 {
            &mut inv.bag_sort_disabled
        } else {
            &mut inv.junk_sale_disabled
        };
        if value {
            set.insert(bag);
        } else {
            set.remove(&bag);
        }
    } else if value {
        inv.bag_slot_flags.insert((bag, flag));
    } else {
        inv.bag_slot_flags.remove(&(bag, flag));
    }
    Ok(())
}
fn free_slots(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let slots: Vec<_> = borrow_state(s)?
        .bags
        .get(&id)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, row)| row.is_none())
        .map(|(i, _)| i + 1)
        .collect();
    let a = create_table(s);
    for (i, slot) in slots.into_iter().enumerate() {
        super::set_table_array(s, a, i as i64 + 1, Val::Num(slot as f64))
    }
    a.into_stack(s)
}
fn free_count(s: &mut LuaState) -> LuaResult<u32> {
    let id = i32::from_stack(s, 1)?;
    let host = borrow_state(s)?;
    let free = host
        .bags
        .get(&id)
        .into_iter()
        .flatten()
        .filter(|r| r.is_none())
        .count() as u32;
    let family = host
        .gameplay
        .inventory
        .bag_info
        .get(&id)
        .map_or(0, |b| b.family);
    drop(host);
    (free, family).into_stack(s)
}
fn total_free(s: &mut LuaState) -> LuaResult<u32> {
    let n = borrow_state(s)?
        .bags
        .range(0..=5)
        .flat_map(|(_, slots)| slots)
        .filter(|r| r.is_none())
        .count();
    (n as u32).into_stack(s)
}
fn bag_item(s: &LuaState) -> LuaResult<Option<(u32, u32)>> {
    let bag = i32::from_stack(s, 1)?;
    let slot = u32::from_stack(s, 2)?;
    let host = borrow_state(s)?;
    Ok(slot
        .checked_sub(1)
        .and_then(|i| host.bags.get(&bag)?.get(i as usize).copied().flatten()))
}
fn has_item(s: &mut LuaState) -> LuaResult<u32> {
    bag_item(s)?.is_some().into_stack(s)
}
fn link(s: &mut LuaState) -> LuaResult<u32> {
    let host = borrow_state(s)?;
    let result = bag_item(s)?.and_then(|(id, _)| item_link(&host, id));
    drop(host);
    result.into_stack(s)
}
fn item_link(host: &SimState, id: u32) -> Option<String> {
    host.gameplay
        .inventory
        .item_links
        .get(&id)
        .cloned()
        .or_else(
            || match host.data_provider.item_tooltip(ItemTooltipQuery::Item(id)) {
                DataLookup::Found { value, .. } => value.link,
                _ => None,
            },
        )
}
fn bag_name(s: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(s, 1)?;
    let name = borrow_state(s)?
        .gameplay
        .inventory
        .bag_info
        .get(&bag)
        .map(|row| row.name.clone());
    name.into_stack(s)
}
fn to_slot(s: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(s, 1)?;
    let slot = borrow_state(s)?
        .gameplay
        .inventory
        .bag_info
        .get(&bag)
        .and_then(|row| row.inventory_slot);
    slot.into_stack(s)
}
fn set_search(s: &mut LuaState) -> LuaResult<u32> {
    let text = String::from_stack(s, 1)?;
    borrow_state_mut(s)?.gameplay.inventory.item_search = text;
    crate::lua_api::frame::event(s, "INVENTORY_SEARCH_UPDATE", &[])?;
    Ok(0)
}
pub(super) fn filtered(sim: &SimState, id: u32) -> bool {
    let search = &sim.gameplay.inventory.item_search;
    !search.is_empty()
        && !matches!(sim.data_provider.item_tooltip(ItemTooltipQuery::Item(id)),DataLookup::Found{value,..} if value.name.to_lowercase().contains(&search.to_lowercase()))
}
fn is_filtered(s: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(s, 1)?;
    let host = borrow_state(s)?;
    let yes = !host.gameplay.inventory.item_search.is_empty()
        && host
            .bags
            .get(&bag)
            .into_iter()
            .flatten()
            .flatten()
            .all(|&(id, _)| filtered(&host, id));
    drop(host);
    yes.into_stack(s)
}
fn cooldown(s: &mut LuaState) -> LuaResult<u32> {
    let item = bag_item(s)?;
    let host = borrow_state(s)?;
    let (start, duration) = item
        .and_then(|(id, _)| host.gameplay.inventory.cooldowns.get(&id).copied())
        .unwrap_or_default();
    drop(host);
    (start, duration, 1u32).into_stack(s)
}
fn info(s: &mut LuaState) -> LuaResult<u32> {
    let Some((id, count)) = bag_item(s)? else {
        return Val::Nil.into_stack(s);
    };
    let bag = i32::from_stack(s, 1)?;
    let slot = u32::from_stack(s, 2)? as usize;
    let host = borrow_state(s)?;
    let locked = host.gameplay.inventory.locked_slots.contains(&(bag, slot));
    let hidden = filtered(&host, id);
    let icon = host.data_provider.item_icon(id);
    let vendor = host.data_provider.item_vendor_value(id);
    let quality = host.gameplay.inventory.item_quality.get(&id).copied();
    let link = item_link(&host, id);
    drop(host);
    let table = create_table_with_fields(
        s,
        &[
            ("itemID", Val::Num(id.into())),
            ("stackCount", Val::Num(count.into())),
            ("isLocked", Val::Bool(locked)),
            ("isFiltered", Val::Bool(hidden)),
        ],
    );
    if let DataLookup::Found { value, .. } = icon {
        table_set(s, table, "iconFileID", Val::Num(value.into()))
    }
    if let DataLookup::Found {
        value: (provider_quality, price),
        ..
    } = vendor
    {
        table_set(
            s,
            table,
            "quality",
            Val::Num(quality.unwrap_or(provider_quality).into()),
        );
        table_set(s, table, "hasNoValue", Val::Bool(price == 0));
    } else if let Some(quality) = quality {
        table_set(s, table, "quality", Val::Num(quality.into()));
    }
    if let Some(link) = link {
        let text = create_string(s, &link);
        table_set(s, table, "hyperlink", text);
    }
    table.into_stack(s)
}
fn sort_right_to_left(sim: &mut SimState) -> &mut bool {
    &mut sim.gameplay.inventory.sort_right_to_left
}

fn insert_left_to_right(sim: &mut SimState) -> &mut bool {
    &mut sim.gameplay.inventory.insert_left_to_right
}

fn bank_autosort_disabled(sim: &mut SimState) -> &mut bool {
    &mut sim.gameplay.inventory.bank_autosort_disabled
}

pub(crate) fn truthy_argument(state: &LuaState) -> LuaResult<bool> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    Ok(!matches!(value, Val::Nil | Val::Bool(false)))
}

fn read(state: &mut LuaState, field: Field) -> LuaResult<u32> {
    let value = *field(&mut *borrow_state_mut(state)?);
    state.push(Val::Bool(value));
    Ok(1)
}

fn write(state: &mut LuaState, field: Field) -> LuaResult<u32> {
    let value = truthy_argument(state)?;
    *field(&mut *borrow_state_mut(state)?) = value;
    Ok(0)
}

fn get_sort(state: &mut LuaState) -> LuaResult<u32> {
    read(state, sort_right_to_left)
}

fn set_sort(state: &mut LuaState) -> LuaResult<u32> {
    write(state, sort_right_to_left)
}

fn get_insert(state: &mut LuaState) -> LuaResult<u32> {
    read(state, insert_left_to_right)
}

fn set_insert(state: &mut LuaState) -> LuaResult<u32> {
    write(state, insert_left_to_right)
}

fn get_bank(state: &mut LuaState) -> LuaResult<u32> {
    read(state, bank_autosort_disabled)
}

fn set_bank(state: &mut LuaState) -> LuaResult<u32> {
    write(state, bank_autosort_disabled)
}
fn c_container_get_bag_slot_flag(state: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(state, 1)?;
    let flag = i32::from_stack(state, 2)?;
    let value = bag_slot_flag_is_set(state, bag, flag)?;
    state.push(Val::Bool(value));
    Ok(1)
}

fn c_container_get_backpack_autosort_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let value = bag_slot_flag_is_set(state, BACKPACK_BAG_INDEX, BAG_SLOT_FLAG_DISABLE_AUTO_SORT)?;
    state.push(Val::Bool(value));
    Ok(1)
}

fn c_container_get_backpack_sell_junk_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let value = bag_slot_flag_is_set(state, BACKPACK_BAG_INDEX, BAG_SLOT_FLAG_EXCLUDE_JUNK_SELL)?;
    state.push(Val::Bool(value));
    Ok(1)
}

fn c_container_set_bag_slot_flag(state: &mut LuaState) -> LuaResult<u32> {
    let bag = i32::from_stack(state, 1)?;
    let flag = i32::from_stack(state, 2)?;
    let value = matches!(stack_val(state, 3), Val::Bool(true));
    set_bag_slot_flag(state, bag, flag, value)?;
    Ok(0)
}

fn c_container_set_backpack_autosort_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disable = truthy_argument(state)?;
    let flag = BAG_SLOT_FLAG_DISABLE_AUTO_SORT;
    set_bag_slot_flag(state, BACKPACK_BAG_INDEX, flag, disable)?;
    Ok(0)
}

fn c_container_set_backpack_sell_junk_disabled(state: &mut LuaState) -> LuaResult<u32> {
    let disable = truthy_argument(state)?;
    let flag = BAG_SLOT_FLAG_EXCLUDE_JUNK_SELL;
    set_bag_slot_flag(state, BACKPACK_BAG_INDEX, flag, disable)?;
    Ok(0)
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    super::register_namespace(
        state,
        "C_Container",
        &[
            ("GetSortBagsRightToLeft", get_sort),
            ("SetSortBagsRightToLeft", set_sort),
            ("GetInsertItemsLeftToRight", get_insert),
            ("SetInsertItemsLeftToRight", set_insert),
            ("GetBankAutosortDisabled", get_bank),
            ("SetBankAutosortDisabled", set_bank),
            ("GetBagSlotFlag", c_container_get_bag_slot_flag),
            (
                "GetBackpackAutosortDisabled",
                c_container_get_backpack_autosort_disabled,
            ),
            (
                "GetBackpackSellJunkDisabled",
                c_container_get_backpack_sell_junk_disabled,
            ),
            ("SetBagSlotFlag", c_container_set_bag_slot_flag),
            (
                "SetBackpackAutosortDisabled",
                c_container_set_backpack_autosort_disabled,
            ),
            (
                "SetBackpackSellJunkDisabled",
                c_container_set_backpack_sell_junk_disabled,
            ),
            ("GetContainerFreeSlots", free_slots),
            ("GetContainerNumFreeSlots", free_count),
            ("CalculateTotalNumberOfFreeBagSlots", total_free),
            ("HasContainerItem", has_item),
            ("GetContainerItemLink", link),
            ("GetContainerItemInfo", info),
            ("GetContainerItemCooldown", cooldown),
            ("SetItemSearch", set_search),
            ("IsContainerFiltered", is_filtered),
            ("GetBagName", bag_name),
            ("ContainerIDToInventoryID", to_slot),
        ],
    )
}
