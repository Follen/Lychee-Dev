//! WDC3–WDC5 indexing and direct projected Arrow decoding.

use crate::binary::{Cursor, cstr_bytes, product, range, sign_extend, u16, u32, u64};
use crate::{
    Error, Result,
    dbd::{Definition, Field, Kind},
    hotfix::{Fields, Overlay},
};
use arrow::array::{
    ArrayRef, Float64Builder, Int64Array, Int64Builder, ListArray, NullBufferBuilder, RecordBatch,
    RecordBatchOptions, StringArray, StringBuilder, UInt64Array, UInt64Builder,
};
use arrow::buffer::{Buffer, MutableBuffer, OffsetBuffer, ScalarBuffer};
use arrow::datatypes::{Field as ArrowField, Schema};
use bytes::Bytes;
use datafusion_execution::memory_pool::MemoryReservation;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    io::Write,
    ops::Range,
    sync::{Arc, Mutex, OnceLock, Weak},
};

const MAX_ROWS: usize = 16_000_000;

/// Unavailable encrypted WDC partition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Gap {
    pub section: usize,
    #[serde(with = "crate::binary::hex_u64")]
    #[schemars(with = "String")]
    pub key: u64,
    pub rows: usize,
    pub copies: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<u32>,
}

/// Compact summary of unavailable encrypted WDC sections.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GapSummary {
    pub encrypted_sections: usize,
    pub encrypted_rows: usize,
    pub missing_keys: Vec<String>,
}

impl GapSummary {
    /// Summarize per-section WDC encryption gaps without duplicating encrypted ID lists.
    pub fn from_gaps(gaps: &[Gap]) -> Self {
        let mut keys = BTreeSet::new();
        let mut encrypted_rows = 0usize;
        for gap in gaps {
            encrypted_rows = encrypted_rows.saturating_add(gap.rows);
            keys.insert(format!("{:016x}", gap.key));
        }
        Self {
            encrypted_sections: gaps.len(),
            encrypted_rows,
            missing_keys: keys.into_iter().collect(),
        }
    }

    /// True when no encrypted sections are missing.
    pub fn is_empty(&self) -> bool {
        self.encrypted_sections == 0
    }
}

/// WDC header and known gaps, independent of schema selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Metadata {
    pub version: u8,
    pub table_hash: u32,
    pub layout_hash: u32,
    pub row_count: usize,
    #[serde(default)]
    pub physical_row_count: usize,
    #[serde(default)]
    pub copy_row_count: usize,
    pub field_count: usize,
    pub stride: usize,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing)]
    pub gaps: Vec<Gap>,
}

/// Projected scan arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Scan {
    pub projection: Option<Vec<usize>>,
    pub ids: Option<Vec<u64>>,
    pub limit: Option<usize>,
}

/// Coverage and actual work from a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ScanStats {
    pub rows: usize,
    pub cells: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "GapSummary::is_empty")]
    pub gap_summary: GapSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<Gap>,
}

#[derive(Debug, Default)]
struct Storage {
    offset: usize,
    bits: usize,
    codec: u32,
    params: [u32; 3],
    extra: Bytes,
    overrides: OnceLock<HashMap<u32, u32>>,
}

impl Storage {
    fn sparse_next(&self, offset: usize, field: &Field) -> Result<usize> {
        let advance = match self.codec {
            0 => field.elements.unwrap_or(1) * usize::from(field.bits),
            2 => 0,
            _ => self.params[1] as usize,
        };
        offset
            .checked_add(advance)
            .ok_or(Error::Invalid("WDC sparse field offset"))
    }

    fn sparse_strings<'a>(
        &self,
        tail: &mut &'a [u8],
        offset: usize,
        count: usize,
        mut emit: impl FnMut(&'a [u8]) -> Result<()>,
    ) -> Result<()> {
        if self.codec != 0 || !offset.is_multiple_of(8) {
            return Err(Error::Invalid("WDC sparse string storage"));
        }
        let mut bytes = tail
            .get(offset / 8..)
            .ok_or(Error::Invalid("WDC sparse string offset"))?;
        for _ in 0..count {
            let nul = memchr::memchr(0, bytes).ok_or(Error::Invalid("WDC sparse string"))?;
            emit(&bytes[..nul])?;
            bytes = &bytes[nul + 1..];
        }
        *tail = bytes;
        Ok(())
    }

    fn reader(&self, count: usize, sparse_width: Option<usize>) -> Result<NumberReader<'_>> {
        if self.codec == 0 {
            let width = match sparse_width {
                Some(bits) => bits,
                None if self.bits.is_multiple_of(count) && self.bits >= count => self.bits / count,
                None => return Err(Error::Invalid("WDC uncompressed field width")),
            };
            return Ok(NumberReader::Bits(width));
        }
        if self.codec != 4 && count != 1 {
            return Err(Error::Invalid("WDC compressed array"));
        }
        let bits = self.params[1] as usize;
        match self.codec {
            1 | 5 => Ok(NumberReader::Bits(bits)),
            2 => {
                let values = self.overrides.get_or_init(|| {
                    self.extra
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|p| {
                            (
                                u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
                                u32::from_le_bytes([p[4], p[5], p[6], p[7]]),
                            )
                        })
                        .collect()
                });
                Ok(NumberReader::Common {
                    values,
                    default: self.params[0],
                })
            }
            3 | 4 => {
                if self.codec == 4 && count != self.params[2] as usize {
                    return Err(Error::Invalid("WDC palette array count"));
                }
                Ok(NumberReader::Palette {
                    bits,
                    count,
                    values: &self.extra,
                })
            }
            _ => Err(Error::Unsupported("WDC field compression")),
        }
    }
}

enum NumberReader<'a> {
    Bits(usize),
    Common {
        values: &'a HashMap<u32, u32>,
        default: u32,
    },
    Palette {
        bits: usize,
        count: usize,
        values: &'a [u8],
    },
}

impl NumberReader<'_> {
    fn width(&self) -> usize {
        match self {
            Self::Bits(bits) => *bits,
            Self::Common { .. } | Self::Palette { .. } => 32,
        }
    }

    fn get(&self, row: &[u8], offset: usize, id: u32, index: usize) -> Result<u64> {
        match *self {
            Self::Bits(bits) => bit_unpack(row, offset + index * bits, bits),
            Self::Common { values, default } => Ok(u64::from(*values.get(&id).unwrap_or(&default))),
            Self::Palette {
                bits,
                count,
                values,
            } => {
                let n = bit_unpack(row, offset, bits)?;
                let item = usize::try_from(n)
                    .ok()
                    .and_then(|n| n.checked_mul(count))
                    .and_then(|n| n.checked_add(index))
                    .ok_or(Error::Invalid("WDC palette index"))?;
                Ok(u64::from(u32(values, product(item, 4)?)?))
            }
        }
    }
}

/// Extract up to 64 little-endian bits from one isolated record.
pub fn bit_unpack(record: &[u8], offset: usize, width: usize) -> Result<u64> {
    if width > 64 {
        return Err(Error::Invalid("WDC packed field extent"));
    }
    let Some(end_bit) = offset.checked_add(width) else {
        return Err(Error::Invalid("WDC packed field extent"));
    };
    let end_byte = end_bit.div_ceil(8);
    if end_byte > record.len() {
        return Err(Error::Invalid("WDC packed field extent"));
    }
    if width == 0 {
        return Ok(0);
    }
    let byte_off = offset >> 3;
    let bit_shift = offset & 7;
    if width == 32 && bit_shift == 0 {
        return u32(record, byte_off).map(u64::from);
    }
    let mask = if width == 64 {
        u64::MAX
    } else {
        (1_u64 << width) - 1
    };
    if let Some(chunk) = record.get(byte_off..byte_off + 8) {
        let lo = u64::from_le_bytes(chunk.try_into().unwrap()) >> bit_shift;
        if bit_shift + width <= 64 {
            return Ok(lo & mask);
        }
        let hi = u64::from(record[byte_off + 8]) << (64 - bit_shift);
        return Ok((lo | hi) & mask);
    }
    let mut buf = [0u8; 8];
    let slice = &record[byte_off..end_byte];
    buf[..slice.len()].copy_from_slice(slice);
    Ok((u64::from_le_bytes(buf) >> bit_shift) & mask)
}

#[derive(Debug)]
struct Section {
    key: u64,
    start: usize,
    rows: usize,
    string_bytes: usize,
    sparse_end: usize,
    id_bytes: usize,
    relation_bytes: usize,
    sparse_count: usize,
    copies: usize,
    encrypted_ids: Vec<u32>,
}

#[derive(Debug)]
struct SectionData {
    strings: Range<usize>,
    string_end: usize,
    unavailable: bool,
    first_ordinal: usize,
    start: usize,
    sparse_records: Vec<Range<usize>>,
    parents: Vec<Option<u32>>,
}

#[derive(Debug, Clone, Copy)]
struct Location {
    section: u32,
    ordinal: u32,
}

#[derive(Debug)]
enum Rows {
    Keyed(Vec<(u32, Location)>),
    Unkeyed(Vec<Location>),
}

impl Rows {
    fn len(&self) -> usize {
        match self {
            Self::Keyed(rows) => rows.len(),
            Self::Unkeyed(rows) => rows.len(),
        }
    }
}

fn keyed_range(rows: &[(u32, Location)], lo: u64, hi: u64) -> &[(u32, Location)] {
    let Some((&(first, _), &(last, _))) = rows.first().zip(rows.last()) else {
        return rows;
    };
    let first = u64::from(first);
    if u64::from(last) - first + 1 == rows.len() as u64 {
        let from = lo.saturating_sub(first).min(rows.len() as u64) as usize;
        let end = hi
            .saturating_add(1)
            .saturating_sub(first)
            .min(rows.len() as u64) as usize;
        return &rows[from..end.max(from)];
    }
    let tail = &rows[rows.partition_point(|r| u64::from(r.0) < lo)..];
    &tail[..tail.partition_point(|r| u64::from(r.0) <= hi)]
}

/// Indexed DB2 binary. Field values are decoded only when requested.
#[derive(Debug)]
pub struct Db2 {
    bytes: Bytes,
    meta: Metadata,
    fields: Vec<Storage>,
    rows: Rows,
    copy_ids: Vec<u32>,
    has_relations: bool,
    sections: Vec<SectionData>,
    sparse: bool,
}

/// Parse WDC metadata and index physical and copy-row locations.
pub fn parse(bytes: Bytes) -> Result<Db2> {
    parse_available(bytes, &[])
}

