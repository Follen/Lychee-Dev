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
    use lychee_lua_vm::vm::closure::{Closure, RustClosure};
    let init = state.load(
        r#"
        local copyPlainEntries=...
        local env={}
        for k,v in pairs(_G) do
            if k~="_G" then
                if type(v)=="table" and rawget(v,0)==nil then
                    local copy=copyPlainEntries(v)
                    if not copy then
                        copy={};for key,val in pairs(v) do copy[key]=val end
                    end
                    env[k]=copy
                else env[k]=v end
            end
        end
        env._G=env
        return env
    "#,
    )?;
    let copy = state.gc.alloc_closure(Closure::Rust(RustClosure::new(
        super::methods::copy_plain_entries,
        "copyPlainEntries",
    )));
    let env = super::methods::call_function_state(
        state,
        Val::Function(init.gc_ref()),
        &[Val::Function(copy)],
    )?;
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
