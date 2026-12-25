// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/c_addons.rs, GPL-3.0-only).
use crate::lua_api::{methods::*, sim, sim_mut};
use crate::{
    SourceOrigin,
    bridge::{FromStack, IntoStack, stack_val},
};
use lychee_lua_vm::{LuaResult, Val, vm::state::LuaState};

fn dispatch(state: &mut LuaState, op: Operation) -> LuaResult<u32> {
    let s = sim(state)?;
    if op == Operation::GetNumAddOns {
        let count = s.addons.iter().len();
        drop(s);
        return (count as f64).into_stack(state);
    }
    let arg = stack_val(state, 1);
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
        Operation::DoesAddOnExist => {
            let exists = addon.is_some();
            drop(s);
            exists.into_stack(state)
        }
        Operation::IsAddOnLoaded => {
            let loaded = s.addons.is_loaded(&name);
            let loading = s.addons.loading(&name);
            drop(s);
            (loaded || loading, loaded).into_stack(state)
        }
        Operation::LoadAddOn => {
            drop(s);
            match crate::loader::load(state, &name) {
                Ok(()) => true.into_stack(state),
                Err(e) => {
                    let detail = e.to_string();
                    let reason = if detail.starts_with("MISSING:") {
                        "MISSING".into()
                    } else if detail == "DISABLED" {
                        detail
                    } else {
                        sim_mut(state)?.lua_errors.push(format!("{name}: {detail}"));
                        detail
                    };
                    (Val::Nil, reason).into_stack(state)
                }
            }
        }
        Operation::IsAddOnLoadOnDemand => {
            let lod = addon.is_some_and(|a| a.manifest.on_demand);
            drop(s);
            lod.into_stack(state)
        }
        Operation::EnableAddOn | Operation::DisableAddOn => {
            drop(s);
            sim_mut(state)?
                .addons
                .set_enabled(&name, op == Operation::EnableAddOn);
            Ok(0)
        }
        Operation::GetAddOnEnableState => {
            let enabled = addon.is_some_and(|a| a.manifest.enabled);
            drop(s);
            (if enabled { 2 } else { 0 }).into_stack(state)
        }
        Operation::IsAddOnLoadable => {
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
        Operation::GetAddOnDependencies | Operation::GetAddOnOptionalDependencies => {
            let Some(addon) = addon else { return Ok(0) };
            let deps = if op == Operation::GetAddOnDependencies {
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
        Operation::GetAddOnMetadata => {
            let field = String::from_stack(state, 2)?;
            let value = addon
                .and_then(|a| a.manifest.metadata.get_ignore_ascii_case(&field))
                .cloned();
            drop(s);
            value.into_stack(state)
        }
        Operation::GetAddOnInfo => {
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
        Operation::GetAddOnName => {
            let out = addon.map(|a| a.name.clone());
            drop(s);
            out.into_stack(state)
        }
        Operation::GetAddOnTitle => {
            let out = addon.map(|a| {
                a.manifest
                    .metadata
                    .get_ignore_ascii_case(&format!("Title-{}", s.profile.locale))
                    .or_else(|| a.manifest.metadata.get_ignore_ascii_case("Title"))
                    .cloned()
                    .unwrap_or_else(|| a.name.clone())
            });
            drop(s);
            out.into_stack(state)
        }
        Operation::GetAddOnNotes => {
            let out = addon.and_then(|a| {
                a.manifest
                    .metadata
                    .get_ignore_ascii_case(&format!("Notes-{}", s.profile.locale))
                    .or_else(|| a.manifest.metadata.get_ignore_ascii_case("Notes"))
                    .cloned()
            });
            drop(s);
            out.into_stack(state)
        }
        Operation::GetAddOnSecurity => {
            let out = addon.map(|a| {
                if a.origin == SourceOrigin::Blizzard {
                    "SECURE"
                } else {
                    "INSECURE"
                }
            });
            drop(s);
            out.into_stack(state)
        }
        Operation::GetAddOnInterfaceVersion => {
            let ver = addon
                .and_then(|a| a.manifest.metadata.get_ignore_ascii_case("Interface"))
                .and_then(|raw| {
                    raw.split(',')
                        .filter_map(|p| p.trim().parse::<u32>().ok())
                        .next()
                })
                .unwrap_or(0);
            drop(s);
            ver.into_stack(state)
        }
        Operation::DoesAddOnHaveLoadError => {
            let err = s.addons.has_load_error(&name);
            drop(s);
            err.into_stack(state)
        }
        Operation::IsAddOnDefaultEnabled => {
            let def = addon.is_some_and(|a| a.default_enabled);
            drop(s);
            def.into_stack(state)
        }
        Operation::GetAddOnLocalTable => {
            let resolved = addon.map(|a| (a.name.clone(), a.origin == SourceOrigin::Blizzard));
            drop(s);
            match resolved {
                Some((addon_name, false)) => {
                    let tbl = crate::loader::addon_private(state, &addon_name);
                    tbl.into_stack(state)
                }
                _ => Val::Nil.into_stack(state),
            }
        }
        Operation::GetNumAddOns => unreachable!(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    DoesAddOnExist,
    GetNumAddOns,
    IsAddOnLoaded,
    LoadAddOn,
    IsAddOnLoadOnDemand,
    EnableAddOn,
    DisableAddOn,
    GetAddOnEnableState,
    IsAddOnLoadable,
    GetAddOnDependencies,
    GetAddOnOptionalDependencies,
    GetAddOnMetadata,
    GetAddOnInfo,
    GetAddOnName,
    GetAddOnTitle,
    GetAddOnNotes,
    GetAddOnSecurity,
    GetAddOnInterfaceVersion,
    DoesAddOnHaveLoadError,
    IsAddOnDefaultEnabled,
    GetAddOnLocalTable,
}
pub(super) fn install(state: &mut LuaState) -> LuaResult<()> {
    c_ns!(state, "C_AddOnProfiler", {
        "IsEnabled" => sim_get!(|state| state
        .cvars
        .get(
            &state.world,
            state.data_provider.as_ref(),
            "addonProfilerEnabled",
        )
        .as_deref()
        .is_some_and(crate::cvars::CVarStorage::bool_value)),
    })?;
    c_ns!(state, "C_AddOns", {
        "IsAddonVersionCheckEnabled" => sim_get!(|h| !h.gameplay.skip_addon_version_check),
        "GetScriptsDisallowedForBeta" => |s| false.into_stack(s),
        "DoesAddOnExist" => |s| dispatch(s, Operation::DoesAddOnExist),
        "GetNumAddOns" => |s| dispatch(s, Operation::GetNumAddOns),
        "IsAddOnLoaded" => |s| dispatch(s, Operation::IsAddOnLoaded),
        "LoadAddOn" => |s| dispatch(s, Operation::LoadAddOn),
        "IsAddOnLoadOnDemand" => |s| {
            dispatch(s, Operation::IsAddOnLoadOnDemand)
        },
        "EnableAddOn" => |s| dispatch(s, Operation::EnableAddOn),
        "DisableAddOn" => |s| dispatch(s, Operation::DisableAddOn),
        "GetAddOnEnableState" => |s| {
            dispatch(s, Operation::GetAddOnEnableState)
        },
        "IsAddOnLoadable" => |s| {
            dispatch(s, Operation::IsAddOnLoadable)
        },
        "GetAddOnDependencies" => |s| {
            dispatch(s, Operation::GetAddOnDependencies)
        },
        "GetAddOnOptionalDependencies" => |s| {
            dispatch(s, Operation::GetAddOnOptionalDependencies)
        },
        "GetAddOnMetadata" => |s| {
            dispatch(s, Operation::GetAddOnMetadata)
        },
        "GetAddOnInfo" => |s| dispatch(s, Operation::GetAddOnInfo),
        "GetAddOnName" => |s| dispatch(s, Operation::GetAddOnName),
        "GetAddOnTitle" => |s| dispatch(s, Operation::GetAddOnTitle),
        "GetAddOnNotes" => |s| dispatch(s, Operation::GetAddOnNotes),
        "GetAddOnSecurity" => |s| dispatch(s, Operation::GetAddOnSecurity),
        "GetAddOnInterfaceVersion" => |s| dispatch(s, Operation::GetAddOnInterfaceVersion),
        "DoesAddOnHaveLoadError" => |s| dispatch(s, Operation::DoesAddOnHaveLoadError),
        "IsAddOnDefaultEnabled" => |s| dispatch(s, Operation::IsAddOnDefaultEnabled),
        "GetAddOnLocalTable" => |s| dispatch(s, Operation::GetAddOnLocalTable),
        "EnableAllAddOns" => |s| {
            sim_mut(s)?.addons.set_all_enabled(true);
            Ok(0)
        },
        "DisableAllAddOns" => |s| {
            sim_mut(s)?.addons.set_all_enabled(false);
            Ok(0)
        },
        "ResetAddOns" => |s| {
            sim_mut(s)?.addons.reset_addons();
            Ok(0)
        },
        "ResetDisabledAddOns" => |s| {
            sim_mut(s)?.addons.reset_disabled_addons();
            Ok(0)
        },
        "SaveAddOns" => |s| {
            sim_mut(s)?.addons.save_addons();
            Ok(0)
        },
        "SetAddonVersionCheck" => |s| {
            let enabled = !matches!(stack_val(s, 1), Val::Nil | Val::Bool(false));
            sim_mut(s)?.gameplay.skip_addon_version_check = !enabled;
            Ok(0)
        },
    })
}
