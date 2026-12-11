//! Bounded WoW listfile import and file ID/path search.

use crate::binary::{array, cstr};
use crate::{Error, Result};
use bytes::{Buf, Bytes, BytesMut};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

/// Supported public listfile publishing formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    CommunityCsv,
    WowexportText,
    WowexportBinary,
}

/// Input limits shared by text and binary listfiles.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Limits {
    pub bytes: usize,
    pub entries: usize,
    pub path_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 512 << 20,
            entries: 12_000_000,
            path_bytes: 4096,
        }
    }
}

/// A file-data ID and one of its public paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct Entry {
    pub id: u32,
    pub path: String,
}

/// Search filters combined with AND and a bounded result count.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Query {
    pub query: Option<String>,
    pub extension: Option<String>,
    pub path: Option<String>,
    pub file_id: Option<u32>,
    pub limit: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            query: None,
            extension: None,
            path: None,
            file_id: None,
            limit: 50,
        }
    }
}

/// Bounded page and coverage of one search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Matches {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// Imported paths sorted by file ID and canonical case-insensitive path.
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
pub struct Listfile {
    pub format: Format,
    #[serde(
        serialize_with = "serialize_entries",
        deserialize_with = "deserialize_entries"
    )]
    #[schemars(with = "Vec<Entry>")]
    entries: Vec<Segment>,
    pub rejected: usize,
}

const INDEX: &str = "listfile-id-index.dat";
const POOLS: [&str; 7] = [
    "listfile-strings.dat",
    "listfile-pf-models.dat",
    "listfile-pf-textures.dat",
    "listfile-pf-sounds.dat",
    "listfile-pf-videos.dat",
    "listfile-pf-text.dat",
    "listfile-pf-fonts.dat",
];

const TEXT_BLOCK_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct Row {
    id: u32,
    path: std::ops::Range<usize>,
}

#[derive(Clone, Default)]
struct Block {
    paths: String,
    rows: Vec<Row>,
}

mod borrowed {
    #[derive(Debug, serde::Serialize)]
    pub(super) struct Entry<'a> {
        pub id: u32,
        pub path: &'a str,
    }
}

impl Block {
    fn add(&mut self, id: u32, path: &str, limits: &Limits) -> Result<bool> {
        let trimmed = path.trim();
        if id == 0 || trimmed.is_empty() || path.len() > limits.path_bytes || path.contains('\0') {
            return Ok(false);
        }
        if self.rows.len() == limits.entries {
            return Err(Error::Limit("listfile entries"));
        }
        self.push(id, trimmed);
        Ok(true)
    }

    fn push(&mut self, id: u32, path: &str) {
        let start = self.paths.len();
        if path.is_ascii() {
            self.paths.push_str(path);
        } else {
            self.paths.push_str(&path.replace('\\', "/").to_lowercase());
        }
        self.rows.push(Row {
            id,
            path: start..self.paths.len(),
        });
    }

    fn canonicalize(&mut self) {
        let mut bytes = std::mem::take(&mut self.paths).into_bytes();
        normalize_ascii(&mut bytes);
        self.paths = String::from_utf8(bytes).expect("ASCII normalization preserves UTF-8");
        self.sort();
    }

    fn sort(&mut self) {
        let cmp = |a: &Row, b: &Row| {
            a.id.cmp(&b.id)
                .then_with(|| self.paths[a.path.clone()].cmp(&self.paths[b.path.clone()]))
        };
        if self.rows.windows(2).all(|w| w[0].id < w[1].id) {
            return;
        }
        if self.rows.len() > 16384 {
            self.rows.par_sort_unstable_by(cmp);
        } else {
            self.rows.sort_unstable_by(cmp);
        }
        self.rows.dedup_by(|a, b| cmp(a, b).is_eq());
    }

    fn parse_lines(&mut self, bytes: &[u8], limits: &Limits) -> Result<usize> {
        let mut rejected = 0;
        let mut unescaped = String::new();
        let mut add_line = |line: &str| -> Result<()> {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return Ok(());
            }
            if let Some((id, field)) = split_id(line) {
                let path = match csv_path(field) {
                    CsvPath::Literal(path) => path,
                    CsvPath::Escaped(path) => {
                        unescape_quotes(path, &mut unescaped);
                        &unescaped
                    }
                };
                if self.add(id, path, limits)? {
                    return Ok(());
                }
            }
            rejected += 1;
            Ok(())
        };
        if let Ok(text) = std::str::from_utf8(bytes) {
            for line in text.lines() {
                add_line(line)?;
            }
        } else {
            let mut invalid_utf8 = 0;
            for bytes in bytes.split(|&b| b == b'\n') {
                match std::str::from_utf8(bytes) {
                    Ok(line) => add_line(line)?,
                    Err(_) => invalid_utf8 += 1,
                }
            }
            rejected += invalid_utf8;
        }
        Ok(rejected)
    }
}

