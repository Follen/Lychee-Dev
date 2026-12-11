// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/c_api/addon_message_prefixes.rs, GPL-3.0-only).
//! Session-local addon-message subscriptions, independent of outbound delivery.
//!
//! Blizzard ChatInfo/ChatConstants documentation defines the three queries and
//! result codes. The published 4.1 API announcement supplies the 16-byte prefix
//! and 512-prefix client limits; current native boundary behavior is unmeasured.

use crate::bridge::stack_val;
use crate::lua_api::methods::{borrow_state, borrow_state_mut, create_table};
use lychee_lua_vm::table_security::unwrap_secret;
use lychee_lua_vm::vm::state::LuaState;
use lychee_lua_vm::{LuaResult, Val, runtime_error};

const PREFIX_BYTE_LIMIT: usize = 16;
const PREFIX_CAPACITY: usize = 512;
const SUCCESS: u32 = 0;
const DUPLICATE_PREFIX: u32 = 1;
const INVALID_PREFIX: u32 = 2;
const MAX_PREFIXES: u32 = 3;

#[derive(Debug, Default)]
pub(crate) struct AddonMessagePrefixes {
    prefixes: Vec<Vec<u8>>,
}

impl AddonMessagePrefixes {
    fn register(&mut self, prefix: Vec<u8>) -> u32 {
        if prefix.is_empty() || prefix.len() > PREFIX_BYTE_LIMIT {
            return INVALID_PREFIX;
        }
        if self.prefixes.contains(&prefix) {
            return DUPLICATE_PREFIX;
        }
        if self.prefixes.len() == PREFIX_CAPACITY {
            return MAX_PREFIXES;
        }
        self.prefixes.push(prefix);
        SUCCESS
    }
}

pub(super) fn register(state: &mut LuaState) -> LuaResult<()> {
    crate::c_api::register_namespace(
        state,
        "C_ChatInfo",
        c_methods! {
            "RegisterAddonMessagePrefix" => register_prefix,
            "SendAddonMessage" => send_message,
            "SendAddonMessageLogged" => send_message,
            "SendChatMessage" => send_chat_message,
            "IsAddonMessagePrefixRegistered" => is_prefix_registered,
            "GetRegisteredAddonMessagePrefixes" => get_registered_prefixes,
        },
    )?;
    use lychee_lua_vm::LuaApiMut;
    state.register_function("SendChatMessage", send_chat_message)?;
    Ok(())
}

fn send_chat_message(_state: &mut LuaState) -> LuaResult<u32> {
    Ok(0)
}

fn read_prefix(state: &LuaState) -> LuaResult<Vec<u8>> {
    let value = unwrap_secret(state, stack_val(state, 1))?;
    let Val::Str(reference) = value else {
        return Err(runtime_error("addon message prefix must be a string"));
    };
    let bytes = state
        .gc
        .string_arena
        .get(reference)
        .expect("rooted addon-message prefix")
        .data();
    // INFERRED cstring conversion: embedded NUL terminates the native prefix.
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    Ok(bytes[..end].to_vec())
}

fn register_prefix(state: &mut LuaState) -> LuaResult<u32> {
    let prefix = read_prefix(state)?;
    lua_values!(
        state,
        borrow_state_mut(state)?
            .addon_message_prefixes
            .register(prefix)
    )
}

fn is_prefix_registered(state: &mut LuaState) -> LuaResult<u32> {
    let prefix = read_prefix(state)?;
    lua_values!(
        state,
        borrow_state(state)?
            .addon_message_prefixes
            .prefixes
            .contains(&prefix)
    )
}

fn get_registered_prefixes(state: &mut LuaState) -> LuaResult<u32> {
    let prefixes = borrow_state(state)?.addon_message_prefixes.prefixes.clone();
    let array = create_table(state);
    state.push(array);
    lua_fill_array!(state, array, prefix in prefixes.iter() => Val::Str(state.gc.intern_string(prefix)));
    Ok(1)
}

fn send_message(state: &mut LuaState) -> LuaResult<u32> {
    let prefix = read_prefix(state)?;
    let args = [1, 2, 3].map(|i| stack_val(state, i));
    if !matches!(args, [Val::Str(_), Val::Str(_), Val::Str(_)]) {
        return Err(runtime_error("expected prefix, message and channel"));
    }
    if borrow_state(state)?
        .addon_message_prefixes
        .prefixes
        .contains(&prefix)
    {
        let sender = borrow_state(state)?
            .world
            .units
            .get("player")
            .map(|u| u.name.clone())
            .unwrap_or_default();
        let sender = crate::lua_api::methods::create_string(state, &sender);
        crate::lua_api::frame::event(
            state,
            "CHAT_MSG_ADDON",
            &[args[0], args[1], args[2], sender],
        )?;
    }
    lua_values!(state, 0.)
}
