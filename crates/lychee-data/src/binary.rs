use crate::{Error, Result};
use std::ops::Range;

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

pub(crate) fn cstr(bytes: &[u8]) -> Result<&str> {
    let end = bytes
        .iter()
        .position(|&value| value == 0)
        .ok_or(Error::Invalid("unterminated string"))?;
    std::str::from_utf8(&bytes[..end]).map_err(|_| Error::Invalid("UTF-8 string"))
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
    if text.len() != N * 2 || !text.is_ascii() {
        return Err(Error::Invalid("hexadecimal length"));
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
