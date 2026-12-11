// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/globals/security/environment.rs, GPL-3.0-only).
//! Real secure/global environment helpers exposed by the WoW client.

use lychee_lua_vm::{LuaApiMut, LuaResult, Val, vm::state::LuaState};

const ENVIRONMENT_HELPERS_LUA: &str = r#"
if GetGlobalEnvironment == nil then
  function GetGlobalEnvironment()
    return _G
  end
end

if GetCurrentEnvironment == nil then
  function GetCurrentEnvironment()
    return getfenv(2)
  end
end

if SwapToGlobalEnvironment == nil then
  function SwapToGlobalEnvironment()
    setfenv(2, _G)
  end
end
"#;

pub(crate) fn register_environment_helpers(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    lua.register_function("loadstring_untainted", loadstring_with_caller_origin)?;
    lua.register_function("scrub", scrub)?;
    lua.register_function("canaccessvalue", |s| {
        let value = crate::bridge::stack_val(s, 1);
        s.push(Val::Bool(
            lychee_lua_vm::table_security::unwrap_secret(s, value).is_ok(),
        ));
        Ok(1)
    })?;
    lua.register_function("canaccessallvalues", |s| {
        let accessible = (s.base..s.top)
            .all(|i| lychee_lua_vm::table_security::unwrap_secret(s, s.stack_get(i)).is_ok());
        s.push(Val::Bool(accessible));
        Ok(1)
    })?;
    lua.register_function("mapvalues", |s| {
        let callback = crate::bridge::stack_val(s, 1);
        let inputs = s.base + 1..s.top;
        for i in inputs.clone() {
            let value = s.stack_get(i);
            let result = super::methods::call_function_state(s, callback, &[value])?;
            s.push(result);
        }
        Ok(inputs.len() as u32)
    })?;
    LuaApiMut::register_function(lua, "IsInGlobalEnvironment", is_in_global_environment)?;
    lua.exec(ENVIRONMENT_HELPERS_LUA)
}

// A chunk compiled on behalf of an addon retains its origin when called later.
fn loadstring_with_caller_origin(state: &mut LuaState) -> LuaResult<u32> {
    let origin = lychee_lua_vm::api::stack_taint_origin(state).map(str::to_owned);
    let count = lychee_lua_vm::stdlib::base::lua_loadstring(state)?;
    if count == 1
        && let Val::Function(f) = state.stack_get(state.top - 1)
    {
        lychee_lua_vm::stdlib::taint::set_closure_taint(state, f, origin.as_deref())?;
    }
    Ok(count)
}

fn scrub(state: &mut LuaState) -> LuaResult<u32> {
    let count = state.top - state.base;
    for index in state.base..state.top {
        let value = state.stack_get(index);
        if !matches!(value, Val::Bool(_) | Val::Num(_) | Val::Str(_))
            || lychee_lua_vm::table_security::is_secret_value(state, value)
        {
            state.stack_set(index, Val::Nil);
        }
    }
    Ok(count as u32)
}

fn is_in_global_environment(state: &mut LuaState) -> LuaResult<u32> {
    // A Rust primitive observes the caller before Lua tail-call frame replacement.
    let caller_environment = state.call_stack[..=state.ci]
        .iter()
        .rev()
        .find_map(|frame| {
            let Val::Function(function) = state.stack_get(frame.func) else {
                return None;
            };
            match state.gc.closures.get(function) {
                Some(lychee_lua_vm::vm::closure::Closure::Lua(closure)) => Some(closure.env),
                _ => None,
            }
        });
    state.push(Val::Bool(caller_environment == Some(state.global)));
    Ok(1)
}

pub(crate) fn init_secure_env(state: &mut LuaState) -> LuaResult<()> {
    use lychee_lua_vm::{
        runtime_error,
        table_security::{TableAccess, check_table_access},
        vm::table::Table,
    };
    let global = state.global;
    let global_key = Val::Str(state.gc.intern_string_static(b"_G"));
    let globals = state
        .gc
        .tables
        .get(global)
        .ok_or_else(|| runtime_error("missing global table"))?;
    let root = state.gc.alloc_table(Table::with_sizes(
        globals.array_len(),
        globals.hash_size() as usize,
    ));
    let env = Val::Table(root);
    let mut previous = Val::Nil;
    while let Some((key, value)) = state
        .gc
        .tables
        .get(global)
        .ok_or_else(|| runtime_error("missing global table"))?
        .next(previous, &state.gc.string_arena)?
    {
        previous = key;
        let value = if key == global_key {
            env
        } else if let Val::Table(table) = value {
            let marker = Val::Num(0.);
            check_table_access(state, table, Some(marker), TableAccess::Index)?;
            let source = state
                .gc
                .tables
                .get(table)
                .ok_or_else(|| runtime_error("missing global namespace"))?;
            if !source.get(marker, &state.gc.string_arena).is_nil() {
                value
            } else if let Some(copy) = state
                .gc
                .tables
                .get_mut(table)
                .and_then(Table::snapshot_plain_entries)
            {
                Val::Table(state.gc.alloc_table(copy))
            } else {
                check_table_access(state, table, None, TableAccess::Iterate)?;
                let source = state
                    .gc
                    .tables
                    .get(table)
                    .ok_or_else(|| runtime_error("missing global namespace"))?;
                let mut copy = Table::with_sizes(source.array_len(), source.hash_size() as usize);
                let mut previous = Val::Nil;
                while let Some((field, contents)) = source.next(previous, &state.gc.string_arena)? {
                    copy.raw_set(field, contents, &state.gc.string_arena)?;
                    previous = field;
                }
                Val::Table(state.gc.alloc_table(copy))
            }
        } else {
            value
        };
        state
            .gc
            .tables
            .get_mut(root)
            .ok_or_else(|| runtime_error("missing secure environment"))?
            .raw_set(key, value, &state.gc.string_arena)?;
    }
    state.gc.barrier_back(root);
    if super::sim(state)?
        .profile
        .source_family
        .is_mainline_family()
    {
        for name in ["settablesecurity", "secretunwrap"] {
            let primitive = super::methods::registry_get(state, name);
            super::methods::table_set(state, env, name, primitive);
        }
    }
    crate::c_api::combat_log::install_secure(state, env)?;
    super::methods::registry_set(state, "addon.secure", env);
    Ok(())
}
