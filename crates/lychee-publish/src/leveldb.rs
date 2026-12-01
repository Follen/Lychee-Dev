//! Parses caller-owned LevelDB table and write-ahead log images.

use std::borrow::Cow;
use std::fmt;

use crate::PublishError;

const TABLE_MAGIC: u64 = 0xdb47_7524_8b80_fb57;
const FOOTER_SIZE: usize = 48;
const BLOCK_TRAILER_SIZE: usize = 5;
const LOG_BLOCK_SIZE: usize = 32 * 1024;
const LOG_HEADER_SIZE: usize = 7;
const MAX_SEQUENCE: u64 = (1 << 56) - 1;
const MAX_PAYLOAD: usize = 64 * 1024 * 1024;

/// A mutation with a LevelDB sequence number and a borrowed key and value.
///
/// A missing value represents a deletion.
pub struct Mutation<'a> {
    pub sequence: u64,
    pub key: &'a [u8],
    pub value: Option<&'a [u8]>,
}

impl fmt::Debug for Mutation<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Mutation")
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

/// Visit records in a LevelDB .ldb or .sst table image, including deletion markers.
///
/// Callers comparing records across tables must use sequence numbers, since tables
/// are ordered by key. A visitor may receive earlier records before a corrupt block
/// is detected.
///
/// # Errors
///
/// Returns an error on invalid handles, record layout, checksums or unsupported compression.
pub fn read_table(image: &[u8], mut visit: impl FnMut(Mutation<'_>)) -> Result<(), PublishError> {
    let footer_start = image.len().checked_sub(FOOTER_SIZE).ok_or_else(invalid)?;
    let (blocks, footer) = image.split_at(footer_start);
    let (mut handles, magic) = footer.split_at(40);
    if le_u64(magic)? != TABLE_MAGIC {
        return Err(invalid());
    }
    let metaindex = BlockHandle::read(&mut handles)?;
    let index = BlockHandle::read(&mut handles)?;
    if metaindex.end()? > index.offset {
        return Err(invalid());
    }
    metaindex.payload(blocks)?;
    let index = index.payload(blocks)?;
    let data = blocks.get(..metaindex.offset).ok_or_else(invalid)?;
    let mut previous_end = 0;
    visit_block(&index, |_, mut handle| {
        let block = BlockHandle::read(&mut handle)?;
        if !handle.is_empty() || block.offset < previous_end {
            return Err(invalid());
        }
        previous_end = block.end()?;
        visit_block(&block.payload(data)?, |key, value| {
            let tag_start = key.len().checked_sub(8).ok_or_else(invalid)?;
            let (key, tag) = key.split_at(tag_start);
            let tag = le_u64(tag)?;
            let value = match tag & 0xff {
                0 if value.is_empty() => None,
                1 => Some(value),
                _ => return Err(invalid()),
            };
            visit(Mutation {
                sequence: tag >> 8,
                key,
                value,
            });
            Ok(())
        })
    })
}

struct BlockHandle {
    offset: usize,
    size: usize,
}

impl BlockHandle {
    fn read(input: &mut &[u8]) -> Result<Self, PublishError> {
        let offset = usize::try_from(varint(input)?).map_err(|_| invalid())?;
        let size = usize::try_from(varint(input)?).map_err(|_| invalid())?;
        Ok(Self { offset, size })
    }

    fn end(&self) -> Result<usize, PublishError> {
        self.offset
            .checked_add(self.size)
            .and_then(|end| end.checked_add(BLOCK_TRAILER_SIZE))
            .ok_or_else(invalid)
    }

    fn payload<'a>(&self, blocks: &'a [u8]) -> Result<Cow<'a, [u8]>, PublishError> {
        let raw = blocks.get(self.offset..self.end()?).ok_or_else(invalid)?;
        let (checksummed, checksum) = raw.split_at(self.size + 1);
        if le_u32(checksum)? != masked_crc32c(std::iter::empty(), checksummed) {
            return Err(invalid());
        }
        let (&compression, data) = checksummed.split_last().ok_or_else(invalid)?;
        match compression {
            0 if data.len() <= MAX_PAYLOAD => Ok(Cow::Borrowed(data)),
            1 if snap::raw::decompress_len(data).is_ok_and(|size| size <= MAX_PAYLOAD) => {
                snap::raw::Decoder::new()
                    .decompress_vec(data)
                    .map(Cow::Owned)
                    .map_err(|_| invalid())
            }
            _ => Err(invalid()),
        }
    }
}

