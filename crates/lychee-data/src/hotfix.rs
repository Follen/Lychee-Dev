//! DBCache parsing, provider adapters, and ordered effective-row overlays.

use crate::binary::{Cursor, cstr, sign_extend, u32};
use crate::dbd::{Definition, Kind};
use crate::{Error, Result};
use bytes::Bytes;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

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
    pub entries: Vec<Entry>,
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
    let mut entries = Vec::new();
    walk(&raw, layout, |entry| entries.push(entry))?;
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
pub struct Overlay<T>(BTreeMap<u64, Option<T>>);

impl<T> Default for Overlay<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Overlay<T> {
    /// Apply the next patch in capture order.
    pub fn apply(&mut self, target: u64, patch: Patch<T>) {
        match patch {
            Patch::Valid(value) => {
                self.0.insert(target, Some(value));
            }
            Patch::Removed => {
                self.0.insert(target, None);
            }
            Patch::NotPublic => {}
        }
    }

    /// Look up the patch for a single logical ID. A present empty slot is a tombstone.
    pub fn get(&self, id: u64) -> Option<Option<&T>> {
        self.0.get(&id).map(Option::as_ref)
    }

    /// Iterate over patch IDs in ascending order, including tombstones.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.0.keys().copied()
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
        let mut base = base.into_iter().peekable();
        let mut patches = self.0.iter().peekable();
        std::iter::from_fn(move || {
            loop {
                let Some((&id, _)) = patches.peek().copied() else {
                    return base.next();
                };
                if let Some(&(base_id, _)) = base.peek() {
                    if base_id < id {
                        return base.next();
                    }
                    if base_id == id {
                        base.next();
                    }
                }
                if let Some((_, Some(value))) = patches.next() {
                    return Some((id, patch_value(value)));
                }
            }
        })
    }
}

/// A hotfix row in DBD column names, ready for the effective catalog.
pub type Fields = Map<String, Value>;

// A valid push -1 entry disables deletions for these cached-key tables.
const CACHED_KEY_TABLES: [u32; 2] = [3744420815, 35137211];

impl Cache {
    /// Resolve a table's entries by ascending push ID, using capture order to break ties.
    pub fn overlay(&self, table_hash: u32, schema: &Definition) -> Result<Overlay<Fields>> {
        schema.validate()?;
        let mut rows: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.table_hash == table_hash)
            .collect();
        let preserve_cached_keys = CACHED_KEY_TABLES.contains(&table_hash)
            && rows.iter().any(|entry| {
                entry.push == -1 && entry.status == Status::Valid && !entry.payload.is_empty()
            });
        rows.sort_by_key(|entry| entry.push);
        let mut overlay = Overlay::default();
        for row in rows {
            let patch = match row.status {
                Status::Valid if !row.payload.is_empty() => {
                    Patch::Valid(decode_fields(&row.payload, row.record_id, schema)?)
                }
                Status::NotPublic => continue,
                Status::Other(5..) => return Err(Error::Invalid("XFTH status")),
                _ if preserve_cached_keys => continue,
                _ => Patch::Removed,
            };
            overlay.apply(u64::from(row.record_id), patch);
        }
        Ok(overlay)
    }
}

/// Decode an XFTH payload using sequential DBD field order, including relation fields.
pub fn decode_fields(bytes: &[u8], id: u32, schema: &Definition) -> Result<Fields> {
    schema.validate()?;
    let mut cursor = Cursor::new(bytes);
    let mut row = Fields::new();
    for field in &schema.fields {
        let read = |cursor: &mut Cursor<'_>| -> Result<Value> {
            if matches!(field.kind, Kind::String | Kind::Locstring) {
                let text = cstr(cursor.rest())?.to_owned();
                cursor.take(text.len() + 1)?;
                return Ok(Value::from(text));
            }
            let bits = usize::from(field.bits);
            let raw = if field.identity && !field.inline {
                u64::from(id)
            } else {
                let mut buf = [0; 8];
                buf[..bits / 8].copy_from_slice(cursor.take(bits / 8)?);
                u64::from_le_bytes(buf)
            };
            if field.identity && raw != u64::from(id) {
                return Err(Error::Invalid("XFTH inline ID"));
            }
            let value = match field.kind {
                Kind::Int if field.identity => Value::from(field.signed_id(raw)?),
                Kind::Int => Value::from(sign_extend(raw, bits)),
                Kind::Uint => Value::from(raw),
                Kind::Float => Value::from(f64::from(f32::from_bits(raw as u32))),
                Kind::String | Kind::Locstring => return Err(Error::Invalid("XFTH type")),
            };
            if value.is_null() {
                return Err(Error::Invalid("nonfinite XFTH float"));
            }
            Ok(value)
        };
        let value = match field.elements {
            Some(n) => Value::Array((0..n).map(|_| read(&mut cursor)).collect::<Result<_>>()?),
            None => read(&mut cursor)?,
        };
        row.insert(field.name.clone(), value);
    }
    if !cursor.rest().is_empty() {
        return Err(Error::Invalid("XFTH trailing payload"));
    }
    Ok(row)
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
