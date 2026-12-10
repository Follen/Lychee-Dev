pub(crate) mod catalog_shop;
// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
mod inventory;
pub(crate) use inventory::inventory_token;
mod outfit_slots;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    catalog_shop::install(state)?;
    outfit_slots::install(state)?;
    super::register_namespace(
        state,
        "C_PaperDollInfo",
        &[
            (
                "GetInventorySlotInfo",
                crate::lua_api::globals::inventory::slot_info,
            ),
            (
                "IsInventorySlotEnabled",
                crate::lua_api::globals::inventory::slot_enabled,
            ),
            ("OffhandHasWeapon", |s| {
                let h = sim(s)?;
                let id = h.equipment.get("player").and_then(|eq| eq.get(&17));
                let weapon = id.is_some_and(|id| h.gameplay.inventory.weapon_items.contains(id));
                drop(h);
                weapon.into_stack(s)
            }),
            ("IsRangedSlotShown", |s| {
                let shown = sim(s)?.profile.source_family != crate::SourceFamily::Mainline;
                shown.into_stack(s)
            }),
        ],
    )?;
    let family = sim(state)?.profile.source_family;
    super::register_namespace(
        state,
        "C_CurrencyInfo",
        &[
            ("GetCurrencyInfo", get_currency_info),
            ("GetCurrencyListSize", |s| 0_u32.into_stack(s)),
            ("GetMaxTransferableAmountFromQuantity", |s| {
                let id = Option::<u32>::from_stack(s, 1)?;
                let qty = Option::<u32>::from_stack(s, 2)?;
                let h = sim(s)?;
                let v = id.zip(qty).and_then(|(id, n)| {
                    h.gameplay
                        .currency_transfer_percent
                        .get(&id)
                        .filter(|p| **p > 0.)
                        .map(|p| (p * 0.01 * n as f32) as u32)
                });
                drop(h);
                v.into_stack(s)
            }),
        ],
    )?;
    if family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_PaperDollInfo",
            &[("AmmoNeeded", |s| {
                let needed = sim(s)?.gameplay.inventory.ammo_required;
                needed.into_stack(s)
            })],
        )?;
    }
    if family.is_mainline_family() {
        super::register_namespace(
            state,
            "C_MerchantFrame",
            &[
                ("GetItemInfo", get_item_info),
                ("SellAllJunkItems", inventory::sell_junk),
            ],
        )?;
        super::register_namespace(
            state,
            "C_PaperDollInfo",
            &[(
                "GetTemporaryEnchantmentInfo",
                get_temporary_enchantment_info,
            )],
        )?;
    }
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        super::register_namespace(state, "C_ToyBox", &[("IsToyUsable", is_toy_usable)])?;
    }
    super::register_namespace(
        state,
        "C_Container",
        &[
            ("GetContainerItemID", get_container_item_id),
            ("SortBags", inventory::sort_bags),
            ("GetItemCooldown", inventory::item_cooldown),
            ("GetContainerNumSlots", get_container_num_slots),
        ],
    )?;
    super::register_namespace(
        state,
        "C_Item",
        &[
            ("GetItemQualityColor", item_quality_color),
            ("GetItemCount", get_item_count),
            ("GetItemIconByID", get_item_icon_by_id),
            ("GetItemNameByID", get_item_name_by_id),
            ("GetItemInfo", |s| {
                let info = item_id(s).and_then(|id| {
                    match sim(s)
                        .ok()?
                        .data_provider
                        .item_tooltip(crate::ItemTooltipQuery::Item(id))
                    {
                        DataLookup::Found { value, .. } => Some(value),
                        _ => None,
                    }
                });
                if let Some(info) = info {
                    info.name.into_stack(s)?;
                    info.link.into_stack(s)?;
                    Ok(2)
                } else {
                    Val::Nil.into_stack(s)
                }
            }),
            ("GetItemSpell", item_spell),
            ("GetItemInfoInstant", inventory::instant_info),
            ("IsUsableItem", inventory::usable),
            ("IsItemInRange", inventory::in_range),
            ("RequestLoadItemDataByID", request_load_item_data_by_id),
        ],
    )?;
    Ok(())
}
fn get_currency_info(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let id = u32::from_stack(state, 1)?;
    let row = s.gameplay.currency_info.get(&id).cloned().or_else(|| {
        match s.data_provider.currency_definition(id) {
            DataLookup::Found { value, .. } => Some(value),
            _ => None,
        }
    });
    drop(s);
    row.map_or(Val::Nil, |v| json_to_lua_value(state, v))
        .into_stack(state)
}

