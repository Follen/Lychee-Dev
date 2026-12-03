//! WDC3–WDC5 indexing and direct projected Arrow decoding.

use crate::binary::{Cursor, cstr_lossy, product, range, sign_extend, u16, u32, u64};
use crate::{
    Error, Result,
    dbd::{Definition, Field, Kind},
    hotfix::{Fields, Overlay},
};
use arrow::array::{
    ArrayRef, Float64Builder, Int64Builder, ListArray, NullBufferBuilder, RecordBatch,
    RecordBatchOptions, StringBuilder, UInt64Builder,
};
use arrow::buffer::OffsetBuffer;
use arrow::datatypes::{Field as ArrowField, Schema};
use bytes::Bytes;
use datafusion_execution::memory_pool::MemoryReservation;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    io::Write,
    ops::Range,
    sync::{Arc, OnceLock},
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
    fn number(&self, row: &[u8], id: u32, index: usize, count: usize) -> Result<(u64, usize)> {
        self.number_at(row, id, index, count, self.offset)
    }

    fn number_at(
        &self,
        row: &[u8],
        id: u32,
        index: usize,
        count: usize,
        offset: usize,
    ) -> Result<(u64, usize)> {
        if self.codec == 0 {
            let width = self.bits / count;
            if !self.bits.is_multiple_of(count) || width == 0 {
                return Err(Error::Invalid("WDC uncompressed field width"));
            }
            return Ok((bit_unpack(row, offset + index * width, width)?, width));
        }
        if self.codec != 4 && count != 1 {
            return Err(Error::Invalid("WDC compressed array"));
        }
        if self.codec == 2 {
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
            return Ok((
                u64::from(values.get(&id).copied().unwrap_or(self.params[0])),
                32,
            ));
        }
        let width = self.params[1] as usize;
        let n = bit_unpack(row, offset, width)?;
        match self.codec {
            1 | 5 => Ok((n, width)),
            3 | 4 => {
                if self.codec == 4 && count != self.params[2] as usize {
                    return Err(Error::Invalid("WDC palette array count"));
                }
                let item = usize::try_from(n)
                    .ok()
                    .and_then(|n| n.checked_mul(count))
                    .and_then(|n| n.checked_add(index))
                    .ok_or(Error::Invalid("WDC palette index"))?;
                Ok((u64::from(u32(&self.extra, product(item, 4)?)?), 32))
            }
            _ => Err(Error::Unsupported("WDC field compression")),
        }
    }
}

