//! TACT keyset import and BLTE frame decryption.

use crate::binary::{Cursor, array, hex};
use crate::{Error, Result};
use salsa20::cipher::{KeyIvInit, StreamCipher};
use serde_json::Value;
use std::collections::BTreeMap;

/// Caller-supplied TACT keys, indexed by their numeric key names.
#[derive(Default, Clone)]
pub struct Keyset(BTreeMap<u64, Vec<u8>>);

impl std::fmt::Debug for Keyset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Keyset")
            .field("count", &self.0.len())
            .finish()
    }
}

impl Keyset {
    /// Import the community WoW.txt format: one hexadecimal key name and key per line.
    pub fn from_wow_text(text: &str) -> Result<Self> {
        let mut keys = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let mut fields = line
                .split('#')
                .next()
                .unwrap_or_default()
                .split_whitespace();
            if let Some(name) = fields.next() {
                keys.add(name, fields.next().ok_or(Error::Invalid("TACT key line"))?)?;
            }
        }
        Ok(keys)
    }

    /// Import an object keyed by key name, or a list of name/key objects.
    pub fn from_json(text: &str) -> Result<Self> {
        let mut keys = Self::default();
        match serde_json::from_str::<Value>(text)? {
            Value::Object(entries) => {
                for (name, key) in entries {
                    keys.add(&name, key.as_str().ok_or(Error::Invalid("TACT key JSON"))?)?;
                }
            }
            Value::Array(entries) => {
                for entry in entries {
                    let name = ["name", "keyName", "key_name", "id"]
                        .iter()
                        .find_map(|field| entry[field].as_str())
                        .ok_or(Error::Invalid("TACT key name"))?;
                    let key = ["key", "value"]
                        .iter()
                        .find_map(|field| entry[field].as_str())
                        .ok_or(Error::Invalid("TACT key value"))?;
                    keys.add(name, key)?;
                }
            }
            _ => return Err(Error::Invalid("TACT key JSON")),
        }
        Ok(keys)
    }

    /// Add a hexadecimal TACT key. Conflicting definitions are rejected.
    pub fn add(&mut self, name: &str, key: &str) -> Result<()> {
        let name = u64::from_be_bytes(hex(name)?);
        let key = match key.len() {
            32 => hex::<16>(key)?.to_vec(),
            64 => hex::<32>(key)?.to_vec(),
            _ => return Err(Error::Invalid("TACT key size")),
        };
        if let Some(previous) = self.0.get(&name) {
            if previous != &key {
                return Err(Error::Invalid("conflicting TACT keys"));
            }
        } else {
            self.0.insert(name, key);
        }
        Ok(())
    }

    /// Test key availability without exposing its material.
    pub fn contains(&self, name: u64) -> bool {
        self.0.contains_key(&name)
    }

    pub(crate) fn decrypt(&self, bytes: &[u8], frame: u32) -> Result<Vec<u8>> {
        let mut cursor = Cursor::new(bytes);
        if cursor.byte()? != 8 {
            return Err(Error::Invalid("TACT key name size"));
        }
        let key_id = u64::from_le_bytes(array(cursor.take(8)?, 0)?);
        let iv_len = usize::from(cursor.byte()?);
        if !matches!(iv_len, 4 | 8) {
            return Err(Error::Invalid("TACT IV size"));
        }
        let mut nonce = [0_u8; 8];
        nonce[..iv_len].copy_from_slice(cursor.take(iv_len)?);
        let salsa = match cursor.byte()? {
            b'S' => true,
            b'A' => false,
            _ => return Err(Error::Unsupported("TACT stream cipher")),
        };
        let key = self.0.get(&key_id).ok_or(Error::MissingKey(key_id))?;
        for (dst, src) in nonce.iter_mut().zip(frame.to_le_bytes()) {
            *dst ^= src;
        }
        let mut data = cursor.rest().to_vec();
        if salsa {
            if key.len() == 32 {
                let mut salsa = salsa20::Salsa20::new_from_slices(key, &nonce)
                    .map_err(|_| Error::Invalid("Salsa20 key"))?;
                salsa.apply_keystream(&mut data);
            } else {
                salsa16(key, nonce, &mut data);
            }
        } else {
            arc4(key, &mut data);
        }
        Ok(data)
    }
}

// RustCrypto exposes the 256-bit Salsa20 variant. TACT also uses the original
// 128-bit initialization constants and a repeated 16-byte key.
fn salsa16(key: &[u8], nonce: [u8; 8], data: &mut [u8]) {
    let mut state = [0_u32; 16];
    for (at, word) in [0, 5, 10, 15]
        .into_iter()
        .zip(b"expand 16-byte k".as_chunks::<4>().0)
    {
        state[at] = word32(word);
    }
    for (i, word) in key.as_chunks::<4>().0.iter().enumerate() {
        state[1 + i] = word32(word);
        state[11 + i] = state[1 + i];
    }
    state[6] = word32(&nonce[..4]);
    state[7] = word32(&nonce[4..]);
    for (counter, chunk) in data.chunks_mut(64).enumerate() {
        state[8] = counter as u32;
        state[9] = ((counter as u64) >> 32) as u32;
        let mut w = state;
        for _ in 0..10 {
            for [a, b, c, d] in [
                [0, 4, 8, 12],
                [5, 9, 13, 1],
                [10, 14, 2, 6],
                [15, 3, 7, 11],
                [0, 1, 2, 3],
                [5, 6, 7, 4],
                [10, 11, 8, 9],
                [15, 12, 13, 14],
            ] {
                w[b] ^= w[a].wrapping_add(w[d]).rotate_left(7);
                w[c] ^= w[b].wrapping_add(w[a]).rotate_left(9);
                w[d] ^= w[c].wrapping_add(w[b]).rotate_left(13);
                w[a] ^= w[d].wrapping_add(w[c]).rotate_left(18);
            }
        }
        for (out, stream) in chunk.iter_mut().zip(
            w.into_iter()
                .zip(state)
                .flat_map(|(a, b)| a.wrapping_add(b).to_le_bytes()),
        ) {
            *out ^= stream;
        }
    }
}

fn word32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn arc4(key: &[u8], data: &mut [u8]) {
    let mut state = std::array::from_fn::<_, 256, _>(|i| i as u8);
    let mut j = 0_u8;
    for (i, k) in (0..256).zip(key.iter().cycle()) {
        j = j.wrapping_add(state[i]).wrapping_add(*k);
        state.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0_u8, 0_u8);
    let mut next = || {
        i = i.wrapping_add(1);
        j = j.wrapping_add(state[usize::from(i)]);
        state.swap(usize::from(i), usize::from(j));
        let at = state[usize::from(i)].wrapping_add(state[usize::from(j)]);
        state[usize::from(at)]
    };
    // TACT ARC4 discards the first 1024 bytes of the stream.
    for _ in 0..1024 {
        next();
    }
    for out in data {
        *out ^= next();
    }
}
