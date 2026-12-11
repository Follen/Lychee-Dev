// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (item_spell and c_merchant_frame/junk, GPL-3.0-only).
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack},
    lua_api::{frame, sim, sim_mut},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
const TOKENS: [&str; 35] = [
    "INVTYPE_NON_EQUIP_IGNORE",
    "INVTYPE_HEAD",
    "INVTYPE_NECK",
    "INVTYPE_SHOULDER",
    "INVTYPE_BODY",
    "INVTYPE_CHEST",
    "INVTYPE_WAIST",
    "INVTYPE_LEGS",
    "INVTYPE_FEET",
    "INVTYPE_WRIST",
    "INVTYPE_HAND",
    "INVTYPE_FINGER",
    "INVTYPE_TRINKET",
    "INVTYPE_WEAPON",
    "INVTYPE_SHIELD",
    "INVTYPE_RANGED",
    "INVTYPE_CLOAK",
    "INVTYPE_2HWEAPON",
    "INVTYPE_BAG",
    "INVTYPE_TABARD",
    "INVTYPE_ROBE",
    "INVTYPE_WEAPONMAINHAND",
    "INVTYPE_WEAPONOFFHAND",
    "INVTYPE_HOLDABLE",
    "INVTYPE_AMMO",
    "INVTYPE_THROWN",
    "INVTYPE_RANGEDRIGHT",
    "INVTYPE_QUIVER",
    "INVTYPE_RELIC",
    "INVTYPE_PROFESSION_TOOL",
    "INVTYPE_PROFESSION_GEAR",
    "INDEX_EQUIPABLESPELL_OFFENSIVE_TYPE",
    "INDEX_EQUIPABLESPELL_UTILITY_TYPE",
    "INDEX_EQUIPABLESPELL_DEFENSIVE_TYPE",
    "INDEX_EQUIPABLESPELL_WEAPON_TYPE",
];
pub(crate) fn inventory_token(value: u8) -> Option<&'static str> {
    TOKENS.get(usize::from(value)).copied()
}
pub(super) fn instant_info(state: &mut LuaState) -> LuaResult<u32> {
    let id = some_or_return!(super::item_id(state), Ok(0));
    let row = sim(state)?.data_provider.instant_item(id);
    let DataLookup::Found { value, .. } = row else {
        return Ok(0);
    };
    id.into_stack(state)?;
    value.class_name.into_stack(state)?;
    value.subclass_name.into_stack(state)?;
    inventory_token(value.inventory_type)
        .filter(|_| value.inventory_type != 0)
        .unwrap_or("")
        .into_stack(state)?;
    value.icon_id.into_stack(state)?;
    value.class_id.into_stack(state)?;
    value.subclass_id.into_stack(state)?;
    Ok(7)
}
pub(super) fn item_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let id = u32::from_stack(state, 1)?;
    let s = sim(state)?;
    let now = s.clock.seconds();
    let (start, duration) = s
        .gameplay
        .inventory
        .cooldowns
        .get(&id)
        .copied()
        .filter(|(start, duration)| now < start + duration)
        .unwrap_or_default();
    drop(s);
    (start, duration, 1).into_stack(state)
}
pub(super) fn c_item_cooldown(state: &mut LuaState) -> LuaResult<u32> {
    let Some(id) = super::item_id(state) else {
        return Ok(0);
    };
    let s = sim(state)?;
    let now = s.clock.seconds();
    let is_mainline = s.profile.source_family.is_mainline_family();
    let (start, duration) = s
        .gameplay
        .inventory
        .cooldowns
        .get(&id)
        .copied()
        .filter(|(start, duration)| now < start + duration)
        .unwrap_or_default();
    drop(s);
    if is_mainline {
        (start, duration, true).into_stack(state)
    } else {
        (start, duration, 1).into_stack(state)
    }
}
pub(super) fn usable(state: &mut LuaState) -> LuaResult<u32> {
    let id =
        super::item_id(state).ok_or_else(|| lychee_lua_vm::runtime_error("expected itemInfo"))?;
    let s = sim(state)?;
    let owned = s
        .bags
        .values()
        .flatten()
        .flatten()
        .any(|i| i.0 == id && i.1 > 0)
        || s.equipment
            .get("player")
            .is_some_and(|slots| slots.values().any(|item| *item == id));
    let usability =
        if owned && matches!(s.data_provider.item_use_spell(id), DataLookup::Found { .. }) {
            s.gameplay
                .inventory
                .use_eligibility
                .get(&id)
                .copied()
                .unwrap_or((true, false))
        } else {
            (false, false)
        };
    drop(s);
    usability.into_stack(state)
}
pub(super) fn in_range(state: &mut LuaState) -> LuaResult<u32> {
    let unit = Option::<String>::from_stack(state, 2)?.unwrap_or_default();
    let s = sim(state)?;
    let result =
        s.world.units.contains_key(&unit) || (unit == "target" && s.world.target_guid.is_some());
    drop(s);
    result.into_stack(state)
}
pub(super) fn sort_bags(state: &mut LuaState) -> LuaResult<u32> {
    let mut changed = Vec::new();
    {
        let mut s = sim_mut(state)?;
        let crate::SimState { gameplay, bags, .. } = &mut *s;
        let inv = &gameplay.inventory;
        for (&bag, slots) in bags.range_mut(0..=5) {
            if inv.bag_sort_disabled.contains(&bag) {
                continue;
            }
            let mut positions = (0..slots.len())
                .filter(|&i| !inv.locked_slots.contains(&(bag, i + 1)))
                .collect::<Vec<_>>();
            if inv.sort_right_to_left {
                positions.reverse();
            }
            let mut contents = positions
                .iter()
                .filter_map(|&i| slots[i])
                .collect::<Vec<_>>();
            contents.sort_by_key(|item| item.0);
            let mut sorted = contents.into_iter();
            let mut moved = false;
            for i in positions {
                let next = sorted.next();
                moved |= next != slots[i];
                slots[i] = next;
            }
            if moved {
                changed.push(bag);
            }
        }
    }
    for &bag in &changed {
        frame::event(state, "BAG_UPDATE", &[Val::Num(f64::from(bag))])?;
    }
    if !changed.is_empty() {
        frame::event(state, "BAG_UPDATE_DELAYED", &[])?;
    }
    Ok(0)
}
pub(super) fn sell_junk(state: &mut LuaState) -> LuaResult<u32> {
    let mut changed = Vec::new();
    {
        let mut s = sim_mut(state)?;
        let crate::SimState {
            gameplay,
            bags,
            data_provider,
            ..
        } = &mut *s;
        let inv = &mut gameplay.inventory;
        if !inv.merchant_open {
            return Ok(0);
        }
        for (&bag, items) in bags.range_mut(0..=5) {
            if inv.junk_sale_disabled.contains(&bag) {
                continue;
            }
            let mut sold = false;
            for (i, slot) in items.iter_mut().enumerate() {
                if inv.locked_slots.contains(&(bag, i + 1)) {
                    continue;
                }
                let Some((id, count)) = *slot else { continue };
                if let DataLookup::Found {
                    value: (0, price), ..
                } = data_provider.item_vendor_value(id)
                    && price > 0
                    && count > 0
                {
                    inv.money = inv
                        .money
                        .saturating_add(price.saturating_mul(u64::from(count)));
                    *slot = None;
                    sold = true;
                }
            }
            if sold {
                changed.push(bag);
            }
        }
    }
    if !changed.is_empty() {
        frame::event(state, "PLAYER_MONEY", &[])?;
        for bag in changed {
            frame::event(state, "BAG_UPDATE", &[Val::Num(f64::from(bag))])?;
        }
        frame::event(state, "MERCHANT_UPDATE", &[])?;
    }
    Ok(0)
}
