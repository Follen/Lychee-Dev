// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (lua_api/globals/unit_misc.rs, GPL-3.0-only).
use super::*;
use crate::{SimState, UnitRecord};
use lychee_lua_vm::table_security;

pub(super) fn unit<'a>(s: &'a SimState, token: &str) -> Option<&'a UnitRecord> {
    s.world.units.get(token).or_else(|| {
        let guid = match token {
            "target" => s.world.target_guid.as_ref(),
            "focus" => s.world.focus_guid.as_ref(),
            "mouseover" => s.world.mouseover_guid.as_ref(),
            _ => None,
        }?;
        s.world.units.values().find(|u| &u.guid == guid)
    })
}
fn identity(s: &mut LuaState, field: fn(&UnitRecord) -> Option<&str>) -> LuaResult<u32> {
    let token = Option::<String>::from_stack(s, 1)?.unwrap_or_default();
    let snapshot = {
        let host = sim(s)?;
        unit(&host, &token).and_then(|u| {
            field(u).map(|v| {
                (
                    v.to_owned(),
                    host.profile.caps.secret_values_12_0
                        && host.gameplay.secrecy.hidden_unit_guids.contains(&u.guid),
                )
            })
        })
    };
    if let Some((text, hidden)) = snapshot {
        let v = create_string(s, &text);
        let result = if hidden {
            table_security::wrap_secret(s, v)?
        } else {
            v
        };
        return result.into_stack(s);
    }
    Val::Nil.into_stack(s)
}
fn name(s: &mut LuaState) -> LuaResult<u32> {
    identity(s, |u| Some(&u.name))
}
pub(super) fn install(lua: &mut Lua) -> LuaResult<()> {
    lua.register_function("IsCursorVisible", |s| {
        let v = !sim(s)?.gameplay.cursor_hidden;
        v.into_stack(s)
    })?;
    lua.register_function("IsResting", sim_global_get!(|host| host.gameplay.resting))?;
    lua.register_function(
        "IsMounted",
        sim_global_get!(|host| host.gameplay.movement.mounted),
    )?;
    lua.register_function(
        "IsFlying",
        sim_global_get!(|host| host.gameplay.movement.flying),
    )?;
    lua.register_function(
        "IsSwimming",
        sim_global_get!(|host| host.gameplay.movement.swimming),
    )?;
    lua.register_function(
        "IsFalling",
        sim_global_get!(|host| host.gameplay.movement.falling),
    )?;
    lua.register_function(
        "IsStealthed",
        sim_global_get!(|host| host.gameplay.movement.stealthed),
    )?;
    lua.register_function("GetUnitSpeed", |s| {
        let token = Option::<String>::from_stack(s, 1)?.unwrap_or_else(|| "player".to_owned());
        let host = sim(s)?;
        let (cur, run, fly, swim) = if token == "player" {
            let m = &host.gameplay.movement;
            let cur = if m.moving {
                if m.speed > 0.0 { m.speed } else { 7.0 }
            } else {
                0.0
            };
            (cur, 7.0, 14.0, 4.7222)
        } else {
            (0.0, 7.0, 14.0, 4.7222)
        };
        drop(host);
        (cur, run, fly, swim).into_stack(s)
    })?;
    lua.register_function("UnitRealmRelationship", |s| {
        let token = String::from_stack(s, 1)?;
        let host = sim(s)?;
        let relationship = unit(&host, &token).map(|_| {
            host.gameplay
                .realm_relationships
                .get(&token)
                .copied()
                .unwrap_or(1)
        });
        drop(host);
        relationship.into_stack(s)
    })?;
    lua.register_function("ShouldKnowUnitHealth", |s| {
        let token = String::from_stack(s, 1)?;
        let known = token == "player" || sim(s)?.gameplay.unit_health_known.contains(&token);
        known.into_stack(s)
    })?;
    lua.register_function("GetComboPoints", |s| {
        let source = String::from_stack(s, 1)?;
        let target = String::from_stack(s, 2)?;
        let points = sim(s)?
            .gameplay
            .combo_points
            .get(&(source, target))
            .copied()
            .unwrap_or_default();
        points.into_stack(s)
    })?;
    lua.register_function("GetRuneType", |s| {
        let index = u32::from_stack(s, 1)?;
        let rune = sim(s)?
            .gameplay
            .rune_types
            .get(index.wrapping_sub(1) as usize)
            .copied();
        rune.into_stack(s)
    })?;
    lua.register_function(
        "RegionalUniqueNamesEnabled",
        sim_global_get!(|host| host.gameplay.regional_names),
    )?;
    lua.register_function("GetEvictionTimeRemaining", |s| {
        let host = sim(s)?;
        let remaining = host
            .gameplay
            .eviction_deadline
            .map(|deadline| (deadline - host.clock.seconds()).max(0.0));
        let remaining = remaining.or_else(|| {
            (host.profile.source_family == crate::SourceFamily::Forever).then_some(0.0)
        });
        drop(host);
        remaining.into_stack(s)
    })?;
    lua.register_function("UnitIsPossessed", |s| {
        let token = String::from_stack(s, 1)?;
        let possessed = sim(s)?.gameplay.possessed_units.contains(&token);
        possessed.into_stack(s)
    })?;
    lua.register_function("UnitPowerType", |s| {
        let token = String::from_stack(s, 1)?;
        let power = unit(&*sim(s)?, &token).map_or(0, |u| u.power_type);
        let token = [
            "MANA",
            "RAGE",
            "FOCUS",
            "ENERGY",
            "COMBO_POINTS",
            "RUNES",
            "RUNIC_POWER",
            "SOUL_SHARDS",
            "LUNAR_POWER",
            "HOLY_POWER",
            "ALTERNATE",
            "MAELSTROM",
            "CHI",
            "INSANITY",
            "OBSOLETE",
            "OBSOLETE2",
            "ARCANE_CHARGES",
            "FURY",
            "PAIN",
            "ESSENCE",
            "RUNE_BLOOD",
            "RUNE_FROST",
            "RUNE_UNHOLY",
            "ALTERNATE_QUEST",
            "ALTERNATE_ENCOUNTER",
            "ALTERNATE_MOUNT",
        ]
        .get(usize::from(power))
        .copied();
        (u32::from(power), token).into_stack(s)
    })?;
    globals_table! { lua;
        GetUnitName => name,
        UnitPVPName => name,
        UnitClassBase => |s| identity(s, |u| Some(&u.class_file)),
    }?;
    lua.register_function("UnitTokenFromGUID", |s| {
        let guid = String::from_stack(s, 1)?;
        let token = sim(s)?
            .world
            .units
            .iter()
            .find(|(_, u)| u.guid == guid)
            .map(|(k, _)| k.clone());
        token.into_stack(s)
    })?;
    lua.register_function("UnitCreatureID", |s| {
        let token = String::from_stack(s, 1)?;
        let host = sim(s)?;
        let id = unit(&host, &token).and_then(|u| {
            let mut fields = u.guid.split('-');
            matches!(fields.next(), Some("Creature" | "Vehicle" | "Pet"))
                .then(|| fields.nth(4)?.parse::<u32>().ok())
                .flatten()
        });
        drop(host);
        id.into_stack(s)
    })?;
    lua.register_function("UnitPlayerControlled", |s| {
        let token = String::from_stack(s, 1)?;
        let host = sim(s)?;
        let result = unit(&host, &token).is_some_and(|u| {
            matches!(token.as_str(), "pet" | "vehicle") || u.guid.starts_with("Player-")
        });
        drop(host);
        result.into_stack(s)
    })
}
