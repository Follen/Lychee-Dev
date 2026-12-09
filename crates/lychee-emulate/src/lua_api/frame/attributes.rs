// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/attributes.rs, GPL-3.0-only).
use super::*;
use crate::widget::AttributeValue;

pub(super) fn method(state: &mut LuaState) -> LuaResult<u32> {
    let id = super::super::methods::frame_id_from_stack(state, 1)?;
    let op = String::from_stack(state, 2)?;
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
