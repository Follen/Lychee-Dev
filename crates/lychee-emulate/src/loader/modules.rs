// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/addon_modules.rs, GPL-3.0-only).
use super::module_import::{ModuleIdentity, resolve_import};
use crate::bridge::{FromStack, IntoStack};
use crate::lua_api::{methods::*, sim, sim_mut};
use lychee_lua_vm::{
    Function, LuaApiMut, LuaResult, Val, runtime_error,
    vm::{proto::Proto, state::LuaState},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Modules {
    origins: HashMap<usize, Arc<Origin>>,
    completed: HashSet<String>,
    generation: u64,
}
struct Origin {
    identity: ModuleIdentity,
    secure: bool,
    deps: Vec<String>,
}
pub(crate) fn install(state: &mut LuaState) -> LuaResult<()> {
    state.register_function("import", import)?;
    if sim(state)?.profile.source_family == crate::SourceFamily::Forever {
        state.register_function("require", import)?;
    }
    Ok(())
}
fn register_prototypes(
    proto: &Proto,
    origin: &Arc<Origin>,
    origins: &mut HashMap<usize, Arc<Origin>>,
) {
    origins.insert(std::ptr::from_ref(proto) as usize, Arc::clone(origin));
    for nested in &proto.protos {
        register_prototypes(nested, origin, origins);
    }
}
fn key(identity: &ModuleIdentity, secure: bool) -> String {
    format!(
        "{}:{}:{}",
        secure,
        identity.addon.to_ascii_lowercase(),
        identity.path.join("/")
    )
}
pub(super) fn begin(
    state: &mut LuaState,
    addon: &super::Addon,
    path: &str,
    f: &Function,
) -> LuaResult<Option<String>> {
    let Some(stem) = path
        .strip_prefix("Interface/AddOns/")
        .and_then(|p| p.strip_suffix(".lua"))
    else {
        return Ok(None);
    };
    let Some((folder, file)) = stem.split_once('/') else {
        return Ok(None);
    };
    let proto = state
        .gc
        .closures
        .get(f.gc_ref())
        .and_then(|c| c.as_lua())
        .map(|c| c.proto.clone())
        .ok_or_else(|| runtime_error("expected Lua module"))?;
    let origin = Arc::new(Origin {
        identity: ModuleIdentity {
            addon: folder.into(),
            path: file.split('/').map(str::to_owned).collect(),
        },
        secure: addon.origin == crate::SourceOrigin::Blizzard && addon.manifest.secure,
        deps: addon
            .manifest
            .required
            .iter()
            .chain(&addon.manifest.optional)
            .cloned()
            .collect(),
    });
    let key = key(&origin.identity, origin.secure);
    let generation = {
        let mut s = sim_mut(state)?;
        let modules = &mut s.modules;
        register_prototypes(&proto, &origin, &mut modules.origins);
        modules.completed.remove(&key);
        modules.generation += 1;
        modules.generation
    };
    // A rooted closure owns its prototype tree, including escaped nested functions.
    let roots = registry_table_or_create(state, "module.roots");
    table_set(
        state,
        roots,
        &generation.to_string(),
        Val::Function(f.gc_ref()),
    );
    Ok(Some(key))
}
pub(super) fn finish(state: &mut LuaState, key: String, value: Val) -> LuaResult<()> {
    state.push(value);
    let values = registry_table_or_create(state, "module.values");
    table_set(state, values, &key, value);
    state.pop();
    sim_mut(state)?.modules.completed.insert(key);
    Ok(())
}
fn import(state: &mut LuaState) -> LuaResult<u32> {
    let request = String::from_stack(state, 1)?;
    let caller = state.call_stack[..state.ci]
        .iter()
        .rev()
        .find(|f| f.is_lua)
        .and_then(|f| match state.stack_get(f.func) {
            Val::Function(func) => state.gc.closures.get(func)?.as_lua(),
            _ => None,
        })
        .map(|c| std::ptr::from_ref(c.proto.as_ref()) as usize);
    let key = {
        let s = sim(state)?;
        let origin = caller.and_then(|ptr| s.modules.origins.get(&ptr));
        let identity = resolve_import(
            &request,
            origin.map(|o| &o.identity),
            origin.map_or(&[][..], |o| o.deps.as_slice()),
        )
        .map_err(|e| runtime_error(e.to_string()))?;
        let key = key(&identity, origin.is_some_and(|o| o.secure));
        if !s.modules.completed.contains(&key) {
            return Err(runtime_error(format!("module not loaded: {request}")));
        }
        key
    };
    let values = registry_get(state, "module.values");
    table_get(state, values, &key).into_stack(state)
}
