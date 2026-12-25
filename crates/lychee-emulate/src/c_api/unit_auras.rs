// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::DataLookup;
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::c_api::source_family;
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::{
    create_string, create_table, table_set, table_set_num, val_to_string,
};
use crate::lua_api::sim;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
pub(crate) mod aura_sound;
mod control;
mod death;
pub(super) mod private;
mod queries;
pub(crate) mod settings;
mod warning;
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    death::register(state)?;
    private::install(state)?;
    control::install(state)?;
    aura_sound::install(state)?;
    queries::install(state)?;
    c_ns!(state, "C_PlayerInfo", { "GUIDIsPlayer" => guid_is_player })?;
    let family = source_family(state)?;
    if family.is_mainline_family() {
        c_ns!(state, "C_UnitAuras", {
            "SetPrivateWarningTextAnchor" => warning::set_anchor,
            "GetGroupBuffVisualAlerts" => settings::get,
            "SetGroupBuffVisualAlerts" => settings::set,
            "GetHiddenGroupBuffs" => |s| {
                let ids = sim(s)?.gameplay.hidden_group_buffs.clone();
                json_to_lua_value(s, serde_json::json!(ids)).into_stack(s)
            },
            "SetHiddenGroupBuffs" => |s| {
                let Val::Table(t) = stack_val(s, 1) else {
                    return Err(lychee_lua_vm::runtime_error("expected spell ID array"));
                };
                lychee_lua_vm::table_security::check_table_access(
                    s,
                    t,
                    None,
                    lychee_lua_vm::table_security::TableAccess::Iterate,
                )?;
                let mut ids = Vec::new();
                if let Some(t) = s.gc.tables.get(t) {
                    for i in 1..=t.len(&s.gc.string_arena) {
                        let Val::Num(id) = t.get_int(i as i64) else {
                            return Err(lychee_lua_vm::runtime_error("expected spell ID"));
                        };
                        if id.fract() != 0. || !(0.0..=u32::MAX as f64).contains(&id) {
                            return Err(lychee_lua_vm::runtime_error("invalid spell ID"));
                        }
                        ids.push(id as u32);
                    }
                }
                let v = json_to_lua_value(s, serde_json::json!(ids));
                crate::lua_api::sim_mut(s)?.gameplay.hidden_group_buffs = ids;
                crate::lua_api::frame::event(s, "HIDDEN_GROUP_BUFFS_CHANGED", &[v])?;
                Ok(0)
            },
        })?;
        c_ns!(state, "C_PlayerInfo", {
            "GetPlayerMythicPlusRatingSummary" => get_player_mythic_plus_rating_summary,
        })?;
    }
    c_ns!(state, "C_Unit", { "GetRaidTargetIndex" => get_raid_target_index })?;
    c_ns!(state, "C_NamePlate", {
        "SetNamePlateSize" => sim_set!(|h, width: f64, height: f64| {
            h.gameplay.nameplate_size = (width, height)
        }),
        "GetNamePlateSize" => sim_get!(gameplay.nameplate_size),
        "GetNamePlateForUnit" => get_name_plate_for_unit,
        "GetNamePlates" => get_name_plates,
    })?;
    c_ns!(state, "C_UnitAuras", {
        "GetAuraSlots" => aura_slots,
        "GetAuraDataBySlot" => get_aura_data_by_aura_instance_id,
        "ClearBlockedAuras" => |s| {
            let unit = Option::<String>::from_stack(s, 1)?;
            if let Some(unit) = unit {
                crate::lua_api::sim_mut(s)?
                    .gameplay
                    .blocked_auras
                    .remove(&unit);
            }
            Ok(0)
        },
        "AddBlockedAura" => sim_set!(|h, unit: String, id: u32| {
            h.gameplay
                .blocked_auras
                .entry(unit)
                .or_default()
                .insert(id.into())
        }),
        "GetAuraDataByIndex" => |state| get_aura_data_by_index_query(state, true, None),
        "GetBuffDataByIndex" => |state| get_aura_data_by_index_query(state, true, Some(false)),
        "GetDebuffDataByIndex" => |state| get_aura_data_by_index_query(state, true, Some(true)),
        "GetAuraDataByAuraInstanceID" => get_aura_data_by_aura_instance_id,
        "GetAuraDataBySpellName" => |state| get_player_aura_by_spell_id_query(state, true, false),
    })?;
    if sim(state)?.profile.caps.secret_values_12_0 {
        c_ns!(state, "C_Secrets", { "ShouldSpellAuraBeSecret" => should_spell_aura_be_secret })?;
    }
    if family.is_mainline_family() {
        c_ns!(state, "C_UnitAuras", {
            "GetPlayerAuraBySpellID" => |state| get_player_aura_by_spell_id_query(state, false, true),
            "GetUnitAuraBySpellID" => |state| get_player_aura_by_spell_id_query(state, false, false),
            "GetAuraDurationRemainingByAuraInstanceID" => get_aura_duration_remaining,
            "DoesAuraHaveExpirationTime" => does_aura_have_expiration_time,
        })?;
    }
    if sim(state)?.profile.channel == lychee_core::ChannelId::ForeverPtr {
        c_ns!(state, "C_PlayerInfo", {
            "IsUnitSelfFound" => |s| {
                let unit = val_to_string(s, stack_val(s, 1)).unwrap_or_default();
                let found = {
                    let h = sim(s)?;
                    h.gameplay.self_found_units.contains(&unit)
                        || (unit == "player" && h.hardcore_realm && h.gameplay.game_rules.contains_key("22"))
                };
                found.into_stack(s)
            },
        })?;
    }
    Ok(())
}