#[derive(Clone)]
enum Segment {
    Indexed(Block),
    // Strictly increasing IDs need only one seek point per 64 records.
    Ordered {
        lines: Bytes,
        canonical: OnceLock<String>,
        seeks: Vec<(u32, usize)>,
        count: usize,
        last: u32,
    },
}

impl Segment {
    fn ordered(chunk: &mut BytesMut, limits: &Limits) -> Option<Self> {
        if !chunk.is_ascii() || memchr::memchr(0, chunk).is_some() {
            return None;
        }
        let mut seeks = Vec::new();
        let (mut last, mut count) = (0, 0usize);
        let mut start = 0;
        let ends = memchr::memchr_iter(b'\n', chunk)
            .chain((!chunk.is_empty() && chunk.last() != Some(&b'\n')).then_some(chunk.len()));
        for end in ends {
            let line = &chunk[start..end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let (id, at) = decimal_prefix(line)?;
            let path = &line[at..];
            if id <= last
                || path.len() > limits.path_bytes
                || *path.first()? <= b' '
                || path[0] == b'"'
                || *path.last()? <= b' '
            {
                return None;
            }
            if count.is_multiple_of(64) {
                seeks.push((id, start));
            }
            start = end + 1;
            last = id;
            count += 1;
        }
        let lines = std::mem::take(chunk).freeze();
        Some(Self::Ordered {
            lines,
            canonical: OnceLock::new(),
            seeks,
            count,
            last,
        })
    }

    fn len(&self) -> usize {
        match self {
            Self::Indexed(b) => b.rows.len(),
            Self::Ordered { count, .. } => *count,
        }
    }

    fn bounds(&self) -> Option<(u32, u32)> {
        match self {
            Self::Indexed(b) => Some((b.rows.first()?.id, b.rows.last()?.id)),
            Self::Ordered { seeks, last, .. } => Some((seeks.first()?.0, *last)),
        }
    }

    fn text(&self) -> &str {
        match self {
            Self::Indexed(b) => &b.paths,
            Self::Ordered {
                lines, canonical, ..
            } => canonical.get_or_init(|| {
                let mut bytes = lines.to_vec();
                normalize_ascii(&mut bytes);
                // SAFETY: ordered segments contain only ASCII.
                unsafe { String::from_utf8_unchecked(bytes) }
            }),
        }
    }

    fn raw(&self) -> &[u8] {
        match self {
            Self::Indexed(b) => b.paths.as_bytes(),
            Self::Ordered { lines, .. } => lines,
        }
    }

    fn entries(&self, id: Option<u32>) -> impl Iterator<Item = borrowed::Entry<'_>> {
        use rayon::iter::Either;
        match self {
            Self::Indexed(b) => {
                let rows = if let Some(id) = id {
                    let from = b.rows.partition_point(|r| r.id < id);
                    let tail = &b.rows[from..];
                    &tail[..tail.partition_point(|r| r.id == id)]
                } else {
                    &b.rows
                };
                Either::Left(rows.iter().map(|r| borrowed::Entry {
                    id: r.id,
                    path: &b.paths[r.path.clone()],
                }))
            }
            Self::Ordered { seeks, .. } => {
                let lines = self.text();
                let slice = if let Some(id) = id {
                    let stop = seeks.partition_point(|&(start, _)| start <= id);
                    let start = seeks[stop.saturating_sub(1)].1;
                    &lines[start..seeks.get(stop).map_or(lines.len(), |&(_, end)| end)]
                } else {
                    lines
                };
                Either::Right(slice.lines().filter_map(move |line| {
                    let (key, path) = split_id(line)?;
                    id.is_none_or(|id| id == key).then(|| borrowed::Entry {
                        id: key,
                        path: path.trim(),
                    })
                }))
            }
        }
    }
}

