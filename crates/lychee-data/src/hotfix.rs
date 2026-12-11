//! DBCache parsing, provider adapters, and ordered effective-row overlays.

use crate::binary::{Cursor, cstr, sign_extend, u32};
use crate::dbd::{Definition, Field, Kind, signed_id};
use crate::{Error, Result};
use bytes::Bytes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    ops::{Deref, DerefMut},
    sync::{Arc, OnceLock},
};

/// Modern XFTH status byte, retaining unknown statuses for inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Valid,
    Removed,
    NotPublic,
    Other(u8),
}

impl From<u8> for Status {
    fn from(status: u8) -> Self {
        match status {
            1 => Self::Valid,
            2 => Self::Removed,
            4 => Self::NotPublic,
            n => Self::Other(n),
        }
    }
}

/// One physical cache record. The payload is a zero-copy slice of DBCache.bin.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entry {
    pub push: i32,
    pub table_hash: u32,
    pub record_id: u32,
    pub region: Option<u32>,
    pub unique: Option<u32>,
    pub status: Status,
    #[serde(with = "payload_bytes")]
    #[schemars(with = "Vec<u8>")]
    pub payload: Bytes,
}

/// Parsed modern DBCache capture and physical layout.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Cache {
    pub version: u32,
    pub layout: u32,
    pub build: u32,
    #[schemars(with = "Vec<Entry>")]
    pub entries: Entries,
}

/// Physical capture order, with the table index rebuilt after mutable access.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Entries {
    records: Vec<Entry>,
    #[serde(skip)]
    tables: OnceLock<HashMap<u32, TableHistory>>,
}

impl From<Vec<Entry>> for Entries {
    fn from(records: Vec<Entry>) -> Self {
        Self {
            records,
            tables: OnceLock::new(),
        }
    }
}

impl Deref for Entries {
    type Target = Vec<Entry>;

    fn deref(&self) -> &Self::Target {
        &self.records
    }
}

impl DerefMut for Entries {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.tables.take();
        &mut self.records
    }
}

impl<'a> IntoIterator for &'a Entries {
    type Item = &'a Entry;
    type IntoIter = std::slice::Iter<'a, Entry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Entries {
    type Item = &'a mut Entry;
    type IntoIter = std::slice::IterMut<'a, Entry>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl IntoIterator for Entries {
    type Item = Entry;
    type IntoIter = std::vec::IntoIter<Entry>;

    fn into_iter(self) -> Self::IntoIter {
        self.records.into_iter()
    }
}

fn walk(raw: &Bytes, layout: u32, mut visit: impl FnMut(Entry)) -> Result<()> {
    let width = 24 + (layout as usize - 7) * 4;
    let push = if layout == 9 { 8 } else { 4 };
    let table = width - 16;
    let mut cursor = Cursor::new(raw.get(44..).ok_or(Error::Invalid("XFTH header"))?);
    let mut count = 0;
    while !cursor.rest().is_empty() {
        count += 1;
        if count > 8_000_000 {
            return Err(Error::Limit("XFTH records"));
        }
        let header = cursor.take(width)?;
        if !header.starts_with(b"XFTH") {
            return Err(Error::Invalid("XFTH record signature"));
        }
        let start = cursor.pos + 44;
        let size = u32(header, table + 8)? as usize;
        cursor.take(size)?;
        visit(Entry {
            push: u32(header, push)? as i32,
            table_hash: u32(header, table)?,
            record_id: u32(header, table + 4)?,
            region: (layout == 9).then(|| u32(header, 4)).transpose()?,
            unique: (layout >= 8).then(|| u32(header, push + 4)).transpose()?,
            status: Status::from(header[table + 12]),
            payload: raw.slice(start..start + size),
        });
    }
    Ok(())
}

