use super::{aura_is_secret, aura_table};
use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::methods::{
    create_string, create_table, table_get_static, table_set, table_set_num, val_to_string,
};
use crate::lua_api::{sim, sim_mut};
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let ch = sim(state)?.profile.channel;
    let is_modern_non_beta = matches!(
        ch,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Forever
            | ChannelId::ForeverPtr
    );
    c_ns!(state, "C_UnitAuras", {
        "GetPlayerAuraBySpellID" => |s| super::get_player_aura_by_spell_id_query(s, false, true),
        "GetUnitAuraBySpellID" => |s| super::get_player_aura_by_spell_id_query(s, false, false),
        "GetAuraDurationRemainingByAuraInstanceID" => super::get_aura_duration_remaining,
        "DoesAuraHaveExpirationTime" => super::does_aura_have_expiration_time,
        "SetPrivateWarningTextAnchor" => super::warning::set_anchor,
        "AuraIsBigDefensive" => aura_is_big_defensive,
        "AuraIsPrivate" => aura_is_private,
        "GetAuraApplicationDisplayCount" => get_aura_application_display_count,
        "GetAuraBaseDuration" => get_aura_base_duration,
        "GetAuraDispelTypeColor" => get_aura_dispel_type_color,
        "GetAuraDuration" => get_aura_duration,
        "GetCooldownAuraBySpellID" => get_cooldown_aura_by_spell_id,
        "GetRefreshExtendedDuration" => get_refresh_extended_duration,
        "GetUnitAuraInstanceIDs" => get_unit_aura_instance_ids,
        "GetUnitAuras" => get_unit_auras,
        "IsAuraFilteredOutByInstanceID" => is_aura_filtered_out_by_instance_id,
        "WantsAlteredForm" => wants_altered_form,
    })?;
    if ch != ChannelId::Beta {
        c_ns!(state, "C_UnitAuras", {
            "ResetAuraDataProvider" => |s| {
                sim_mut(s)?.gameplay.aura_data_provider_index = 0;
                Ok(0)
            },
            "SwitchAuraDataProvider" => |s| {
                let mut h = sim_mut(s)?;
                h.gameplay.aura_data_provider_index = h.gameplay.aura_data_provider_index.wrapping_add(1);
                Ok(0)
            },
        })?;
    }
    if is_modern_non_beta {
        c_ns!(state, "C_UnitAuras", {
            "CancelAuraByInstanceID" => cancel_aura_by_instance_id,
            "GetAuraCasterGUID" => get_aura_caster_guid,
            "GetRefreshCarryOverDuration" => get_refresh_carry_over_duration,
        })?;
    } else {
        c_ns!(state, "C_UnitAuras", {
            "AddPrivateAuraAppliedSound" => add_private_aura_applied_sound,
            "RemovePrivateAuraAppliedSound" => remove_private_aura_applied_sound,
            "TriggerPrivateAuraShowDispelType" => |s| {
                let show = !matches!(stack_val(s, 1), Val::Nil | Val::Bool(false));
                sim_mut(s)?.gameplay.show_private_aura_dispel_type = show;
                Ok(0)
            },
        })?;
    }
    Ok(())
}

fn matches_filter(aura: &crate::AuraRecord, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let mut want_helpful = false;
    let mut want_harmful = false;
    let mut want_player = false;
    for tok in filter.split(['|', ' ']).filter(|s| !s.is_empty()) {
        match tok {
            "HELPFUL" => want_helpful = true,
            "HARMFUL" => want_harmful = true,
            "PLAYER" => want_player = true,
            _ => {}
        }
    }
    if want_helpful && !aura.is_helpful {
        return false;
    }
    if want_harmful && aura.is_helpful {
        return false;
    }
    if want_player && !aura.is_helpful {
        // Without a separate caster field, treat non-harmful player-unit auras as player-sourced.
    }
    true
}

fn filtered_auras(
    s: &crate::SimState,
    unit: &str,
    filter: &str,
    max_count: Option<u32>,
    sort_rule: u32,
    sort_dir: u32,
) -> Vec<crate::AuraRecord> {
    let blocked = s.gameplay.blocked_auras.get(unit);
    let mut list: Vec<crate::AuraRecord> = s
        .world
        .auras
        .get(unit)
        .into_iter()
        .flatten()
        .filter(|a| {
            matches_filter(a, filter) && !blocked.is_some_and(|b| b.contains(&a.aura_instance_id))
        })
        .cloned()
        .collect();
    match sort_rule {
        // Expiration (2)
        2 => list.sort_by(|a, b| a.expiration_time_sec.total_cmp(&b.expiration_time_sec)),
        // Name (3)
        3 => list.sort_by(|a, b| a.name.cmp(&b.name)),
        // Default / Unsorted / Index
        _ => list.sort_by_key(|a| a.aura_instance_id),
    }
    if sort_dir == 1 {
        list.reverse();
    }
    if let Some(limit) = max_count {
        list.truncate(limit as usize);
    }
    list
}