fn get_aura_duration_remaining(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let s = sim(state)?;
    let remaining = s.world.auras.get(&unit).and_then(|list| {
        list.iter().find(|a| a.aura_instance_id == aid).map(|a| {
            if a.duration_sec <= 0.0 {
                0.0
            } else {
                (a.expiration_time_sec - s.clock.seconds()).max(0.0)
            }
        })
    });
    drop(s);
    match remaining {
        Some(v) => v.into_stack(state),
        None => Val::Nil.into_stack(state),
    }
}

fn does_aura_have_expiration_time(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let s = sim(state)?;
    let has = s
        .world
        .auras
        .get(&unit)
        .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
        .is_some_and(|a| a.duration_sec > 0.0);
    drop(s);
    has.into_stack(state)
}
fn get_player_mythic_plus_rating_summary(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let value = s
        .world
        .units
        .get(&key)
        .and_then(|u| s.gameplay.player_ratings.get(&u.guid))
        .cloned();
    drop(s);
    value
        .map_or(Val::Nil, |v| json_to_lua_value(state, v))
        .into_stack(state)
}

pub(crate) fn get_raid_target_index(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let result = s
        .world
        .units
        .get(&key)
        .and_then(|u| s.gameplay.raid_targets.get(&u.guid))
        .map_or(Val::Nil, |&v| Val::Num(v.into()));
    drop(s);
    result.into_stack(state)
}

fn get_name_plate_for_unit(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let id = s.nameplates.get(&key).copied();
    drop(s);
    let plate = id.map_or(Val::Nil, |id| crate::lua_api::frame::reference(state, id));
    plate.into_stack(state)
}

fn get_name_plates(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let ids: Vec<_> = s.nameplates.values().copied().collect();
    drop(s);
    let result = create_table(state);
    if let Val::Table(table) = result {
        for (i, id) in ids.into_iter().enumerate() {
            let plate = crate::lua_api::frame::reference(state, id);
            table_set_num(state, table, (i + 1) as f64, plate);
        }
    }
    result.into_stack(state)
}

fn get_aura_data_by_index_query(
    state: &mut LuaState,
    by_index: bool,
    force_harmful: Option<bool>,
) -> LuaResult<u32> {
    let s = sim(state)?;
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let n = f64::from_stack(state, 2)?;
    let filter = Option::<String>::from_stack(state, 3)?.unwrap_or_default();
    let harmful = force_harmful.unwrap_or_else(|| filter.split('|').any(|v| v == "HARMFUL"));
    let aura = s
        .world
        .auras
        .get(&key)
        .and_then(|auras| {
            if by_index {
                if n < 1. || n.fract() != 0. {
                    None
                } else {
                    auras
                        .iter()
                        .filter(|a| a.is_helpful != harmful)
                        .nth((n as usize).saturating_sub(1))
                }
            } else {
                auras.iter().find(|a| a.aura_instance_id as f64 == n)
            }
        })
        .cloned();
    let Some(aura) = aura else { return Ok(0) };
    let restrict = aura_is_secret(&s, aura.spell_id);
    drop(s);
    aura_table(state, &aura, restrict).into_stack(state)
}

fn get_aura_data_by_aura_instance_id(state: &mut LuaState) -> LuaResult<u32> {
    get_aura_data_by_index_query(state, false, None)
}

fn should_spell_aura_be_secret(state: &mut LuaState) -> LuaResult<u32> {
    let s = sim(state)?;
    let result = Val::Bool(aura_is_secret(&s, u32::from_stack(state, 1)?));
    drop(s);
    result.into_stack(state)
}

