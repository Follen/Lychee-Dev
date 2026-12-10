use crate::{Error, Result};
use std::ops::Range;

pub(crate) fn parallel_blake3(bytes: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    if bytes.len() >= (256 << 10) {
        hasher.update_rayon(bytes);
    } else {
        hasher.update(bytes);
    }
    hasher.finalize()
}

pub(crate) fn range(offset: usize, length: usize, len: usize) -> Result<Range<usize>> {
    let end = offset
        .checked_add(length)
        .filter(|&end| end <= len)
        .ok_or(Error::Invalid("binary extent"))?;
    Ok(offset..end)
}

pub(crate) fn product(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or(Error::Invalid("binary extent"))
}

pub(crate) fn array<const N: usize>(at: &[u8], offset: usize) -> Result<[u8; N]> {
    at.get(offset..)
        .and_then(|tail| tail.first_chunk::<N>())
        .copied()
        .ok_or(Error::Invalid("truncated binary field"))
}

pub(crate) fn u16(at: &[u8], n: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(array(at, n)?))
}

pub(crate) fn u32(at: &[u8], n: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(array(at, n)?))
}

pub(crate) fn u64(at: &[u8], n: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(array(at, n)?))
}

fn cstr_bytes(bytes: &[u8]) -> Result<&[u8]> {
    let end = bytes
        .iter()
        .position(|&value| value == 0)
        .ok_or(Error::Invalid("unterminated string"))?;
    Ok(&bytes[..end])
}

pub(crate) fn cstr(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(cstr_bytes(bytes)?).map_err(|_| Error::Invalid("UTF-8 string"))
}

pub(crate) fn cstr_lossy(bytes: &[u8]) -> Result<std::borrow::Cow<'_, str>> {
    Ok(String::from_utf8_lossy(cstr_bytes(bytes)?))
}

/// Byte cursor for packed headers with sequential fields.
pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let span = range(self.pos, len, self.bytes.len())?;
        self.pos = span.end;
        Ok(&self.bytes[span])
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        &self.bytes[self.pos..]
    }

    pub(crate) fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
}

pub(crate) fn hex<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != N * 2 {
        return Err(Error::Invalid("hexadecimal length"));
    }
    if !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Invalid("hexadecimal digit"));
    }
    let mut bytes = [0; N];
    for (i, out) in bytes.iter_mut().enumerate() {
        *out = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
            .map_err(|_| Error::Invalid("hexadecimal digit"))?;
    }
    Ok(bytes)
}

pub(crate) fn hex_string(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub(crate) fn sign_extend(raw: u64, bits: usize) -> i64 {
    ((raw << (64 - bits)) as i64) >> (64 - bits)
}

pub(crate) mod hex_key {
    use super::{hex, hex_string};
    use serde::{Deserializer, Serializer, de};
    use std::fmt;

    pub(crate) fn serialize<S: Serializer>(
        key: &[u8; 16],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex_string(key))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[u8; 16], D::Error> {
        struct KeyVisitor;

        impl<'de> de::Visitor<'de> for KeyVisitor {
            type Value = [u8; 16];

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a 32-character hexadecimal key or 16-byte array")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                hex(value).map_err(|_| E::custom("expected 32 hexadecimal characters"))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut bytes = [0u8; 16];
                for (index, slot) in bytes.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                }
                if seq.next_element::<u8>()?.is_some() {
                    return Err(de::Error::invalid_length(17, &self));
                }
                Ok(bytes)
            }
        }

        deserializer.deserialize_any(KeyVisitor)
    }
}

pub(crate) mod hex_u64 {
    use serde::{Deserializer, Serializer, de};
    use std::fmt;

    pub(crate) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:016x}"))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        struct HexU64Visitor;

        impl<'de> de::Visitor<'de> for HexU64Visitor {
            type Value = u64;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a 16-character hexadecimal string or unsigned 64-bit integer")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(value)
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                let text = value
                    .strip_prefix("0x")
                    .or_else(|| value.strip_prefix("0X"))
                    .unwrap_or(value);
                if text.is_empty()
                    || text.len() > 16
                    || !text.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(E::custom("expected 1..=16 hexadecimal characters"));
                }
                u64::from_str_radix(text, 16).map_err(|_| E::custom("invalid hexadecimal u64 key"))
            }
        }

        deserializer.deserialize_any(HexU64Visitor)
    }
}