fn normalize_ascii(bytes: &mut [u8]) {
    const LANES: u64 = 0x0101_0101_0101_0101;
    const HIGH: u64 = LANES * 0x80;
    let (words, tail) = bytes.as_chunks_mut::<8>();
    for word in words {
        let raw = u64::from_ne_bytes(*word);
        // Clearing the high bits keeps additions independent in each byte.
        // Only original ASCII lanes may change, including on UTF-8 input.
        let low = raw & !HIGH;
        let upper = (low + LANES * (0x80 - b'A') as u64)
            & !(low + LANES * (0x7f - b'Z') as u64)
            & !raw
            & HIGH;
        let slash = low ^ (LANES * u64::from(b'\\'));
        let slash_match = !(slash + LANES * 0x7f) & !raw & HIGH;
        *word =
            ((raw | (upper >> 2)) ^ ((slash_match >> 7) * u64::from(b'\\' ^ b'/'))).to_ne_bytes();
    }
    for b in tail {
        *b = if *b == b'\\' {
            b'/'
        } else {
            b.to_ascii_lowercase()
        };
    }
}

fn normalize(path: &str) -> Cow<'_, str> {
    let path = path.trim();
    if path
        .bytes()
        .all(|b| b.is_ascii() && !b.is_ascii_uppercase() && b != b'\\')
    {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(path.replace('\\', "/").to_lowercase())
    }
}

fn serialize_entries<S: serde::Serializer>(
    blocks: &[Segment],
    ser: S,
) -> std::result::Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = ser.serialize_seq(Some(blocks.iter().map(Segment::len).sum()))?;
    for entry in blocks.iter().flat_map(|b| b.entries(None)) {
        seq.serialize_element(&entry)?;
    }
    seq.end()
}

impl std::fmt::Debug for Listfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let entries = std::fmt::from_fn(|f| {
            f.debug_list()
                .entries(self.entries.iter().flat_map(|b| b.entries(None)))
                .finish()
        });
        f.debug_struct("Listfile")
            .field("format", &self.format)
            .field("entries", &entries)
            .field("rejected", &self.rejected)
            .finish()
    }
}

fn deserialize_entries<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> std::result::Result<Vec<Segment>, D::Error> {
    let entries = Vec::<Entry>::deserialize(de)?;
    let mut block = Block::default();
    for Entry { id, path } in entries {
        let path = path.trim();
        if id == 0 || path.is_empty() || path.contains('\0') {
            return Err(serde::de::Error::custom("invalid listfile entry"));
        }
        block.push(id, path);
    }
    block.canonicalize();
    Ok(vec![Segment::Indexed(block)])
}

fn decimal_prefix(line: &[u8]) -> Option<(u32, usize)> {
    // Up to nine decimal digits fit in u32 without an overflow check.
    let mut id = 0;
    for (i, &b) in line.iter().take(10).enumerate() {
        match b {
            b';' | b',' if i != 0 => return Some((id, i + 1)),
            b'0'..=b'9' if i < 9 => id = id * 10 + u32::from(b - b'0'),
            _ => break,
        }
    }
    None
}

fn split_id(line: &str) -> Option<(u32, &str)> {
    if let Some((id, at)) = decimal_prefix(line.as_bytes()) {
        return Some((id, &line[at..]));
    }
    let (id, path) = line.trim_start_matches('\u{feff}').split_once([';', ','])?;
    Some((id.trim().parse().ok()?, path))
}

enum CsvPath<'a> {
    Literal(&'a str),
    Escaped(&'a str),
}

fn csv_path(path: &str) -> CsvPath<'_> {
    let path = path.trim();
    match path.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(s) if s.contains("\"\"") => CsvPath::Escaped(s),
        Some(s) => CsvPath::Literal(s),
        None => CsvPath::Literal(path),
    }
}

fn unescape_quotes(mut path: &str, out: &mut String) {
    out.clear();
    while let Some((prefix, rest)) = path.split_once("\"\"") {
        out.push_str(prefix);
        out.push('"');
        path = rest;
    }
    out.push_str(path);
}

pub(crate) fn text_entry(line: &str) -> Option<(u32, Cow<'_, str>)> {
    let (id, field) = split_id(line)?;
    let path = match csv_path(field) {
        CsvPath::Literal(path) => Cow::Borrowed(path),
        CsvPath::Escaped(path) => {
            let mut out = String::new();
            unescape_quotes(path, &mut out);
            Cow::Owned(out)
        }
    };
    Some((id, path))
}

