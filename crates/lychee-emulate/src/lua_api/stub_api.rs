//! Session-owned dispatch and matching for the host's API stub actions.
use super::{
    encoding::{json_to_lua_value, lua_value_to_json},
    methods::*,
    sim, sim_mut,
};
use crate::{AdminAction, ApiStubRule, DataProvenance, bridge::stack_val};
use lychee_lua_vm::{LuaResult, Val, runtime_error, vm::state::LuaState};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct StubApiRegistry {
    pub(crate) rules: BTreeMap<String, Vec<ApiStubRule>>,
    pub last_provenance: Option<DataProvenance>,
}
impl StubApiRegistry {
    fn next(&mut self, name: &str, args: Option<&[Value]>) -> Option<Vec<Value>> {
        let rules = self.rules.get_mut(name)?;
        let i = rules
            .iter()
            .position(|r| r.match_args.is_some() && r.match_args.as_deref() == args)
            .or_else(|| rules.iter().position(|r| r.match_args.is_none()))?;
        let rule = &mut rules[i];
        let i = usize::try_from(rule.call_count).unwrap_or(usize::MAX);
        rule.call_count = rule.call_count.saturating_add(1);
        self.last_provenance = Some(rule.provenance);
        Some(
            rule.sequence
                .get(i)
                .or_else(|| {
                    if rule.returns.is_empty() {
                        rule.sequence.last()
                    } else {
                        None
                    }
                })
                .unwrap_or(&rule.returns)
                .clone(),
        )
    }
}
fn allowed(path: &str) -> bool {
    let Some((namespace, method)) = path.split_once('.') else {
        return false;
    };
    let identifier = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    };
    namespace.starts_with("C_")
        && identifier(namespace)
        && identifier(method)
        && !matches!(
            namespace,
            "C_AddOns"
                | "C_CVar"
                | "C_Timer"
                | "C_UnitAuras"
                | "C_Secrets"
                | "C_RestrictedActions"
                | "C_SecureTransfer"
                | "C_ChatInfo"
                | "C_UI"
                | "C_RestrictedEditMode"
                | "C_RestrictedAccountActions"
        )
        && !path.to_ascii_lowercase().contains("admin")
        && !path.to_ascii_lowercase().contains("protected")
        && !path.to_ascii_lowercase().contains("secret")
        && !path.to_ascii_lowercase().contains("secure")
}
pub(crate) fn dispatch(state: &mut LuaState) -> LuaResult<u32> {
    let path = val_to_string(state, stack_val(state, 1))
        .ok_or_else(|| runtime_error("expected API path"))?;
    if matches!(stack_val(state, 2), Val::Bool(true)) {
        sim_mut(state)?.coverage.emulated_apis_called += 1;
    }
    if !sim(state)?.stubs.rules.contains_key(&path) {
        state.push(Val::Bool(false));
        return Ok(1);
    }
    let values = &state.stack[state.base + 2..state.top];
    if values
        .iter()
        .any(|v| lychee_lua_vm::table_security::is_secret_value(state, *v))
    {
        state.push(Val::Bool(false));
        return Ok(1);
    }
    let args = values
        .iter()
        .map(|v| lua_value_to_json(state, *v))
        .collect::<Option<Vec<_>>>();
    let Some(args) = args else {
        state.push(Val::Bool(false));
        return Ok(1);
    };
    let results = sim_mut(state)?.stubs.next(&path, Some(&args));
    state.push(Val::Bool(results.is_some()));
    let mut n = 1;
    for v in results.into_iter().flatten() {
        let value = json_to_lua_value(state, v);
        state.push(value);
        n += 1;
    }
    Ok(n)
}
pub(crate) fn bind(
    state: &mut LuaState,
    table: Val,
    namespace: &str,
    method: &'static str,
) -> LuaResult<()> {
    use lychee_lua_vm::vm::closure::{Closure, LuaClosure, Upvalue};
    let registered = registry_get(state, "api.registered");
    let path = format!("{namespace}.{method}");
    let mut wrapper = table_get(state, registered, &path);
    if wrapper.is_nil() {
        let original = table_get_static(state, table, method);
        let path_value = create_string(state, &path);
        let Val::Function(template) = registry_get(state, "api.dispatcher") else {
            return Err(runtime_error("missing API dispatcher"));
        };
        let template = state
            .gc
            .closures
            .get(template)
            .and_then(Closure::as_lua)
            .ok_or_else(|| runtime_error("invalid API dispatcher"))?;
        let mut closure = LuaClosure {
            proto: template.proto.clone(),
            env: template.env,
            upvalues: template.upvalues.clone(),
        };
        for (key, slot) in closure
            .proto
            .upvalue_names
            .iter()
            .zip(&mut closure.upvalues)
        {
            let value = match key.as_str() {
                "path" => path_value,
                "original" => original,
                "boot" => Val::Bool(true),
                _ => continue,
            };
            *slot = state.gc.alloc_upvalue(Upvalue::new_closed(value));
        }
        wrapper = Val::Function(state.gc.alloc_closure(Closure::Lua(closure)));
        table_set(state, registered, &path, wrapper);
    }
    table_set_static(state, table, method, wrapper);
    Ok(())
}
pub(crate) fn wrap(state: &mut LuaState, path: &str) -> LuaResult<()> {
    let name = create_string(state, path);
    let wrap = registry_get(state, "api.wrap");
    call_function_state(state, wrap, &[name])?;
    Ok(())
}
pub(crate) fn apply(state: &mut LuaState, action: AdminAction) -> LuaResult<()> {
    match action {
        AdminAction::StubApi {
            api,
            returns,
            sequence,
            match_args,
            provenance,
        } => {
            if !allowed(&api) {
                return Err(runtime_error("cannot stub protected API path"));
            }
            {
                // Host-created dispatchers live on data query paths only. Existing
                // arbitrary addon closures cannot retroactively gain stable identity.
                wrap(state, &api)?;
            }
            let rule = ApiStubRule {
                returns,
                sequence,
                match_args,
                provenance,
                call_count: 0,
            };
            let mut s = sim_mut(state)?;
            let rules = s.stubs.rules.entry(api).or_default();
            if let Some(previous) = rules.iter_mut().find(|r| r.match_args == rule.match_args) {
                *previous = rule;
            } else {
                rules.push(rule);
            }
            Ok(())
        }
        AdminAction::ClearApiStub { api } => {
            let names: Vec<_> = if let Some(api) = api {
                vec![api]
            } else {
                sim(state)?.stubs.rules.keys().cloned().collect()
            };
            for path in names {
                sim_mut(state)?.stubs.rules.remove(&path);
                let n = create_string(state, &path);
                let clear = registry_get(state, "api.clear");
                call_function_state(state, clear, &[n])?;
            }
            Ok(())
        }
        _ => Err(runtime_error("expected an API stub action")),
    }
}

pub(crate) fn install(lua: &mut lychee_lua_vm::Lua) -> LuaResult<()> {
    use lychee_lua_vm::{
        LuaApiMut,
        vm::closure::{Closure, RustClosure},
    };
    let chunk = lua.load_bytes(
        include_bytes!(concat!(env!("OUT_DIR"), "/stub_api.luac")),
        "@engine/stub_api.lua",
    )?;
    let dispatch = Val::Function(
        lua.state_mut()
            .gc
            .alloc_closure(Closure::Rust(RustClosure::new(dispatch, "StubApi"))),
    );
    let result = lua.call_function(&chunk, &[dispatch])?;
    for (key, value) in ["api.wrap", "api.clear", "api.registered", "api.dispatcher"]
        .into_iter()
        .zip(result)
    {
        registry_set(lua.state_mut(), key, value);
    }
    Ok(())
}