/// Index DB2 while retaining explicit BLTE missing-key ranges as section gaps.
pub fn parse_available(bytes: Bytes, unavailable: &[crate::blte::Gap]) -> Result<Db2> {
    let mut input = Cursor::new(&bytes);
    let version = match input.take(4)? {
        b"WDC3" => 3,
        b"WDC4" => 4,
        b"WDC5" => {
            input.take(132)?;
            5
        }
        _ => return Err(Error::Unsupported("WDC signature")),
    };
    let h = input.take(68)?;
    let word = |at| u32(h, at).map(|n| n as usize);
    let (row_count, field_count, stride) = (word(0)?, word(4)?, word(8)?);
    let flags = u16(h, 36)?;
    let identity = usize::from(u16(h, 38)?);
    let (total_fields, storage_bytes, common_bytes, palette_bytes, section_count) =
        (word(40)?, word(52)?, word(56)?, word(60)?, word(64)?);
    if row_count > MAX_ROWS
        || total_fields > 4096
        || field_count > total_fields
        || section_count > 65536
        || !storage_bytes.is_multiple_of(24)
        || storage_bytes / 24 > total_fields
    {
        return Err(Error::Invalid("WDC header counts"));
    }
    let sparse = flags & 1 != 0;
    if !sparse && row_count > 0 && stride == 0 {
        return Err(Error::Invalid("WDC record stride"));
    }
    let header_sections = input.take(product(section_count, 40)?)?;
    let mut sections = Vec::with_capacity(section_count);
    let mut total_rows = 0_u64;
    let mut total_copies = 0_u64;
    for h in header_sections.as_chunks::<40>().0 {
        let word = |at| u32(h, at).map(|n| n as usize);
        let section = Section {
            key: u64(h, 0)?,
            start: word(8)?,
            rows: word(12)?,
            string_bytes: word(16)?,
            sparse_end: word(20)?,
            id_bytes: word(24)?,
            relation_bytes: word(28)?,
            sparse_count: word(32)?,
            copies: word(36)?,
            encrypted_ids: Vec::new(),
        };
        total_rows += section.rows as u64;
        total_copies += section.copies as u64;
        if total_rows + total_copies > MAX_ROWS as u64 {
            return Err(Error::Limit("WDC rows"));
        }
        sections.push(section);
    }
    if total_rows != row_count as u64 {
        return Err(Error::Invalid("WDC section row count"));
    }
    let placements = input.take(product(total_fields, 4)?)?;
    let storage = input.take(storage_bytes)?;
    let palette_start = input.pos;
    input.take(palette_bytes)?;
    let common_start = input.pos;
    input.take(common_bytes)?;
    let mut palette_offset = palette_start;
    let mut common_offset = common_start;
    let mut fields = Vec::with_capacity(total_fields);
    for (i, placement) in placements.as_chunks::<4>().0.iter().enumerate() {
        let field = if let Some(s) = storage.as_chunks::<24>().0.get(i) {
            let (codec, size) = (u32(s, 8)?, u32(s, 4)? as usize);
            let extra = match codec {
                2 if size % 8 == 0 => {
                    let span = range(common_offset, size, input.pos)?;
                    common_offset = span.end;
                    bytes.slice(span)
                }
                3 | 4 if size % 4 == 0 => {
                    let span = range(palette_offset, size, common_start)?;
                    palette_offset = span.end;
                    bytes.slice(span)
                }
                0 | 1 | 5 if size == 0 => Bytes::new(),
                _ => return Err(Error::Unsupported("WDC field storage")),
            };
            Storage {
                offset: usize::from(u16(s, 0)?),
                bits: usize::from(u16(s, 2)?),
                codec,
                params: [u32(s, 12)?, u32(s, 16)?, u32(s, 20)?],
                extra,
                ..Storage::default()
            }
        } else {
            let bits = 32_i32 - i32::from(u16(placement, 0)? as i16);
            if bits < 0 {
                return Err(Error::Invalid("WDC field placement"));
            }
            Storage {
                offset: usize::from(u16(placement, 2)?) * 8,
                bits: bits as usize,
                ..Storage::default()
            }
        };
        fields.push(field);
    }
    if palette_offset != common_start || common_offset != input.pos {
        return Err(Error::Invalid("WDC auxiliary storage sizes"));
    }
    if version >= 4 {
        for section in sections.iter_mut().filter(|s| s.key != 0) {
            let n = u32(input.take(4)?, 0)? as usize;
            if n > MAX_ROWS {
                return Err(Error::Limit("WDC encrypted ID list"));
            }
            section.encrypted_ids = words(input.take(product(n, 4)?)?);
        }
    }
    for gap in unavailable {
        if gap.bytes.start < input.pos {
            return Err(Error::MissingKey(gap.key));
        }
        if gap.bytes.is_empty() || gap.bytes.end > bytes.len() {
            return Err(Error::Invalid("WDC unavailable range"));
        }
    }
    let meta = Metadata {
        version,
        table_hash: u32(h, 16)?,
        layout_hash: u32(h, 20)?,
        row_count,
        physical_row_count: row_count,
        copy_row_count: 0,
        field_count,
        stride,
        gap_summary: GapSummary::default(),
        gaps: Vec::new(),
    };
    // Bound the initial reservation by the available payload, even for truncated files.
    // Encrypted sections reserve space only after their records are readable.
    let readable_entries = sections
        .iter()
        .filter(|s| s.key == 0 && unavailable.is_empty())
        .map(|s| s.rows + s.copies)
        .sum::<usize>();
    let min_entry_size = if sparse { 8 } else { stride.clamp(1, 8) };
    let capacity = readable_entries.min((bytes.len() - input.pos) / min_entry_size);
    let mut db = Db2 {
        bytes: bytes.clone(),
        meta,
        fields,
        rows: Rows::Keyed(Vec::new()),
        copy_ids: Vec::new(),
        has_relations: word(48)? > 0 || sections.iter().any(|s| s.relation_bytes > 0),
        sections: Vec::with_capacity(section_count),
        sparse,
    };
    let mut index = Index {
        db: &mut db,
        previous_end: input.pos,
        ordinal: 0,
        copies: Vec::new(),
        capacity,
        sections_ordered: true,
        identity,
        unavailable,
        relation_by_id: version >= 4 && flags & 2 != 0,
    };
    for (number, section) in sections.iter_mut().enumerate() {
        if let Err(error) = index.add(number, section) {
            return Err(index.first_error(&sections, error));
        }
    }
    if !index.sections_ordered
        && let Rows::Keyed(rows) = &mut index.db.rows
        && let Err(error) = sort_unique(rows, "duplicate WDC ID")
    {
        return Err(index.first_error(&sections, error));
    }
    let physical_available = index.db.rows.len();
    index.db.copy_ids = resolve_copies(&mut index.db.rows, index.copies, &index.db.meta.gaps)?;
    db.meta.row_count = db.rows.len();
    db.meta.copy_row_count = db.rows.len().saturating_sub(physical_available);
    db.meta.gap_summary = GapSummary::from_gaps(&db.meta.gaps);
    Ok(db)
}

struct Index<'a> {
    db: &'a mut Db2,
    previous_end: usize,
    ordinal: usize,
    copies: Vec<(u32, CopySource)>,
    capacity: usize,
    sections_ordered: bool,
    identity: usize,
    relation_by_id: bool,
    unavailable: &'a [crate::blte::Gap],
}

impl Index<'_> {
    // Sorting defers cross-section duplicates. On malformed input, report the first
    // failure in file order: physical IDs precede the copy table in each section.
    fn first_error(&mut self, sections: &[Section], error: Error) -> Error {
        let mut physical = None;
        if let Rows::Keyed(rows) = &mut self.db.rows {
            rows.sort_unstable_by_key(|(id, row)| (*id, row.section));
            physical = rows
                .windows(2)
                .filter(|w| w[0].0 == w[1].0)
                .map(|w| w[1].1.section as usize)
                .min();
        }
        let copies = physical.map_or(self.copies.len(), |section| {
            sections[..section]
                .iter()
                .zip(&self.db.sections)
                .filter(|(_, data)| !data.unavailable)
                .map(|(s, _)| s.copies)
                .sum()
        });
        if let Err(duplicate) = sort_unique(&mut self.copies[..copies], "duplicate WDC copy ID") {
            duplicate
        } else if physical.is_some() {
            Error::Invalid("duplicate WDC ID")
        } else {
            error
        }
    }

    fn add(&mut self, number: usize, section: &mut Section) -> Result<()> {
        let bytes = &self.db.bytes;
        let sparse = self.db.sparse;
        let stride = self.db.meta.stride;
        if section.start < self.previous_end {
            return Err(Error::Invalid("WDC section order"));
        }
        let record_end = if sparse {
            if section.sparse_count != section.rows
                || section.string_bytes != 0
                || section.sparse_end < section.start
            {
                return Err(Error::Invalid("WDC sparse section"));
            }
            section.sparse_end
        } else {
            if section.sparse_count != 0 {
                return Err(Error::Invalid("WDC fixed section has sparse map"));
            }
            range(section.start, product(section.rows, stride)?, bytes.len())?.end
        };
        let strings = range(record_end, section.string_bytes, bytes.len())?;
        let mut aux = Cursor::new(&bytes[strings.end..]);
        let id_data = aux.take(section.id_bytes)?;
        let copy_data = aux.take(product(section.copies, 8)?)?;
        let offset_map = aux.take(product(section.sparse_count, 6)?)?;
        let id_size = product(section.sparse_count, 4)?;
        let (sparse_ids, relations) = if self.relation_by_id {
            (aux.take(id_size)?, aux.take(section.relation_bytes)?)
        } else {
            let relations = aux.take(section.relation_bytes)?;
            (aux.take(id_size)?, relations)
        };
        self.previous_end = strings.end + aux.pos;
        let missing_key = self
            .unavailable
            .iter()
            .find(|gap| gap.bytes.start < self.previous_end && section.start < gap.bytes.end)
            .map(|gap| gap.key);
        // Client-produced, already zeroed WDC data also identifies unavailable sections.
        let missing_key = missing_key.or_else(|| {
            (section.key != 0
                && section.start < self.previous_end
                && bytes[section.start..self.previous_end]
                    .iter()
                    .all(|&b| b == 0))
            .then_some(section.key)
        });
        let prev = self.db.sections.last().map_or(0, |s| s.string_end);
        let string_end = prev
            .checked_add(strings.len())
            .ok_or(Error::Invalid("WDC string size"))?;
        self.db.sections.push(SectionData {
            strings,
            string_end,
            unavailable: missing_key.is_some(),
            first_ordinal: self.ordinal,
            start: section.start,
            sparse_records: Vec::new(),
            parents: Vec::new(),
        });
        if let Some(key) = missing_key {
            self.db.meta.gaps.push(Gap {
                section: number,
                key,
                rows: section.rows,
                copies: section.copies,
                ids: std::mem::take(&mut section.encrypted_ids),
            });
            self.ordinal += section.rows;
            return Ok(());
        }
        if !id_data.is_empty() && id_data.len() != product(section.rows, 4)? {
            return Err(Error::Invalid("WDC ID list"));
        }
        if sparse && !id_data.is_empty() && id_data != sparse_ids {
            return Err(Error::Invalid("WDC sparse ID list differs from offset map"));
        }
        let listed = (if sparse { sparse_ids } else { id_data })
            .as_chunks::<4>()
            .0;
        let section_base = self.db.rows.len();
        let zero_list = !listed.is_empty() && listed.iter().all(|id| *id == [0; 4]);
        if section.rows > 1
            && zero_list
            && !relations.is_empty()
            && copy_data.is_empty()
            && !self.relation_by_id
            && matches!(&self.db.rows, Rows::Keyed(rows) if rows.is_empty())
        {
            self.db.rows = Rows::Unkeyed(Vec::with_capacity(self.capacity.max(section.rows)));
        }
        if matches!(self.db.rows, Rows::Unkeyed(_)) && section.rows > 0 && !zero_list {
            return Err(Error::Invalid("mixed keyed and unkeyed WDC rows"));
        }
        let data = &mut self.db.sections[number];
        let offsets = offset_map.as_chunks::<6>().0;
        data.sparse_records.reserve_exact(offsets.len());
        let mut add_extent = |entry: &[u8; 6]| -> Result<()> {
            let start = u32(entry, 0)? as usize;
            let len = usize::from(u16(entry, 4)?);
            if start < section.start || len == 0 {
                return Err(Error::Invalid("WDC sparse record"));
            }
            data.sparse_records.push(range(start, len, record_end)?);
            Ok(())
        };

        let location = |i: usize| Location {
            section: number as u32,
            ordinal: (self.ordinal + i) as u32,
        };
        match &mut self.db.rows {
            Rows::Unkeyed(rows) => {
                for entry in offsets {
                    add_extent(entry)?;
                }
                rows.extend((0..section.rows).map(location));
            }
            Rows::Keyed(rows) => {
                if rows.capacity() == 0 && section.rows > 0 {
                    rows.reserve_exact(self.capacity.max(section.rows));
                } else {
                    rows.reserve(section.rows);
                }
                let mut ordered = true;
                let mut last_id = 0;
                let mut push = |i, id| {
                    ordered &= i == 0 || last_id < id;
                    last_id = id;
                    rows.push((id, location(i)));
                };
                if !listed.is_empty() {
                    for (i, id) in listed.iter().enumerate() {
                        if sparse {
                            add_extent(&offsets[i])?;
                        }
                        push(i, u32::from_le_bytes(*id));
                    }
                } else if section.rows != 0 {
                    let store = self
                        .db
                        .fields
                        .get(self.identity)
                        .ok_or(Error::Invalid("WDC inline ID column"))?;
                    if store.codec == 2 {
                        return Err(Error::Invalid("WDC inline ID compression"));
                    }
                    let reader = store.reader(1, None)?;
                    let records = bytes[section.start..record_end].chunks_exact(stride);
                    if matches!(reader, NumberReader::Bits(32)) && store.offset.is_multiple_of(8) {
                        let at = store.offset / 8;
                        if at + 4 > stride {
                            return Err(Error::Invalid("WDC packed field extent"));
                        }
                        for (i, record) in records.enumerate() {
                            push(i, u32(record, at)?);
                        }
                    } else {
                        for (i, record) in records.enumerate() {
                            let id = u32::try_from(reader.get(record, store.offset, 0, 0)?)
                                .map_err(|_| Error::Invalid("WDC inline ID value"))?;
                            push(i, id);
                        }
                    }
                }
                let (prior, current) = rows.split_at_mut(section_base);
                if !ordered {
                    sort_unique(current, "duplicate WDC ID")?;
                }
                if let (Some(last), Some(first)) = (prior.last(), current.first()) {
                    self.sections_ordered &= last.0 < first.0;
                }
            }
        }
        // Sparse records may share an identical extent. The ordinal order is needed for reads.
        let mut extents = Cow::Borrowed(data.sparse_records.as_slice());
        if !extents.is_sorted_by_key(|span| span.start) {
            extents.to_mut().sort_by_key(|span| span.start);
        }
        if extents
            .windows(2)
            .any(|w| w[0].end > w[1].start && w[0] != w[1])
        {
            return Err(Error::Invalid("overlapping WDC sparse records"));
        }
        if !relations.is_empty() {
            let count = u32(relations, 0)? as usize;
            if product(count, 8)?.checked_add(12) != Some(relations.len()) {
                return Err(Error::Invalid("WDC relation count"));
            }
            if count != 0 {
                data.parents.resize(section.rows, None);
            }
            for rel in relations[12..].as_chunks::<8>().0 {
                let index = u32(rel, 4)?;
                let ordinal = match &self.db.rows {
                    Rows::Keyed(rows) if self.relation_by_id => {
                        let current = &rows[section_base..];
                        let found = current
                            .binary_search_by_key(&index, |r| r.0)
                            .map_err(|_| Error::Invalid("WDC relation row"))?;
                        current[found].1.ordinal as usize - self.ordinal
                    }
                    Rows::Keyed(_) if index as usize >= section.rows => {
                        return Err(Error::Invalid("WDC relation ordinal"));
                    }
                    _ => index as usize,
                };
                let slot = data
                    .parents
                    .get_mut(ordinal)
                    .ok_or(Error::Invalid("WDC relation row"))?;
                let parent = u32(rel, 0)?;
                if slot.replace(parent).is_some_and(|prior| prior != parent) {
                    return Err(Error::Invalid("conflicting WDC relation"));
                }
            }
        }
        self.copies.reserve(section.copies);
        for entry in copy_data.as_chunks::<8>().0 {
            self.copies
                .push((u32(entry, 0)?, CopySource::Id(u32(entry, 4)?)));
        }
        self.ordinal += section.rows;
        Ok(())
    }
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect()
}