/// Parse modern v7/v8/v9 DBCache.bin. Both shipped v8 record layouts are recognized.
pub fn parse_dbcache(raw: Bytes) -> Result<Cache> {
    if !raw.starts_with(b"XFTH") || raw.len() < 44 {
        return Err(Error::Invalid("XFTH header"));
    }
    let version = u32(&raw, 4)?;
    let build = u32(&raw, 8)?;
    if !matches!(version, 7..=9) {
        return Err(Error::Unsupported("XFTH version"));
    }
    if build == 0 || build > i32::MAX as u32 {
        return Err(Error::Invalid("XFTH build"));
    }
    let layout = if version == 8 && raw.len() > 44 {
        match (walk(&raw, 7, |_| {}), walk(&raw, 8, |_| {})) {
            (Ok(()), Err(_)) => 7,
            (Err(_), Ok(())) => 8,
            (Ok(()), Ok(())) => return Err(Error::Invalid("ambiguous XFTH v8 layout")),
            (Err(_), Err(error)) => return Err(error),
        }
    } else {
        version
    };
    // Bound the initial allocation for captures with unusually large payloads.
    let capacity = ((raw.len() - 44) / (24 + (layout as usize - 7) * 4)).min(16_384);
    let mut records = Vec::with_capacity(capacity);
    walk(&raw, layout, |entry| records.push(entry))?;
    let entries = Entries::from(records);
    Ok(Cache {
        version,
        layout,
        build,
        entries,
    })
}

/// One update in input order. Only valid rows and explicit deletions modify state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Patch<T> {
    Valid(T),
    NotPublic,
    Removed,
}

/// Ordered updates keyed by logical target ID. Missing entries preserve the base value.
#[derive(Debug, Clone)]
pub struct Overlay<T> {
    patches: BTreeMap<u64, Option<T>>,
    captured: Option<CapturedRows<T>>,
}

#[derive(Debug, Clone)]
struct CapturedRows<T> {
    data: Arc<BoundCapture>,
    project: fn(&Fields) -> &T,
}

#[derive(Debug)]
struct BoundCapture {
    records: Arc<[(u32, Option<Bytes>)]>,
    layout: Arc<RowLayout>,
    values: OnceLock<Vec<OnceLock<Fields>>>,
}

impl<T> CapturedRows<T> {
    fn value(&self, index: usize) -> Option<&T> {
        let (id, bytes) = &self.data.records[index];
        let bytes = bytes.as_ref()?;
        let values = self.data.values.get_or_init(|| {
            (0..self.data.records.len())
                .map(|_| OnceLock::new())
                .collect()
        });
        let fields = values[index].get_or_init(|| {
            self.data
                .layout
                .decode(bytes, *id)
                .expect("immutable XFTH row was validated with this layout")
        });
        Some((self.project)(fields))
    }
}

impl Overlay<Fields> {
    fn from_capture(data: Arc<BoundCapture>) -> Self {
        Self {
            captured: Some(CapturedRows {
                data,
                project: |fields| fields,
            }),
            ..Self::default()
        }
    }
}

// Merge two strictly ordered streams. The second stream wins ties.
fn merge_ordered<V>(
    earlier: impl Iterator<Item = (u64, V)>,
    later: impl Iterator<Item = (u64, V)>,
) -> impl Iterator<Item = (u64, V)> {
    let mut earlier = earlier.peekable();
    let mut later = later.peekable();
    std::iter::from_fn(move || match (earlier.peek(), later.peek()) {
        (_, None) => earlier.next(),
        (Some((left, _)), Some((right, _))) if left < right => earlier.next(),
        (Some((left, _)), Some((right, _))) if left == right => {
            earlier.next();
            later.next()
        }
        _ => later.next(),
    })
}

impl<T> Default for Overlay<T> {
    fn default() -> Self {
        Self {
            patches: BTreeMap::new(),
            captured: None,
        }
    }
}

impl<T> Overlay<T> {
    /// Apply the next patch in capture order.
    pub fn apply(&mut self, target: u64, patch: Patch<T>) {
        let value = match patch {
            Patch::Valid(value) => Some(value),
            Patch::Removed => None,
            Patch::NotPublic => return,
        };
        self.patches.insert(target, value);
    }