fn visit_block(
    block: &[u8],
    mut visit: impl FnMut(&[u8], &[u8]) -> Result<(), PublishError>,
) -> Result<(), PublishError> {
    let count_start = block.len().checked_sub(4).ok_or_else(invalid)?;
    let (body, count) = block.split_at(count_start);
    let count = le_u32(count)? as usize;
    let restarts_size = count
        .checked_mul(4)
        .filter(|size| *size != 0)
        .ok_or_else(invalid)?;
    let (mut entries, restarts) = body
        .split_at_checked(body.len().checked_sub(restarts_size).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let entries_len = entries.len();
    let mut restarts = restarts
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .peekable();
    if restarts.peek() != Some(&0) {
        return Err(invalid());
    }
    if entries.is_empty() && count == 1 {
        return Ok(());
    }

    let mut key = Vec::new();
    while !entries.is_empty() {
        let offset = entries_len - entries.len();
        let shared = length(&mut entries)?;
        let suffix = length(&mut entries)?;
        let value = length(&mut entries)?;
        if restarts.peek().is_some_and(|next| *next as usize == offset) {
            restarts.next();
            if shared != 0 {
                return Err(invalid());
            }
        }
        if shared > key.len() {
            return Err(invalid());
        }
        key.truncate(shared);
        key.extend_from_slice(take(&mut entries, suffix)?);
        visit(&key, take(&mut entries, value)?)?;
    }
    if restarts.next().is_some() {
        return Err(invalid());
    }
    Ok(())
}

/// Visit write-batch mutations in a LevelDB .log image in log order.
///
/// The visitor may receive preceding mutations before an error is detected.
///
/// # Errors
///
/// Returns an error on corrupt fragments, checksums, or invalid write batches.
pub fn read_log(image: &[u8], mut visit: impl FnMut(Mutation<'_>)) -> Result<(), PublishError> {
    let mut pending: Option<Vec<u8>> = None;
    for mut block in image.chunks(LOG_BLOCK_SIZE) {
        while let Some(header) = block.first_chunk::<LOG_HEADER_SIZE>() {
            if header == &[0; LOG_HEADER_SIZE] {
                break;
            }
            block = &block[LOG_HEADER_SIZE..];
            let kind = header[6];
            let size = usize::from(u16::from_le_bytes([header[4], header[5]]));
            let fragment = take(&mut block, size)?;
            if le_u32(&header[..4])? != masked_crc32c([kind], fragment) {
                return Err(invalid());
            }
            match (kind, &mut pending) {
                (1, None) => visit_batch(fragment, &mut visit)?,
                (2, None) => pending = Some(fragment.to_vec()),
                (3 | 4, Some(batch)) => {
                    if fragment.len() > MAX_PAYLOAD.saturating_sub(batch.len()) {
                        return Err(invalid());
                    }
                    batch.extend_from_slice(fragment);
                    if kind == 4 {
                        visit_batch(batch, &mut visit)?;
                        pending = None;
                    }
                }
                _ => return Err(invalid()),
            }
        }
        if block.iter().any(|byte| *byte != 0) {
            return Err(invalid());
        }
    }
    if pending.is_some() {
        return Err(invalid());
    }
    Ok(())
}

fn visit_batch(mut batch: &[u8], visit: &mut impl FnMut(Mutation<'_>)) -> Result<(), PublishError> {
    let first = le_u64(take(&mut batch, 8)?)?;
    let count = u64::from(le_u32(take(&mut batch, 4)?)?);
    if first > MAX_SEQUENCE || count.saturating_sub(1) > MAX_SEQUENCE - first {
        return Err(invalid());
    }
    for sequence in first..first + count {
        let kind = take(&mut batch, 1)?[0];
        let key_size = length(&mut batch)?;
        let key = take(&mut batch, key_size)?;
        let value = match kind {
            0 => None,
            1 => {
                let size = length(&mut batch)?;
                Some(take(&mut batch, size)?)
            }
            _ => return Err(invalid()),
        };
        visit(Mutation {
            sequence,
            key,
            value,
        });
    }
    if !batch.is_empty() {
        return Err(invalid());
    }
    Ok(())
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> Result<&'a [u8], PublishError> {
    let (head, tail) = input.split_at_checked(size).ok_or_else(invalid)?;
    *input = tail;
    Ok(head)
}

fn varint(input: &mut &[u8]) -> Result<u64, PublishError> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let byte = take(input, 1)?[0];
        if shift == 63 && byte > 1 {
            return Err(invalid());
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok(value);
        }
    }
    Err(invalid())
}

fn length(input: &mut &[u8]) -> Result<usize, PublishError> {
    let value = u32::try_from(varint(input)?).map_err(|_| invalid())?;
    Ok(value as usize)
}

fn le_u32(bytes: &[u8]) -> Result<u32, PublishError> {
    bytes
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| invalid())
}

fn le_u64(bytes: &[u8]) -> Result<u64, PublishError> {
    bytes
        .try_into()
        .map(u64::from_le_bytes)
        .map_err(|_| invalid())
}

fn masked_crc32c(prefix: impl IntoIterator<Item = u8>, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0_u32; 256];
        let mut index = 0;
        while index < table.len() {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = (value >> 1) ^ (0x82f6_3b78 & 0_u32.wrapping_sub(value & 1));
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    let crc = prefix
        .into_iter()
        .chain(bytes.iter().copied())
        .fold(!0_u32, |crc, byte| {
            (crc >> 8) ^ TABLE[usize::from(crc as u8 ^ byte)]
        });
    (!crc).rotate_right(15).wrapping_add(0xa282_ead8)
}

fn invalid() -> PublishError {
    PublishError::Input("invalid or unsupported LevelDB snapshot".into())
}