fn get_player_aura_by_spell_id_query(
    state: &mut LuaState,
    by_name: bool,
    player: bool,
) -> LuaResult<u32> {
    let s = sim(state)?;
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();

    let unit = if player { "player" } else { &key };
    let spell = if by_name {
        None
    } else {
        Some(u32::from_stack(state, if player { 1 } else { 2 })?)
    };
    let name = if by_name {
        Some(String::from_stack(state, 2)?)
    } else {
        None
    };
    let filter = Option::<String>::from_stack(state, 3)?.unwrap_or_default();
    let harmful = filter.split('|').any(|v| v == "HARMFUL");
    let found = s
        .world
        .auras
        .get(unit)
        .and_then(|auras| {
            auras.iter().find(|a| {
                if let Some(id) = spell {
                    a.spell_id == id && (!player || a.is_helpful)
                } else {
                    name.as_ref() == Some(&a.name) && a.is_helpful != harmful
                }
            })
        })
        .cloned();
    let Some(aura) = found else { return Ok(0) };
    if aura_is_secret(&s, aura.spell_id)
        || by_name && aura.secret_fields.iter().any(|field| field == "name")
    {
        return Ok(0);
    }
    drop(s);
    aura_table(state, &aura, false).into_stack(state)
}

pub(crate) fn aura_is_secret(s: &crate::SimState, spell_id: u32) -> bool {
    let mask = match s.data_provider.spell_aura_secrecy_mask(spell_id) {
        DataLookup::Found { value, .. } => value,
        _ => 0,
    };
    s.profile.caps.secret_values_12_0
        && (mask & 0x0200_0000 != 0 || s.world.in_combat && mask & 0x0400_0000 == 0)
}
fn aura_table(state: &mut LuaState, a: &crate::AuraRecord, restricted: bool) -> Val {
    use lychee_lua_vm::table_security::{
        wrap_host_secret_bool, wrap_host_secret_number, wrap_host_secret_string,
    };
    let t = create_table(state);
    let secret = |field: &str| a.secret_fields.iter().any(|k| k == field);
    for (k, num) in [
        ("auraInstanceID", a.aura_instance_id as f64),
        ("spellId", f64::from(a.spell_id)),
        ("applications", a.applications.into()),
        ("duration", a.duration_sec),
        ("expirationTime", a.expiration_time_sec),
    ] {
        let v = if secret(k) || restricted && k != "auraInstanceID" {
            wrap_host_secret_number(state, num)
        } else {
            Val::Num(num)
        };
        table_set(state, t, k, v);
    }
    let name = if restricted || secret("name") {
        wrap_host_secret_string(state, &a.name)
    } else {
        create_string(state, &a.name)
    };
    table_set(state, t, "name", name);
    for (k, b) in [("isHelpful", a.is_helpful), ("isHarmful", !a.is_helpful)] {
        let v = if secret(k) {
            wrap_host_secret_bool(state, b)
        } else {
            Val::Bool(b)
        };
        table_set(state, t, k, v);
    }
    t
}

fn guid_is_player(state: &mut LuaState) -> LuaResult<u32> {
    let valid = val_to_string(state, stack_val(state, 1))
        .and_then(|guid| {
            let (realm, id) = guid.strip_prefix("Player-")?.split_once('-')?;
            Some(
                [realm, id]
                    .into_iter()
                    .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_hexdigit())),
            )
        })
        .unwrap_or(false);
    valid.into_stack(state)
}

fn aura_slots(s: &mut LuaState) -> LuaResult<u32> {
    let unit = String::from_stack(s, 1)?;
    let filter = Option::<String>::from_stack(s, 2)?.unwrap_or_default();
    let limit = Option::<u32>::from_stack(s, 3)?.unwrap_or(u32::MAX) as usize;
    let start = Option::<u32>::from_stack(s, 4)?.unwrap_or_default() as usize;
    let harmful = filter.split('|').any(|flag| flag == "HARMFUL");
    let h = sim(s)?;
    let blocked = h.gameplay.blocked_auras.get(&unit);
    let ids: Vec<_> = h
        .world
        .auras
        .get(&unit)
        .into_iter()
        .flatten()
        .filter(|a| {
            a.is_helpful != harmful && !blocked.is_some_and(|b| b.contains(&a.aura_instance_id))
        })
        .map(|a| a.aura_instance_id)
        .collect();
    drop(h);
    let end = start.saturating_add(limit).min(ids.len());
    let next = (limit != 0 && end < ids.len()).then_some(end as u32);
    next.into_stack(s)?;
    let batch = ids.get(start..end).unwrap_or_default();
    for &id in batch {
        s.push(Val::Num(id as f64));
    }
    Ok(1 + batch.len() as u32)
}