    /// Look up the patch for a single logical ID. A present empty slot is a tombstone.
    pub fn get(&self, id: u64) -> Option<Option<&T>> {
        if let Some(patch) = self.patches.get(&id) {
            return Some(patch.as_ref());
        }
        let rows = self.captured.as_ref()?;
        let records = &rows.data.records;
        let id = u32::try_from(id).ok()?;
        let offset = id.checked_sub(records.first()?.0)? as usize;
        let index = if records.get(offset).is_some_and(|r| r.0 == id) {
            offset
        } else {
            records.binary_search_by_key(&id, |r| r.0).ok()?
        };
        Some(rows.value(index))
    }

    /// Iterate over patch IDs in ascending order, including tombstones.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.presence().map(|(id, _)| id)
    }

    pub(crate) fn presence(&self) -> impl Iterator<Item = (u64, bool)> + '_ {
        let captured = self.captured.iter().flat_map(|rows| {
            rows.data
                .records
                .iter()
                .map(|(id, bytes)| (u64::from(*id), bytes.is_some()))
        });
        merge_ordered(
            captured,
            self.patches
                .iter()
                .map(|(&id, value)| (id, value.is_some())),
        )
    }

    /// Merge strictly ascending unique base rows with the resolved updates using one pass.
    /// Both inputs are borrowed and output is yielded in strictly ascending order.
    pub fn merge<'a>(
        &'a self,
        base: impl IntoIterator<Item = (u64, &'a T)> + 'a,
    ) -> impl Iterator<Item = (u64, &'a T)> + 'a {
        self.merge_with(base, |value| value)
    }

    pub(crate) fn merge_with<'a, R: 'a>(
        &'a self,
        base: impl IntoIterator<Item = (u64, R)> + 'a,
        mut patch_value: impl FnMut(&'a T) -> R + 'a,
    ) -> impl Iterator<Item = (u64, R)> + 'a {
        let captured = self.captured.iter().flat_map(|rows| {
            rows.data
                .records
                .iter()
                .enumerate()
                .map(move |(i, r)| (u64::from(r.0), rows.value(i)))
        });
        let patches = self.patches.iter().map(|(&id, value)| (id, value.as_ref()));
        let effective = merge_ordered(captured, patches)
            .map(move |(id, value)| (id, value.map(&mut patch_value)));
        merge_ordered(base.into_iter().map(|(id, row)| (id, Some(row))), effective)
            .filter_map(|(id, row)| Some((id, row?)))
    }
}

/// A hotfix row in DBD column names, ready for the effective catalog.
pub type Fields = Map<String, Value>;

// A valid push -1 entry disables deletions for these cached-key tables.
const CACHED_KEY_TABLES: [u32; 2] = [3744420815, 35137211];

#[derive(Debug, Clone, Default)]
struct TableHistory {
    indices: Vec<usize>,
    resolved: OnceLock<TableIndex>,
}

#[derive(Debug, Clone)]
struct TableIndex {
    // All valid payloads before the first invalid status, in push and capture order.
    payloads: Vec<usize>,
    invalid_status: bool,
    winners: Arc<[(u32, Option<Bytes>)]>,
    bound: OnceLock<(Definition, Arc<BoundCapture>)>,
}

