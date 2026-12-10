// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (GPL-3.0-only).
use crate::{
    bridge::{FromStack, IntoStack},
    lua_api::sim,
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, vm::state::LuaState};
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("GetGuildFactionGroup", |s| {
        let host = sim(s)?;
        let faction = host.gameplay.guild.faction.or_else(|| {
            super::languages::RACE_DATA
                .get(host.gameplay.player_race_index)
                .and_then(|r| match r.2 {
                    "Horde" => Some(0),
                    "Alliance" => Some(1),
                    _ => None,
                })
        });
        drop(host);
        faction.into_stack(s)
    })?;
    lua.register_function("PartialPlayTime", |s| {
        let b = sim(s)?.gameplay.account.partial_play_time;
        b.into_stack(s)
    })?;
    lua.register_function("NoPlayTime", |s| {
        let b = sim(s)?.gameplay.account.no_play_time;
        b.into_stack(s)
    })?;
    lua.register_function("GetBillingTimeRested", |s| {
        let n = sim(s)?.gameplay.account.billing_time_rested;
        n.into_stack(s)
    })?;
    lua.register_function("UnitFactionGroup", faction)?;
    lua.register_function("UnitSex", |s| {
        let unit = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        let sim = sim(s)?;
        let sex = super::unit_identity::unit(&sim, &unit).map(|row| {
            let player = sim
                .world
                .units
                .get("player")
                .is_some_and(|p| p.guid == row.guid);
            sim.gameplay
                .unit_sex
                .get(&unit)
                .copied()
                .or_else(|| {
                    sim.world.units.iter().find_map(|(token, alias)| {
                        (alias.guid == row.guid)
                            .then(|| sim.gameplay.unit_sex.get(token).copied())
                            .flatten()
                    })
                })
                .unwrap_or(if player { 2 } else { 1 })
        });
        drop(sim);
        sex.map(u32::from).into_stack(s)
    })?;
    lua.register_function("GetText", |s| {
        let token = crate::bridge::stack_val(s, 1);
        let key = crate::lua_api::methods::val_to_string(s, token);
        let value = key
            .map(|key| s.get_global_val(&key))
            .filter(|v| matches!(v, lychee_lua_vm::Val::Str(_)))
            .unwrap_or(token);
        value.into_stack(s)
    })?;
    lua.register_function("UnitGetAvailableRoles", |s| {
        let unit = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
        available_roles(s, &unit)
    })?;
    lua.register_function("GetAverageItemLevel", |s| {
        (0.0_f64, 0.0_f64, 0.0_f64).into_stack(s)
    })?;
    lua.register_function("UnitIsDead", |s| {
        let (dead, ghost) = death_state(s)?;
        (dead && !ghost).into_stack(s)
    })?;
    lua.register_function("UnitIsGhost", |s| {
        let (_, ghost) = death_state(s)?;
        ghost.into_stack(s)
    })?;
    lua.register_function("UnitIsDeadOrGhost", |s| {
        let (dead, ghost) = death_state(s)?;
        (dead || ghost).into_stack(s)
    })?;
    lua.register_function("GetCurrentRegion", |s| {
        let region = sim(s)?.gameplay.account_region;
        (region as i32).into_stack(s)
    })?;
    lua.register_function("GetCurrentRegionName", |s| {
        let region = sim(s)?.gameplay.account_region;
        region.name().into_stack(s)
    })
}
fn faction(s: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(s, 1)?;
    let world = sim(s)?;
    let player = world.world.units.get("player");
    let same = player.is_some_and(|p| {
        world
            .world
            .units
            .get(&unit)
            .is_some_and(|u| u.guid == p.guid)
    });
    let faction = super::languages::RACE_DATA
        .get(world.gameplay.player_race_index)
        .map(|r| r.2);
    drop(world);
    if let Some(faction) = faction.filter(|_| same) {
        (faction, faction).into_stack(s)
    } else {
        Ok(0)
    }
}

fn death_state(state: &LuaState) -> LuaResult<(bool, bool)> {
    let unit = Option::<String>::from_stack(state, 1)?.unwrap_or_default();
    let s = sim(state)?;
    let member = s.world.units.get(&unit).or_else(|| {
        if unit == "target" {
            s.world
                .target_guid
                .as_ref()
                .and_then(|guid| s.world.units.values().find(|u| u.guid == *guid))
        } else {
            None
        }
    });
    Ok((
        member.is_some_and(|u| u.health <= 0),
        unit == "player" && s.gameplay.player_is_ghost,
    ))
}

pub(crate) fn available_roles(s: &mut LuaState, unit: &str) -> LuaResult<u32> {
    let roles = unit_roles(&*sim(s)?, unit);
    (roles[0], roles[1], roles[2]).into_stack(s)
}
pub(crate) fn unit_roles(world: &crate::SimState, unit: &str) -> [bool; 3] {
    world
        .gameplay
        .available_unit_roles
        .get(unit)
        .copied()
        .or_else(|| {
            world.world.units.get(unit).map(|u| {
                let class = u.class_file.as_str();
                [
                    matches!(
                        class,
                        "WARRIOR" | "DRUID" | "PALADIN" | "MONK" | "DEATHKNIGHT" | "DEMONHUNTER"
                    ),
                    matches!(
                        class,
                        "DRUID" | "PALADIN" | "MONK" | "SHAMAN" | "PRIEST" | "EVOKER"
                    ),
                    true,
                ]
            })
        })
        .unwrap_or([false; 3])
}