impl Listfile {
    /// Read the ID/path pairs from community CSV or wow.export text.
    pub fn parse_text(format: Format, bytes: &[u8], limits: &Limits) -> Result<Self> {
        Self::check_text(format, bytes.len(), limits)?;
        let buffer = if bytes.len() >= 4 * TEXT_BLOCK_BYTES {
            let mut buffer = BytesMut::zeroed(bytes.len());
            buffer
                .par_chunks_mut(TEXT_BLOCK_BYTES)
                .zip(bytes.par_chunks(TEXT_BLOCK_BYTES))
                .for_each(|(dst, src)| dst.copy_from_slice(src));
            buffer
        } else {
            BytesMut::from(bytes)
        };
        Self::parse_chunks(format, buffer, limits)
    }

    /// Import a file read into memory, retaining its allocation for ordered text.
    pub fn parse_owned_text(format: Format, bytes: Vec<u8>, limits: &Limits) -> Result<Self> {
        Self::check_text(format, bytes.len(), limits)?;
        Self::parse_chunks(format, Bytes::from(bytes).into(), limits)
    }

    fn check_text(format: Format, len: usize, limits: &Limits) -> Result<()> {
        if format == Format::WowexportBinary {
            return Err(Error::Invalid("text listfile kind"));
        }
        if len > limits.bytes {
            return Err(Error::Limit("listfile bytes"));
        }
        Ok(())
    }

    fn parse_chunks(format: Format, mut rest: BytesMut, limits: &Limits) -> Result<Self> {
        if rest.starts_with(b"\xef\xbb\xbf") {
            rest.advance(3);
        }
        let mut chunks = Vec::new();
        while rest.len() > TEXT_BLOCK_BYTES {
            let Some(end) = rest[TEXT_BLOCK_BYTES..].iter().position(|&b| b == b'\n') else {
                break;
            };
            chunks.push(rest.split_to(TEXT_BLOCK_BYTES + end + 1));
        }
        chunks.push(rest);
        let accepted = AtomicUsize::new(0);
        let rejected = AtomicUsize::new(0);
        let parse = |mut chunk: BytesMut| -> Result<Segment> {
            let (segment, count) = if let Some(segment) = Segment::ordered(&mut chunk, limits) {
                let count = segment.len();
                (segment, count)
            } else {
                let mut block = Block::default();
                rejected.fetch_add(block.parse_lines(&chunk, limits)?, Relaxed);
                let count = block.rows.len();
                block.canonicalize();
                (Segment::Indexed(block), count)
            };
            if accepted.fetch_add(count, Relaxed) + count > limits.entries {
                return Err(Error::Limit("listfile entries"));
            }
            Ok(segment)
        };
        let mut entries = if chunks.len() == 1 {
            chunks.into_iter().map(parse).collect::<Result<Vec<_>>>()?
        } else {
            chunks
                .into_par_iter()
                .map(parse)
                .collect::<Result<Vec<_>>>()?
        };
        entries.retain(|block| block.len() != 0);
        if entries.is_empty() {
            return Err(Error::Invalid("empty listfile"));
        }
        // A globally ordered file can keep its independently sorted blocks in place.
        if !entries
            .windows(2)
            .all(|w| w[0].bounds().unwrap().1 < w[1].bounds().unwrap().0)
        {
            let mut merged = Block {
                paths: String::with_capacity(entries.iter().map(|b| b.text().len()).sum()),
                rows: Vec::with_capacity(entries.iter().map(Segment::len).sum()),
            };
            for entry in entries.iter().flat_map(|b| b.entries(None)) {
                let start = merged.paths.len();
                merged.paths.push_str(entry.path);
                merged.rows.push(Row {
                    id: entry.id,
                    path: start..merged.paths.len(),
                });
            }
            merged.sort();
            entries = vec![Segment::Indexed(merged)];
        }
        Ok(Self {
            format,
            entries,
            rejected: rejected.into_inner(),
        })
    }