impl TableIndex {
    fn new(records: &[Entry], table_hash: u32, mut indices: Vec<usize>) -> Self {
        let preserve_keys = CACHED_KEY_TABLES.contains(&table_hash)
            && indices.iter().any(|&i| {
                let row = &records[i];
                row.push == -1 && row.status == Status::Valid && !row.payload.is_empty()
            });
        // Stable sorting keeps the capture order for tied pushes.
        indices.sort_by_key(|&i| records[i].push);
        let mut winners = Vec::new();
        let mut invalid_status = false;
        indices.retain(|&i| {
            if invalid_status {
                return false;
            }
            let row = &records[i];
            let update = match row.status {
                Status::Valid if !row.payload.is_empty() => Some(i),
                Status::NotPublic => return false,
                Status::Other(5..) => {
                    invalid_status = true;
                    return false;
                }
                _ if preserve_keys => return false,
                _ => None,
            };
            if let Some((id, previous)) = winners.last_mut()
                && *id == row.record_id
            {
                *previous = update;
            } else {
                winners.push((row.record_id, update));
            }
            update.is_some()
        });
        if !winners.is_sorted_by_key(|r| r.0) {
            winners.sort_by_key(|r| r.0);
            winners.dedup_by(|later, earlier| {
                if later.0 == earlier.0 {
                    earlier.1 = later.1;
                    true
                } else {
                    false
                }
            });
        }
        let winners = winners
            .into_iter()
            .map(|(id, i)| (id, i.map(|i| records[i].payload.clone())))
            .collect();
        Self {
            payloads: indices,
            invalid_status,
            winners,
            bound: OnceLock::new(),
        }
    }
}

impl Entries {
    fn table(&self, hash: u32) -> Option<&TableIndex> {
        let history = self
            .tables
            .get_or_init(|| {
                let mut tables = HashMap::<_, TableHistory>::new();
                for (i, entry) in self.records.iter().enumerate() {
                    tables.entry(entry.table_hash).or_default().indices.push(i);
                }
                tables
            })
            .get(&hash)?;
        Some(
            history
                .resolved
                .get_or_init(|| TableIndex::new(&self.records, hash, history.indices.clone())),
        )
    }
}

impl Cache {
    /// Validate every payload in push order. Decode winning fields on first access.
    pub fn overlay(&self, table_hash: u32, schema: &Definition) -> Result<Overlay<Fields>> {
        let Some(table) = self.entries.table(table_hash) else {
            schema.validate()?;
            return Ok(Overlay::default());
        };
        if let Some((definition, rows)) = table.bound.get()
            && definition == schema
        {
            return Ok(Overlay::from_capture(Arc::clone(rows)));
        }
        let layout = RowLayout::new(schema)?;
        for &i in &table.payloads {
            let row = &self.entries[i];
            layout.check(&row.payload, row.record_id)?;
        }
        if table.invalid_status {
            return Err(Error::Invalid("XFTH status"));
        }
        let layout = Arc::new(layout);
        let open = || {
            Arc::new(BoundCapture {
                records: Arc::clone(&table.winners),
                layout: Arc::clone(&layout),
                values: OnceLock::new(),
            })
        };
        // The first handle releases its decoded fields when the caller drops it.
        // Repeated bindings share another handle to the same validated layout.
        if table.bound.get().is_none() {
            let _ = table.bound.set((schema.clone(), open()));
        }
        Ok(Overlay::from_capture(open()))
    }
}

#[derive(Debug, Clone, Copy)]
enum Scalar {
    Identity { inline: bool, signed: bool },
    Signed,
    Unsigned,
    Float,
    Text,
}

#[derive(Debug)]
struct Column {
    name: String,
    scalar: Scalar,
    width: usize,
    elements: Option<usize>,
}

fn integer(cursor: &mut Cursor<'_>, width: usize) -> Result<u64> {
    let mut buf = [0; 8];
    buf[..width].copy_from_slice(cursor.take(width)?);
    Ok(u64::from_le_bytes(buf))
}

fn inline_id(cursor: &mut Cursor<'_>, width: usize, id: u32) -> Result<()> {
    if integer(cursor, width)? != u64::from(id) {
        return Err(Error::Invalid("XFTH inline ID"));
    }
    Ok(())
}

fn float(cursor: &mut Cursor<'_>) -> Result<f32> {
    let value = f32::from_bits(integer(cursor, 4)? as u32);
    if !value.is_finite() {
        return Err(Error::Invalid("nonfinite XFTH float"));
    }
    Ok(value)
}

fn text<'a>(cursor: &mut Cursor<'a>) -> Result<&'a str> {
    let value = cstr(cursor.rest())?;
    cursor.take(value.len() + 1)?;
    Ok(value)
}

