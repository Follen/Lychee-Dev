// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/attributes.rs, GPL-3.0-only).
use super::*;
use crate::widget::AttributeValue;

pub(super) fn method(state: &mut LuaState) -> LuaResult<u32> {
    let op = String::from_stack(state, 2)?;
    let id = if op == "set" {
        let receiver = stack_val(state, 1);
        let id = super::id(state, receiver)?;
        let host = sim(state)?;
        let f = host
            .widgets
            .get(id)
            .ok_or_else(|| runtime_error("unknown frame"))?;
        if f.is_fully_locked_down()
            || !f.access_allowed
            || host.world.in_combat && (f.is_protected || f.access_restrictions & 1 != 0)
        {
            return Err(runtime_error("protected frame operation"));
        }
        // Blizzard's public settings entry points write attributes on their own private
        // delegate. The calling closure must belong to the code that sealed this
        // frame and hold the identical receiver. Callback execution retains its taint.
        if f.forbidden
            && !lychee_lua_vm::api::state_is_secure(state)
            && !host.attribute_owners.get(&id).is_some_and(|owner| {
                caller(state).is_some_and(|c| {
                    owner
                        .protos
                        .iter()
                        .any(|p| lychee_lua_vm::vm::proto::ProtoRef::ptr_eq(p, &c.proto))
                        && c.upvalues.iter().any(|&uv| {
                            state
                                .gc
                                .upvalues
                                .get(uv)
                                .is_some_and(|u| u.get(&state.stack) == receiver)
                        })
                })
            })
        {
            return Err(runtime_error("protected frame operation"));
        }
        id
    } else {
        super::super::methods::frame_id_from_stack(state, 1)?
    };
    let refs = registry_table_or_create(state, "__wow_attr_refs__");
    if op == "clear" {
        let entries = std::mem::take(&mut sim_mut(state)?.widgets.get_mut(id).unwrap().attributes);
        for attr in entries.into_values() {
            if let AttributeValue::LuaRef(key) = attr {
                table_set(state, refs, &key, Val::Nil);
            }
        }
        return Ok(0);
    }
    let key = String::from_stack(state, 3)?;
    if op == "get" {
        let attr = sim(state)?
            .widgets
            .get(id)
            .and_then(|f| f.attributes.get(&key))
            .cloned();
        let value = match attr {
            Some(AttributeValue::String(s)) => create_string(state, &s),
            Some(AttributeValue::Boolean(b)) => Val::Bool(b),
            Some(AttributeValue::Number(n)) => Val::Num(n),
            Some(AttributeValue::LuaRef(key)) => table_get(state, refs, &key),
            _ => Val::Nil,
        };
        state.push(value);
        return Ok(1);
    }
    let value = stack_val(state, 4);
    let ref_key = format!("{id}:{key}");
    let mut reference = Val::Nil;
    let attr = match value {
        Val::Nil => None,
        Val::Bool(b) => Some(AttributeValue::Boolean(b)),
        Val::Num(n) => Some(AttributeValue::Number(n)),
        _ => {
            // Keep Lua references rooted, including strings with embedded bytes and secret values.
            reference = value;
            Some(AttributeValue::LuaRef(ref_key.clone()))
        }
    };
    table_set(state, refs, &ref_key, reference);
    let mut s = sim_mut(state)?;
    let attributes = &mut s.widgets.get_mut(id).unwrap().attributes;
    if let Some(attr) = attr {
        attributes.insert(key, attr);
    } else {
        attributes.remove(&key);
    }
    Ok(0)
}
/// Immediate caller of a private host operation wrapped by a stock frame method.
pub(super) fn caller(s: &LuaState) -> Option<&lychee_lua_vm::vm::closure::LuaClosure> {
    let frame = s.call_stack.get(s.ci.checked_sub(2)?)?;
    let Val::Function(f) = s.stack_get(frame.func) else {
        return None;
    };
    match s.gc.closures.get(f)? {
        lychee_lua_vm::vm::closure::Closure::Lua(c) => Some(c),
        _ => None,
    }
}