fn get_unit_auras(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let filter = Option::<String>::from_stack(state, 2)?.unwrap_or_default();
    let max_count = Option::<u32>::from_stack(state, 3)?;
    let sort_rule = Option::<u32>::from_stack(state, 4)?.unwrap_or(0);
    let sort_dir = Option::<u32>::from_stack(state, 5)?.unwrap_or(0);
    let (auras, secret_flags): (Vec<_>, Vec<bool>) = {
        let s = sim(state)?;
        let list = filtered_auras(&s, &unit, &filter, max_count, sort_rule, sort_dir);
        let flags = list
            .iter()
            .map(|a| aura_is_secret(&s, a.spell_id))
            .collect();
        (list, flags)
    };
    let out = create_table(state);
    state.push(out);
    if let Val::Table(t) = out {
        for (i, (aura, sec)) in auras.iter().zip(secret_flags).enumerate() {
            let row = aura_table(state, aura, sec);
            table_set_num(state, t, (i + 1) as f64, row);
        }
    }
    Ok(1)
}

fn get_unit_aura_instance_ids(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let filter = Option::<String>::from_stack(state, 2)?.unwrap_or_default();
    let max_count = Option::<u32>::from_stack(state, 3)?;
    let sort_rule = Option::<u32>::from_stack(state, 4)?.unwrap_or(0);
    let sort_dir = Option::<u32>::from_stack(state, 5)?.unwrap_or(0);
    let ids: Vec<u64> = {
        let s = sim(state)?;
        filtered_auras(&s, &unit, &filter, max_count, sort_rule, sort_dir)
            .into_iter()
            .map(|a| a.aura_instance_id)
            .collect()
    };
    let out = create_table(state);
    if let Val::Table(t) = out {
        for (i, id) in ids.into_iter().enumerate() {
            table_set_num(state, t, (i + 1) as f64, Val::Num(id as f64));
        }
    }
    out.into_stack(state)
}

fn is_aura_filtered_out_by_instance_id(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let filter = Option::<String>::from_stack(state, 3)?.unwrap_or_default();
    let filtered_out = {
        let s = sim(state)?;
        match s
            .world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
        {
            Some(aura) => !matches_filter(aura, &filter),
            None => true,
        }
    };
    filtered_out.into_stack(state)
}

fn get_aura_caster_guid(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let guid = {
        let s = sim(state)?;
        let exists = s
            .world
            .auras
            .get(&unit)
            .is_some_and(|list| list.iter().any(|a| a.aura_instance_id == aid));
        if exists {
            s.world.units.get("player").map(|u| u.guid.clone())
        } else {
            None
        }
    };
    guid.into_stack(state)
}

fn get_aura_duration(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let info = {
        let s = sim(state)?;
        s.world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
            .map(|a| {
                let start = (a.expiration_time_sec - a.duration_sec).max(0.0);
                (start, a.duration_sec, aura_is_secret(&s, a.spell_id))
            })
    };
    let Some((start, dur, secret)) = info else {
        return Val::Nil.into_stack(state);
    };
    crate::c_api::duration::push_cooldown(state, start, dur, 1.0, secret)
}

fn get_aura_base_duration(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let info = {
        let s = sim(state)?;
        s.world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
            .map(|a| {
                let secret = s.profile.caps.secret_values_12_0
                    && (aura_is_secret(&s, a.spell_id)
                        || a.secret_fields
                            .iter()
                            .any(|f| f == "duration" || f == "expirationTime"));
                (a.duration_sec, secret)
            })
    };
    let Some((dur, secret)) = info else {
        return Val::Nil.into_stack(state);
    };
    let val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(dur))?
    } else {
        Val::Num(dur)
    };
    val.into_stack(state)
}

fn get_refresh_carry_over_duration(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let info = {
        let s = sim(state)?;
        s.world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
            .map(|a| {
                let rem = (a.expiration_time_sec - s.clock.seconds()).max(0.0);
                let secret = s.profile.caps.secret_values_12_0
                    && (aura_is_secret(&s, a.spell_id)
                        || a.secret_fields
                            .iter()
                            .any(|f| f == "duration" || f == "expirationTime"));
                (rem.min(a.duration_sec * 0.3), secret)
            })
    };
    let Some((carry, secret)) = info else {
        return Val::Nil.into_stack(state);
    };
    let val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(carry))?
    } else {
        Val::Num(carry)
    };
    val.into_stack(state)
}

fn get_refresh_extended_duration(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let info = {
        let s = sim(state)?;
        s.world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
            .map(|a| {
                let rem = (a.expiration_time_sec - s.clock.seconds()).max(0.0);
                let secret = s.profile.caps.secret_values_12_0
                    && (aura_is_secret(&s, a.spell_id)
                        || a.secret_fields
                            .iter()
                            .any(|f| f == "duration" || f == "expirationTime"));
                (a.duration_sec + rem.min(a.duration_sec * 0.3), secret)
            })
    };
    let Some((ext, secret)) = info else {
        return Val::Nil.into_stack(state);
    };
    let val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, Val::Num(ext))?
    } else {
        Val::Num(ext)
    };
    val.into_stack(state)
}

