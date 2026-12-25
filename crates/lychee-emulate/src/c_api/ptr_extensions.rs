//! PTR2 (`12.2.0`) and Forever-PTR (`1.60.2`) channel-specific C APIs and globals.
//!
//! Each API is gated to the exact channels whose Blizzard API documentation declares it,
//! ensuring PTR-only APIs do not leak into `retail` (`12.1.7`) or `forever` (`1.60.1`).

use crate::bridge::{FromStack, IntoStack, stack_val};
use crate::lua_api::encoding::json_to_lua_value;
use crate::lua_api::methods::val_to_string;
use crate::lua_api::sim;
use lychee_core::ChannelId;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaApiMut, LuaResult, Val};

pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    let (channel, iface) = {
        let h = sim(state)?;
        (h.profile.channel, h.profile.interface_version)
    };

    if matches!(
        channel,
        ChannelId::Retail
            | ChannelId::Ptr
            | ChannelId::Ptr2
            | ChannelId::Beta
            | ChannelId::ForeverPtr
    ) {
        c_ns!(state, "C_MawBuffs", {
            "GetMawBuff" => get_maw_buff,
            "HasAnyMawBuffs" => sim_get!(|h| !h.gameplay.maw_buffs.is_empty()),
        })?;
    }

    if channel == ChannelId::ForeverPtr {
        c_ns!(state, "C_DuelInfo", {
            "GetDuelerInfo" => get_dueler_info,
        })?;
    }

    if channel == ChannelId::Ptr2 || (channel == ChannelId::Retail && iface >= 120_200) {
        state.register_function("secureget", secure_get)?;
        state.register_function("hasallsecretcaps", has_all_secret_caps)?;
        state.register_function("hasanysecretcaps", has_any_secret_caps)?;
        state.register_function("secretwrapwithcaps", secret_wrap_with_caps)?;
        state.register_function("GetNumBossTokens", |s| 8_u32.into_stack(s))?;
        state.register_function("UnitPredictedPowerCost", unit_predicted_power_cost)?;
        state.register_function(
            "UnitPowerAfterPredictedCost",
            unit_power_after_predicted_cost,
        )?;
    }

    Ok(())
}

fn get_maw_buff(state: &mut LuaState) -> LuaResult<u32> {
    let index = usize::try_from(i32::from_stack(state, 1)?.saturating_sub(1)).unwrap_or(usize::MAX);
    let spell_id = sim(state)?.gameplay.maw_buffs.get(index).copied();
    let Some(spell_id) = spell_id else {
        return Val::Nil.into_stack(state);
    };
    let name = match sim(state)?.data_provider.spell_name(spell_id) {
        crate::DataLookup::Found { value, .. } => value.to_string(),
        _ => format!("Anima Power #{spell_id}"),
    };
    let v = serde_json::json!({
        "spellID": spell_id,
        "name": name,
        "count": 1,
    });
    json_to_lua_value(state, v).into_stack(state)
}

fn get_dueler_info(state: &mut LuaState) -> LuaResult<u32> {
    let dueler = sim(state)?.gameplay.dueler.clone();
    match dueler {
        Some((guid, level)) => (guid, level).into_stack(state),
        None => Ok(0),
    }
}

/// Raw table field lookup with a taint barrier (field taint does not propagate to caller).
fn secure_get(state: &mut LuaState) -> LuaResult<u32> {
    let tbl_val = stack_val(state, 1);
    let key_val = stack_val(state, 2);
    let Val::Table(tid) = tbl_val else {
        return Err(lychee_lua_vm::runtime_error(
            "bad argument #1 to 'secureget' (table expected)",
        ));
    };
    let val = lychee_lua_vm::table_security::secure_raw_get(state, tid, key_val)?;
    val.into_stack(state)
}

fn parse_secret_caps_mask(state: &LuaState, index: i32, fn_name: &str) -> LuaResult<u64> {
    let raw = stack_val(state, index);
    if !lychee_lua_vm::api::state_is_secure(state)
        && lychee_lua_vm::table_security::is_secret_value(state, raw)
    {
        return Err(lychee_lua_vm::runtime_error(format!(
            "bad argument #{index} to '{fn_name}' (secret value not allowed)"
        )));
    }
    let Val::Num(n) = raw else {
        return Err(lychee_lua_vm::runtime_error(format!(
            "bad argument #{index} to '{fn_name}' (number expected)"
        )));
    };
    if !n.is_finite() || n.fract() != 0.0 || n < 0.0 || n > u64::MAX as f64 {
        return Err(lychee_lua_vm::runtime_error(format!(
            "bad argument #{index} to '{fn_name}' (invalid SecretCapability mask)"
        )));
    }
    Ok(n as u64)
}

fn has_all_secret_caps(state: &mut LuaState) -> LuaResult<u32> {
    let val = stack_val(state, 1);
    let mask = parse_secret_caps_mask(state, 2, "hasallsecretcaps")?;
    let result = lychee_lua_vm::table_security::secret_caps(state, val)
        .is_some_and(|caps| (caps & mask) == mask);
    result.into_stack(state)
}

fn has_any_secret_caps(state: &mut LuaState) -> LuaResult<u32> {
    let val = stack_val(state, 1);
    let mask = parse_secret_caps_mask(state, 2, "hasanysecretcaps")?;
    let result = lychee_lua_vm::table_security::secret_caps(state, val)
        .is_some_and(|caps| (caps & mask) != 0);
    result.into_stack(state)
}

fn secret_wrap_with_caps(state: &mut LuaState) -> LuaResult<u32> {
    // Signature: secretwrapwithcaps(caps, value1, ...) -> wrapped values.
    let mask = parse_secret_caps_mask(state, 1, "secretwrapwithcaps")?;
    let argc = state.top.saturating_sub(state.base);
    if argc <= 1 {
        return Ok(0);
    }
    let mut out = Vec::with_capacity(argc - 1);
    for i in 2..=argc {
        let v = stack_val(state, i as i32);
        let wrapped = if lychee_lua_vm::table_security::is_secret_value(state, v) {
            v
        } else {
            lychee_lua_vm::table_security::wrap_secret_with_caps(state, v, mask)?
        };
        out.push(wrapped);
    }
    for v in &out {
        state.push(*v);
    }
    Ok(out.len() as u32)
}

fn predicted_cost_for(host: &crate::SimState, unit: &str) -> f64 {
    if !matches!(unit, "player" | "pet" | "vehicle") {
        return 0.0;
    }
    if unit == "player" {
        if host.gameplay.cast.is_some() {
            host.gameplay.predicted_cast_cost
        } else {
            0.0
        }
    } else if host.gameplay.unit_casts.contains_key(unit) {
        host.gameplay.predicted_cast_cost
    } else {
        0.0
    }
}

fn unit_predicted_power_cost(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let cost = {
        let host = sim(state)?;
        predicted_cost_for(&host, &unit)
    };
    cost.into_stack(state)
}

fn unit_power_after_predicted_cost(state: &mut LuaState) -> LuaResult<u32> {
    let unit = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let host = sim(state)?;
    let power = host.world.units.get(&unit).map_or(0.0, |u| u.power as f64);
    let cost = predicted_cost_for(&host, &unit);
    let hide = host.profile.caps.secret_values_12_0 && host.gameplay.secrecy.stats;
    drop(host);
    let result = Val::Num(power - cost);
    if hide {
        return lychee_lua_vm::table_security::wrap_secret(state, result)?.into_stack(state);
    }
    result.into_stack(state)
}