/// Extract up to 64 little-endian bits from one isolated record.
pub fn bit_unpack(record: &[u8], offset: usize, width: usize) -> Result<u64> {
    if width > 64
        || offset
            .checked_add(width)
            .is_none_or(|end| end.div_ceil(8) > record.len())
    {
        return Err(Error::Invalid("WDC packed field extent"));
    }
    let (mut value, mut copied) = (0_u64, 0);
    while copied < width {
        let bit = offset + copied;
        let shift = bit % 8;
        let n = (8 - shift).min(width - copied);
        value |= ((u64::from(record[bit / 8] >> shift)) & ((1_u64 << n) - 1)) << copied;
        copied += n;
    }
    Ok(value)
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
struct Strings {
    file: Range<usize>,
    virtual_end: usize,
    unavailable: bool,
}

#[derive(Debug, Clone)]
struct Location {
    bytes: Range<usize>,
    ordinal: usize,
    relation: Option<u32>,
}

#[derive(Debug)]
enum Rows {
    Keyed(BTreeMap<u32, Location>),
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

/// Indexed DB2 binary. Field values are decoded only when requested.
#[derive(Debug)]
pub struct Db2 {
    bytes: Bytes,
    meta: Metadata,
    fields: Vec<Storage>,
    rows: Rows,
    has_relations: bool,
    strings: Vec<Strings>,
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
    let mut db = Db2 {
        bytes: bytes.clone(),
        meta,
        fields,
        rows: Rows::Keyed(BTreeMap::new()),
        has_relations: word(48)? > 0 || sections.iter().any(|s| s.relation_bytes > 0),
        strings: Vec::new(),
        sparse,
    };
    let mut index = Index {
        db: &mut db,
        previous_end: input.pos,
        ordinal: 0,
        copies: BTreeMap::new(),
        identity,
        unavailable,
        relation_by_id: version >= 4 && flags & 2 != 0,
    };
    for (number, section) in sections.into_iter().enumerate() {
        index.add(number, section)?;
    }
    let physical_available = index.db.rows.len();
    resolve_copies(&mut index.db.rows, index.copies, &index.db.meta.gaps)?;
    db.meta.row_count = db.rows.len();
    db.meta.copy_row_count = db.rows.len().saturating_sub(physical_available);
    db.meta.gap_summary = GapSummary::from_gaps(&db.meta.gaps);
    Ok(db)
}

struct Index<'a> {
    db: &'a mut Db2,
    previous_end: usize,
    ordinal: usize,
    copies: BTreeMap<u32, u32>,
    identity: usize,
    relation_by_id: bool,
    unavailable: &'a [crate::blte::Gap],
}

impl Index<'_> {
    fn add(&mut self, number: usize, section: Section) -> Result<()> {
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
        let prev = self.db.strings.last().map_or(0, |s| s.virtual_end);
        let virtual_end = prev
            .checked_add(strings.len())
            .ok_or(Error::Invalid("WDC string size"))?;
        self.db.strings.push(Strings {
            file: strings,
            virtual_end,
            unavailable: missing_key.is_some(),
        });
        if let Some(key) = missing_key {
            self.db.meta.gaps.push(Gap {
                section: number,
                key,
                rows: section.rows,
                copies: section.copies,
                ids: section.encrypted_ids,
            });
            self.ordinal += section.rows;
            return Ok(());
        }
        if !id_data.is_empty() && id_data.len() != product(section.rows, 4)? {
            return Err(Error::Invalid("WDC ID list"));
        }
        let listed = words(if sparse { sparse_ids } else { id_data });
        if sparse && !id_data.is_empty() && words(id_data) != listed {
            return Err(Error::Invalid("WDC sparse ID list differs from offset map"));
        }
        let section_base = self.db.rows.len();
        let zero_list = !listed.is_empty() && listed.iter().all(|&id| id == 0);
        if section.rows > 1
            && zero_list
            && !relations.is_empty()
            && copy_data.is_empty()
            && !self.relation_by_id
            && matches!(&self.db.rows, Rows::Keyed(rows) if rows.is_empty())
        {
            self.db.rows = Rows::Unkeyed(Vec::with_capacity(section.rows));
        }
        if matches!(self.db.rows, Rows::Unkeyed(_)) && section.rows > 0 && !zero_list {
            return Err(Error::Invalid("mixed keyed and unkeyed WDC rows"));
        }
        let mut ids = match &self.db.rows {
            Rows::Keyed(_) => Vec::with_capacity(section.rows),
            Rows::Unkeyed(_) => Vec::new(),
        };
        let mut extents = Vec::new();
        for i in 0..section.rows {
            let span = if sparse {
                let entry = &offset_map[i * 6..][..6];
                let start = u32(entry, 0)? as usize;
                let len = usize::from(u16(entry, 4)?);
                if start < section.start || len == 0 {
                    return Err(Error::Invalid("WDC sparse record"));
                }
                let span = range(start, len, record_end)?;
                extents.push(span.clone());
                span
            } else {
                let start = section.start + i * stride;
                start..start + stride
            };
            let id = if let Some(&id) = listed.get(i) {
                id
            } else {
                let store = self
                    .db
                    .fields
                    .get(self.identity)
                    .ok_or(Error::Invalid("WDC inline ID column"))?;
                if store.codec == 2 {
                    return Err(Error::Invalid("WDC inline ID compression"));
                }
                u32::try_from(store.number(&bytes[span.clone()], 0, 0, 1)?.0)
                    .map_err(|_| Error::Invalid("WDC inline ID value"))?
            };
            let row = Location {
                bytes: span,
                ordinal: self.ordinal + i,
                relation: None,
            };
            match &mut self.db.rows {
                Rows::Keyed(rows) => {
                    if rows.insert(id, row).is_some() {
                        return Err(Error::Invalid("duplicate WDC ID"));
                    }
                    ids.push(id);
                }
                Rows::Unkeyed(rows) => rows.push(row),
            }
        }
        extents.sort_by_key(|span| span.start);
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
            for rel in relations[12..].as_chunks::<8>().0 {
                let index = u32(rel, 4)?;
                let row = match &mut self.db.rows {
                    Rows::Unkeyed(rows) => rows[section_base..].get_mut(index as usize),
                    Rows::Keyed(rows) => {
                        let id = if self.relation_by_id {
                            index
                        } else {
                            *ids.get(index as usize)
                                .ok_or(Error::Invalid("WDC relation ordinal"))?
                        };
                        rows.get_mut(&id).filter(|row| row.ordinal >= self.ordinal)
                    }
                }
                .ok_or(Error::Invalid("WDC relation row"))?;
                // Copy rows can repeat the source ordinal and its parent.
                let parent = u32(rel, 0)?;
                if row
                    .relation
                    .replace(parent)
                    .is_some_and(|prior| prior != parent)
                {
                    return Err(Error::Invalid("conflicting WDC relation"));
                }
            }
        }
        for entry in copy_data.as_chunks::<8>().0 {
            if self.copies.insert(u32(entry, 0)?, u32(entry, 4)?).is_some() {
                return Err(Error::Invalid("duplicate WDC copy ID"));
            }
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

fn resolve_copies(rows: &mut Rows, copies: BTreeMap<u32, u32>, gaps: &[Gap]) -> Result<()> {
    if copies.is_empty() {
        return Ok(());
    }
    let Rows::Keyed(rows) = rows else {
        return Err(Error::Invalid("WDC copies require keyed rows"));
    };
    if copies.keys().any(|key| rows.contains_key(key)) {
        return Err(Error::Invalid("duplicate WDC copy target"));
    }
    let mut unavailable: BTreeSet<_> = gaps
        .iter()
        .flat_map(|gap| gap.ids.iter().copied())
        .collect();
    for &destination in copies.keys() {
        if rows.contains_key(&destination) || unavailable.contains(&destination) {
            continue;
        }
        let (mut path, mut seen, mut id) = (Vec::new(), BTreeSet::new(), destination);
        loop {
            if let Some(record) = rows.get(&id).cloned() {
                rows.extend(path.into_iter().map(|alias| (alias, record.clone())));
                break;
            }
            if unavailable.contains(&id)
                || (!copies.contains_key(&id) && gaps.iter().any(|gap| gap.ids.is_empty()))
            {
                unavailable.extend(path);
                break;
            }
            if !seen.insert(id) {
                return Err(Error::Invalid("cyclic WDC copy records"));
            }
            path.push(id);
            id = *copies
                .get(&id)
                .ok_or(Error::Invalid("WDC missing copy source"))?;
        }
    }
    Ok(())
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
            (Self::Text(b), Cell::Text(v)) => {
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
            }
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
    overlay: Overlay<Fields>,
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
        let sectionless_zero_width_relations = self.strings.is_empty()
            && self
                .fields
                .get(next..)
                .is_some_and(|tail| tail.iter().all(|f| f.bits == 0));
        let counts_relations = next + noninline_relations == self.meta.field_count
            && (self.has_relations || sectionless_zero_width_relations);
        if next != self.meta.field_count && next != self.fields.len() && !counts_relations {
            return Err(Error::Invalid("DBD and WDC field counts disagree"));
        }
        Ok(Table {
            db: self,
            definition,
            inline,
            overlay: Overlay::default(),
        })
    }

    fn text(&self, row: &Location, offset: usize, pointer: u64) -> Result<Cow<'_, str>> {
        if pointer == 0 {
            return Ok(Cow::Borrowed(""));
        }
        let row_start =
            (row.ordinal as i64 - self.meta.physical_row_count as i64) * self.meta.stride as i64;
        let target = row_start + offset as i64 + i64::from(pointer as i32);
        let target = usize::try_from(target).map_err(|_| Error::Invalid("WDC string pointer"))?;
        let index = self.strings.partition_point(|s| s.virtual_end <= target);
        let strings = self
            .strings
            .get(index)
            .ok_or(Error::Invalid("WDC string pointer"))?;
        if strings.unavailable {
            return Err(Error::MissingKey(
                self.meta
                    .gaps
                    .iter()
                    .find(|gap| gap.section == index)
                    .map_or(0, |gap| gap.key),
            ));
        }
        let start = strings.file.end - (strings.virtual_end - target);
        cstr_lossy(&self.bytes[start..strings.file.end])
    }
}

