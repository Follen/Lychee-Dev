// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_addons.rs, GPL-3.0-only).
use super::{methods::*, sim, sim_mut};
use crate::{
    SourceOrigin,
    bridge::{FromStack, IntoStack, stack_val},
};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};

pub(super) fn dispatch(state: &mut LuaState, op: &str) -> LuaResult<u32> {
    sim_mut(state)?.coverage.emulated_apis_called += 1;
    let s = sim(state)?;
    if op == "GetNumAddOns" {
        let count = s.addons.iter().len();
        drop(s);
        return (count as f64).into_stack(state);
    }
    let arg = stack_val(state, 2);
    let name = match arg {
        Val::Num(n) if n >= 1. && n.fract() == 0. => s
            .addons
            .iter()
            .nth((n as usize) - 1)
            .map(|a| a.name.clone()),
        Val::Str(_) => val_to_string(state, arg),
        _ => None,
    }
    .unwrap_or_default();
    let addon = s.addons.get(&name);
    match op {
        "IsAddOnLoaded" => {
            let loaded = s.addons.is_loaded(&name);
            let loading = s.addons.loading(&name);
            drop(s);
            (loaded || loading, loaded).into_stack(state)
        }
        "LoadAddOn" => {
            drop(s);
            match crate::loader::load(state, &name) {
                Ok(()) => true.into_stack(state),
                Err(e) => (Val::Nil, e.to_string()).into_stack(state),
            }
        }
        "IsAddOnLoadOnDemand" => {
            let lod = addon.is_some_and(|a| a.manifest.on_demand);
            drop(s);
            lod.into_stack(state)
        }
        "GetAddOnEnableState" => {
            let enabled = addon.is_some_and(|a| a.manifest.enabled);
            drop(s);
            (if enabled { 2 } else { 0 }).into_stack(state)
        }
        "IsAddOnLoadable" => {
            let reason = match addon {
                None => Some("MISSING"),
                Some(a) if !a.manifest.enabled || !a.manifest.allowed => Some("DISABLED"),
                Some(a)
                    if a.manifest
                        .required
                        .iter()
                        .any(|n| s.addons.get(n).is_none()) =>
                {
                    Some("DEP_MISSING")
                }
                _ => None,
            };
            drop(s);
            (reason.is_none(), reason.map(str::to_owned)).into_stack(state)
        }
        "GetAddOnDependencies" | "GetAddOnOptionalDependencies" => {
            let Some(addon) = addon else { return Ok(0) };
            let deps = if op == "GetAddOnDependencies" {
                &addon.manifest.required
            } else {
                &addon.manifest.optional
            }
            .clone();
            drop(s);
            for name in &deps {
                let arg = create_string(state, name);
                state.push(arg);
            }
            Ok(deps.len() as u32)
        }
        "GetAddOnMetadata" => {
            let field = String::from_stack(state, 3)?;
            let value = addon
                .and_then(|a| a.manifest.metadata.get_ignore_ascii_case(&field))
                .cloned();
            drop(s);
            value.into_stack(state)
        }
        "GetAddOnInfo" => {
            let Some(addon) = addon else {
                drop(s);
                return Val::Nil.into_stack(state);
            };
            let meta = |key: &str| addon.manifest.metadata.get_ignore_ascii_case(key).cloned();
            let name = addon.name.clone();
            let title = meta(&format!("Title-{}", s.profile.locale))
                .or_else(|| meta("Title"))
                .unwrap_or_else(|| name.clone());
            let notes = meta(&format!("Notes-{}", s.profile.locale)).or_else(|| meta("Notes"));
            let enabled = addon.manifest.enabled && addon.manifest.allowed;
            let security = if addon.origin == SourceOrigin::Blizzard {
                "SECURE"
            } else {
                "INSECURE"
            };
            drop(s);
            for v in [Some(name), Some(title), notes] {
                let arg = v.as_deref().map_or(Val::Nil, |s| create_string(state, s));
                state.push(arg);
            }
            state.push(Val::Bool(enabled));
            let reason = if enabled {
                Val::Nil
            } else {
                create_string(state, "DISABLED")
            };
            state.push(reason);
            let security = create_string(state, security);
            state.push(security);
            Ok(6)
        }
        _ => Err(runtime_error("unknown addon query")),
    }
}