fn sort_unique<T>(pairs: &mut [(u32, T)], duplicate: &'static str) -> Result<()> {
    pairs.sort_unstable_by_key(|r| r.0);
    if pairs.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err(Error::Invalid(duplicate));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum CopySource {
    Id(u32),
    Visiting,
    Resolved(Option<Location>),
}

fn resolve_copies(
    rows: &mut Rows,
    mut copies: Vec<(u32, CopySource)>,
    gaps: &[Gap],
) -> Result<Vec<u32>> {
    if copies.is_empty() {
        return Ok(Vec::new());
    }
    if !copies.is_sorted_by(|a, b| a.0 < b.0) {
        sort_unique(&mut copies, "duplicate WDC copy ID")?;
    }
    let Rows::Keyed(rows) = rows else {
        return Err(Error::Invalid("WDC copies require keyed rows"));
    };
    if copies
        .iter()
        .any(|(id, _)| rows.binary_search_by_key(id, |r| r.0).is_ok())
    {
        return Err(Error::Invalid("duplicate WDC copy target"));
    }
    let mut unavailable: Vec<_> = gaps
        .iter()
        .flat_map(|gap| gap.ids.iter().copied())
        .collect();
    unavailable.sort_unstable();
    let unknown_ids = gaps.iter().any(|gap| gap.ids.is_empty());
    let mut path = Vec::new();
    for i in 0..copies.len() {
        if matches!(copies[i].1, CopySource::Resolved(_)) {
            continue;
        }
        let mut id = copies[i].0;
        let source = loop {
            if let Ok(index) = rows.binary_search_by_key(&id, |r| r.0) {
                break Some(rows[index].1);
            }
            if unavailable.binary_search(&id).is_ok() {
                break None;
            }
            let Ok(index) = copies.binary_search_by_key(&id, |r| r.0) else {
                if unknown_ids {
                    break None;
                }
                return Err(Error::Invalid("WDC missing copy source"));
            };
            match copies[index].1 {
                CopySource::Resolved(row) => break row,
                CopySource::Visiting => return Err(Error::Invalid("cyclic WDC copy records")),
                CopySource::Id(next) => {
                    copies[index].1 = CopySource::Visiting;
                    path.push(index);
                    id = next;
                }
            }
        };
        copies[i].1 = CopySource::Resolved(source);
        for index in path.drain(..) {
            copies[index].1 = CopySource::Resolved(source);
        }
    }
    let copy_ids = copies.iter().map(|&(id, _)| id).collect();
    let physical = rows.len();
    rows.extend(copies.into_iter().filter_map(|(id, source)| match source {
        CopySource::Resolved(Some(location)) => Some((id, location)),
        _ => None,
    }));
    if physical > 0
        && rows
            .get(physical)
            .is_some_and(|first| first.0 < rows[physical - 1].0)
    {
        rows.sort_unstable_by_key(|r| r.0);
    }
    Ok(copy_ids)
}

#[derive(Clone)]
enum Cell<'a> {
    Null,
    Int(i64),
    Uint(u64),
    Float(f64),
    Text(Cow<'a, str>),
}

impl Cell<'_> {
    fn float(value: f64) -> Self {
        if value.is_finite() {
            Self::Float(value)
        } else {
            Self::Null
        }
    }

    fn matches(self, value: &Value) -> bool {
        match self {
            Self::Null => false,
            Self::Int(n) => value.as_i64() == Some(n),
            Self::Uint(n) => value.as_u64() == Some(n),
            Self::Float(n) => value.as_f64() == Some(n),
            Self::Text(text) => value.as_str() == Some(text.as_ref()),
        }
    }

    fn json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Int(v) => Value::from(v),
            Self::Uint(v) => Value::from(v),
            Self::Float(v) => Value::from(v),
            Self::Text(v) => Value::from(v),
        }
    }
}

enum Scalar {
    Int(Int64Builder),
    Uint(UInt64Builder),
    Float(Float64Builder),
    Text(StringBuilder),
}

impl Scalar {
    fn new(kind: Kind, capacity: usize) -> Self {
        match kind {
            Kind::Int => Self::Int(Int64Builder::with_capacity(capacity)),
            Kind::Uint => Self::Uint(UInt64Builder::with_capacity(capacity)),
            Kind::Float => Self::Float(Float64Builder::with_capacity(capacity)),
            Kind::String | Kind::Locstring => Self::Text(StringBuilder::with_capacity(capacity, 0)),
        }
    }

    fn push(&mut self, cell: Cell<'_>, budget: Option<&MemoryReservation>) -> Result<()> {
        match (self, cell) {
            (Self::Int(b), Cell::Int(v)) => b.append_value(v),
            (Self::Uint(b), Cell::Uint(v)) => b.append_value(v),
            (Self::Float(b), Cell::Float(v)) => b.append_value(v),
            (Self::Text(b), Cell::Text(v)) => append_text(b, &v, budget)?,
            (Self::Int(b), Cell::Null) => b.append_null(),
            (Self::Uint(b), Cell::Null) => b.append_null(),
            (Self::Float(b), Cell::Null) => b.append_null(),
            (Self::Text(b), Cell::Null) => b.append_null(),
            _ => return Err(Error::Invalid("Arrow cell type")),
        }
        Ok(())
    }

    fn finish(self) -> ArrayRef {
        match self {
            Self::Int(mut b) => Arc::new(b.finish()),
            Self::Uint(mut b) => Arc::new(b.finish()),
            Self::Float(mut b) => Arc::new(b.finish()),
            Self::Text(mut b) => Arc::new(b.finish()),
        }
    }
}

fn plain_strings<'a>(
    strings: impl ExactSizeIterator<Item = Result<&'a [u8]>>,
    budget: Option<&MemoryReservation>,
) -> Result<ArrayRef> {
    let rows = strings.len();
    charge(budget, (rows + 1) * 4)?;
    let mut offsets = Vec::with_capacity(rows + 1);
    offsets.push(0i32);
    let mut values = Vec::new();
    for raw in strings {
        let raw = raw?;
        let repaired;
        let bytes = if raw.is_ascii() {
            raw
        } else {
            repaired = String::from_utf8_lossy(raw);
            repaired.as_bytes()
        };
        let end = values.len() + bytes.len();
        offsets.push(i32::try_from(end).map_err(|_| Error::Limit("Arrow strings"))?);
        if end > values.capacity() {
            let next = end.max(values.capacity() * 2).max(8);
            charge(budget, next - values.capacity())?;
            values.reserve_exact(next - values.len());
        }
        values.extend_from_slice(bytes);
    }
    // SAFETY: each slice is independently valid UTF-8. Offsets start at zero
    // and record the checked end of each slice in the owned values buffer.
    let array = unsafe {
        StringArray::new_unchecked(OffsetBuffer::new(offsets.into()), values.into(), None)
    };
    Ok(Arc::new(array))
}

fn append_text(b: &mut StringBuilder, v: &str, budget: Option<&MemoryReservation>) -> Result<()> {
    if v.len() > i32::MAX as usize - b.values_slice().len() {
        return Err(Error::Limit("Arrow strings"));
    }
    let required = b.values_slice().len() + v.len();
    let capacity = b.values_capacity();
    if required > capacity {
        // Arrow 60's StringBuilder extends a Vec<u8> from a slice.
        let next = required.max(capacity * 2).max(8);
        charge(budget, next - capacity)?;
    }
    b.append_value(v);
    Ok(())
}

