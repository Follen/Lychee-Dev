use crate::c_api::source_family;
pub(crate) mod catalog_shop;
// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
mod extended;
mod inventory;
pub(crate) use inventory::inventory_token;
mod outfit_slots;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    catalog_shop::install(state)?;
    outfit_slots::install(state)?;
    c_ns!(state, "C_PaperDollInfo", {
        "GetInventorySlotInfo" => crate::lua_api::globals::inventory::slot_info,
        "IsInventorySlotEnabled" => crate::lua_api::globals::inventory::slot_enabled,
        "OffhandHasWeapon" => sim_get!(|h| {
            let id = h.equipment.get("player").and_then(|eq| eq.get(&17));
            id.is_some_and(|id| h.gameplay.inventory.weapon_items.contains(id))
        }),
        "IsRangedSlotShown" => sim_get!(profile.source_family != crate::SourceFamily::Mainline),
    })?;
    let family = source_family(state)?;
    c_ns!(state, "C_CurrencyInfo", {
        "GetCurrencyInfo" => get_currency_info,
        "GetCurrencyListSize" => |s| 0_u32.into_stack(s),
        "GetMaxTransferableAmountFromQuantity" => sim_get!(|h, id: Option<u32>, qty: Option<u32>| id.zip(qty).and_then(|(id, n)| {
            h.gameplay
                .currency_transfer_percent
                .get(&id)
                .filter(|p| **p > 0.)
                .map(|p| (p * 0.01 * n as f32) as u32)
        })),
    })?;
    if family.is_mainline_family() {
        c_ns!(state, "C_PaperDollInfo", {
            "AmmoNeeded" => sim_get!(gameplay.inventory.ammo_required),
        })?;
    }
    if family.is_mainline_family() {
        c_ns!(state, "C_MerchantFrame", {
            "GetItemInfo" => get_item_info,
            "SellAllJunkItems" => inventory::sell_junk,
        })?;
        c_ns!(state, "C_PaperDollInfo", {
            "GetTemporaryEnchantmentInfo" => get_temporary_enchantment_info,
        })?;
    }
    if family.is_mainline_family() || family == crate::SourceFamily::Mists {
        c_ns!(state, "C_ToyBox", { "IsToyUsable" => is_toy_usable })?;
    }
    c_ns!(state, "C_Container", {
        "GetContainerItemID" => get_container_item_id,
        "SortBags" => inventory::sort_bags,
        "GetItemCooldown" => inventory::item_cooldown,
        "GetContainerNumSlots" => get_container_num_slots,
    })?;
    c_ns!(state, "C_Item", {
        "GetItemQualityColor" => item_quality_color,
        "GetItemCount" => get_item_count,
        "GetItemIconByID" => get_item_icon_by_id,
        "GetItemNameByID" => get_item_name_by_id,
        "GetItemInfo" => |s| {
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
        },
        "GetItemSpell" => item_spell,
        "GetItemInfoInstant" => inventory::instant_info,
        "IsUsableItem" => inventory::usable,
        "IsItemInRange" => inventory::in_range,
        "RequestLoadItemDataByID" => request_load_item_data_by_id,
        "GetItemQualityByID" => get_item_quality_by_id,
        "GetItemQuality" => get_item_quality,
        "GetItemLink" => get_item_link,
        "GetItemLinkByGUID" => |_| Ok(0),
        "GetItemStats" => |s| {
            let existing = crate::bridge::stack_val(s, 2);
            if matches!(existing, Val::Table(_)) {
                existing.into_stack(s)
            } else {
                crate::lua_api::methods::create_table(s).into_stack(s)
            }
        },
        "GetItemSubClassInfo" => |s| ("", false).into_stack(s),
        "GetItemClassInfo" => get_item_class_info,
        "GetItemMaxStackSizeByID" => |s| {
            item_id(s).map(|_| 1_u32).into_stack(s)
        },
        "GetItemInventoryTypeByID" => get_item_inventory_type_by_id,
        "GetItemCooldown" => inventory::c_item_cooldown,
        "GetCurrentItemLevel" => |s| {
            item_location_id(s, 1).map(|_| 1_u32).into_stack(s)
        },
        "GetDetailedItemLevelInfo" => |s| {
            if item_id(s).is_some() {
                (1_u32, false, 1_u32).into_stack(s)
            } else {
                Ok(0)
            }
        },
        "DoesItemExist" => |s| item_location_id(s, 1).is_some().into_stack(s),
        "DoesItemExistByID" => |s| {
            let exists = item_id(s).is_some_and(|id| {
                sim(s).ok().is_some_and(|h| {
                    matches!(
                        h.data_provider.item_tooltip(crate::ItemTooltipQuery::Item(id)),
                        DataLookup::Found { .. }
                    ) || matches!(h.data_provider.item_icon(id), DataLookup::Found { .. })
                        || matches!(h.data_provider.instant_item(id), DataLookup::Found { .. })
                })
            });
            exists.into_stack(s)
        },
        "IsItemDataCachedByID" => |s| {
            let cached = item_id(s).is_some_and(|id| {
                sim(s).ok().is_some_and(|h| {
                    matches!(
                        h.data_provider.item_tooltip(crate::ItemTooltipQuery::Item(id)),
                        DataLookup::Found { .. }
                    )
                })
            });
            cached.into_stack(s)
        },
        "IsLocked" => is_item_location_locked,
        "ItemHasRange" => |s| false.into_stack(s),
        "IsItemKeystoneByID" => |s| false.into_stack(s),
        "IsBoundToAccountUntilEquip" => |s| false.into_stack(s),
        "IsItemBindToAccountUntilEquip" => |s| false.into_stack(s),
        "GetItemFamily" => |s| item_id(s).map(|_| 0_u32).into_stack(s),
        "GetItemGem" => |_| Ok(0),
        "GetItemUpgradeInfo" => |_| Ok(0),
    })?;
    {
        use lychee_lua_vm::LuaApiMut;
        state.register_function("GetItemClassInfo", get_item_class_info)?;
    }
    extended::install(state)?;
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
    lua_args!(state; bag: i32, slot: u32);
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