fn get_item_info(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let id = u32::from_stack(state, 1)?;
    let row = id
        .checked_sub(1)
        .and_then(|i| crate::lua_api::globals::merchant::visible_merchant_item(&s, i as usize))
        .cloned();
    drop(s);
    row.map_or(Val::Nil, |v| json_to_lua_value(state, v))
        .into_stack(state)
}

fn get_temporary_enchantment_info(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let id = u32::from_stack(state, 1)?;
    let row = s.gameplay.temporary_enchantments.get(&id).cloned();
    drop(s);
    row.map_or(Val::Nil, |v| json_to_lua_value(state, v))
        .into_stack(state)
}

fn is_toy_usable(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Bool(s.gameplay.usable_toys.contains(&u32::from_stack(state, 1)?));
    drop(s);
    result.into_stack(state)
}

pub(crate) fn get_container_item_id(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let bag = i32::from_stack(state, 1)?;
    let slot = u32::from_stack(state, 2)?;
    let id = slot
        .checked_sub(1)
        .and_then(|n| s.bags.get(&bag)?.get(n as usize)?.as_ref())
        .map(|t| t.0);
    drop(s);
    id.into_stack(state)
}

pub(crate) fn get_container_num_slots(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Num(s.bags.get(&i32::from_stack(state, 1)?).map_or(0, Vec::len) as f64);
    drop(s);
    result.into_stack(state)
}

fn get_item_count(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let id = u32::from_stack(state, 1)?;
    let bags: u64 = s
        .bags
        .values()
        .flatten()
        .flatten()
        .filter(|item| item.0 == id)
        .map(|x| u64::from(x.1))
        .sum();
    let worn = s
        .equipment
        .get("player")
        .into_iter()
        .flat_map(|slots| slots.values())
        .filter(|v| **v == id)
        .count();
    let result = Val::Num(bags as f64 + worn as f64);
    drop(s);
    result.into_stack(state)
}

fn get_item_icon_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let id = u32::from_stack(state, 1)?;
    let lookup = data.item_icon(id);
    let value = match lookup {
        DataLookup::Found { value, .. } => Some(value),
        _ => None,
    };
    drop(s);
    value.into_stack(state)
}

fn get_item_name_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    let id = u32::from_stack(state, 1)?;
    let name = match data.item_tooltip(crate::ItemTooltipQuery::Item(id)) {
        DataLookup::Found { value, .. } => Some(value.name),
        _ => None,
    };
    drop(s);
    name.into_stack(state)
}

fn request_load_item_data_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let data = &*s.data_provider;
    use crate::event::{Event, EventArg};
    let id = u32::from_stack(state, 1)?;
    let found = matches!(
        data.item_tooltip(crate::ItemTooltipQuery::Item(id)),
        DataLookup::Found { .. }
    );
    drop(s);
    sim_mut(state)?.events.push(Event {
        name: "ITEM_DATA_LOAD_RESULT".into(),
        args: vec![EventArg::Number(id.into()), EventArg::Boolean(found)],
    });
    Ok(0)
}

fn item_quality_color(state: &mut LuaState) -> LuaResult<u32> {
    let quality = i32::from_stack(state, 1)?;
    let packed = super::color::quality(state, quality);
    let [_, r, g, b] = packed.to_be_bytes().map(|v| f64::from(v) / 255.);
    (r, g, b, format!("{packed:08x}")).into_stack(state)
}

pub(super) fn item_id(state: &LuaState) -> Option<u32> {
    let arg = crate::bridge::stack_val(state, 1);
    match arg {
        Val::Num(v) if v.fract() == 0.0 && v > 0. && v <= f64::from(u32::MAX) => Some(v as u32),
        Val::Str(_) => crate::lua_api::methods::val_to_string(state, arg).and_then(|s| {
            s.parse().ok().or_else(|| {
                s.split_once("item:")?
                    .1
                    .split(|c: char| !c.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            })
        }),
        _ => None,
    }
}

fn item_spell(state: &mut LuaState) -> LuaResult<u32> {
    let id = item_id(state);
    let Some(id) = id else { return Ok(0) };
    let s = sim(state)?;
    let DataLookup::Found { value: spell, .. } = s.data_provider.item_use_spell(id) else {
        return Ok(0);
    };
    let name = s.data_provider.spell_name(spell);
    drop(s);
    if let DataLookup::Found { value: name, .. } = name {
        (name.to_string(), spell).into_stack(state)
    } else {
        Ok(0)
    }
}
