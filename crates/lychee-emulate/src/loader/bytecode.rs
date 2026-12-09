// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/lua_file.rs, GPL-3.0-only).
use crate::{
    BytecodeCachePolicy,
    lua_api::{SimState, sim, sim_mut},
};
use lychee_lua_vm::{Function, LuaApiMut, LuaResult, runtime_error, vm::state::LuaState};
use std::{collections::BTreeMap, sync::Arc};

/// Immutable VM bytecode only. No Lua values or references cross generations.
#[derive(Clone, Default)]
pub struct BytecodePack {
    entries: BTreeMap<String, Arc<[u8]>>,
}
impl BytecodePack {
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&str, &[u8])> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_ref()))
    }
}
impl SimState {
    /// Supply an in-memory pack produced by this VM's compiler.
    pub fn seed_bytecode(&mut self, pack: &BytecodePack) {
        if !matches!(self.cache_policy, BytecodeCachePolicy::Disabled) {
            self.chunks.entries.clone_from(&pack.entries);
        }
    }
    /// The host owns pack storage. The engine never opens the policy path.
    pub fn bytecode_for_export(&self) -> Option<&BytecodePack> {
        matches!(self.cache_policy, BytecodeCachePolicy::ReadWrite(_)).then_some(&self.chunks)
    }
}

pub(super) fn compile(state: &mut LuaState, path: &str, bytes: &[u8]) -> LuaResult<Function> {
    // Replay immutable VM bytecode into a fresh closure. An addon can change a
    // chunk's environment, so a closure itself is never a cache entry.
    let chunk_name = format!("@{path}");
    let chunk = if matches!(sim(state)?.cache_policy, BytecodeCachePolicy::Disabled) {
        state.load_bytes(bytes, &chunk_name)?
    } else {
        let key = format!("{}:{}", path, blake3::hash(bytes));
        let cached = sim(state)?.chunks.entries.get(&key).cloned();
        if let Some(cached) = cached {
            state.load_bytes(&cached, &chunk_name)?
        } else {
            let f = state.load_bytes(bytes, &chunk_name)?;
            let Some(lychee_lua_vm::vm::closure::Closure::Lua(closure)) =
                state.gc.closures.get(f.gc_ref())
            else {
                return Err(runtime_error("missing compiled Lua closure"));
            };
            let bytecode =
                lychee_lua_vm::vm::dump::dump(&closure.proto, Some(&state.gc.string_arena), false);
            sim_mut(state)?
                .chunks
                .entries
                .insert(key, Arc::from(bytecode));
            f
        }
    };
    Ok(chunk)
}