fn item_location_bag_slot(state: &mut LuaState, idx: i32) -> Option<(i32, usize)> {
    let Val::Table(t) = crate::bridge::stack_val(state, idx) else {
        return None;
    };
    let bag = crate::lua_api::methods::table_get(state, Val::Table(t), "bagID").as_number()?;
    let slot = crate::lua_api::methods::table_get(state, Val::Table(t), "slotIndex").as_number()?;
    (slot >= 1.0).then_some((bag as i32, slot as usize))
}

fn item_location_id(state: &mut LuaState, idx: i32) -> Option<u32> {
    let Val::Table(t) = crate::bridge::stack_val(state, idx) else {
        return None;
    };
    if let Some((bag, slot)) = item_location_bag_slot(state, idx) {
        let s = sim(state).ok()?;
        return s
            .bags
            .get(&bag)?
            .get(slot.checked_sub(1)?)?
            .map(|(id, _)| id);
    }
    if let Some(equip) =
        crate::lua_api::methods::table_get(state, Val::Table(t), "equipmentSlotIndex").as_number()
    {
        let s = sim(state).ok()?;
        return s.equipment.get("player")?.get(&(equip as u32)).copied();
    }
    None
}

fn get_item_quality_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = item_id(state) else {
        return Ok(0);
    };
    let quality = match sim(state)?.data_provider.item_vendor_value(id) {
        DataLookup::Found { value: (q, _), .. } => Some(q),
        _ => None,
    };
    quality.into_stack(state)
}

fn get_item_quality(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = item_location_id(state, 1) else {
        return Ok(0);
    };
    let quality = match sim(state)?.data_provider.item_vendor_value(id) {
        DataLookup::Found { value: (q, _), .. } => Some(q),
        _ => None,
    };
    quality.into_stack(state)
}

fn get_item_link(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = item_location_id(state, 1) else {
        return Ok(0);
    };
    let link = match sim(state)?
        .data_provider
        .item_tooltip(crate::ItemTooltipQuery::Item(id))
    {
        DataLookup::Found { value, .. } => value.link,
        _ => None,
    };
    link.into_stack(state)
}

fn get_item_inventory_type_by_id(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = item_id(state) else {
        return Ok(0);
    };
    let inv_type = match sim(state)?.data_provider.instant_item(id) {
        DataLookup::Found { value, .. } => Some(u32::from(value.inventory_type)),
        _ => None,
    };
    inv_type.into_stack(state)
}

fn get_item_class_info(state: &mut LuaState) -> LuaResult<u32> {
    const CLASSES: &[&str] = &[
        "Consumable",
        "Container",
        "Weapon",
        "Gem",
        "Armor",
        "Reagent",
        "Projectile",
        "Tradeskill",
        "Item Enhancement",
        "Recipe",
        "Currency",
        "Quiver",
        "Quest",
        "Key",
        "Permanent",
        "Miscellaneous",
        "Glyph",
        "Battle Pets",
        "WoW Token",
        "Profession",
    ];
    let class_id = Option::<i32>::from_stack(state, 1)?;
    let name = class_id
        .and_then(|id| usize::try_from(id).ok())
        .and_then(|idx| CLASSES.get(idx).copied());
    name.into_stack(state)
}

fn is_item_location_locked(state: &mut LuaState) -> LuaResult<u32> {
    let locked = item_location_bag_slot(state, 1).is_some_and(|(bag, slot)| {
        sim(state)
            .ok()
            .is_some_and(|s| s.gameplay.inventory.locked_slots.contains(&(bag, slot)))
    });
    locked.into_stack(state)
}
