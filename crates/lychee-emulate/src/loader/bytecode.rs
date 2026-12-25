// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/loader/lua_file.rs, GPL-3.0-only).
pub use super::xml_stream::XmlPack;
use crate::{
    BytecodeCachePolicy,
    lua_api::{SimState, sim, sim_mut},
};
use lychee_lua_vm::{Function, LuaApiMut, LuaResult, runtime_error, vm::state::LuaState};
use std::{collections::BTreeMap, sync::Arc};

// Derived from lychee-lua-vm so compiler/codegen changes automatically invalidate disk packs.
pub const BYTECODE_ABI: &str = lychee_lua_vm::COMPILER_ABI;

pub(super) fn seal(magic: &[u8; 8], payload: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + payload.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(blake3::hash(&payload).as_bytes());
    out.extend_from_slice(&payload);
    out
}

pub(super) fn unseal<'a>(magic: &[u8; 8], bytes: &'a [u8]) -> Option<&'a [u8]> {
    let (digest, payload) = bytes.strip_prefix(magic)?.split_at_checked(32)?;
    (digest == blake3::hash(payload).as_bytes()).then_some(payload)
}

pub(super) fn put_entry(out: &mut Vec<u8>, key: &[u8; 32], value: &[u8]) {
    out.extend_from_slice(key);
    out.extend_from_slice(&(value.len() as u64).to_le_bytes());
    out.extend_from_slice(value);
}

pub(super) fn take_entry<'a>(input: &mut &'a [u8]) -> Option<([u8; 32], &'a [u8])> {
    let key = input.split_off(..32)?.try_into().ok()?;
    let n = u64::from_le_bytes(input.split_off(..8)?.try_into().ok()?);
    Some((key, input.split_off(..usize::try_from(n).ok()?)?))
}

/// Immutable VM bytecode only. No Lua values or references cross generations.
#[derive(Clone, Default)]
pub struct BytecodePack {
    entries: Arc<BTreeMap<[u8; 32], Arc<[u8]>>>,
    dirty: bool,
    pub(crate) xml: XmlPack,
}
impl BytecodePack {
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&[u8; 32], &[u8])> {
        self.entries.iter().map(|(k, v)| (k, v.as_ref()))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        let abi = BYTECODE_ABI.as_bytes();
        payload.extend_from_slice(&(abi.len() as u16).to_le_bytes());
        payload.extend_from_slice(abi);
        for (key, value) in self.entries() {
            put_entry(&mut payload, key, value);
        }
        seal(b"LYBC0002", payload)
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut payload = unseal(b"LYBC0002", bytes)?;
        let abi_len = u16::from_le_bytes(payload.split_off(..2)?.try_into().ok()?) as usize;
        let abi = payload.split_off(..abi_len)?;
        if abi != BYTECODE_ABI.as_bytes() {
            return None;
        }
        let mut entries = BTreeMap::new();
        while !payload.is_empty() {
            let (key, value) = take_entry(&mut payload)?;
            if !value.starts_with(b"\x1bLua") || entries.insert(key, Arc::from(value)).is_some() {
                return None;
            }
        }
        Some(Self {
            entries: Arc::new(entries),
            ..Self::default()
        })
    }

    pub(crate) fn save_if_changed(
        &mut self,
        save: impl FnOnce(&[u8]) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        if self.dirty {
            save(&self.to_bytes())?;
            self.dirty = false;
        }
        Ok(())
    }
}
impl SimState {
    /// Supply an in-memory pack produced by this VM's compiler.
    pub fn seed_bytecode(&mut self, pack: &BytecodePack) {
        if !matches!(self.cache_policy, BytecodeCachePolicy::Disabled) {
            self.chunks.clone_from(pack);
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
        let mut hash = blake3::Hasher::new();
        hash.update(BYTECODE_ABI.as_bytes());
        hash.update(&[0]);
        hash.update(&(path.len() as u64).to_le_bytes());
        hash.update(path.as_bytes());
        hash.update(bytes);
        let key = *hash.finalize().as_bytes();
        let cached = sim(state)?.chunks.entries.get(&key).cloned();
        if let Some(cached) = cached
            && let Ok(chunk) = state.load_bytes(&cached, &chunk_name)
        {
            chunk
        } else {
            let f = state.load_bytes(bytes, &chunk_name)?;
            let Some(lychee_lua_vm::vm::closure::Closure::Lua(closure)) =
                state.gc.closures.get(f.gc_ref())
            else {
                return Err(runtime_error("missing compiled Lua closure"));
            };
            let bytecode =
                lychee_lua_vm::vm::dump::dump(&closure.proto, Some(&state.gc.string_arena), false);
            let mut sim = sim_mut(state)?;
            Arc::make_mut(&mut sim.chunks.entries).insert(key, Arc::from(bytecode));
            sim.chunks.dirty = true;
            f
        }
    };
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytecode_pack_round_trips_and_rejects_legacy_or_mismatched_abi() {
        let mut pack = BytecodePack::default();
        let key = *blake3::hash(b"sample.lua").as_bytes();
        Arc::make_mut(&mut pack.entries).insert(key, Arc::from(&b"\x1bLuaQdummy"[..]));
        let bytes = pack.to_bytes();

        let decoded = BytecodePack::from_bytes(&bytes).expect("valid LYBC0002 pack");
        assert_eq!(decoded.entries().len(), 1);

        // Legacy LYBC0001 envelope is rejected automatically.
        let mut legacy_payload = Vec::new();
        put_entry(&mut legacy_payload, &key, b"\x1bLuaQdummy");
        let legacy = seal(b"LYBC0001", legacy_payload);
        assert!(BytecodePack::from_bytes(&legacy).is_none());

        // Mismatched compiler ABI inside LYBC0002 is rejected automatically.
        let mut stale_payload = Vec::new();
        let old_abi = b"lua51-0";
        stale_payload.extend_from_slice(&(old_abi.len() as u16).to_le_bytes());
        stale_payload.extend_from_slice(old_abi);
        put_entry(&mut stale_payload, &key, b"\x1bLuaQdummy");
        let stale = seal(b"LYBC0002", stale_payload);
        assert!(BytecodePack::from_bytes(&stale).is_none());

        // Corrupted checksum is rejected automatically.
        let mut corrupt = bytes;
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        assert!(BytecodePack::from_bytes(&corrupt).is_none());
    }
}