enum Row<'a> {
    Base(&'a Location),
    Patch(&'a Fields),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RowKey {
    Id(u64),
    Unkeyed(usize),
}

impl From<RowKey> for u64 {
    fn from(key: RowKey) -> Self {
        match key {
            RowKey::Id(id) => id,
            RowKey::Unkeyed(_) => 0,
        }
    }
}

/// DB2 data with a selected DBD definition and an optional effective overlay.
#[derive(Debug)]
pub struct Table {
    db: Db2,
    definition: Definition,
    inline: Vec<Option<usize>>,
    fixed_scalars: Vec<FixedScalar>,
    overlay: Overlay<Fields>,
    // Overlay owns the payloads. Its ordered keys let range scans seek to the first patch.
    overlay_ids: Box<[u64]>,
    effective_rows: usize,
    buffers: Arc<Mutex<Vec<MutableBuffer>>>,
}

#[derive(Debug, Clone, Copy)]
enum FixedScalar {
    Id,
    Uint(usize),
    Text(usize),
    Other,
}

impl FixedScalar {
    fn bind(field: &Field, store: Option<&Storage>) -> Self {
        if field.identity && field.kind == Kind::Uint {
            return Self::Id;
        }
        if let Some(s) = store
            && !field.identity
            && field.elements.is_none()
            && s.codec == 0
            && s.bits == 32
            && s.offset.is_multiple_of(8)
        {
            let at = s.offset / 8;
            match field.kind {
                Kind::Uint if field.bits == 32 => return Self::Uint(at),
                Kind::String | Kind::Locstring => return Self::Text(at),
                _ => {}
            }
        }
        Self::Other
    }
}

fn fixed_word(record: &[u8], at: usize) -> Result<u32> {
    record
        .get(at..)
        .and_then(|s| s.first_chunk::<4>())
        .copied()
        .map(u32::from_le_bytes)
        .ok_or(Error::Invalid("WDC packed field extent"))
}

const BATCH_ROWS: usize = 1024;
// Wide scans produce many equally sized primitive arrays. Retain only freed
// allocations, never decoded rows. A live RecordBatch exclusively owns its bytes.
const WORD_PAGE_BYTES: usize = BATCH_ROWS * 4 * size_of::<u64>();
const MAX_FREE_PAGES: usize = (8 << 20) / WORD_PAGE_BYTES;

struct WordBuffer {
    data: MutableBuffer,
    pool: Weak<Mutex<Vec<MutableBuffer>>>,
}

impl WordBuffer {
    fn take(rows: usize, pool: &Arc<Mutex<Vec<MutableBuffer>>>) -> Self {
        let (page, pool) = if rows == BATCH_ROWS {
            let free = pool.lock().ok().and_then(|mut pages| pages.pop());
            (free, Arc::downgrade(pool))
        } else {
            (None, Weak::new())
        };
        Self {
            data: page
                .unwrap_or_else(|| MutableBuffer::from_len_zeroed(rows * 4 * size_of::<u64>())),
            pool,
        }
    }
}

impl AsRef<[u8]> for WordBuffer {
    fn as_ref(&self) -> &[u8] {
        self.data.as_slice()
    }
}

impl Drop for WordBuffer {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade()
            && let Ok(mut buffers) = pool.lock()
            && buffers.len() < MAX_FREE_PAGES
        {
            buffers.push(std::mem::take(&mut self.data));
        }
    }
}

impl Db2 {
    /// File layout and partial-coverage evidence.
    pub fn metadata(&self) -> &Metadata {
        &self.meta
    }

    /// Bind the selected DBD layout to this file's physical fields.
    pub fn bind(self, definition: Definition) -> Result<Table> {
        definition.validate()?;
        let mut next = 0;
        let inline: Vec<_> = definition
            .fields
            .iter()
            .map(|f| {
                f.inline.then(|| {
                    let at = next;
                    next += 1;
                    at
                })
            })
            .collect();
        let noninline_relations = definition
            .fields
            .iter()
            .filter(|f| !f.inline && f.relation)
            .count();
        let sectionless_zero_width_relations = self.sections.is_empty()
            && self
                .fields
                .get(next..)
                .is_some_and(|tail| tail.iter().all(|f| f.bits == 0));
        let counts_relations = next + noninline_relations == self.meta.field_count
            && (self.has_relations || sectionless_zero_width_relations);
        if next != self.meta.field_count && next != self.fields.len() && !counts_relations {
            return Err(Error::Invalid("DBD and WDC field counts disagree"));
        }
        let fixed_scalars = if self.sparse {
            Vec::new()
        } else {
            definition
                .fields
                .iter()
                .zip(&inline)
                .map(|(f, i)| FixedScalar::bind(f, i.and_then(|n| self.fields.get(n))))
                .collect()
        };
        Ok(Table {
            fixed_scalars,
            effective_rows: self.rows.len(),
            buffers: Arc::default(),
            db: self,
            definition,
            inline,
            overlay: Overlay::default(),
            overlay_ids: Box::default(),
        })
    }

    fn record(&self, row: &Location) -> &[u8] {
        let section = &self.sections[row.section as usize];
        let i = row.ordinal as usize - section.first_ordinal;
        let span = if self.sparse {
            section.sparse_records[i].clone()
        } else {
            let stride = self.meta.stride;
            let start = section.start + i * stride;
            start..start + stride
        };
        &self.bytes[span]
    }

    fn text_bytes(&self, row: &Location, offset: usize, pointer: u64) -> Result<&[u8]> {
        if pointer == 0 {
            return Ok(&[]);
        }
        let row_start =
            (row.ordinal as i64 - self.meta.physical_row_count as i64) * self.meta.stride as i64;
        let target = row_start + offset as i64 + i64::from(pointer as i32);
        let target = usize::try_from(target).map_err(|_| Error::Invalid("WDC string pointer"))?;
        let index = self.sections.partition_point(|s| s.string_end <= target);
        let section = self
            .sections
            .get(index)
            .ok_or(Error::Invalid("WDC string pointer"))?;
        if section.unavailable {
            return Err(Error::MissingKey(
                self.meta
                    .gaps
                    .iter()
                    .find(|gap| gap.section == index)
                    .map_or(0, |gap| gap.key),
            ));
        }
        let start = section.strings.end - (section.string_end - target);
        cstr_bytes(&self.bytes[start..section.strings.end])
    }

    fn text(&self, row: &Location, offset: usize, pointer: u64) -> Result<Cow<'_, str>> {
        Ok(String::from_utf8_lossy(
            self.text_bytes(row, offset, pointer)?,
        ))
    }
}

impl Table {
    /// Install a resolved hotfix index for effective reads.
    pub fn set_overlay(&mut self, patches: Overlay<Fields>) {
        let mut count = self.db.rows.len();
        self.overlay_ids = patches
            .presence()
            .map(|(id, present)| {
                let replaced = match &self.db.rows {
                    Rows::Unkeyed(rows) if id == 0 => rows.len(),
                    _ => usize::from(self.location(id, false).is_some()),
                };
                count = count - replaced + usize::from(present);
                id
            })
            .collect();
        self.effective_rows = count;
        self.overlay = patches;
    }

    /// Selected fields and graph edges.
    pub fn definition(&self) -> &Definition {
        &self.definition
    }

    /// Source metadata, including unreadable sections.
    pub fn metadata(&self) -> &Metadata {
        &self.db.meta
    }

    /// Copy targets in ascending ID order, for feeds that visit physical rows first.
    pub fn copy_ids(&self) -> &[u32] {
        &self.db.copy_ids
    }

    /// Physical file order, followed by copy and hotfix-only rows in ID order.
    pub(crate) fn feed_order(&self, id: u32) -> (u8, u32) {
        if self.copy_ids().binary_search(&id).is_ok() {
            return (1, id);
        }
        if let Rows::Keyed(rows) = &self.db.rows
            && let Ok(index) = rows.binary_search_by_key(&id, |r| r.0)
        {
            return (0, rows[index].1.ordinal);
        }
        (2, id)
    }

    pub(crate) fn has_patch(&self, id: u32, effective: bool) -> bool {
        effective && self.overlay_ids.binary_search(&u64::from(id)).is_ok()
    }

    pub(crate) fn encrypted_key(&self, id: u32, effective: bool) -> Option<u64> {
        if self.has_patch(id, effective) {
            return None;
        }
        self.metadata()
            .gaps
            .iter()
            .find(|gap| gap.ids.contains(&id))
            .map(|gap| gap.key)
    }

    pub(crate) fn is_removed(&self, id: u32, effective: bool) -> bool {
        effective && matches!(self.overlay.get(id.into()), Some(None))
    }

    /// Exact readable row count, including logical copies and active patches.
    pub(crate) fn unfiltered_row_count(&self, effective: bool) -> usize {
        if effective {
            self.effective_rows
        } else {
            self.db.rows.len()
        }
    }

    /// Direct non-zero logical record IDs in scan order without JSON serialization.
    pub(crate) fn nonzero_record_ids(&self, effective: bool) -> Vec<u64> {
        self.selected(None, effective)
            .filter_map(|(id, _)| (id != 0).then_some(id))
            .collect()
    }

    /// Materialize only the projected columns for the selected logical IDs and limit.
    pub fn scan(&self, scan: &Scan, effective: bool) -> Result<(RecordBatch, ScanStats)> {
        self.scan_impl(scan, effective, false)
    }

    /// Materialize projected columns and include full per-section encrypted gap details.
    pub fn scan_with_gaps(&self, scan: &Scan, effective: bool) -> Result<(RecordBatch, ScanStats)> {
        self.scan_impl(scan, effective, true)
    }

    fn scan_impl(
        &self,
        scan: &Scan,
        effective: bool,
        include_gaps: bool,
    ) -> Result<(RecordBatch, ScanStats)> {
        let projection = scan.projection.as_deref();
        let schema = Arc::new(self.definition.arrow_schema(projection)?);
        let mut iter = self.selected(scan.ids.as_deref(), effective);
        let rows: Vec<_> = iter
            .by_ref()
            .take(scan.limit.unwrap_or(usize::MAX))
            .collect();
        let truncated = iter.next().is_some();
        let batch = self.batch(&rows, projection, schema, None)?;
        let stats = ScanStats {
            rows: rows.len(),
            cells: rows.len().saturating_mul(batch.num_columns()),
            truncated,
            gap_summary: self.db.meta.gap_summary.clone(),
            gaps: if include_gaps {
                self.db.meta.gaps.clone()
            } else {
                Vec::new()
            },
        };
        Ok((batch, stats))
    }

    pub(crate) fn batches(
        &self,
        scan: &Scan,
        ranges: &[(u64, u64)],
        effective: bool,
        batch_size: usize,
        budget: &MemoryReservation,
        emit: impl FnMut(RecordBatch, MemoryReservation) -> Result<()>,
    ) -> Result<()> {
        let projection = scan.projection.as_deref();
        let schema = Arc::new(self.definition.arrow_schema(projection)?);
        let rows = self.scan_rows(scan, ranges, effective);
        self.decode_batches(rows, projection, schema, batch_size, budget, emit)
    }