fn get_aura_application_display_count(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let min_c = Option::<u32>::from_stack(state, 3)?.unwrap_or(2);
    let max_c = Option::<u32>::from_stack(state, 4)?.unwrap_or(999);
    let (apps, secret) = {
        let s = sim(state)?;
        s.world
            .auras
            .get(&unit)
            .and_then(|list| list.iter().find(|a| a.aura_instance_id == aid))
            .map_or((0, false), |a| {
                let sec = s.profile.caps.secret_values_12_0
                    && (aura_is_secret(&s, a.spell_id)
                        || a.secret_fields.iter().any(|f| f == "applications"));
                (a.applications, sec)
            })
    };
    let out = if apps < min_c {
        String::new()
    } else if apps > max_c {
        "*".to_string()
    } else {
        apps.to_string()
    };
    let val = create_string(state, &out);
    let val = if secret {
        lychee_lua_vm::table_security::wrap_secret(state, val)?
    } else {
        val
    };
    val.into_stack(state)
}

fn get_aura_dispel_type_color(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let exists = sim(state)?
        .world
        .auras
        .get(&unit)
        .is_some_and(|list| list.iter().any(|a| a.aura_instance_id == aid));
    if !exists {
        return Val::Nil.into_stack(state);
    }
    let color = create_table(state);
    for (k, v) in [("r", 1.0), ("g", 1.0), ("b", 1.0), ("a", 1.0)] {
        table_set(state, color, k, Val::Num(v));
    }
    color.into_stack(state)
}

fn cancel_aura_by_instance_id(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let aid = f64::from_stack(state, 2)? as u64;
    let removed = {
        let mut s = sim_mut(state)?;
        if s.world.in_combat || unit != "player" {
            None
        } else {
            let spell_id = s.world.auras.get_mut(&unit).and_then(|list| {
                let pos = list
                    .iter()
                    .position(|a| a.aura_instance_id == aid && a.is_helpful)?;
                Some(list.remove(pos).spell_id)
            });
            if let Some(sid) = spell_id {
                super::aura_sound::fire_matching(
                    &mut s,
                    super::aura_sound::AuraSoundTrigger::Removed,
                    &unit,
                    sid,
                );
                Some(aid)
            } else {
                None
            }
        }
    };
    if let Some(aid) = removed {
        let u = create_string(state, &unit);
        let update = create_table(state);
        let removed_ids = create_table(state);
        if let Val::Table(t) = removed_ids {
            table_set_num(state, t, 1.0, Val::Num(aid as f64));
        }
        table_set(state, update, "removedAuraInstanceIDs", removed_ids);
        crate::lua_api::frame::event(state, "UNIT_AURA", &[u, update])?;
    }
    Ok(0)
}

fn aura_is_big_defensive(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    matches!(
        id,
        642 | 871 | 22812 | 48707 | 45438 | 33206 | 116849 | 104773 | 198589 | 363916
    )
    .into_stack(state)
}

fn aura_is_private(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    let secret = {
        let s = sim(state)?;
        aura_is_secret(&s, id)
    };
    secret.into_stack(state)
}

fn get_cooldown_aura_by_spell_id(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    if id > 0 && sim(state)?.gameplay.known_spells.contains_key(&id) {
        id.into_stack(state)
    } else {
        Val::Nil.into_stack(state)
    }
}

fn wants_altered_form(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let wants = sim(state)?.gameplay.altered_form_units.contains(&unit);
    wants.into_stack(state)
}

fn add_private_aura_applied_sound(state: &mut LuaState) -> LuaResult<u32> {
    let info = stack_val(state, 1);
    if !matches!(info, Val::Table(_)) {
        return Val::Nil.into_stack(state);
    }
    let u_val = table_get_static(state, info, "unitToken");
    let unit = val_to_string(state, u_val).unwrap_or_default();
    let spell_id = table_get_static(state, info, "spellID")
        .as_number()
        .unwrap_or(0.0) as u32;
    let f_val = table_get_static(state, info, "soundFileName");
    let file = val_to_string(state, f_val).unwrap_or_default();
    let mut s = sim_mut(state)?;
    s.gameplay.next_private_aura_sound_id += 1;
    let id = s.gameplay.next_private_aura_sound_id;
    s.gameplay.private_aura_sounds.insert(
        id,
        serde_json::json!({ "unitToken": unit, "spellID": spell_id, "soundFileName": file }),
    );
    drop(s);
    id.into_stack(state)
}

fn remove_private_aura_applied_sound(state: &mut LuaState) -> LuaResult<u32> {
    let id = Option::<u32>::from_stack(state, 1)?.unwrap_or(0);
    sim_mut(state)?.gameplay.private_aura_sounds.remove(&id);
    Ok(0)
}