    /// Required component names in wow.export binary listfile order.
    pub fn binary_components() -> impl Iterator<Item = &'static str> {
        [INDEX].into_iter().chain(POOLS)
    }

    /// Read wow.export's big-endian ID index and component string pools.
    pub fn parse_binary(components: &BTreeMap<String, &[u8]>, limits: &Limits) -> Result<Self> {
        let get = |key| {
            components
                .get(key)
                .copied()
                .ok_or_else(|| Error::Missing(format!("listfile component {key}")))
        };
        let index = get(INDEX)?;
        let (records, tail) = index.as_chunks::<9>();
        if records.is_empty() || !tail.is_empty() {
            return Err(Error::Invalid("binary listfile index"));
        }
        let pools = POOLS.into_iter().map(get).collect::<Result<Vec<_>>>()?;
        let size = pools.iter().try_fold(index.len(), |len, pool| {
            len.checked_add(pool.len())
                .ok_or(Error::Limit("listfile bytes"))
        })?;
        if size > limits.bytes || records.len() > limits.entries {
            return Err(Error::Limit("binary listfile"));
        }
        let mut block = Block::default();
        let mut rejected = 0;
        for entry in records {
            let id = u32::from_be_bytes(array(entry, 0)?);
            let pos = u32::from_be_bytes(array(entry, 4)?) as usize;
            let pool = pools
                .get(usize::from(entry[8]))
                .ok_or(Error::Invalid("listfile string pool"))?;
            let text = pool
                .get(pos..)
                .ok_or(Error::Invalid("listfile string offset"))?;
            let capped = text.len().min(limits.path_bytes.saturating_add(1));
            if !block.add(id, cstr(&text[..capped])?, limits)? {
                rejected += 1;
            }
        }
        if block.rows.is_empty() {
            return Err(Error::Invalid("empty listfile"));
        }
        block.canonicalize();
        Ok(Self {
            format: Format::WowexportBinary,
            entries: vec![Segment::Indexed(block)],
            rejected,
        })
    }

    /// Search ID, extension, full path and substring. Stop after the first omitted match.
    pub fn search(&self, query: &Query) -> Matches {
        let needle = query.query.as_deref().map(normalize);
        let path = query.path.as_deref().map(normalize);
        let extension = query
            .extension
            .as_deref()
            .map(|s| s.trim_start_matches('.').to_lowercase());
        let blocks = if let Some(id) = query.file_id {
            // ID ranges of distinct blocks do not overlap.
            let i = self
                .entries
                .partition_point(|b| b.bounds().is_none_or(|(_, last)| last < id));
            self.entries.get(i..=i).unwrap_or(&[])
        } else {
            &self.entries[..]
        };
        let finder = path
            .as_deref()
            .filter(|_| query.file_id.is_none())
            .map(|path| {
                // Directory prefixes recur throughout listfiles. Test the leaf first.
                let leaf = path.rsplit('/').next().unwrap_or(path);
                let stable = leaf
                    .as_bytes()
                    .split(|b| b.is_ascii_alphabetic() || !b.is_ascii())
                    .max_by_key(|s| s.len())
                    .unwrap_or_default();
                let raw = stable.len() >= 3;
                (
                    memchr::memmem::Finder::new(if raw { stable } else { leaf.as_bytes() }),
                    raw,
                )
            });
        let candidate = |block: &Segment| {
            finder.as_ref().is_none_or(|(f, raw)| {
                f.find(if *raw {
                    block.raw()
                } else {
                    block.text().as_bytes()
                })
                .is_some()
            })
        };
        let candidates = finder
            .as_ref()
            .filter(|_| blocks.len() >= 4)
            .map(|_| blocks.par_iter().map(&candidate).collect::<Vec<_>>());
        let mut matches = blocks
            .iter()
            .enumerate()
            .filter(|(i, block)| {
                if let Some(found) = &candidates {
                    return found[*i];
                }
                candidate(block)
            })
            .flat_map(|(_, b)| b.entries(query.file_id))
            .filter(|e| {
                path.as_deref().is_none_or(|p| p == e.path)
                    && needle.as_deref().is_none_or(|n| e.path.contains(n))
                    && extension.as_ref().is_none_or(|ext| {
                        e.path
                            .rsplit('/')
                            .next()
                            .and_then(|name| name.rsplit_once('.'))
                            .is_some_and(|(_, suffix)| suffix == ext)
                    })
            });
        let entries = matches
            .by_ref()
            .take(query.limit)
            .map(|e| Entry {
                id: e.id,
                path: e.path.to_owned(),
            })
            .collect();
        Matches {
            entries,
            truncated: matches.next().is_some(),
        }
    }
}
