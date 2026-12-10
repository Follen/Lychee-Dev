// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
use crate::{
    bridge::{IntoStack, stack_val},
    lua_api::{methods::val_to_string, sim},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
const EMPTY_PROFESSION_SLOT_ICON: i32 = 130766;

/// `(slot_id, icon_file_id)` for every named equipment/bag slot the sim
/// recognises. Keys are lowercase for case-insensitive lookup.
const INVENTORY_SLOTS: &[(&str, i32, i32)] = &[
    ("headslot", 1, 136516),
    ("neckslot", 2, 136519),
    ("shoulderslot", 3, 136526),
    ("shirtslot", 4, 136525),
    ("chestslot", 5, 136512),
    ("waistslot", 6, 136529),
    ("legsslot", 7, 136517),
    ("feetslot", 8, 136513),
    ("wristslot", 9, 136530),
    ("handsslot", 10, 136515),
    ("finger0slot", 11, 136514),
    ("finger1slot", 12, 136514),
    ("trinket0slot", 13, 136528),
    ("trinket1slot", 14, 136528),
    ("backslot", 15, 136521),
    ("mainhandslot", 16, 136518),
    ("secondaryhandslot", 17, 136524),
    ("rangedslot", 18, 136520),
    ("tabardslot", 19, 136527),
    ("prof0toolslot", 20, EMPTY_PROFESSION_SLOT_ICON),
    ("prof0gear0slot", 21, EMPTY_PROFESSION_SLOT_ICON),
    ("prof0gear1slot", 22, EMPTY_PROFESSION_SLOT_ICON),
    ("prof1toolslot", 23, EMPTY_PROFESSION_SLOT_ICON),
    ("prof1gear0slot", 24, EMPTY_PROFESSION_SLOT_ICON),
    ("prof1gear1slot", 25, EMPTY_PROFESSION_SLOT_ICON),
    ("cookingtoolslot", 26, EMPTY_PROFESSION_SLOT_ICON),
    ("cookinggear0slot", 27, EMPTY_PROFESSION_SLOT_ICON),
    ("fishingtoolslot", 28, EMPTY_PROFESSION_SLOT_ICON),
    ("ammoslot", 0, 136510),
];
pub(crate) fn slot_info(state: &mut LuaState) -> LuaResult<u32> {
    let Some(name) = val_to_string(state, stack_val(state, 1)) else {
        return Val::Nil.into_stack(state);
    };
    let modern = sim(state)?.profile.source_family.is_mainline_family();
    match lookup_slot(&name, modern) {
        Some((id, icon)) => (id, icon, false).into_stack(state),
        None => Val::Nil.into_stack(state),
    }
}
pub(crate) fn slot_enabled(state: &mut LuaState) -> LuaResult<u32> {
    let modern = sim(state)?.profile.source_family.is_mainline_family();
    let name = val_to_string(state, stack_val(state, 1));
    name.is_some_and(|key| lookup_slot(&key, modern).is_some())
        .into_stack(state)
}
fn lookup_slot(name: &str, modern: bool) -> Option<(i32, i32)> {
    let name = name.to_ascii_lowercase();

    let bag = match name.as_str() {
        "bag0slot" => Some(0),
        "bag1slot" => Some(1),
        "bag2slot" => Some(2),
        "bag3slot" => Some(3),
        "bag4slot" => Some(4),
        "reagentbag0slot" | "reagentbagslot" => Some(if modern { 4 } else { 5 }),
        _ => None,
    };
    if let Some(index) = bag {
        return Some(((if modern { 29 } else { 20 }) + index, 136511));
    }
    INVENTORY_SLOTS
        .iter()
        .find(|(key, _, _)| *key == name)
        .map(|(_, id, icon)| (*id, *icon))
}

pub(super) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    use crate::{bridge::FromStack, c_api::item};
    use lychee_lua_vm::LuaApiMut;
    register_equipment_queries(lua)?;
    lua.register_function("GetKeyRingSize", |s| {
        let count = sim(s)?.bags.get(&-1).map_or(0, Vec::len);
        (count as u32).into_stack(s)
    })?;
    lua.register_function("IsInventoryItemProfessionBag", |s| {
        let unit = Option::<String>::from_stack(s, 1)?;
        let slot = match stack_val(s, 2) {
            Val::Num(n)
                if n.is_finite() && n.fract() == 0. && (0.0..=u32::MAX as f64).contains(&n) =>
            {
                n as u32
            }
            _ => return false.into_stack(s),
        };
        if unit.as_deref() != Some("player") {
            return false.into_stack(s);
        }
        let host = sim(s)?;
        let Some(id) = host.equipment.get("player").and_then(|eq| eq.get(&slot)) else {
            return Ok(0);
        };
        let yes = host.gameplay.inventory.profession_bag_items.contains(id);
        drop(host);
        yes.into_stack(s)
    })?;
    lua.register_function("GetContainerNumSlots", item::get_container_num_slots)?;
    lua.register_function("GetContainerItemID", item::get_container_item_id)?;
    lua.register_function("GetContainerItemLink", |s| {
        let bag = i32::from_stack(s, 1)?;
        let slot = u32::from_stack(s, 2)?;
        let host = sim(s)?;
        let item = slot
            .checked_sub(1)
            .and_then(|i| host.bags.get(&bag)?.get(i as usize)?.as_ref())
            .map(|(id, _)| format!("item:{id}"));
        drop(host);
        item.into_stack(s)
    })?;
    lua.register_function("IsKeyRingEnabled", |s| {
        let enabled = sim(s)?.bags.get(&-1).is_some_and(|slots| !slots.is_empty());
        enabled.into_stack(s)
    })?;
    lua.register_function("HasKey", |s| {
        let result = sim(s)?.bags.get(&-1).is_some_and(|slots| {
            slots
                .iter()
                .flatten()
                .any(|(id, count)| *id != 0 && *count > 0)
        });
        result.into_stack(s)
    })
}