    fn scan_rows<'a>(
        &'a self,
        scan: &Scan,
        ranges: &'a [(u64, u64)],
        effective: bool,
    ) -> impl Iterator<Item = (u64, Row<'a>)> + 'a {
        let rows = if ranges.is_empty() {
            self.selected(scan.ids.as_deref(), effective)
        } else {
            Box::new(
                ranges
                    .iter()
                    .flat_map(move |&(lo, hi)| self.range_rows(lo, hi, effective)),
            )
        };
        rows.take(scan.limit.unwrap_or(usize::MAX))
    }

    fn decode_batches<'a>(
        &'a self,
        mut rows: impl Iterator<Item = (u64, Row<'a>)>,
        projection: Option<&[usize]>,
        schema: Arc<Schema>,
        batch_size: usize,
        budget: &MemoryReservation,
        mut emit: impl FnMut(RecordBatch, MemoryReservation) -> Result<()>,
    ) -> Result<()> {
        let mut batch =
            Vec::with_capacity(batch_size.min(rows.size_hint().1.unwrap_or(batch_size)));
        loop {
            batch.extend(rows.by_ref().take(batch_size));
            if batch.is_empty() {
                break;
            }
            let reservation = budget.new_empty();
            let decoded =
                self.batch(&batch, projection, Arc::clone(&schema), Some(&reservation))?;
            emit(decoded, reservation)?;
            batch.clear();
        }
        Ok(())
    }

    pub(crate) fn collect_batches(
        &self,
        scan: &Scan,
        ranges: &[(u64, u64)],
        effective: bool,
        schema: &Arc<Schema>,
        budget: &MemoryReservation,
        max_rows: usize,
    ) -> Result<Vec<RecordBatch>> {
        let projection = scan.projection.as_deref();
        if let Rows::Keyed(base) = &self.db.rows
            && (!effective || self.overlay_ids.is_empty())
            && let [(lo, hi)] = ranges
            && scan.ids.is_none()
        {
            let rows = keyed_range(base, *lo, *hi);
            let rows = &rows[..rows.len().min(scan.limit.unwrap_or(usize::MAX))];
            if rows.len() <= BATCH_ROWS && rows.len() <= max_rows && !self.db.sparse {
                if rows.is_empty() {
                    return Ok(Vec::new());
                }
                if let Some(batch) = self.fixed_range_batch(rows, projection, schema, budget)? {
                    return Ok(vec![batch]);
                }
            }
        }
        // Workers own disjoint output batches. Streamed reads keep their original
        // backpressure and only collected, wide base scans take this path.
        if let Rows::Keyed(base) = &self.db.rows
            && (!effective || self.overlay_ids.is_empty())
            && scan.ids.is_none()
            && ranges.is_empty()
            && schema.fields.len() >= 8
        {
            let n = base.len().min(scan.limit.unwrap_or(usize::MAX));
            if n >= 4 * BATCH_ROWS && n <= max_rows {
                let parallel = base[..n]
                    .par_chunks(BATCH_ROWS)
                    .map(|chunk| {
                        let rows: Vec<_> = chunk
                            .iter()
                            .map(|(id, loc)| (u64::from(*id), Row::Base(loc)))
                            .collect();
                        let work = budget.new_empty();
                        let batch =
                            self.batch(&rows, projection, Arc::clone(schema), Some(&work))?;
                        work.try_resize(batch.get_array_memory_size())?;
                        Ok((batch, work))
                    })
                    .collect::<Result<Vec<_>>>();
                // Serial decoding preserves the first error and precise budget
                // behavior when several scratch reservations cannot coexist.
                if let Ok(batches) = parallel {
                    return Ok(batches.into_iter().map(|(batch, _)| batch).collect());
                }
            }
        }
        let mut batches = Vec::new();
        let mut count = 0;
        self.decode_batches(
            self.scan_rows(scan, ranges, effective),
            projection,
            Arc::clone(schema),
            BATCH_ROWS,
            budget,
            |batch, work| {
                count += batch.num_rows();
                if count > max_rows {
                    return Err(Error::Limit("SQL result rows"));
                }
                drop(work);
                budget.try_grow(batch.get_array_memory_size())?;
                batches.push(batch);
                Ok(())
            },
        )?;
        Ok(batches)
    }

    fn fixed_range_batch(
        &self,
        rows: &[(u32, Location)],
        projection: Option<&[usize]>,
        schema: &Arc<Schema>,
        budget: &MemoryReservation,
    ) -> Result<Option<RecordBatch>> {
        if (0..schema.fields.len()).any(|out| {
            let i = projection.map_or(out, |p| p[out]);
            matches!(self.fixed_scalars[i], FixedScalar::Other)
        }) {
            return Ok(None);
        }
        let work = budget.new_empty();
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(schema.fields.len());
        for out in 0..schema.fields.len() {
            let i = projection.map_or(out, |p| p[out]);
            let scalar = self.fixed_scalars[i];
            let at = match scalar {
                FixedScalar::Id => {
                    charge(Some(&work), rows.len() * 8)?;
                    columns.push(Arc::new(UInt64Array::from_iter_values(
                        rows.iter().map(|r| u64::from(r.0)),
                    )));
                    continue;
                }
                FixedScalar::Text(at) | FixedScalar::Uint(at) => at,
                FixedScalar::Other => return Ok(None),
            };
            let words = rows
                .iter()
                .map(|(_, loc)| Ok((loc, fixed_word(self.db.record(loc), at)?)));
            match scalar {
                FixedScalar::Text(_) => columns.push(plain_strings(
                    words.map(|r| {
                        let (loc, pointer) = r?;
                        self.db.text_bytes(loc, at, u64::from(pointer))
                    }),
                    Some(&work),
                )?),
                FixedScalar::Uint(_) => {
                    charge(Some(&work), rows.len() * 8)?;
                    let values = words
                        .map(|v| v.map(|(_, n)| u64::from(n)))
                        .collect::<Result<Vec<_>>>()?;
                    columns.push(Arc::new(UInt64Array::from(values)));
                }
                _ => return Ok(None),
            }
        }
        let batch = RecordBatch::try_new(Arc::clone(schema), columns)?;
        work.try_resize(batch.get_array_memory_size())?;
        Ok(Some(batch))
    }

    fn batch(
        &self,
        rows: &[(u64, Row<'_>)],
        projection: Option<&[usize]>,
        schema: Arc<Schema>,
        budget: Option<&MemoryReservation>,
    ) -> Result<RecordBatch> {
        // Decode in physical order. Each row's slice starts just after its last
        // inline string; intervening numeric offsets are shared across the batch.
        let mut order: Vec<_> = (0..schema.fields.len())
            .map(|output| (projection.map_or(output, |p| p[output]), output))
            .collect();
        order.sort_unstable();
        let mut remaining = order.as_slice();
        let mut arrays = Vec::with_capacity(order.len());
        let last_inline = remaining.iter().rev().find_map(|&(index, _)| {
            let f = &self.definition.fields[index];
            (f.inline && !f.identity).then_some(index)
        });
        let mut records = BatchRows::new(self, rows, budget, last_inline.is_some());
        let sparse_end = if self.db.sparse && records.base_count != 0 {
            last_inline.map_or(0, |last| last + 1)
        } else {
            0
        };
        let mut prefix = 0..sparse_end;
        let mut sparse_offset = 0_usize;
        while let Some(&(selected, _)) = remaining.first() {
            let index = prefix.next().unwrap_or(selected);
            let field = &self.definition.fields[index];
            if selected == index
                && records.base_count == rows.len()
                && let Some(group) = remaining.first_chunk::<4>()
                && remaining.get(4).is_none_or(|&(i, _)| i > index + 3)
                && let Some(at) = self.u32_group(index, group, sparse_offset)
            {
                let columns = records.four_u32_columns(at)?;
                arrays.extend(group.iter().zip(columns).map(|(&(_, out), col)| (out, col)));
                remaining = &remaining[4..];
                if index < sparse_end {
                    prefix.nth(2);
                    sparse_offset += 128;
                }
                continue;
            }
            let n = remaining.partition_point(|&(i, _)| i == index);
            let (outputs, rest) = remaining.split_at(n);
            remaining = rest;
            let store = self.inline[index].map(|i| &self.db.fields[i]);
            let sparse = store.filter(|_| index < sparse_end);
            let inline_string =
                sparse.is_some() && matches!(field.kind, Kind::String | Kind::Locstring);
            let reader = store
                .filter(|_| {
                    !outputs.is_empty()
                        && !inline_string
                        && !field.identity
                        && records.base_count != 0
                })
                .map(|store| InlineColumn::new(field, store, sparse.map(|_| sparse_offset)))
                .transpose()?;
            if let [(_, output)] = outputs
                && let Some(store) = sparse
                && inline_string
                && field.elements.is_none()
                && records.base_count == rows.len()
            {
                if store.codec != 0 || !sparse_offset.is_multiple_of(8) {
                    return Err(Error::Invalid("WDC sparse string storage"));
                }
                let strings = records.tails.iter_mut().map(|tail| {
                    let bytes = tail
                        .get(sparse_offset / 8..)
                        .ok_or(Error::Invalid("WDC sparse string offset"))?;
                    let end =
                        memchr::memchr(0, bytes).ok_or(Error::Invalid("WDC sparse string"))?;
                    *tail = &bytes[end + 1..];
                    Ok(&bytes[..end])
                });
                arrays.push((*output, plain_strings(strings, budget)?));
                sparse_offset = 0;
                continue;
            }
            if let [(_, output)] = outputs
                && let Some(reader) = &reader
                && matches!(field.kind, Kind::String | Kind::Locstring)
                && field.elements.is_none()
                && records.base_count == rows.len()
            {
                let at = reader.offset / 8;
                let strings = rows.iter().zip(&records.tails).map(|((_, row), tail)| {
                    let Row::Base(loc) = row else {
                        unreachable!("all rows are base records")
                    };
                    let raw = tail
                        .get(at..)
                        .and_then(|s| s.first_chunk::<4>())
                        .ok_or(Error::Invalid("WDC packed field extent"))?;
                    self.db
                        .text_bytes(loc, at, u64::from(u32::from_le_bytes(*raw)))
                });
                arrays.push((*output, plain_strings(strings, budget)?));
                continue;
            }
            if let [(_, output)] = outputs
                && let Some(array) = records.integer_array(field, reader.as_ref())?
            {
                arrays.push((*output, array));
                if let Some(store) = sparse {
                    sparse_offset = store.sparse_next(sparse_offset, field)?;
                }
                continue;
            }
            let mut columns = outputs
                .iter()
                .map(|_| BatchColumn::new(field, rows.len(), budget))
                .collect::<Result<Vec<_>>>()?;
            if let Some(store) = sparse
                && matches!(field.kind, Kind::String | Kind::Locstring)
            {
                records.sparse_strings(index, store, sparse_offset, &mut columns)?;
                sparse_offset = 0;
            } else {
                for column in &mut columns {
                    records.fill_column(index, reader.as_ref(), column)?;
                }
                if let Some(store) = sparse {
                    sparse_offset = store.sparse_next(sparse_offset, field)?;
                }
            }
            for ((_, output), column) in outputs.iter().zip(columns) {
                arrays.push((*output, column.finish(field)?));
            }
        }
        arrays.sort_unstable_by_key(|&(output, _)| output);
        Ok(RecordBatch::try_new_with_options(
            schema,
            arrays.into_iter().map(|(_, array)| array).collect(),
            &RecordBatchOptions::new().with_row_count(Some(rows.len())),
        )?)
    }

    // Adjacent plain words can share one bounds check and one visit to the
    // source record. Other projections and packed layouts use their own readers.
    fn u32_group(
        &self,
        start: usize,
        selected: &[(usize, usize); 4],
        sparse_bit: usize,
    ) -> Option<usize> {
        let first = &self.db.fields[self.inline[start]?];
        let bit = if self.db.sparse {
            sparse_bit
        } else {
            first.offset
        };
        if !bit.is_multiple_of(8) {
            return None;
        }
        for (lane, &(i, _)) in selected.iter().enumerate() {
            let f = &self.definition.fields[i];
            let store = &self.db.fields[self.inline[i]?];
            if i != start + lane
                || f.identity
                || f.kind != Kind::Uint
                || f.bits != 32
                || f.elements.is_some()
                || store.codec != 0
                || (!self.db.sparse && (store.bits != 32 || store.offset != bit + 32 * lane))
            {
                return None;
            }
        }
        Some(bit / 8)
    }

    fn selected<'a>(
        &'a self,
        ids: Option<&[u64]>,
        effective: bool,
    ) -> Box<dyn Iterator<Item = (u64, Row<'a>)> + 'a> {
        let base = match &self.db.rows {
            Rows::Keyed(base) => base,
            Rows::Unkeyed(rows) => {
                const UNKEYED_ROW_ID: u64 = 0;
                if let Some(ids) = ids {
                    let ids: BTreeSet<_> = ids.iter().copied().collect();
                    return Box::new(
                        ids.into_iter()
                            .flat_map(move |id| self.range_rows(id, id, effective)),
                    );
                }
                let replaced_by_patch = effective && self.overlay.get(UNKEYED_ROW_ID).is_some();
                let base = if replaced_by_patch {
                    &[]
                } else {
                    rows.as_slice()
                };
                let base = base.iter().map(|row| (UNKEYED_ROW_ID, Row::Base(row)));
                if !effective {
                    return Box::new(base);
                }
                let patches = self.overlay.merge_with(std::iter::empty(), Row::Patch);
                return Box::new(base.chain(patches));
            }
        };
        if let Some(ids) = ids {
            let ids: BTreeSet<_> = ids.iter().copied().collect();
            return Box::new(
                ids.into_iter()
                    .filter_map(move |id| self.location(id, effective).map(|row| (id, row))),
            );
        }
        let base = base
            .iter()
            .map(|(id, row)| (u64::from(*id), Row::Base(row)));
        if !effective {
            return Box::new(base);
        }
        Box::new(self.overlay.merge_with(base, Row::Patch))
    }

    fn location(&self, id: u64, effective: bool) -> Option<Row<'_>> {
        if effective && let Some(patch) = self.overlay.get(id) {
            return patch.map(Row::Patch);
        }
        match &self.db.rows {
            Rows::Keyed(rows) => {
                let key = u32::try_from(id).ok()?;
                let offset = key.checked_sub(rows.first()?.0)? as usize;
                let pair = rows.get(offset).filter(|r| r.0 == key).or_else(|| {
                    rows.binary_search_by_key(&key, |r| r.0)
                        .ok()
                        .map(|i| &rows[i])
                })?;
                Some(&pair.1)
            }
            Rows::Unkeyed(rows) if id == 0 => rows.first(),
            Rows::Unkeyed(_) => None,
        }
        .map(Row::Base)
    }

    fn range_rows(
        &self,
        lo: u64,
        hi: u64,
        effective: bool,
    ) -> Box<dyn Iterator<Item = (u64, Row<'_>)> + '_> {
        let base: Box<dyn Iterator<Item = _>> = match &self.db.rows {
            Rows::Keyed(rows) => Box::new(
                keyed_range(rows, lo, hi)
                    .iter()
                    .map(|(id, row)| (u64::from(*id), Row::Base(row))),
            ),
            Rows::Unkeyed(rows) if lo == 0 && (!effective || self.overlay.get(0).is_none()) => {
                Box::new(rows.iter().map(|row| (0, Row::Base(row))))
            }
            Rows::Unkeyed(_) => Box::new(std::iter::empty()),
        };
        if !effective || self.overlay_ids.is_empty() {
            return base;
        }
        let first = self.overlay_ids.partition_point(|&id| id < lo);
        let patches = &self.overlay_ids[first..];
        let mut patches = patches[..patches.partition_point(|&id| id <= hi)]
            .iter()
            .copied()
            .peekable();
        let mut base = base.peekable();
        Box::new(std::iter::from_fn(move || {
            loop {
                let Some(&patch) = patches.peek() else {
                    return base.next();
                };
                if let Some(&(id, _)) = base.peek() {
                    if id < patch {
                        return base.next();
                    }
                    if id == patch {
                        base.next();
                        continue;
                    }
                }
                patches.next();
                if let Some(Some(row)) = self.overlay.get(patch) {
                    return Some((patch, Row::Patch(row)));
                }
            }
        }))
    }

    fn cells(
        &self,
        id: u64,
        row: &Row<'_>,
        field_idx: usize,
        mut emit: impl FnMut(Cell<'_>) -> Result<()>,
    ) -> Result<bool> {
        let field = &self.definition.fields[field_idx];
        let count = field.elements.unwrap_or(1);
        if field.identity {
            emit(if field.kind == Kind::Int {
                Cell::Int(field.signed_id(id)?)
            } else {
                Cell::Uint(id)
            })?;
            return Ok(true);
        }
        if let Row::Patch(row) = row {
            let Some(value) = row.get(&field.name).filter(|v| !v.is_null()) else {
                return Ok(false);
            };
            if field.elements.is_some() {
                let array = value
                    .as_array()
                    .filter(|v| v.len() == count)
                    .ok_or(Error::Invalid("hotfix array cardinality"))?;
                for value in array {
                    emit(json_cell(value, field.kind)?)?;
                }
            } else {
                emit(json_cell(value, field.kind)?)?;
            }
            return Ok(true);
        }
        let Row::Base(row) = row else {
            return Ok(false);
        };
        let Some(index) = self.inline[field_idx] else {
            let section = &self.db.sections[row.section as usize];
            if let Some(&Some(value)) = section
                .parents
                .get(row.ordinal as usize - section.first_ordinal)
            {
                emit(numeric(field, u64::from(value), 32)?)?;
                return Ok(true);
            }
            return Ok(false);
        };
        let mut bytes = self.db.record(row);
        let record_id = u32::try_from(id).map_err(|_| Error::Invalid("WDC logical ID"))?;
        let mut offset = 0;
        if self.db.sparse {
            for (prior, inline) in self.definition.fields[..field_idx].iter().zip(&self.inline) {
                let Some(i) = *inline else { continue };
                let store = &self.db.fields[i];
                if matches!(prior.kind, Kind::String | Kind::Locstring) {
                    store.sparse_strings(
                        &mut bytes,
                        offset,
                        prior.elements.unwrap_or(1),
                        |_| Ok(()),
                    )?;
                    offset = 0;
                } else {
                    offset = store.sparse_next(offset, prior)?;
                }
            }
        }
        let store = &self.db.fields[index];
        if self.db.sparse && matches!(field.kind, Kind::String | Kind::Locstring) {
            store.sparse_strings(&mut bytes, offset, count, |s| {
                emit(Cell::Text(String::from_utf8_lossy(s)))
            })?;
        } else {
            let reader = InlineColumn::new(field, store, self.db.sparse.then_some(offset))?;
            reader.cells(&self.db, row, bytes, record_id, emit)?;
        }
        Ok(true)
    }

    fn json_row(&self, id: u64, row: &Row<'_>, projection: Option<&[usize]>) -> Result<Fields> {
        let mut values = Fields::new();
        let base = match row {
            Row::Base(loc) if !self.fixed_scalars.is_empty() => Some((loc, self.db.record(loc))),
            _ => None,
        };
        for (i, field) in self.definition.project(projection)?.enumerate() {
            let idx = projection.map_or(i, |p| p[i]);
            if let Some((loc, record)) = base {
                let value = match self.fixed_scalars[idx] {
                    FixedScalar::Id => Some(Value::from(id)),
                    FixedScalar::Uint(at) => Some(Value::from(fixed_word(record, at)?)),
                    FixedScalar::Text(at) => Some(Value::from(self.db.text(
                        loc,
                        at,
                        u64::from(fixed_word(record, at)?),
                    )?)),
                    FixedScalar::Other => None,
                };
                if let Some(value) = value {
                    values.insert(field.name.clone(), value);
                    continue;
                }
            }
            let mut value = Value::Null;
            if field.elements.is_some() {
                let mut items = Vec::new();
                if self.cells(id, row, idx, |c| {
                    items.push(c.json());
                    Ok(())
                })? {
                    value = Value::Array(items);
                }
            } else {
                self.cells(id, row, idx, |c| {
                    value = c.json();
                    Ok(())
                })?;
            }
            values.insert(field.name.clone(), value);
        }
        Ok(values)
    }

    /// Return a typed row by logical ID.
    pub fn row(&self, id: u64, effective: bool) -> Result<Option<Fields>> {
        self.location(id, effective)
            .map(|row| self.json_row(id, &row, None))
            .transpose()
    }

    fn row_key(&self, id: u64, row: &Row<'_>) -> RowKey {
        match (&self.db.rows, row) {
            (Rows::Unkeyed(_), Row::Base(location)) => RowKey::Unkeyed(location.ordinal as usize),
            _ => RowKey::Id(id),
        }
    }

    pub(crate) fn rows_by_id(
        &self,
        id: u64,
        limit: usize,
        effective: bool,
    ) -> Result<Vec<(RowKey, Fields)>> {
        if matches!(self.db.rows, Rows::Keyed(_)) {
            if limit != 0
                && let Some(row) = self.location(id, effective)
            {
                return Ok(vec![(RowKey::Id(id), self.json_row(id, &row, None)?)]);
            }
            return Ok(Vec::new());
        }
        self.selected(Some(&[id]), effective)
            .take(limit)
            .map(|(id, row)| Ok((self.row_key(id, &row), self.json_row(id, &row, None)?)))
            .collect()
    }

    /// Return schema metadata and at most two decoded rows.
    pub fn inspect(&self, effective: bool) -> Result<Inspection> {
        let sample = self
            .selected(None, effective)
            .take(2)
            .map(|(id, row)| self.json_row(id, &row, None))
            .collect::<Result<_>>()?;
        Ok(Inspection {
            definition: self.definition.clone(),
            metadata: self.db.meta.clone(),
            sample,
        })
    }

    /// Find exact scalar or array-element matches in a single column.
    pub fn foreign_key(
        &self,
        column: &str,
        value: &Value,
        limit: usize,
        effective: bool,
    ) -> Result<Vec<(u64, Fields)>> {
        self.foreign_key_rows(column, value, limit, effective)
    }

    pub(crate) fn foreign_key_rows<K: From<RowKey>>(
        &self,
        column: &str,
        value: &Value,
        limit: usize,
        effective: bool,
    ) -> Result<Vec<(K, Fields)>> {
        let index = self
            .definition
            .column(column)
            .ok_or_else(|| Error::Missing(format!("DBD column {column}")))?;
        self.find(&[index], limit, effective, |cell| cell.matches(value))
    }

    /// Search the string fields in physical order for a case-insensitive substring.
    pub fn search(&self, query: &str, limit: usize, effective: bool) -> Result<Vec<(u64, Fields)>> {
        self.search_rows(query, limit, effective)
    }

    pub(crate) fn search_rows<K: From<RowKey>>(
        &self,
        query: &str,
        limit: usize,
        effective: bool,
    ) -> Result<Vec<(K, Fields)>> {
        let q = query.to_lowercase();
        let text: Vec<_> = self
            .definition
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| matches!(f.kind, Kind::String | Kind::Locstring).then_some(i))
            .collect();
        self.find(
            &text,
            limit,
            effective,
            |cell| matches!(cell, Cell::Text(value) if value.to_lowercase().contains(&q)),
        )
    }

    fn find<K: From<RowKey>>(
        &self,
        columns: &[usize],
        limit: usize,
        effective: bool,
        mut test: impl FnMut(Cell<'_>) -> bool,
    ) -> Result<Vec<(K, Fields)>> {
        let mut output = Vec::new();
        for (id, row) in self.selected(None, effective) {
            if output.len() == limit {
                break;
            }
            for &column in columns {
                let mut found = false;
                self.cells(id, &row, column, |c| {
                    found |= test(c);
                    Ok(())
                })?;
                if found {
                    output.push((
                        self.row_key(id, &row).into(),
                        self.json_row(id, &row, None)?,
                    ));
                    break;
                }
            }
        }
        Ok(output)
    }

    /// Stream a begin frame, projected row records, and a terminal end frame.
    pub fn write_jsonl(
        &self,
        mut writer: impl Write,
        scan: &Scan,
        effective: bool,
    ) -> Result<ScanStats> {
        let mut stats = ScanStats {
            gap_summary: self.db.meta.gap_summary.clone(),
            ..ScanStats::default()
        };
        let projection = scan.projection.as_deref();
        let columns: Vec<_> = self
            .definition
            .project(projection)?
            .map(|f| &f.name)
            .collect();
        frame(
            &mut writer,
            &serde_json::json!({"type":"begin","schema":"lycheedev.result.v2","columns":columns}),
        )?;
        let max = scan.limit.unwrap_or(usize::MAX);
        let mut rows = self.selected(scan.ids.as_deref(), effective);
        for (id, row) in rows.by_ref().take(max) {
            let record = self.json_row(id, &row, projection)?;
            frame(
                &mut writer,
                &serde_json::json!({"type":"record","id":id,"result":record}),
            )?;
            stats.rows += 1;
            stats.cells += columns.len();
        }
        let truncated = rows.next().is_some();
        stats.truncated = truncated;
        let mut end = serde_json::json!({
            "records": stats.rows,
            "truncated": truncated,
        });
        if !stats.gap_summary.is_empty() {
            end["gap_summary"] = serde_json::to_value(&stats.gap_summary)?;
        }
        let envelope = lychee_core::Envelope::success("data db2 stream", end);
        frame(
            &mut writer,
            &serde_json::json!({"type":"end","envelope":envelope}),
        )?;
        writer.flush()?;
        Ok(stats)
    }
}

struct BatchRows<'a> {
    table: &'a Table,
    rows: &'a [(u64, Row<'a>)],
    budget: Option<&'a MemoryReservation>,
    tails: Vec<&'a [u8]>,
    base_count: usize,
}

