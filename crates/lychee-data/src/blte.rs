//! Bounded BLTE frame decoding with checksum verification.

use crate::binary::{array, product, range};
use crate::tact::Keyset;
use crate::{Error, Result};
use bytes::Bytes;
use md5::{Digest, Md5};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::ops::Range;

const MAX_NESTING: u8 = 8;
const FRAME_HEADER: usize = 24;

/// Decode BLTE, reusing the source allocation for a single raw frame.
/// A missing TACT key or corrupt segment fails the entire read.
pub fn decode(encoded: Bytes, keys: &Keyset, max_bytes: usize) -> Result<Bytes> {
    container(encoded, keys, max_bytes, 0, None)
}

/// An unavailable ciphertext frame in the decoded byte coordinate space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Gap {
    pub bytes: Range<usize>,
    #[serde(with = "crate::binary::hex_u64")]
    #[schemars(with = "String")]
    pub key: u64,
}

/// Decode independently authenticated chunks and mark missing-key byte ranges.
/// Marked ranges contain zeros and must never be interpreted as decoded data.
pub fn decode_available(
    encoded: Bytes,
    keys: &Keyset,
    max_bytes: usize,
) -> Result<(Bytes, Vec<Gap>)> {
    let mut missing = Vec::new();
    let bytes = container(encoded, keys, max_bytes, 0, Some((&mut missing, 0)))?;
    Ok((bytes, missing))
}

pub(crate) fn encoding_key(encoded: &[u8]) -> Result<[u8; 16]> {
    let size = header_size(encoded)?;
    let hashed = if size == 0 { encoded } else { &encoded[..size] };
    Ok(Md5::digest(hashed).into())
}

/// Detect sparse/unfetched all-zero chunks in a locally stored BLTE container.
/// Valid BLTE chunks always start with a non-zero ASCII mode byte, so complete
/// files check only one byte per chunk without hashing.
pub(crate) fn check_complete(encoded: &[u8]) -> Result<()> {
    check_chunks(encoded, |index, count, payload, _| {
        if is_all_zero_chunk(payload) {
            return Err(Error::Missing(format!(
                "local BLTE chunk {index}/{count} is unfetched (sparse all-zero payload)"
            )));
        }
        Ok(())
    })
}

pub(crate) fn verify_chunks(encoded: &[u8]) -> Result<()> {
    check_chunks(encoded, |_, _, payload, digest| {
        if Md5::digest(payload)[..] != *digest {
            return Err(Error::Invalid("BLTE frame checksum"));
        }
        Ok(())
    })
}

fn check_chunks(
    encoded: &[u8],
    check: impl Fn(u32, u32, &[u8], &[u8]) -> Result<()>,
) -> Result<()> {
    let header = header_size(encoded)?;
    if header == 0 {
        return Ok(());
    }
    if encoded[8] != 0x0f {
        return Err(Error::Invalid("BLTE header flags"));
    }
    let count = u32::from_be_bytes([0, encoded[9], encoded[10], encoded[11]]);
    if count == 0 || 12 + product(count as usize, FRAME_HEADER)? != header {
        return Err(Error::Invalid("BLTE frame table"));
    }
    let mut offset = header;
    for (index, entry) in (0..count).zip(encoded[12..header].as_chunks::<FRAME_HEADER>().0) {
        let compressed = u32::from_be_bytes(array(entry, 0)?) as usize;
        let span = range(offset, compressed, encoded.len())
            .map_err(|_| Error::Invalid("truncated BLTE payload"))?;
        offset = span.end;
        let payload = &encoded[span];
        let digest = &entry[8..24];
        if digest != [0; 16] {
            check(index, count, payload, digest)?;
        }
    }
    if offset != encoded.len() {
        return Err(Error::Invalid("BLTE trailing bytes"));
    }
    Ok(())
}

fn is_all_zero_chunk(payload: &[u8]) -> bool {
    payload.first() == Some(&0) && payload.iter().all(|&b| b == 0)
}

fn header_size(encoded: &[u8]) -> Result<usize> {
    if !encoded.starts_with(b"BLTE") {
        return Err(Error::Invalid("BLTE signature"));
    }
    let size = u32::from_be_bytes(array(encoded, 4)?) as usize;
    if size != 0 && !(12..=encoded.len()).contains(&size) {
        return Err(Error::Invalid("BLTE header size"));
    }
    Ok(size)
}

