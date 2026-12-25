// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use crate::bridge::{IntoStack, stack_val};
use crate::lua_api::methods::val_to_string;
use crate::lua_api::{sim, sim_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val};
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_CVar", { "GetCVarInfo" => get_cvar_info })?;
    let supports_temp_cvar = matches!(
        sim(state)?.profile.channel,
        lychee_core::ChannelId::Retail
            | lychee_core::ChannelId::Ptr
            | lychee_core::ChannelId::Ptr2
            | lychee_core::ChannelId::Forever
            | lychee_core::ChannelId::ForeverPtr
    );
    if supports_temp_cvar {
        c_ns!(state, "C_CVar", {
            "SetTempCVar" => |s| {
                let name = val_to_string(s, stack_val(s, 1))
                    .ok_or_else(|| lychee_lua_vm::runtime_error("expected CVar name"))?;
                let value = match stack_val(s, 2) {
                    Val::Bool(b) => u8::from(b).to_string(),
                    Val::Num(n) => n.to_string(),
                    v => val_to_string(s, v)
                        .ok_or_else(|| lychee_lua_vm::runtime_error("expected CVar value"))?,
                };
                sim_mut(s)?
                    .cvars
                    .temporary
                    .insert(name.to_ascii_lowercase(), value);
                Ok(0)
            },
            "RemoveTempCVar" => |s| {
                let name = val_to_string(s, stack_val(s, 1))
                    .ok_or_else(|| lychee_lua_vm::runtime_error("expected CVar name"))?;
                sim_mut(s)?
                    .cvars
                    .temporary
                    .remove(&name.to_ascii_lowercase());
                Ok(0)
            },
        })?;
    }
    c_ns!(state, "C_CVar", {
        "GetCVarBitfield" => get_bitfield,
        "SetCVarBitfield" => set_bitfield,
        "AreCVarsLoaded" => |s| true.into_stack(s),
        "GetCVar" => get_c_var,
        "GetCVarBool" => get_c_var_bool,
        "GetCVarDefault" => get_c_var_default,
        "SetCVar" => set_c_var,
        "RegisterCVar" => register_c_var,
        "ResetTestCVars" => |s| {
            sim_mut(s)?.cvars.temporary.clear();
            Ok(0)
        },
    })?;
    Ok(())
}
fn get_cvar_info(state: &mut LuaState) -> LuaResult<u32> {
    use crate::bridge::FromStack;
    let input = stack_val(state, 1);
    if lychee_lua_vm::table_security::is_secret_value(state, input) {
        return Err(lychee_lua_vm::runtime_error(
            "C_CVar.GetCVarInfo: secret name",
        ));
    }
    let name = String::from_stack(state, 1)?;
    let s = sim(state)?;
    let provider = &*s.data_provider;
    let flags = match provider.cvar_meta(&name) {
        crate::DataLookup::Found { value, .. } => value.flags,
        _ if s.cvars.is_registered(&name) || s.cvars.default_value(provider, &name).is_some() => {
            crate::cvars::RETAIL_UI_DEFAULTS
                .iter()
                .find(|(key, _, _)| {
                    s.profile.source_family.is_mainline_family() && key.eq_ignore_ascii_case(&name)
                })
                .or_else(|| {
                    crate::cvars::STANDARD_CVAR_DEFAULTS
                        .iter()
                        .find(|(key, _, _)| key.eq_ignore_ascii_case(&name))
                })
                .map_or(0, |entry| entry.2)
        }
        _ => return Ok(0),
    };
    let value = s.cvars.get(&s.world, provider, &name);
    let default = s.cvars.default_value(provider, &name);
    drop(s);
    value.into_stack(state)?;
    default.into_stack(state)?;
    for mask in [1, 2, 4, 8, 16] {
        state.push(Val::Bool(flags & mask != 0));
    }
    Ok(7)
}

