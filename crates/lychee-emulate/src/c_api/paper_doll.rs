// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_paper_doll_info.rs, GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::methods::*,
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};
const MAX_ARMOR_EFFECTIVENESS: f64 = 0.85;
const LOW_LEVEL_ARMOR_BASE: f64 = 400.0;
const LOW_LEVEL_ARMOR_PER_LEVEL: f64 = 85.0;
const HIGH_LEVEL_ARMOR_PER_LEVEL: f64 = 467.5;
const HIGH_LEVEL_ARMOR_OFFSET: f64 = 22_167.5;
const HIGH_LEVEL_ARMOR_FORMULA_MIN_LEVEL: f64 = 60.0;
fn armor_effectiveness(armor: f64, attacker_level: f64) -> f64 {
    if armor <= 0.0 {
        return 0.0;
    }

    let mitigation_constant = armor_mitigation_constant(attacker_level);
    (armor / (armor + mitigation_constant)).clamp(0.0, MAX_ARMOR_EFFECTIVENESS)
}

fn armor_mitigation_constant(attacker_level: f64) -> f64 {
    let level = attacker_level.max(1.0);
    if level < HIGH_LEVEL_ARMOR_FORMULA_MIN_LEVEL {
        return LOW_LEVEL_ARMOR_BASE + LOW_LEVEL_ARMOR_PER_LEVEL * level;
    }

    (HIGH_LEVEL_ARMOR_PER_LEVEL * level - HIGH_LEVEL_ARMOR_OFFSET).max(1.0)
}
fn target_armor(s: &mut LuaState) -> LuaResult<u32> {
    let armor = f64::from_stack(s, 1)?;
    let host = borrow_state(s)?;
    let target = host.world.units.get("target").or_else(|| {
        let guid = host.world.target_guid.as_deref()?;
        host.world.units.values().find(|u| u.guid == guid)
    });
    let level = some_or_return!(target.map(|t| t.level), Ok(0));
    drop(host);
    armor_effectiveness(armor, level.into()).into_stack(s)
}
fn offhand(s: &LuaState) -> LuaResult<Option<lychee_core::emulate::InstantItemRecord>> {
    let sim = borrow_state(s)?;
    let Some(id) = sim.equipment.get("player").and_then(|slots| slots.get(&17)) else {
        return Ok(None);
    };
    Ok(match sim.data_provider.instant_item(*id) {
        crate::DataLookup::Found { value, .. } => Some(value),
        _ => None,
    })
}
fn stagger(s: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(s, 1)?;
    let sim = borrow_state(s)?;
    let ratio = if sim.profile.source_family.is_mainline_family()
        && matches!(unit.as_str(), "self" | "player")
    {
        sim.world
            .units
            .get("player")
            .filter(|u| u.max_health > 0)
            .map_or(0., |u| {
                sim.gameplay.inventory.stagger_amount / u.max_health as f64 * 100.
            })
    } else {
        0.
    };
    drop(sim);
    (ratio, Val::Nil).into_stack(s)
}
fn cancel_enchantment(s: &mut LuaState) -> LuaResult<u32> {
    let slot = u32::from_stack(s, 1)?;
    if (16..=18).contains(&slot)
        && borrow_state_mut(s)?
            .gameplay
            .temporary_enchantments
            .remove(&slot)
            .is_some()
    {
        crate::lua_api::frame::event(s, "WEAPON_ENCHANT_CHANGED", &[])?;
    }
    Ok(0)
}
fn cursor_can_go_in_slot(s: &mut LuaState) -> LuaResult<u32> {
    let slot = u32::from_stack(s, 1)?;
    let sim = borrow_state(s)?;
    let compatible = match &sim.gameplay.cursor {
        Some(crate::lua_api::globals::cursor::Cursor::Item { item_id, .. }) => {
            match sim.data_provider.instant_item(*item_id) {
                crate::DataLookup::Found { value, .. } => {
                    inventory_type_matches_slot(value.inventory_type, slot)
                }
                _ => false,
            }
        }
        _ => false,
    };
    drop(sim);
    compatible.into_stack(s)
}

fn inventory_type_matches_slot(inv_type: u8, slot: u32) -> bool {
    match slot {
        1 => inv_type == 1,
        2 => inv_type == 2,
        3 => inv_type == 3,
        4 => inv_type == 4,
        5 => matches!(inv_type, 5 | 20),
        6 => inv_type == 6,
        7 => inv_type == 7,
        8 => inv_type == 8,
        9 => inv_type == 9,
        10 => inv_type == 10,
        11 | 12 => inv_type == 11,
        13 | 14 => inv_type == 12,
        15 => inv_type == 16,
        16 => matches!(inv_type, 13 | 15 | 17 | 21 | 26),
        17 => matches!(inv_type, 13 | 14 | 22 | 23),
        18 => matches!(inv_type, 15 | 25 | 26 | 28),
        19 => inv_type == 19,
        _ => false,
    }
}

pub(super) fn install(s: &mut LuaState) -> LuaResult<()> {
    let (family, channel) = {
        let host = borrow_state(s)?;
        (host.profile.source_family, host.profile.channel)
    };
    if family != crate::SourceFamily::WrathTitan {
        c_ns!(s, "C_PaperDollInfo", {
            "GetMinItemLevel" => sim_get!(|sim| sim
            .gameplay
            .inventory
            .minimum_item_level
            .filter(|v| *v != 0 && sim.world.units.contains_key("player"))),
            "OffhandHasWeapon" => lua_get!(|s| {
                offhand(s)?.is_some_and(|v| matches!(v.inventory_type, 13 | 17 | 21 | 22))
            }),
        })?
    }
    if family.is_mainline_family() {
        c_ns!(s, "C_PaperDollInfo", {
            "OffhandHasShield" => lua_get!(|s| {
                offhand(s)?.is_some_and(|v| v.class_id == 4 && v.subclass_id == 6)
            }),
            "CancelTemporaryEnchantment" => cancel_enchantment,
        })?;
        if channel == lychee_core::ChannelId::Beta {
            c_ns!(s, "C_PaperDollInfo", {
                "CanCursorCanGoInSlot" => cursor_can_go_in_slot,
            })?;
        } else {
            c_ns!(s, "C_PaperDollInfo", {
                "CursorCanGoInSlot" => cursor_can_go_in_slot,
            })?;
        }
    } else {
        c_ns!(s, "C_PaperDollInfo", {
            "GetInspectGuildInfo" => sim_get!(|host| {
                let guild = &host.gameplay.guild;
                let name = some_or_return!(guild.name.clone(), Ok(0));
                let count = guild.members.len() as u32;
                (0u32, count, name)
            }),
        })?
    }
    c_ns!(s, "C_PaperDollInfo", {
        "GetArmorEffectiveness" => lua_get!(|state, armor: f64, attacker_level: f64| {
            Val::Num(armor_effectiveness(armor, attacker_level))
        }),
        "GetArmorEffectivenessAgainstTarget" => target_armor,
        "GetStaggerPercentage" => stagger,
    })
}