impl<'a> BatchRows<'a> {
    fn four_u32_columns(&self, at: usize) -> Result<[ArrayRef; 4]> {
        let n = self.tails.len();
        charge(self.budget, n * 4 * 8)?;
        if n == 0 {
            return Ok(std::array::from_fn(|_| {
                Arc::new(UInt64Array::from(Vec::<u64>::new())) as ArrayRef
            }));
        }
        let mut page = WordBuffer::take(n, &self.table.buffers);
        let values = page.data.typed_data_mut::<u64>();
        let (a, rest) = values.split_at_mut(n);
        let (b, rest) = rest.split_at_mut(n);
        let (c, d) = rest.split_at_mut(n);
        for ((((a, b), c), d), tail) in a.iter_mut().zip(b).zip(c).zip(d).zip(&self.tails) {
            let words = tail
                .get(at..)
                .and_then(|bytes| bytes.first_chunk::<16>())
                .ok_or(Error::Invalid("WDC packed field extent"))?
                .as_chunks::<4>()
                .0;
            *a = u64::from(u32::from_le_bytes(words[0]));
            *b = u64::from(u32::from_le_bytes(words[1]));
            *c = u64::from(u32::from_le_bytes(words[2]));
            *d = u64::from(u32::from_le_bytes(words[3]));
        }
        let bytes = Bytes::from_owner(page);
        Ok(std::array::from_fn(|column| {
            let start = column * n * 8;
            let buf = Buffer::from(bytes.slice(start..start + n * 8));
            Arc::new(UInt64Array::new(ScalarBuffer::new(buf, 0, n), None)) as ArrayRef
        }))
    }