impl Table {
    /// Install a resolved hotfix index for effective reads.
    pub fn set_overlay(&mut self, patches: Overlay<Fields>) {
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
        effective: bool,
        batch_size: usize,
        budget: &MemoryReservation,
        mut emit: impl FnMut(RecordBatch, MemoryReservation) -> Result<()>,
    ) -> Result<()> {
        let projection = scan.projection.as_deref();
        let schema = Arc::new(self.definition.arrow_schema(projection)?);
        let mut rows = self
            .selected(scan.ids.as_deref(), effective)
            .take(scan.limit.unwrap_or(usize::MAX));
        let mut batch = Vec::with_capacity(batch_size);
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

    fn batch(
        &self,
        rows: &[(u64, Row<'_>)],
        projection: Option<&[usize]>,
        schema: Arc<Schema>,
        budget: Option<&MemoryReservation>,
    ) -> Result<RecordBatch> {
        let mut arrays = Vec::new();
        for (i, f) in self.definition.project(projection)?.enumerate() {
            let column = projection.map_or(i, |p| p[i]);
            let elements = product(rows.len(), f.elements.unwrap_or(1))?;
            if f.elements.is_some() && elements > i32::MAX as usize {
                return Err(Error::Limit("Arrow list elements"));
            }
            let bytes = if matches!(f.kind, Kind::String | Kind::Locstring) {
                product(elements + 1, 4)?
            } else {
                product(elements, 8)?
            };
            charge(budget, bytes.next_multiple_of(64))?;
            charge(budget, validity_bytes(elements))?;
            if f.elements.is_some() {
                charge(
                    budget,
                    product(rows.len() + 1, 4)?.next_multiple_of(64) + validity_bytes(rows.len()),
                )?;
            }
            let mut scalar = Scalar::new(f.kind, elements);
            if let Some(count) = f.elements {
                let mut offsets = Vec::with_capacity(rows.len() + 1);
                offsets.push(0_i32);
                let mut valid = NullBufferBuilder::new(rows.len());
                let mut offset = 0_i32;
                for (id, row) in rows {
                    let present = self.cells(*id, row, column, |c| scalar.push(c, budget))?;
                    if present {
                        offset = offset
                            .checked_add(count as i32)
                            .ok_or(Error::Limit("Arrow list elements"))?;
                    }
                    offsets.push(offset);
                    valid.append(present);
                }
                arrays.push(Arc::new(ListArray::try_new(
                    Arc::new(ArrowField::new("item", f.scalar_type(), true)),
                    OffsetBuffer::new(offsets.into()),
                    scalar.finish(),
                    valid.finish(),
                )?) as ArrayRef);
            } else {
                for (id, row) in rows {
                    if !self.cells(*id, row, column, |c| scalar.push(c, budget))? {
                        scalar.push(Cell::Null, budget)?;
                    }
                }
                arrays.push(scalar.finish());
            }
        }
        Ok(RecordBatch::try_new_with_options(
            schema,
            arrays,
            &RecordBatchOptions::new().with_row_count(Some(rows.len())),
        )?)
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
                let include_unkeyed_group = ids.is_none_or(|ids| ids.contains(&UNKEYED_ROW_ID));
                let replaced_by_patch = effective && self.overlay.get(UNKEYED_ROW_ID).is_some();
                let base = if include_unkeyed_group && !replaced_by_patch {
                    rows.as_slice()
                } else {
                    &[]
                };
                let base = base.iter().map(|row| (UNKEYED_ROW_ID, Row::Base(row)));
                if !effective {
                    return Box::new(base);
                }
                let selected = ids.map(|ids| ids.iter().copied().collect::<BTreeSet<_>>());
                let patches = self
                    .overlay
                    .merge_with(std::iter::empty(), Row::Patch)
                    .filter(move |(id, _)| selected.as_ref().is_none_or(|ids| ids.contains(id)));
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
            .map(|(&id, row)| (u64::from(id), Row::Base(row)));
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
            Rows::Keyed(rows) => rows.get(&u32::try_from(id).ok()?),
            Rows::Unkeyed(rows) if id == 0 => rows.first(),
            Rows::Unkeyed(_) => None,
        }
        .map(Row::Base)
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
            if let Some(value) = row.relation {
                emit(numeric(field, u64::from(value), 32)?)?;
                return Ok(true);
            }
            return Ok(false);
        };
        let bytes = &self.db.bytes[row.bytes.clone()];
        let record_id = u32::try_from(id).map_err(|_| Error::Invalid("WDC logical ID"))?;
        if self.db.sparse {
            return self.sparse_cells(bytes, record_id, field_idx, emit);
        }
        let store = self
            .db
            .fields
            .get(index)
            .ok_or(Error::Invalid("WDC field index"))?;
        for i in 0..count {
            let (raw, bits) = store.number(bytes, record_id, i, count)?;
            let value = if matches!(field.kind, Kind::Locstring | Kind::String) {
                if store.codec != 0 || bits != 32 || !store.offset.is_multiple_of(8) {
                    return Err(Error::Unsupported("WDC string field storage"));
                }
                Cell::Text(self.db.text(row, store.offset / 8 + i * 4, raw)?)
            } else {
                numeric(
                    field,
                    raw,
                    if store.codec == 1 {
                        usize::from(field.bits)
                    } else {
                        bits
                    },
                )?
            };
            emit(value)?;
        }
        Ok(true)
    }

    fn sparse_cells(
        &self,
        bytes: &[u8],
        id: u32,
        wanted: usize,
        mut emit: impl FnMut(Cell<'_>) -> Result<()>,
    ) -> Result<bool> {
        let mut offset = 0_usize;
        for (index, field) in self.definition.fields[..=wanted].iter().enumerate() {
            let Some(i) = self.inline[index] else {
                continue;
            };
            let storage = self
                .db
                .fields
                .get(i)
                .ok_or(Error::Invalid("WDC sparse field index"))?;
            let count = field.elements.unwrap_or(1);
            if matches!(field.kind, Kind::String | Kind::Locstring) {
                if !offset.is_multiple_of(8) || storage.codec != 0 {
                    return Err(Error::Invalid("WDC sparse string storage"));
                }
                for _ in 0..count {
                    let rest = bytes
                        .get(offset / 8..)
                        .ok_or(Error::Invalid("WDC sparse string offset"))?;
                    let len = rest
                        .iter()
                        .position(|&b| b == 0)
                        .ok_or(Error::Invalid("WDC sparse string"))?;
                    offset = offset
                        .checked_add(product(len + 1, 8)?)
                        .ok_or(Error::Invalid("WDC sparse string size"))?;
                    if index == wanted {
                        emit(Cell::Text(String::from_utf8_lossy(&rest[..len])))?;
                    }
                }
            } else {
                let bits = usize::from(field.bits);
                if index == wanted {
                    for element in 0..count {
                        let (raw, width) = if storage.codec == 0 {
                            (bit_unpack(bytes, offset + element * bits, bits)?, bits)
                        } else {
                            storage.number_at(bytes, id, element, count, offset)?
                        };
                        emit(numeric(
                            field,
                            raw,
                            if storage.codec == 1 { bits } else { width },
                        )?)?;
                    }
                }
                let advance = match storage.codec {
                    0 => count * bits,
                    2 => 0,
                    _ => storage.params[1] as usize,
                };
                offset = offset
                    .checked_add(advance)
                    .ok_or(Error::Invalid("WDC sparse field offset"))?;
            }
        }
        Ok(true)
    }

    fn json_row(&self, id: u64, row: &Row<'_>, projection: Option<&[usize]>) -> Result<Fields> {
        let mut values = Fields::new();
        for (i, field) in self.definition.project(projection)?.enumerate() {
            let idx = projection.map_or(i, |p| p[i]);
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
            (Rows::Unkeyed(_), Row::Base(location)) => RowKey::Unkeyed(location.ordinal),
            _ => RowKey::Id(id),
        }
    }

    pub(crate) fn rows_by_id(
        &self,
        id: u64,
        limit: usize,
        effective: bool,
    ) -> Result<Vec<(RowKey, Fields)>> {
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
