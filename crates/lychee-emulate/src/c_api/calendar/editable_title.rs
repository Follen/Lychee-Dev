// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (c_api/c_calendar/editable_title.rs, GPL-3.0-only).
//! Local title edits on the supplied editable Calendar event.
use super::editable_access::can_edit;
use crate::bridge::stack_val;
use crate::c_api::calendar::native as table_set_rust_fn_static;
use crate::lua_api::methods::{borrow_state, borrow_state_mut};
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

pub(super) fn register(
    state: &mut LuaState,
    namespace: lychee_lua_vm::vm::gc::arena::GcRef<lychee_lua_vm::vm::table::Table>,
) -> LuaResult<()> {
    table_set_rust_fn_static(state, namespace, "EventSetTitle", set_title)?;
    table_set_rust_fn_static(state, namespace, "EventSetDescription", set_description)
}

fn set_title(state: &mut LuaState) -> LuaResult<u32> {
    set_text(state, true)
}

fn set_description(state: &mut LuaState) -> LuaResult<u32> {
    set_text(state, false)
}

fn set_text(state: &mut LuaState, title: bool) -> LuaResult<u32> {
    let value = lychee_lua_vm::table_security::unwrap_secret(state, stack_val(state, 1))?;
    let Val::Str(value) = value else {
        return Err(runtime_error(if title {
            "Usage: C_Calendar.EventSetTitle(title)"
        } else {
            "Usage: C_Calendar.EventSetDescription(description)"
        }));
    };
    let input = state
        .gc
        .string_arena
        .get(value)
        .expect("valid Lua string")
        .data();
    let input = input
        .split(|byte| *byte == 0)
        .next()
        .unwrap_or_default()
        .to_vec();
    let allowed = {
        let host = borrow_state(state)?;
        can_edit(&host)
    };
    if allowed {
        let mut host = borrow_state_mut(state)?;
        let event = host
            .gameplay
            .calendar
            .context_policy
            .editable
            .as_mut()
            .expect("editable event checked above");
        let field = if title {
            &mut event.title
        } else {
            &mut event.description
        };
        if *field != input {
            *field = filter_text(&input, title);
            event.dirty = true;
        }
    }
    Ok(0)
}

fn filter_text(input: &[u8], title: bool) -> Vec<u8> {
    let mut result = Vec::new();
    let mut count = 0;
    let (max_bytes, max_count) = if title { (128, 32) } else { (1024, 256) };
    for (index, byte) in input.iter().copied().enumerate() {
        if title
            && (byte == b'\r'
                || byte == b'\n'
                || (byte == b'\\' && input.get(index + 1) == Some(&b'n')))
        {
            break;
        }
        if byte == b'|' {
            continue;
        }
        if result.len() == max_bytes {
            break;
        }
        if byte & 0xc0 != 0x80 {
            if count == max_count {
                break;
            }
            count += 1;
        }
        result.push(byte);
    }
    result
}
