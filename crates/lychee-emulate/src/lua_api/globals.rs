// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/mod.rs, GPL-3.0-only).
use super::{sim, sim_mut, stub_api};
use crate::{
    DataLookup,
    bridge::{FromStack, IntoStack, stack_val, table_set_rust_fn},
    lua_api::{encoding::json_to_lua_value, methods::*},
};
use lychee_lua_vm::{Lua, LuaApiMut, LuaResult, RustFn, Val, runtime_error, vm::state::LuaState};

fn query(state: &mut LuaState) -> LuaResult<u32> {
    let api = String::from_stack(state, 1)?;
    if let Some(op) = api.strip_prefix("C_AddOns.") {
        return super::addons::dispatch(state, op);
    }
    let key = val_to_string(state, stack_val(state, 2)).unwrap_or_default();
    sim_mut(state)?.coverage.emulated_apis_called += 1;
    let s = sim(state)?;
    let data = &*s.data_provider;
    let result = match api.as_str() {
        "GetTime" => Val::Num(s.clock.seconds()),
        "debugprofilestop" => Val::Num(s.clock.seconds() * 1000.),
        "InCombatLockdown" => Val::Bool(s.world.in_combat),
        "GetLocale" => {
            let v = s.profile.locale.clone();
            drop(s);
            return v.into_stack(state);
        }
        "GetBuildInfo" => {
            let p = s.profile.clone();
            drop(s);
            return (
                p.build_version,
                p.build_number.to_string(),
                String::new(),
                p.interface_version as i32,
            )
                .into_stack(state);
        }
        "C_UnitAuras.GetAuraDataByIndex" | "C_UnitAuras.GetAuraDataByAuraInstanceID" => {
            let n = f64::from_stack(state, 3)?;
            let filter = Option::<String>::from_stack(state, 4)?.unwrap_or_default();
            let harmful = filter.split('|').any(|v| v == "HARMFUL");
            let aura = s
                .world
                .auras
                .get(&key)
                .and_then(|auras| {
                    if api.ends_with("Index") {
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
            let mask = match data.spell_aura_secrecy_mask(aura.spell_id) {
                DataLookup::Found { value, .. } => value,
                _ => 0,
            };
            let restrict = s.profile.caps.secret_values_12_0
                && (mask & 0x0200_0000 != 0 || s.world.in_combat && mask & 0x0400_0000 == 0);
            drop(s);
            return aura_table(state, &aura, restrict).into_stack(state);
        }
        "C_Spell.GetSpellName" => {
            let id = f64::from_stack(state, 2)? as u32;
            let v = match data.spell_name(id) {
                DataLookup::Found { value, .. } => Some(value.to_string()),
                _ => None,
            };
            drop(s);
            return v.into_stack(state);
        }
        "C_Texture.GetAtlasInfo" => {
            let info = data.atlas_by_name(&key);
            drop(s);
            if let DataLookup::Found { value: a, .. } = info {
                let v = json_to_lua_value(
                    state,
                    serde_json::json!({"width":a.width,"height":a.height,"file":a.file_data_id,"leftTexCoord":a.left_tex_coord,"rightTexCoord":a.right_tex_coord,"topTexCoord":a.top_tex_coord,"bottomTexCoord":a.bottom_tex_coord,"tilesHorizontally":a.tiles_horizontally,"tilesVertically":a.tiles_vertically}),
                );
                state.push(v);
                return Ok(1);
            }
            return Ok(0);
        }
        "C_UIColor.GetColors" => {
            let rows = data.all_global_colors();
            drop(s);
            let DataLookup::Found { value: rows, .. } = rows else {
                return Ok(0);
            };
            let mixin = state.get_global_val("ColorMixin");
            let mix = state.get_global_val("Mixin");
            if !rows.is_empty() && mixin.is_nil() {
                return Err(runtime_error("unable to find ColorMixin"));
            }
            let list = create_table(state);
            let Val::Table(listref) = list else {
                unreachable!()
            };
            for (i, (tag, color)) in rows.into_iter().enumerate() {
                let [a, r, g, b] = color.to_be_bytes().map(|c| f64::from(f32::from(c) / 255.));
                let c = create_table_with_fields(
                    state,
                    &[
                        ("r", Val::Num(r)),
                        ("g", Val::Num(g)),
                        ("b", Val::Num(b)),
                        ("a", Val::Num(a)),
                    ],
                );
                call_function_state(state, mix, &[c, mixin])?;
                let tag = create_string(state, &tag);
                let row = create_table_with_fields(state, &[("baseTag", tag), ("color", c)]);
                table_set_num(state, listref, (i + 1) as f64, row);
            }
            return list.into_stack(state);
        }
        "C_Texture.GetAtlasExists" => {
            Val::Bool(matches!(data.atlas_by_name(&key), DataLookup::Found { .. }))
        }
        "C_CVar.GetCVar" | "C_CVar.GetCVarBool" | "C_CVar.GetCVarDefault" => {
            let v = if api.ends_with("Default") {
                s.cvars.default_value(data, &key)
            } else {
                s.cvars.get(&s.world, data, &key)
            };
            drop(s);
            if api.ends_with("Bool") {
                return v
                    .as_deref()
                    .is_some_and(crate::cvars::CVarStorage::bool_value)
                    .into_stack(state);
            }
            return v.into_stack(state);
        }
        "C_CVar.SetCVar" | "C_CVar.RegisterCVar" => {
            let val = match stack_val(state, 3) {
                Val::Num(n) => n.to_string(),
                Val::Bool(b) => u8::from(b).to_string(),
                v => val_to_string(state, v).unwrap_or_default(),
            };
            drop(s);
            let mut s = sim_mut(state)?;
            let super::SimState { world, cvars, .. } = &mut *s;
            if api.ends_with("SetCVar") {
                cvars.set(world, &key, val);
            } else {
                cvars.register(&key, &val);
            }
            drop(s);
            return true.into_stack(state);
        }
        "C_XMLUtil.GetTemplateInfo" => {
            drop(s);
            let info = sim_mut(state)?.templates.get_template_info(&key);
            if let Some(i) = info {
                let v = json_to_lua_value(
                    state,
                    serde_json::json!({"type":i.frame_type,"frameType":i.frame_type,"frameTemplate":i.template_name,"template":i.template_name,"width":i.width,"height":i.height,"keyValues":i.key_values.iter().map(|kv|{let mut v=serde_json::json!({"key":kv.key,"value":kv.value});if let Some(ty)=&kv.value_type{v["type"]=ty.clone().into();}v}).collect::<Vec<_>>() }),
                );
                return v.into_stack(state);
            }
            return Ok(0);
        }
        "C_UI.GetUIParent" | "C_UI.GetWorldFrame" => {
            let name = if api.ends_with("UIParent") {
                "UIParent"
            } else {
                "WorldFrame"
            };
            let id = s.widgets.get_id_by_name(name);
            drop(s);
            let v = id.map_or(Val::Nil, |id| super::frame::reference(state, id));
            return v.into_stack(state);
        }
        "C_UI.Reload" => {
            drop(s);
            sim_mut(state)?.ui_reload_requested = true;
            return Ok(0);
        }
        "BreakUpLargeNumbers" => {
            let n = f64::from_stack(state, 2)?;
            let v = s.intl_provider.format_number(&s.profile.locale, n);
            drop(s);
            return v.into_stack(state);
        }
        "UnitExists" => Val::Bool(s.world.units.contains_key(&key)),
        "UnitName" | "UnitGUID" | "UnitHealth" | "UnitHealthMax" | "UnitPower" | "UnitPowerMax"
        | "UnitLevel" | "UnitClass" => {
            let Some(unit) = s.world.units.get(&key) else {
                return Ok(0);
            };
            match api.as_str() {
                "UnitName" | "UnitGUID" | "UnitClass" => {
                    let v = match api.as_str() {
                        "UnitName" => &unit.name,
                        "UnitGUID" => &unit.guid,
                        _ => &unit.class_file,
                    }
                    .clone();
                    drop(s);
                    if api == "UnitClass" {
                        return (v.clone(), v).into_stack(state);
                    }
                    return v.into_stack(state);
                }
                "UnitHealth" => Val::Num(unit.health as f64),
                "UnitHealthMax" => Val::Num(unit.max_health as f64),
                "UnitPower" => Val::Num(unit.power as f64),
                "UnitPowerMax" => Val::Num(unit.max_power as f64),
                _ => Val::Num(unit.level.into()),
            }
        }
        _ => return Err(runtime_error("unknown engine query")),
    };
    drop(s);
    result.into_stack(state)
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
pub(crate) fn install(lua: &mut Lua) -> LuaResult<()> {
    let set = lua.get_global_val("setfenv");
    registry_set(lua.state_mut(), "engine.setfenv", set);
    let catalog = sim(lua.state_mut())?
        .source
        .api_catalog()
        .unwrap_or_default();
    for (name, data) in [("Enum", &catalog.enums), ("Constants", &catalog.constants)] {
        let value = json_to_lua_value(
            lua.state_mut(),
            serde_json::to_value(data).map_err(|_| runtime_error("invalid constants"))?,
        );
        lua.set_global_val(name, value)?;
    }
    let host = lua.create_table();
    for (name, f) in [("query", query as RustFn), ("stub", stub_api::dispatch)] {
        table_set_rust_fn(lua.state_mut(), host.gc_ref(), name, f)?;
    }
    let boot = lua.load_bytes(include_bytes!("globals.lua"), "@engine/globals.lua")?;
    let result = lua.call_function(&boot, &[Val::Table(host.gc_ref())])?;
    for (key, val) in ["api.wrap", "api.clear", "timer.tick"]
        .into_iter()
        .zip(result)
    {
        registry_set(lua.state_mut(), key, val);
    }
    Ok(())
}