    fn new(
        table: &'a Table,
        rows: &'a [(u64, Row<'a>)],
        budget: Option<&'a MemoryReservation>,
        inline: bool,
    ) -> Self {
        let mut base_count = 0;
        let tails = if inline {
            rows.iter()
                .map(|(_, row)| match row {
                    Row::Base(row) => {
                        base_count += 1;
                        table.db.record(row)
                    }
                    Row::Patch(_) => &[],
                })
                .collect()
        } else {
            Vec::new()
        };
        Self {
            table,
            rows,
            budget,
            tails,
            base_count,
        }
    }

    fn sparse_strings(
        &mut self,
        index: usize,
        store: &Storage,
        offset: usize,
        columns: &mut [BatchColumn],
    ) -> Result<()> {
        let count = self.table.definition.fields[index].elements.unwrap_or(1);
        if columns.is_empty() {
            for ((_, row), tail) in self.rows.iter().zip(&mut self.tails) {
                if matches!(row, Row::Base(_)) {
                    store.sparse_strings(tail, offset, count, |_| Ok(()))?;
                }
            }
            return Ok(());
        }
        for ((id, row), tail) in self.rows.iter().zip(&mut self.tails) {
            match row {
                Row::Base(_) => {
                    store.sparse_strings(tail, offset, count, |raw| {
                        let text = String::from_utf8_lossy(raw);
                        for col in &mut *columns {
                            col.scalar
                                .push(Cell::Text(Cow::Borrowed(&text)), self.budget)?;
                        }
                        Ok(())
                    })?;
                    for col in &mut *columns {
                        col.end(true, self.budget)?;
                    }
                }
                Row::Patch(_) => {
                    for col in &mut *columns {
                        let present = self
                            .table
                            .cells(*id, row, index, |c| col.scalar.push(c, self.budget))?;
                        col.end(present, self.budget)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn integer_array(
        &self,
        field: &Field,
        reader: Option<&InlineColumn<'_>>,
    ) -> Result<Option<ArrayRef>> {
        if field.elements.is_some() || !matches!(field.kind, Kind::Uint | Kind::Int) {
            return Ok(None);
        }
        let rows = self.rows.len();
        if field.identity {
            charge(self.budget, rows * 8)?;
            return Ok(Some(if field.kind == Kind::Uint {
                Arc::new(UInt64Array::from_iter_values(
                    self.rows.iter().map(|(id, _)| *id),
                ))
            } else {
                let mut ids = Vec::with_capacity(rows);
                for (id, _) in self.rows {
                    ids.push(field.signed_id(*id)?);
                }
                Arc::new(Int64Array::from(ids))
            }));
        }
        let Some(reader) = reader else {
            return Ok(None);
        };
        let NumberReader::Bits(width @ (8 | 16 | 32 | 64)) = reader.numbers else {
            return Ok(None);
        };
        if self.base_count != rows || !reader.offset.is_multiple_of(8) {
            return Ok(None);
        }
        charge(self.budget, rows * 8)?;
        let at = reader.offset / 8;
        let bits = usize::from(field.bits);
        let array: ArrayRef = if field.kind == Kind::Uint {
            let mask = u64::MAX >> (64 - bits);
            let mut values = Vec::with_capacity(rows);
            aligned_values(&self.tails, at, width, |raw| values.push(raw & mask))?;
            Arc::new(UInt64Array::from(values))
        } else {
            let sign_bits = reader.value_bits.min(bits).max(1);
            let mut signed = Vec::with_capacity(rows);
            aligned_values(&self.tails, at, width, |raw| {
                signed.push(sign_extend(raw, sign_bits))
            })?;
            Arc::new(Int64Array::from(signed))
        };
        Ok(Some(array))
    }

    fn fill_column(
        &self,
        index: usize,
        reader: Option<&InlineColumn<'_>>,
        column: &mut BatchColumn,
    ) -> Result<()> {
        if let Some(reader) = reader
            && column.list.is_none()
            && self.base_count == self.rows.len()
        {
            if let Scalar::Text(builder) = &mut column.scalar {
                // InlineColumn already validated the fixed 32-bit string pointer.
                let at = reader.offset / 8;
                for ((_, row), tail) in self.rows.iter().zip(&self.tails) {
                    let Row::Base(loc) = row else {
                        unreachable!("all rows are base records")
                    };
                    let raw = tail
                        .get(at..)
                        .and_then(|s| s.first_chunk::<4>())
                        .ok_or(Error::Invalid("WDC packed field extent"))?;
                    let value = self
                        .table
                        .db
                        .text(loc, at, u64::from(u32::from_le_bytes(*raw)))?;
                    append_text(builder, &value, self.budget)?;
                }
                return Ok(());
            }
            if reader.fill_aligned_float(column, self)? {
                return Ok(());
            }
        }
        for (i, (id, row)) in self.rows.iter().enumerate() {
            let present = match (reader, row) {
                (Some(reader), Row::Base(location)) => {
                    // Physical rows have u32 keys, including logical copies.
                    reader.cells(&self.table.db, location, self.tails[i], *id as u32, |c| {
                        column.scalar.push(c, self.budget)
                    })?;
                    true
                }
                _ => self
                    .table
                    .cells(*id, row, index, |c| column.scalar.push(c, self.budget))?,
            };
            column.end(present, self.budget)?;
        }
        Ok(())
    }
}

struct BatchColumn {
    scalar: Scalar,
    list: Option<(Vec<i32>, NullBufferBuilder, i32)>,
}

impl BatchColumn {
    fn new(field: &Field, rows: usize, budget: Option<&MemoryReservation>) -> Result<Self> {
        let elements = product(rows, field.elements.unwrap_or(1))?;
        if field.elements.is_some() && elements > i32::MAX as usize {
            return Err(Error::Limit("Arrow list elements"));
        }
        let bytes = if matches!(field.kind, Kind::String | Kind::Locstring) {
            product(elements + 1, 4)?
        } else {
            product(elements, 8)?
        };
        charge(budget, bytes.next_multiple_of(64))?;
        charge(budget, validity_bytes(elements))?;
        let list = if let Some(count) = field.elements {
            charge(
                budget,
                product(rows + 1, 4)?.next_multiple_of(64) + validity_bytes(rows),
            )?;
            let mut offsets = Vec::with_capacity(rows + 1);
            offsets.push(0);
            Some((offsets, NullBufferBuilder::new(rows), count as i32))
        } else {
            None
        };
        Ok(Self {
            scalar: Scalar::new(field.kind, elements),
            list,
        })
    }

    fn end(&mut self, present: bool, budget: Option<&MemoryReservation>) -> Result<()> {
        if let Some((offsets, valid, count)) = &mut self.list {
            let previous = offsets.last().copied().unwrap_or(0);
            offsets.push(if present { previous + *count } else { previous });
            valid.append(present);
        } else if !present {
            self.scalar.push(Cell::Null, budget)?;
        }
        Ok(())
    }

    fn finish(self, field: &Field) -> Result<ArrayRef> {
        let values = self.scalar.finish();
        if let Some((offsets, mut valid, _)) = self.list {
            Ok(Arc::new(ListArray::try_new(
                Arc::new(ArrowField::new("item", field.scalar_type(), true)),
                OffsetBuffer::new(offsets.into()),
                values,
                valid.finish(),
            )?))
        } else {
            Ok(values)
        }
    }
}

struct InlineColumn<'a> {
    field: &'a Field,
    numbers: NumberReader<'a>,
    offset: usize,
    value_bits: usize,
}

impl<'a> InlineColumn<'a> {
    fn new(field: &'a Field, store: &'a Storage, sparse_offset: Option<usize>) -> Result<Self> {
        let offset = sparse_offset.unwrap_or(store.offset);
        let numbers = store.reader(
            field.elements.unwrap_or(1),
            sparse_offset.map(|_| usize::from(field.bits)),
        )?;
        if matches!(field.kind, Kind::Locstring | Kind::String)
            && (store.codec != 0 || numbers.width() != 32 || !offset.is_multiple_of(8))
        {
            return Err(Error::Unsupported("WDC string field storage"));
        }
        let value_bits = if store.codec == 1 {
            usize::from(field.bits)
        } else {
            numbers.width()
        };
        Ok(Self {
            field,
            numbers,
            offset,
            value_bits,
        })
    }

    fn cells(
        &self,
        db: &Db2,
        location: &Location,
        bytes: &[u8],
        id: u32,
        mut emit: impl FnMut(Cell<'_>) -> Result<()>,
    ) -> Result<()> {
        for element in 0..self.field.elements.unwrap_or(1) {
            let raw = self.numbers.get(bytes, self.offset, id, element)?;
            let value = if matches!(self.field.kind, Kind::String | Kind::Locstring) {
                Cell::Text(db.text(location, self.offset / 8 + element * 4, raw)?)
            } else {
                numeric(self.field, raw, self.value_bits)?
            };
            emit(value)?;
        }
        Ok(())
    }

    fn fill_aligned_float(&self, column: &mut BatchColumn, rows: &BatchRows<'_>) -> Result<bool> {
        let NumberReader::Bits(width @ (8 | 16 | 32 | 64)) = self.numbers else {
            return Ok(false);
        };
        if !self.offset.is_multiple_of(8) {
            return Ok(false);
        }
        let at = self.offset / 8;
        let Scalar::Float(b) = &mut column.scalar else {
            return Ok(false);
        };
        aligned_values(&rows.tails, at, width, |raw| {
            let value = f64::from(f32::from_bits(raw as u32));
            b.append_option(value.is_finite().then_some(value));
        })?;
        Ok(true)
    }
}

fn aligned_values(
    rows: &[&[u8]],
    at: usize,
    width: usize,
    mut append: impl FnMut(u64),
) -> Result<()> {
    fn words<const N: usize>(
        rows: &[&[u8]],
        at: usize,
        mut append: impl FnMut([u8; N]),
    ) -> Result<()> {
        for row in rows {
            let bytes = row
                .get(at..)
                .and_then(|tail| tail.first_chunk::<N>())
                .ok_or(Error::Invalid("WDC packed field extent"))?;
            append(*bytes);
        }
        Ok(())
    }
    match width {
        8 => words(rows, at, |v: [u8; 1]| append(u64::from(v[0]))),
        16 => words(rows, at, |v| append(u64::from(u16::from_le_bytes(v)))),
        32 => words(rows, at, |v| append(u64::from(u32::from_le_bytes(v)))),
        64 => words(rows, at, |v| append(u64::from_le_bytes(v))),
        _ => unreachable!("aligned scalar width"),
    }
}

fn charge(budget: Option<&MemoryReservation>, bytes: usize) -> Result<()> {
    if let Some(reservation) = budget {
        reservation
            .try_grow(bytes)
            .map_err(|_| Error::Limit("Arrow batch bytes"))?;
    }
    Ok(())
}

fn validity_bytes(elements: usize) -> usize {
    // Arrow's MutableBuffer rounds the bitmap allocation to 64-byte multiples.
    elements.div_ceil(8).next_multiple_of(64)
}

fn frame(writer: &mut impl Write, value: &Value) -> Result<()> {
    serde_json::to_writer(&mut *writer, value)?;
    writer.write_all(b"\n")?;
    Ok(())
}

fn numeric(field: &Field, raw: u64, bits: usize) -> Result<Cell<'static>> {
    Ok(match field.kind {
        Kind::Int => {
            let width = bits.min(usize::from(field.bits)).max(1);
            Cell::Int(sign_extend(raw, width))
        }
        Kind::Uint => {
            let bits = usize::from(field.bits);
            Cell::Uint(raw & (u64::MAX >> (64 - bits)))
        }
        Kind::Float => Cell::float(f64::from(f32::from_bits(raw as u32))),
        Kind::String | Kind::Locstring => return Err(Error::Invalid("numeric WDC field kind")),
    })
}

fn json_cell(value: &Value, kind: Kind) -> Result<Cell<'_>> {
    if value.is_null() {
        return Ok(Cell::Null);
    }
    let cell = match kind {
        Kind::Int => value
            .as_i64()
            .or_else(|| value.as_str()?.parse().ok())
            .map(Cell::Int),
        Kind::Uint => value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .map(Cell::Uint),
        Kind::Float => value
            .as_f64()
            .or_else(|| value.as_str()?.parse().ok())
            .map(Cell::float),
        Kind::String | Kind::Locstring => value.as_str().map(|s| Cell::Text(Cow::Borrowed(s))),
    };
    cell.ok_or(Error::Invalid("hotfix cell type"))
}

/// Inspection output includes a bounded sample and missing-section evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Inspection {
    pub definition: Definition,
    pub metadata: Metadata,
    pub sample: Vec<Fields>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotfix::Patch;
    use arrow::array::{Array, Float64Array, StringArray, UInt64Array};

    // Two fixed WDC4 sections with inline IDs and a relationship for each physical row.
    fn sectioned(ids: [u32; 4], copies: &[(u32, u32)], relation_by_id: bool) -> Bytes {
        fn put(raw: &mut [u8], at: usize, n: u32) {
            raw[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        let mut raw = vec![0; 72 + 2 * 40 + 4];
        raw[..4].copy_from_slice(b"WDC4");
        for (at, n) in [(4, 4), (8, 1), (12, 4), (44, 1), (68, 2)] {
            put(&mut raw, at, n);
        }
        put(&mut raw, 40, if relation_by_id { 2 } else { 0 });
        for (section, pair) in ids.as_chunks::<2>().0.iter().enumerate() {
            let header = 72 + section * 40;
            let start = raw.len() as u32;
            put(&mut raw, header + 8, start);
            put(&mut raw, header + 12, 2);
            put(&mut raw, header + 28, 28);
            raw.extend(pair.iter().flat_map(|id| id.to_le_bytes()));
            if section == 0 {
                put(&mut raw, header + 36, copies.len() as u32);
                for &(dst, src) in copies {
                    raw.extend(dst.to_le_bytes());
                    raw.extend(src.to_le_bytes());
                }
            }
            raw.extend([2u32, 0, 0].into_iter().flat_map(u32::to_le_bytes));
            for (i, &id) in pair.iter().enumerate() {
                raw.extend((10 + section as u32 * 2 + i as u32).to_le_bytes());
                raw.extend((if relation_by_id { id } else { i as u32 }).to_le_bytes());
            }
        }
        raw.into()
    }

    #[test]
    fn interleaved_sections_and_copy_chains_keep_physical_parents() {
        for by_id in [false, true] {
            let db = parse(sectioned([9, 1, 7, 3], &[(8, 2), (2, 3), (0, 8)], by_id)).unwrap();
            assert_eq!(
                (db.metadata().row_count, db.metadata().copy_row_count),
                (7, 3)
            );
            let def = crate::dbd::parse("COLUMNS\nuint ID\nuint Parent\nLAYOUT 00000000\n$id$ID<u32>\n$noninline,relation$Parent<u32>")
                .unwrap().variants.remove(0).definition;
            let table = db.bind(def).unwrap();
            let result: Vec<_> = table
                .range_rows(0, u64::MAX, false)
                .map(|(id, _)| {
                    (
                        id,
                        table.row(id, false).unwrap().unwrap()["Parent"]
                            .as_u64()
                            .unwrap(),
                    )
                })
                .collect();
            assert_eq!(
                result,
                [
                    (0, 13),
                    (1, 11),
                    (2, 13),
                    (3, 13),
                    (7, 12),
                    (8, 13),
                    (9, 10)
                ]
            );
            assert_eq!(
                table
                    .range_rows(4, 7, false)
                    .map(|r| r.0)
                    .collect::<Vec<_>>(),
                [7]
            );
        }
    }

    #[test]
    fn rejects_duplicate_ids_and_broken_copy_chains() {
        for (ids, copies, reason) in [
            ([9, 1, 3, 9], &[][..], "duplicate WDC ID"),
            ([9, 1, 3, 3], &[(2, 9), (2, 1)], "duplicate WDC copy ID"),
            ([9, 9, 3, 3], &[(2, 9), (2, 1)], "duplicate WDC ID"),
            (
                [9, 1, 7, 3],
                &[(2, 3), (8, 9), (2, 7)],
                "duplicate WDC copy ID",
            ),
            ([9, 1, 7, 3], &[(3, 1)], "duplicate WDC copy target"),
            ([9, 1, 7, 3], &[(8, 2), (2, 8)], "cyclic WDC copy records"),
            ([9, 1, 7, 3], &[(8, 2), (2, 0)], "WDC missing copy source"),
        ] {
            assert!(
                matches!(parse(sectioned(ids, copies, false)), Err(Error::Invalid(message)) if message == reason)
            );
        }
    }

    #[test]
    fn sparse_projection_skips_corrupt_tail_and_reorders_duplicate_lists() {
        let definition = crate::dbd::parse(
            "COLUMNS\nuint ID\nstring Prefix\nstring Names\nfloat Value\nstring Tail\nLAYOUT AABBCCDD\n$noninline,id$ID<u32>\nPrefix\nNames[2]\nValue\nTail",
        ).unwrap().variants.remove(0).definition;
        let start = 112 + 4 * 4;
        let mut raw = vec![0; start];
        raw[..4].copy_from_slice(b"WDC4");
        let mut offsets = Vec::new();
        for (name, value) in [(b"one".as_slice(), 1.5f32), (b"two", f32::NAN)] {
            let pos = raw.len();
            raw.extend_from_slice(b"skip\0");
            raw.extend_from_slice(name);
            raw.extend_from_slice(b"\0\xff\0");
            raw.extend(value.to_le_bytes());
            raw.extend_from_slice(b"unterminated");
            offsets.extend((pos as u32).to_le_bytes());
            offsets.extend(((raw.len() - pos) as u16).to_le_bytes());
        }
        let end = raw.len();
        for (at, n) in [
            (4, 2),
            (8, 4),
            (24, 0xAABBCCDD),
            (40, 1),
            (44, 4),
            (68, 1),
            (80, start as u32),
            (84, 2),
            (92, end as u32),
            (104, 2),
        ] {
            raw[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        raw.extend(offsets);
        raw.extend([1u32, 2].into_iter().flat_map(u32::to_le_bytes));
        let mut table = parse(raw.into()).unwrap().bind(definition).unwrap();
        let mut overlay = Overlay::default();
        overlay.apply(3, Patch::Valid(Fields::new()));
        overlay.apply(
            4,
            Patch::Valid(
                serde_json::json!({"Names":["patched",null],"Value":7})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        );
        table.set_overlay(overlay);
        let scan = Scan {
            projection: Some(vec![3, 2, 0, 2, 3]),
            ..Default::default()
        };
        let (batch, stats) = table.scan(&scan, true).unwrap();
        assert_eq!((stats.rows, stats.cells), (4, 20));
        assert_eq!(batch.column(0), batch.column(4));
        assert_eq!(batch.column(1), batch.column(3));
        let values = batch
            .column(0)
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap();
        assert_eq!(
            values.iter().collect::<Vec<_>>(),
            [Some(1.5), None, None, Some(7.0)]
        );
        let ids = batch
            .column(2)
            .as_any()
            .downcast_ref::<UInt64Array>()
            .unwrap();
        assert_eq!(ids.values().as_ref(), [1, 2, 3, 4]);
        let names = batch
            .column(1)
            .as_any()
            .downcast_ref::<ListArray>()
            .unwrap();
        assert_eq!(names.value_offsets(), [0, 2, 4, 4, 6]);
        assert!(names.is_null(2));
        let names = names
            .values()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(
            names.iter().collect::<Vec<_>>(),
            [
                Some("one"),
                Some("�"),
                Some("two"),
                Some("�"),
                Some("patched"),
                None
            ]
        );
        let corrupt = Scan {
            projection: Some(vec![4]),
            ..Default::default()
        };
        assert!(matches!(
            table.scan(&corrupt, true),
            Err(Error::Invalid("WDC sparse string"))
        ));
        let patch_only = Scan {
            ids: Some(vec![3, 4]),
            ..corrupt
        };
        assert!(table.scan(&patch_only, true).is_ok());
    }
}