fn get_c_var(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let value = s.cvars.get(&s.world, data, &key);
    drop(s);
    value.into_stack(state)
}

fn get_c_var_bool(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let value = s.cvars.get(&s.world, data, &key);
    drop(s);
    value
        .as_deref()
        .is_some_and(crate::cvars::CVarStorage::bool_value)
        .into_stack(state)
}

fn get_c_var_default(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let s = sim(state)?;
    let data = &*s.data_provider;
    let value = s.cvars.default_value(data, &key);
    drop(s);
    value.into_stack(state)
}

fn set_c_var(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let val = match stack_val(state, 2) {
        Val::Num(n) => n.to_string(),
        Val::Bool(b) => u8::from(b).to_string(),
        v => val_to_string(state, v).unwrap_or_default(),
    };
    let mut s = sim_mut(state)?;
    let crate::SimState {
        world,
        cvars,
        data_provider,
        ..
    } = &mut *s;
    let social_cvar = key.eq_ignore_ascii_case("socialUIEnabledClient");
    let changed =
        social_cvar && cvars.get(world, &**data_provider, &key).as_deref() != Some(val.as_str());
    cvars.set(world, &key, val);
    drop(s);
    if changed {
        crate::lua_api::frame::event(state, "SOCIAL_UI_SYSTEM_STATUS_UPDATED", &[])?;
    }
    true.into_stack(state)
}

fn register_c_var(state: &mut LuaState) -> LuaResult<u32> {
    let key = val_to_string(state, stack_val(state, 1)).unwrap_or_default();
    let val = match stack_val(state, 2) {
        Val::Num(n) => n.to_string(),
        Val::Bool(b) => u8::from(b).to_string(),
        v => val_to_string(state, v).unwrap_or_default(),
    };
    let mut s = sim_mut(state)?;
    s.cvars.register(&key, &val);
    drop(s);
    true.into_stack(state)
}

fn bit_position(state: &LuaState) -> Option<(String, usize, u8)> {
    let name = val_to_string(state, stack_val(state, 1))?;
    let index = stack_val(state, 2);
    let n = index
        .as_number()
        .or_else(|| val_to_string(state, index)?.parse().ok())?
        .floor();
    if !(1.0..=1048576.0).contains(&n) {
        return None;
    }
    let bit = n as usize - 1;
    Some((name, 1 + bit / 6, 1 << (bit % 6)))
}
fn get_bitfield(state: &mut LuaState) -> LuaResult<u32> {
    let Some((name, index, mask)) = bit_position(state) else {
        return false.into_stack(state);
    };
    let s = sim(state)?;
    let packed = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), &name)
        .unwrap_or_default();
    drop(s);
    packed
        .as_bytes()
        .get(index)
        .is_some_and(|v| v & mask != 0)
        .into_stack(state)
}
fn set_bitfield(state: &mut LuaState) -> LuaResult<u32> {
    let Some((name, index, mask)) = bit_position(state) else {
        return false.into_stack(state);
    };
    let enabled = !matches!(stack_val(state, 3), Val::Nil | Val::Bool(false));
    let mut s = sim_mut(state)?;
    let mut packed = s
        .cvars
        .get(&s.world, s.data_provider.as_ref(), &name)
        .unwrap_or_default()
        .into_bytes();
    if packed.is_empty() {
        packed.push(b'0');
    }
    if packed.len() <= index {
        packed.resize(index + 1, b'@');
    }
    let old = packed[index];
    packed[index] = 0x40 | (if enabled { old | mask } else { old & !mask }) & 0x3f;
    while packed.last() == Some(&b'@') {
        packed.pop();
    }
    let value = String::from_utf8(packed)
        .map_err(|_| lychee_lua_vm::runtime_error("invalid CVar bitfield"))?;
    let crate::SimState { world, cvars, .. } = &mut *s;
    cvars.set(world, &name, value);
    drop(s);
    true.into_stack(state)
}