fn register_equipment_queries(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    use crate::bridge::FromStack;
    use lychee_lua_vm::LuaApiMut;
    lua.register_function("GetInventoryItemDurability", |s| {
        let slot = u32::from_stack(s, 1)?;
        let h = sim(s)?;
        let durability = h
            .equipment
            .get("player")
            .and_then(|eq| eq.get(&slot))
            .and_then(|item| h.gameplay.inventory.equipped_durability.get(&(slot, *item)))
            .copied();
        let forever = h.profile.source_family == crate::SourceFamily::Forever;
        drop(h);
        match durability {
            Some((_, 0)) if forever => Ok(0),
            Some(pair) => pair.into_stack(s),
            None if forever => Ok(0),
            None => Val::Nil.into_stack(s),
        }
    })?;
    lua.register_function("GetInventoryAlertStatus", |s| {
        let slot = u32::from_stack(s, 1)?;
        let alert = sim(s)?
            .gameplay
            .inventory
            .alerts
            .get(&slot)
            .copied()
            .unwrap_or_default();
        alert.into_stack(s)
    })?;
    lua.register_function("GetInventoryItemLink", |s| {
        let unit = String::from_stack(s, 1)?;
        let slot = u32::from_stack(s, 2)?;
        let h = sim(s)?;
        let link = h
            .equipment
            .get(&unit)
            .and_then(|eq| eq.get(&slot))
            .map(|id| {
                h.gameplay
                    .inventory
                    .item_links
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| format!("item:{id}"))
            });
        drop(h);
        link.into_stack(s)
    })?;
    lua.register_function("GetInventoryItemQuality", |s| {
        let unit = String::from_stack(s, 1)?;
        let slot = u32::from_stack(s, 2)?;
        let h = sim(s)?;
        let quality = h
            .equipment
            .get(&unit)
            .and_then(|eq| eq.get(&slot))
            .and_then(|id| h.gameplay.inventory.item_quality.get(id))
            .copied();
        drop(h);
        quality.into_stack(s)
    })?;
    lua.register_function("GetInventoryItemTexture", |s| {
        let unit = String::from_stack(s, 1)?;
        let slot = u32::from_stack(s, 2)?;
        let host = sim(s)?;
        let icon = host
            .equipment
            .get(&unit)
            .and_then(|eq| eq.get(&slot))
            .and_then(|id| match host.data_provider.item_icon(*id) {
                crate::DataLookup::Found { value, .. } => Some(value),
                _ => None,
            });
        drop(host);
        icon.into_stack(s)
    })?;
    lua.register_function("IsDualWielding", |s| {
        let host = sim(s)?;
        let result = [16, 17]
            .into_iter()
            .all(|slot| weapon_type(&host, slot).is_some_and(|v| matches!(v, 13 | 21 | 22)));
        drop(host);
        result.into_stack(s)
    })?;
    lua.register_function("IsRangedWeapon", |s| {
        let host = sim(s)?;
        let result = weapon_type(&host, 18).is_some_and(|v| matches!(v, 15 | 25 | 26));
        drop(host);
        result.into_stack(s)
    })?;
    lua.register_function("UnitHasRelicSlot", |s| {
        let token = String::from_stack(s, 1)?;
        let host = sim(s)?;
        let result = super::unit_identity::unit(&host, &token)
            .is_some_and(|u| matches!(u.class_file.as_str(), "PALADIN" | "SHAMAN" | "DRUID"));
        drop(host);
        result.into_stack(s)
    })?;
    lua.register_function("UnitUsesAmmo", |s| {
        let selector = lychee_lua_vm::table_security::unwrap_secret(s, stack_val(s, 1))?;
        let token = val_to_string(s, selector)
            .ok_or_else(|| lychee_lua_vm::runtime_error("UnitUsesAmmo requires a unit token"))?;
        let host = sim(s)?;
        let result = super::unit_identity::unit(&host, &token).is_some_and(|u| {
            u.guid.starts_with("Player-")
                && matches!(u.class_file.as_str(), "WARRIOR" | "HUNTER" | "ROGUE")
        });
        drop(host);
        result.into_stack(s)
    })
}
fn weapon_type(host: &crate::SimState, slot: u32) -> Option<u8> {
    let item = *host.equipment.get("player")?.get(&slot)?;
    match host.data_provider.instant_item(item) {
        crate::DataLookup::Found { value, .. } if value.class_id == 2 => Some(value.inventory_type),
        _ => None,
    }
}