impl Column {
    fn read(&self, cursor: &mut Cursor<'_>, id: u32) -> Result<Value> {
        Ok(match self.scalar {
            Scalar::Identity { inline, signed } => {
                if inline {
                    inline_id(cursor, self.width, id)?;
                }
                if signed {
                    Value::from(signed_id(u64::from(id), (self.width * 8) as u8)?)
                } else {
                    Value::from(id)
                }
            }
            Scalar::Signed => {
                Value::from(sign_extend(integer(cursor, self.width)?, self.width * 8))
            }
            Scalar::Unsigned => Value::from(integer(cursor, self.width)?),
            Scalar::Float => Value::from(f64::from(float(cursor)?)),
            Scalar::Text => Value::from(text(cursor)?),
        })
    }

    fn check(&self, cursor: &mut Cursor<'_>, id: u32) -> Result<()> {
        let count = self.elements.unwrap_or(1);
        match self.scalar {
            Scalar::Identity { inline: true, .. } => inline_id(cursor, self.width, id)?,
            Scalar::Identity { .. } => {}
            Scalar::Signed | Scalar::Unsigned => {
                cursor.take(self.width * count)?;
            }
            Scalar::Float => {
                for _ in 0..count {
                    float(cursor)?;
                }
            }
            Scalar::Text => {
                for _ in 0..count {
                    text(cursor)?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct RowLayout {
    columns: Vec<Column>,
    integer_row: Option<IntegerRow>,
}

#[derive(Debug, Default)]
struct IntegerRow {
    size: usize,
    inline_id: Option<std::ops::Range<usize>>,
}

impl IntegerRow {
    fn compile(columns: &[Column]) -> Option<Self> {
        let mut row = Self::default();
        for col in columns {
            match col.scalar {
                Scalar::Text | Scalar::Float => return None,
                Scalar::Identity { inline: false, .. } => continue,
                Scalar::Identity { inline: true, .. } => {
                    row.inline_id = Some(row.size..row.size + col.width);
                }
                _ => {}
            }
            row.size += col.width * col.elements.unwrap_or(1);
        }
        Some(row)
    }

    fn matches(&self, bytes: &[u8], id: u32) -> bool {
        bytes.len() == self.size
            && self
                .inline_id
                .as_ref()
                .is_none_or(|span| match &bytes[span.clone()] {
                    [a] => u32::from(*a) == id,
                    [a, b] => u32::from(u16::from_le_bytes([*a, *b])) == id,
                    [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]) == id,
                    raw => raw == u64::from(id).to_le_bytes(),
                })
    }
}

impl RowLayout {
    fn new(schema: &Definition) -> Result<Self> {
        schema.validate()?;
        let columns: Vec<_> = schema
            .fields
            .iter()
            .map(|field| Column {
                name: field.name.clone(),
                scalar: match field.kind {
                    _ if field.identity => Scalar::Identity {
                        inline: field.inline,
                        signed: field.kind == Kind::Int,
                    },
                    Kind::Int => Scalar::Signed,
                    Kind::Uint => Scalar::Unsigned,
                    Kind::Float => Scalar::Float,
                    Kind::String | Kind::Locstring => Scalar::Text,
                },
                width: usize::from(field.bits) / 8,
                elements: field.elements,
            })
            .collect();
        Ok(Self {
            integer_row: IntegerRow::compile(&columns),
            columns,
        })
    }

    fn decode(&self, bytes: &[u8], id: u32) -> Result<Fields> {
        let mut cursor = Cursor::new(bytes);
        let mut row = Fields::new();
        for col in &self.columns {
            let value = match col.elements {
                Some(n) => Value::Array(
                    (0..n)
                        .map(|_| col.read(&mut cursor, id))
                        .collect::<Result<_>>()?,
                ),
                None => col.read(&mut cursor, id)?,
            };
            row.insert(col.name.to_owned(), value);
        }
        Self::finish(cursor)?;
        Ok(row)
    }

    fn check(&self, bytes: &[u8], id: u32) -> Result<()> {
        if self
            .integer_row
            .as_ref()
            .is_some_and(|row| row.matches(bytes, id))
        {
            return Ok(());
        }
        let mut cursor = Cursor::new(bytes);
        for col in &self.columns {
            col.check(&mut cursor, id)?;
        }
        Self::finish(cursor)
    }

    fn finish(cursor: Cursor<'_>) -> Result<()> {
        if !cursor.rest().is_empty() {
            return Err(Error::Invalid("XFTH trailing payload"));
        }
        Ok(())
    }
}

/// Decode an XFTH payload using sequential DBD field order, including relation fields.
pub fn decode_fields(bytes: &[u8], id: u32, schema: &Definition) -> Result<Fields> {
    RowLayout::new(schema)?.decode(bytes, id)
}

/// Name and type one Wago payload without collapsing its provider record.
pub fn decode_wago_fields(raw: &Value, record_id: u32, schema: &Definition) -> Result<Fields> {
    schema.validate()?;
    let parsed = raw
        .as_str()
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    let mut fields = Fields::new();
    let mut insert = |field: &Field, cell: &Value| -> Result<()> {
        let value = if field.identity {
            let expected = wago_identity(field, record_id)?;
            let input = wago_integer(cell).ok_or(Error::Invalid("Wago identity"))?;
            if input != i128::from(record_id) && Some(input) != wago_integer(&expected) {
                return Err(Error::Invalid("Wago identity mismatch"));
            }
            expected
        } else if cell.is_null() {
            Value::Null
        } else if let Some(count) = field.elements {
            let cells = cell
                .as_array()
                .filter(|v| v.len() == count)
                .ok_or(Error::Invalid("Wago field array"))?;
            Value::Array(
                cells
                    .iter()
                    .map(|item| wago_scalar(field, item))
                    .collect::<Result<_>>()?,
            )
        } else {
            wago_scalar(field, cell)?
        };
        if fields.insert(field.name.clone(), value).is_some() {
            return Err(Error::Invalid("duplicate Wago field"));
        }
        Ok(())
    };
    match parsed.as_ref().unwrap_or(raw) {
        Value::Object(map) => {
            for (key, cell) in map {
                if let Some(i) = schema.column(key) {
                    insert(&schema.fields[i], cell)?;
                }
            }
        }
        Value::Array(cells) => {
            let full = cells.len() == schema.fields.len();
            let columns = schema
                .fields
                .iter()
                .filter(|f| full || f.inline || !f.identity);
            if columns.clone().count() != cells.len() {
                return Err(Error::Invalid("Wago positional row"));
            }
            for (field, cell) in columns.zip(cells) {
                insert(field, cell)?;
            }
        }
        _ => return Err(Error::Invalid("Wago payload")),
    }
    if let Some(field) = schema.identity().map(|i| &schema.fields[i])
        && !fields.contains_key(&field.name)
    {
        fields.insert(field.name.clone(), wago_identity(field, record_id)?);
    }
    Ok(fields)
}

fn wago_integer(cell: &Value) -> Option<i128> {
    cell.as_i64()
        .map(i128::from)
        .or_else(|| cell.as_u64().map(i128::from))
        .or_else(|| cell.as_str()?.parse().ok())
}

fn wago_identity(field: &Field, id: u32) -> Result<Value> {
    if (field.inline || field.kind == Kind::Uint) && u128::from(id) >= 1_u128 << field.bits {
        return Err(Error::Invalid("Wago identity width"));
    }
    Ok(if field.kind == Kind::Int {
        Value::from(field.signed_id(id.into())?)
    } else {
        Value::from(id)
    })
}

fn wago_scalar(field: &Field, cell: &Value) -> Result<Value> {
    if cell.is_null() {
        return Ok(Value::Null);
    }
    match field.kind {
        Kind::Int | Kind::Uint => {
            let n = wago_integer(cell).ok_or(Error::Invalid("Wago integer"))?;
            if field.kind == Kind::Int {
                let half = 1_i128 << (field.bits - 1);
                if (-half..half).contains(&n) {
                    return Ok(Value::from(n as i64));
                }
            } else if (0..1_i128 << field.bits).contains(&n) {
                return Ok(Value::from(n as u64));
            }
            Err(Error::Invalid("Wago integer width"))
        }
        Kind::Float => cell
            .as_f64()
            .or_else(|| cell.as_str()?.parse::<f64>().ok())
            .map(Value::from)
            .ok_or(Error::Invalid("Wago float")),
        Kind::String | Kind::Locstring => cell
            .as_str()
            .map(Value::from)
            .ok_or(Error::Invalid("Wago string")),
    }
}

/// Import an Inertia JSON hotfix page or its records array for one DBD table.
pub fn wago_json(json: &[u8], table: &str, schema: &Definition) -> Result<Overlay<Fields>> {
    schema.validate()?;
    if json.len() > 64 << 20 {
        return Err(Error::Limit("Wago hotfix JSON"));
    }
    let root: Value = serde_json::from_slice(json)?;
    let records = root
        .as_array()
        .or_else(|| {
            root.pointer("/props/hotfixes/data")
                .and_then(Value::as_array)
        })
        .ok_or(Error::Invalid("Wago hotfix records"))?;
    let mut records: Vec<_> = records
        .iter()
        .filter(|row| {
            row["table_name"]
                .as_str()
                .is_some_and(|name| name.eq_ignore_ascii_case(table))
        })
        .collect();
    let n = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
    if records.iter().any(|row| n(&row["push_id"]).is_none()) {
        return Err(Error::Invalid("Wago hotfix push ID"));
    }
    records.sort_by_key(|row| (n(&row["push_id"]), n(&row["id"])));
    let mut overlay = Overlay::default();
    for row in records {
        let id = n(&row["record_id"])
            .and_then(|id| u64::try_from(id).ok())
            .ok_or(Error::Invalid("Wago record ID"))?;
        let status = n(&row["status"])
            .and_then(|value| u8::try_from(value).ok())
            .ok_or(Error::Invalid("Wago status"))?;
        let patch = match Status::from(status) {
            Status::Valid => {
                let raw = &row["data"];
                let parsed = raw
                    .as_str()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                let data = parsed.as_ref().unwrap_or(raw);
                let mut fields = if let Some(object) = data.as_object() {
                    object.clone()
                } else {
                    let values = data.as_array().ok_or(Error::Invalid("Wago hotfix data"))?;
                    let expected = schema
                        .fields
                        .iter()
                        .filter(|f| f.inline || !f.identity)
                        .count();
                    if values.len() != expected && values.len() != schema.fields.len() {
                        return Err(Error::Invalid("Wago positional row"));
                    }
                    schema
                        .fields
                        .iter()
                        .filter(|f| values.len() != expected || f.inline || !f.identity)
                        .map(|f| f.name.clone())
                        .zip(values.iter().cloned())
                        .collect()
                };
                if let Some(idx) = schema.identity() {
                    let field = &schema.fields[idx];
                    let identity = if field.kind == Kind::Int {
                        Value::from(field.signed_id(id)?)
                    } else {
                        Value::from(id)
                    };
                    fields.insert(field.name.clone(), identity);
                }
                Patch::Valid(fields)
            }
            Status::Removed => Patch::Removed,
            _ => continue,
        };
        overlay.apply(id, patch);
    }
    Ok(overlay)
}

/// Open the DBCache format published as a Raidbots capture and verify its build.
pub fn raidbots_cache(raw: Bytes, build: u32) -> Result<Cache> {
    let cache = parse_dbcache(raw)?;
    if cache.build != build {
        return Err(Error::Invalid("Raidbots cache build"));
    }
    Ok(cache)
}

mod payload_bytes {
    use bytes::Bytes;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        payload: &Bytes,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(payload)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Bytes, D::Error> {
        Vec::<u8>::deserialize(deserializer).map(Bytes::from)
    }
}
