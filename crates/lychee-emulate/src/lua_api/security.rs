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
    LuaApiMut::register_function(lua, "IsInGlobalEnvironment", is_in_global_environment)?;
    lua.exec(ENVIRONMENT_HELPERS_LUA)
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
    let init = state.load(
        r#"
        local env={}
        for k,v in pairs(_G) do
            if k~="_G" then
                if type(v)=="table" and rawget(v,0)==nil then
                    local copy={};for key,val in pairs(v) do copy[key]=val end
                    env[k]=copy
                else env[k]=v end
            end
        end
        env._G=env
        return env
    "#,
    )?;
    let env = super::methods::call_function_state(state, Val::Function(init.gc_ref()), &[])?;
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
