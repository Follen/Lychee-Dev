//! Reconstructs standalone SQLite images from caller-owned snapshots.

use crate::PublishError;

const DB_HEADER_LENGTH: usize = 100;
const WAL_HEADER_LENGTH: usize = 32;
const FRAME_HEADER_LENGTH: usize = 24;
const WAL_VERSION: u32 = 3_007_000;
const MAX_PAGES: u32 = 0xffff_fffe;

struct WalHeader {
    little_endian_checksum: bool,
    salts: [u8; 8],
    checksum: [u32; 2],
}

/// Merge committed WAL frames into a standalone SQLite database image.
///
/// The database and log must come from the same snapshot. An invalid or incomplete
/// frame ends the usable log. Frames beyond the last valid commit are discarded.
/// Pass an empty log to make a standalone image from a checkpointed database.
///
/// # Errors
///
/// Returns an error if the database or WAL header is invalid, a validated commit
/// describes an impossible database size, or the resulting image cannot be allocated.
pub fn merge_sqlite_wal(db: &[u8], wal: &[u8]) -> Result<Vec<u8>, PublishError> {
    let page_size = database_page_size(db)?;
    if !db.len().is_multiple_of(page_size) {
        return Err(invalid("SQLite snapshot ends in a partial page"));
    }

    let mut image = Vec::new();
    reserve_image(&mut image, db.len())?;
    image.extend_from_slice(db);
    if !wal.is_empty() {
        replay(&mut image, wal, page_size)?;
    }
    if database_page_size(&image)? != page_size {
        return Err(invalid("SQLite WAL changed the database page size"));
    }

    // SQLite cannot deserialize a WAL-mode database into a standalone connection.
    image[18..20].fill(1);
    Ok(image)
}

fn database_page_size(db: &[u8]) -> Result<usize, PublishError> {
    let header = db
        .get(..DB_HEADER_LENGTH)
        .filter(|header| &header[..16] == b"SQLite format 3\0")
        .ok_or_else(|| invalid("invalid SQLite database header"))?;
    let field = u16::from_be_bytes([header[16], header[17]]);
    let size = if field == 1 {
        65536
    } else {
        usize::from(field)
    };
    if size < 512
        || !size.is_power_of_two()
        || header[18..20]
            .iter()
            .any(|version| !matches!(version, 1 | 2))
        || header[21..24] != [64, 32, 32]
    {
        return Err(invalid("invalid SQLite database format or page size"));
    }
    Ok(size)
}

impl WalHeader {
    fn parse(bytes: &[u8], page_size: usize) -> Result<Self, PublishError> {
        let bytes = bytes
            .first_chunk::<WAL_HEADER_LENGTH>()
            .ok_or_else(|| invalid("truncated SQLite WAL header"))?;
        let little_endian_checksum = match be_word(bytes) {
            0x377f_0682 => true,
            0x377f_0683 => false,
            _ => return Err(invalid("invalid SQLite WAL magic")),
        };
        if be_word(&bytes[4..]) != WAL_VERSION || be_word(&bytes[8..]) as usize != page_size {
            return Err(invalid("SQLite WAL format or page size differs"));
        }
        let checksum = update_checksum([0, 0], &bytes[..24], little_endian_checksum);
        if checksum != stored_checksum(&bytes[24..]) {
            return Err(invalid("invalid SQLite WAL header checksum"));
        }
        let mut salts = [0; 8];
        salts.copy_from_slice(&bytes[16..24]);
        Ok(Self {
            little_endian_checksum,
            salts,
            checksum,
        })
    }

    fn accept_frame(&mut self, frame: &[u8]) -> bool {
        if be_word(frame) == 0 || frame[8..16] != self.salts {
            return false;
        }
        let checksum = update_checksum(self.checksum, &frame[..8], self.little_endian_checksum);
        let checksum = update_checksum(
            checksum,
            &frame[FRAME_HEADER_LENGTH..],
            self.little_endian_checksum,
        );
        if checksum != stored_checksum(&frame[16..]) {
            return false;
        }
        self.checksum = checksum;
        true
    }
}

fn replay(image: &mut Vec<u8>, wal: &[u8], page_size: usize) -> Result<(), PublishError> {
    let mut header = WalHeader::parse(wal, page_size)?;
    let frames = &wal[WAL_HEADER_LENGTH..];
    let frame_size = FRAME_HEADER_LENGTH + page_size;
    let mut transaction_start = 0;
    for (index, frame) in frames.chunks_exact(frame_size).enumerate() {
        if !header.accept_frame(frame) {
            break;
        }
        let pages = be_word(&frame[4..]);
        if pages != 0 {
            let transaction_end = (index + 1) * frame_size;
            apply_commit(
                image,
                &frames[transaction_start..transaction_end],
                pages,
                page_size,
            )?;
            transaction_start = transaction_end;
        }
    }
    Ok(())
}

fn apply_commit(
    image: &mut Vec<u8>,
    transaction: &[u8],
    pages: u32,
    page_size: usize,
) -> Result<(), PublishError> {
    let frames = transaction.chunks_exact(FRAME_HEADER_LENGTH + page_size);
    let pages_before = image.len() / page_size;
    let pages_after = pages as usize;
    // SQLite never writes the reserved lock-byte page.
    let lock_page = 0x4000_0000 / page_size + 1;
    let skips_lock = usize::from(pages_before < lock_page && lock_page <= pages_after);
    let added = pages_after.saturating_sub(pages_before);
    let size = pages_after
        .checked_mul(page_size)
        .filter(|_| pages <= MAX_PAGES && added <= frames.len() + skips_lock)
        .ok_or_else(|| invalid("impossible SQLite WAL commit size"))?;

    reserve_image(image, size)?;
    image.resize(size, 0);
    for frame in frames {
        let page = be_word(frame) as usize;
        if page <= pages_after {
            let offset = (page - 1) * page_size;
            image[offset..offset + page_size].copy_from_slice(&frame[FRAME_HEADER_LENGTH..]);
        }
    }
    Ok(())
}

fn reserve_image(image: &mut Vec<u8>, size: usize) -> Result<(), PublishError> {
    image
        .try_reserve(size.saturating_sub(image.len()))
        .map_err(|_| invalid("SQLite image is too large"))
}

fn be_word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn stored_checksum(bytes: &[u8]) -> [u32; 2] {
    [be_word(bytes), be_word(&bytes[4..])]
}

fn update_checksum(mut checksum: [u32; 2], bytes: &[u8], little_endian: bool) -> [u32; 2] {
    let word = if little_endian {
        |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        be_word
    };
    for pair in bytes.as_chunks::<8>().0 {
        checksum[0] = checksum[0]
            .wrapping_add(word(pair))
            .wrapping_add(checksum[1]);
        checksum[1] = checksum[1]
            .wrapping_add(word(&pair[4..]))
            .wrapping_add(checksum[0]);
    }
    checksum
}

fn invalid(message: &str) -> PublishError {
    PublishError::Input(message.into())
}
