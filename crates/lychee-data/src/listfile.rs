//! Bounded WoW listfile import and file ID/path search.

use crate::binary::{array, cstr};
use crate::{Error, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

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
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Listfile {
    pub format: Format,
    #[serde(deserialize_with = "deserialize_entries")]
    entries: Vec<Entry>,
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

fn normalize(path: &str) -> String {
    path.trim().replace('\\', "/").to_lowercase()
}

fn sort_entries(entries: &mut Vec<Entry>) {
    entries.sort_unstable();
    entries.dedup();
}

fn deserialize_entries<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> std::result::Result<Vec<Entry>, D::Error> {
    let mut entries = Vec::<Entry>::deserialize(de)?;
    for entry in &mut entries {
        entry.path = normalize(&entry.path);
        if entry.id == 0 || entry.path.is_empty() || entry.path.contains('\0') {
            return Err(serde::de::Error::custom("invalid listfile entry"));
        }
    }
    sort_entries(&mut entries);
    Ok(entries)
}

pub(crate) fn text_entry(line: &str) -> Option<(u32, Cow<'_, str>)> {
    let (id, path) = line.trim_start_matches('\u{feff}').split_once([';', ','])?;
    let path = path.trim();
    let path = match path.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(s) if s.contains("\"\"") => Cow::Owned(s.replace("\"\"", "\"")),
        Some(s) => Cow::Borrowed(s),
        None => Cow::Borrowed(path),
    };
    Some((id.trim().parse().ok()?, path))
}

impl Listfile {
    /// Read the ID/path pairs from community CSV or wow.export text.
    pub fn parse_text(format: Format, bytes: &[u8], limits: &Limits) -> Result<Self> {
        if format == Format::WowexportBinary {
            return Err(Error::Invalid("text listfile kind"));
        }
        if bytes.len() > limits.bytes {
            return Err(Error::Limit("listfile bytes"));
        }
        let mut result = Self {
            format,
            entries: Vec::new(),
            rejected: 0,
        };
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        for line in bytes.split(|&b| b == b'\n') {
            let Ok(line) = std::str::from_utf8(line) else {
                result.rejected += 1;
                continue;
            };
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((id, path)) = text_entry(line) else {
                result.rejected += 1;
                continue;
            };
            result.add(id, &path, limits)?;
        }
        result.finish()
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
        let mut result = Self {
            format: Format::WowexportBinary,
            entries: Vec::new(),
            rejected: 0,
        };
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
            result.add(id, cstr(&text[..capped])?, limits)?;
        }
        result.finish()
    }

    fn add(&mut self, id: u32, path: &str, limits: &Limits) -> Result<()> {
        if id == 0
            || path.trim().is_empty()
            || path.len() > limits.path_bytes
            || path.contains('\0')
        {
            self.rejected += 1;
        } else {
            if self.entries.len() >= limits.entries {
                return Err(Error::Limit("listfile entries"));
            }
            self.entries.push(Entry {
                id,
                path: normalize(path),
            });
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Self> {
        if self.entries.is_empty() {
            return Err(Error::Invalid("empty listfile"));
        }
        sort_entries(&mut self.entries);
        Ok(self)
    }

    /// Search ID, extension, full path and substring. Stop after the first omitted match.
    pub fn search(&self, query: &Query) -> Matches {
        let needle = query.query.as_deref().map(normalize);
        let path = query.path.as_deref().map(normalize);
        let extension = query
            .extension
            .as_deref()
            .map(|s| s.trim_start_matches('.').to_lowercase());
        let entries = if let Some(id) = query.file_id {
            let start = self.entries.partition_point(|row| row.id < id);
            let end = self.entries.partition_point(|row| row.id <= id);
            &self.entries[start..end]
        } else {
            &self.entries[..]
        };
        let mut matches = entries.iter().filter(|entry| {
            needle
                .as_ref()
                .is_none_or(|needle| entry.path.contains(needle))
                && path.as_ref().is_none_or(|path| &entry.path == path)
                && extension.as_ref().is_none_or(|ext| {
                    entry
                        .path
                        .rsplit('/')
                        .next()
                        .and_then(|name| name.rsplit_once('.'))
                        .is_some_and(|(_, suffix)| suffix == ext)
                })
        });
        let entries = matches.by_ref().take(query.limit).cloned().collect();
        Matches {
            entries,
            truncated: matches.next().is_some(),
        }
    }
}