fn container(
    encoded: Bytes,
    keys: &Keyset,
    max_bytes: usize,
    depth: u8,
    mut missing: Option<(&mut Vec<Gap>, usize)>,
) -> Result<Bytes> {
    let header = header_size(&encoded)?;
    if header == 0 {
        return frame(encoded.slice(8..), keys, max_bytes, depth, 0, missing);
    }
    if encoded[8] != 0x0f {
        return Err(Error::Invalid("BLTE header flags"));
    }
    let count = u32::from_be_bytes([0, encoded[9], encoded[10], encoded[11]]);
    if count == 0 || 12 + product(count as usize, FRAME_HEADER)? != header {
        return Err(Error::Invalid("BLTE frame table"));
    }
    let entries = encoded[12..header].as_chunks::<FRAME_HEADER>().0;
    let mut offset = header;
    let mut produced = 0;
    let mut spans = entries.iter().enumerate().map(|(index, entry)| {
        let compressed = u32::from_be_bytes(array(entry, 0)?) as usize;
        let len = u32::from_be_bytes(array(entry, 4)?) as usize;
        if len > max_bytes - produced {
            return Err(Error::Limit("BLTE output"));
        }
        let span = range(offset, compressed, encoded.len())?;
        offset = span.end;
        let output = produced..produced + len;
        produced = output.end;
        Ok((index as u32, entry, span, output))
    });
    let base = missing.as_ref().map(|(_, base)| *base);
    let decode =
        |(index, entry, span, output): (u32, &[u8; FRAME_HEADER], Range<usize>, Range<usize>)| {
            let payload = encoded.slice(span);
            let digest = &entry[8..24];
            if digest != [0; 16] && Md5::digest(&payload)[..] != *digest {
                if is_all_zero_chunk(&payload) {
                    return Err(Error::Missing(format!(
                        "local BLTE chunk {index}/{count} is unfetched (sparse all-zero payload)"
                    )));
                }
                return Err(Error::Invalid("BLTE frame checksum"));
            }
            let mut gaps = Vec::new();
            let len = output.len();
            let gap_start = base.unwrap_or(0) + output.start;
            let frame_gaps = base.map(|_| (&mut gaps, gap_start));
            let decoded = match frame(payload, keys, len, depth, index, frame_gaps) {
                Ok(bytes) if bytes.len() == len => bytes,
                Ok(_) => return Err(Error::Invalid("BLTE decoded size")),
                Err(Error::MissingKey(key)) if base.is_some() && len > 0 => {
                    gaps.clear();
                    gaps.push(Gap {
                        bytes: gap_start..gap_start + len,
                        key,
                    });
                    Bytes::from(vec![0; len])
                }
                Err(error) => return Err(error),
            };
            Ok((decoded, gaps))
        };

    let mut output = Vec::new();
    let mut append = |(bytes, gaps): (Bytes, Vec<Gap>)| {
        if let Some((missing, _)) = &mut missing {
            missing.extend(gaps);
        }
        output.extend_from_slice(&bytes);
    };
    if count == 1 {
        let (bytes, gaps) = decode(spans.next().expect("validated nonempty frame table")?)?;
        if offset != encoded.len() {
            return Err(Error::Invalid("BLTE trailing bytes"));
        }
        if let Some((missing, _)) = missing {
            missing.extend(gaps);
        }
        return Ok(bytes);
    }
    // Bound the parallel plan and avoid scheduling small containers or deeply nested work.
    if depth == 0
        && count <= 65536
        && entries
            .iter()
            .map(|e| u32::from_be_bytes([e[4], e[5], e[6], e[7]]) as u64)
            .sum::<u64>()
            >= 256 << 10
    {
        let mut plan = Vec::new();
        let mut bad_span = None;
        for span in spans {
            match span {
                Ok(span) => plan.push(span),
                Err(error) => {
                    bad_span = Some(error);
                    break;
                }
            }
        }
        // Only hold one group of decoded chunks alongside the assembled bytes.
        for group in plan.chunks(16) {
            let decoded: Vec<_> = group.par_iter().cloned().map(decode).collect();
            for part in decoded {
                append(part?);
            }
        }
        if let Some(error) = bad_span {
            return Err(error);
        }
    } else {
        for span in spans {
            append(decode(span?)?);
        }
    }
    if offset != encoded.len() {
        return Err(Error::Invalid("BLTE trailing bytes"));
    }
    Ok(Bytes::from(output))
}

fn frame(
    data: Bytes,
    keys: &Keyset,
    max: usize,
    depth: u8,
    index: u32,
    missing: Option<(&mut Vec<Gap>, usize)>,
) -> Result<Bytes> {
    if depth > MAX_NESTING {
        return Err(Error::Limit("BLTE recursion"));
    }
    let mode = *data.first().ok_or(Error::Invalid("empty BLTE frame"))?;
    let bytes = data.slice(1..);
    match mode {
        b'N' => {
            if bytes.len() > max {
                return Err(Error::Limit("BLTE output"));
            }
            Ok(bytes)
        }
        b'Z' => {
            let mut reader = flate2::bufread::ZlibDecoder::new(&bytes[..]);
            let mut decoded = Vec::new();
            (&mut reader)
                .take((max as u64).saturating_add(1))
                .read_to_end(&mut decoded)?;
            if decoded.len() > max {
                return Err(Error::Limit("BLTE output"));
            }
            if reader.total_in() != bytes.len() as u64 {
                return Err(Error::Invalid("zlib frame length"));
            }
            Ok(Bytes::from(decoded))
        }
        b'4' => {
            let size = usize::try_from(u64::from_le_bytes(array(&bytes, 0)?))
                .map_err(|_| Error::Limit("BLTE output"))?;
            if size > max {
                return Err(Error::Limit("BLTE output"));
            }
            let compressed = &bytes[8..];
            if size > compressed.len().saturating_mul(255) {
                return Err(Error::Invalid("LZ4 output length"));
            }
            let decoded = lz4_flex::block::decompress(compressed, size)
                .map_err(|_| Error::Invalid("LZ4 block"))?;
            if size != decoded.len() {
                return Err(Error::Invalid("LZ4 output length"));
            }
            Ok(Bytes::from(decoded))
        }
        b'S' => {
            let len =
                snap::raw::decompress_len(&bytes).map_err(|_| Error::Invalid("Snappy frame"))?;
            if len > max {
                return Err(Error::Limit("BLTE output"));
            }
            if len > bytes.len().saturating_mul(255) {
                return Err(Error::Invalid("Snappy output length"));
            }
            let output = snap::raw::Decoder::new()
                .decompress_vec(&bytes)
                .map_err(|_| Error::Invalid("Snappy frame"))?;
            Ok(Bytes::from(output))
        }
        b'F' => container(bytes, keys, max, depth + 1, missing),
        b'E' => frame(
            Bytes::from(keys.decrypt(&bytes, index)?),
            keys,
            max,
            depth + 1,
            index,
            missing,
        ),
        _ => Err(Error::Unsupported("BLTE frame mode")),
    }
}
