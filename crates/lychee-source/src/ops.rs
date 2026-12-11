//! Agent-facing queries, version comparison, and addon validation.
use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    env, fs,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use fst::{IntoStreamer, Streamer};
use lychee_core::{ProductCatalog, ProductId};
use lychee_wow_lua::{
    analyzer::{Analysis, LuaUnit, Relationship, RelationshipKind, WowLuaAnalyzer},
    api_doc::{ApiKind, ApiRecord, export_api_definition_chunks_for_limit, export_api_definitions},
    builtins,
    encoding::{Document, EncodingWarning},
    flow::{FlowReport, analyze_flow},
    toc::{LoadClosure, LoadContext, LoadStatus, LoadStep, load_closure, parse_toc},
    widgets,
    xml::{Frame, InlineScript, parse_xml},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Result,
    git_store::AddonTree,
    index::{ArchivedEdgeRow, ArchivedSymbolRow, Coverage, SnapshotFile, Topic, decode_edge},
    invalid,
};

const MAX_PAGE: usize = 500;
const MAX_OFFSET: usize = 100_000;
const MAX_LINES: usize = 500;

// Entries contain only owned metadata and row numbers, so reopening the same verified
// archive can reuse them without extending an mmap's lifetime.
type InterfaceVersions = VecDeque<((ProductId, String), Vec<u32>)>;

#[derive(Default)]
struct Lookups {
    interfaces: Mutex<InterfaceVersions>,
    lines: OnceLock<Vec<OnceLock<FileLines>>>,
    files: OnceLock<FileOrder>,
    predicates: OnceLock<bool>,
    builtins: OnceLock<Vec<ApiRecord>>,
    builtin_typedefs: OnceLock<Vec<ApiRecord>>,
    builtin_names: OnceLock<HashSet<String>>,
    builtin_folded: OnceLock<Vec<String>>,
    api_records: OnceLock<Vec<OnceLock<Box<ApiRecord>>>>,
    names: OnceLock<FoldedNames>,
    outgoing: OnceLock<EdgeBuckets>,
    methods: OnceLock<EdgeBuckets>,
    registrations: OnceLock<RegistrationsCsr>,
    events: OnceLock<context::EventIndex>,
    usage: Mutex<context::UsagePostings>,
    bundles: Mutex<context::ApiBundles>,
    flow_api: OnceLock<Vec<ApiRecord>>,
}

fn lookups(index: &SnapshotFile) -> Arc<Lookups> {
    type Entry = (blake3::Hash, Arc<Lookups>);
    static RECENT: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let digest = index.digest();
    if let Some((_, lookup)) = recent.iter().find(|(key, _)| *key == digest) {
        return Arc::clone(lookup);
    }
    let result = Arc::new(Lookups::default());
    recent.truncate(7);
    recent.push_front((digest, Arc::clone(&result)));
    result
}

impl Lookups {
    fn api_record(&self, index: &SnapshotFile, id: u32) -> Result<&ApiRecord> {
        let rows = self.api_records.get_or_init(|| {
            (0..index.coverage().api_records)
                .map(|_| OnceLock::new())
                .collect()
        });
        let slot = &rows[id as usize];
        if let Some(record) = slot.get() {
            return Ok(record);
        }
        let record = Box::new(index.api_at(id as usize)?);
        Ok(slot.get_or_init(|| record))
    }

    fn has_predicates(&self, index: &SnapshotFile) -> bool {
        *self.predicates.get_or_init(|| {
            index
                .symbols()
                .iter()
                .any(|r| r.api.is_some() && r.kind == "predicate")
        })
    }

    fn builtin_records(&self, index: &SnapshotFile) -> &[ApiRecord] {
        self.builtins.get_or_init(|| {
            if self.has_predicates(index) {
                builtins::builtin_records()
            } else {
                builtins::builtin_records_for_api(&[])
            }
        })
    }

    fn builtin_typedefs(&self) -> &[ApiRecord] {
        self.builtin_typedefs
            .get_or_init(builtins::builtin_typedefs)
    }

    fn builtin_api(&self, index: &SnapshotFile) -> impl Iterator<Item = &ApiRecord> {
        self.builtin_records(index)
            .iter()
            .chain(self.builtin_typedefs().iter())
    }

    fn has_builtin_api(&self, index: &SnapshotFile, name: &str) -> bool {
        let names = self
            .builtin_names
            .get_or_init(|| self.builtin_api(index).map(|r| r.name.clone()).collect());
        names.contains(name)
    }

    fn files(&self, index: &SnapshotFile) -> &FileOrder {
        self.files.get_or_init(|| {
            let penalties: Vec<_> = index
                .files()
                .iter()
                .map(|f| path_penalty(f.path.as_str()))
                .collect();
            let mut order: Vec<_> = (0..penalties.len()).collect();
            order.sort_by_key(|&i| penalties[i]);
            FileOrder {
                allowed: index
                    .files()
                    .iter()
                    .map(|f| path_allowed_for_query(f.path.as_str(), None))
                    .collect(),
                penalties,
                order,
                grams: Mutex::default(),
            }
        })
    }

    fn outgoing<'a>(
        &'a self,
        index: &'a SnapshotFile,
        name: &'a str,
    ) -> impl Iterator<Item = usize> + 'a {
        self.outgoing
            .get_or_init(|| EdgeBuckets::new(index, |e| Some(e.from.as_str())))
            .bucket(name)
            .filter(move |&id| index.edges()[id].from == name)
    }

    fn method_calls<'a>(
        &'a self,
        index: &'a SnapshotFile,
        method: &'a str,
    ) -> impl Iterator<Item = usize> + 'a {
        fn method_name(e: &ArchivedEdgeRow) -> Option<&str> {
            if e.kind != 0 {
                return None;
            }
            e.to.as_str().rsplit_once('.').map(|(_, method)| method)
        }
        self.methods
            .get_or_init(|| EdgeBuckets::new(index, method_name))
            .bucket(method)
            .filter(move |&id| method_name(&index.edges()[id]) == Some(method))
    }

    fn registrations(&self, index: &SnapshotFile) -> &RegistrationsCsr {
        self.registrations
            .get_or_init(|| RegistrationsCsr::load_or_build(index))
    }
}

fn reject_if_existing(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => lychee_core::reject_symlink_or_reparse(path).map(|_| ()),
    }
}

fn src_secondary_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    #[cfg(not(windows))]
    let base = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })?;
    let dir = base.join("lycheedev-src-idx-v2");
    if dir.exists() {
        lychee_core::reject_symlink_or_reparse(&dir).ok()?;
    } else if lychee_core::is_read_only_mode() {
        return None;
    } else {
        fs::create_dir_all(&dir).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        lychee_core::reject_symlink_or_reparse(&dir).ok()?;
    }
    Some(dir)
}

fn read_secondary_cache(path: &Path, magic: &[u8; 8], digest: blake3::Hash) -> Option<Vec<u8>> {
    lychee_core::reject_symlink_or_reparse(path).ok()?;
    let mut bytes = fs::read(path).ok()?;
    if bytes.len() < 80 || &bytes[..8] != magic || &bytes[8..40] != digest.as_bytes() {
        return None;
    }
    let payload_len = bytes.len() - 32;
    if blake3::hash(&bytes[..payload_len]).as_bytes() != &bytes[payload_len..] {
        return None;
    }
    bytes.truncate(payload_len);
    Some(bytes)
}

fn publish_secondary_cache(path: &Path, mut buf: Vec<u8>) {
    if lychee_core::is_read_only_mode() {
        return;
    }
    let checksum = blake3::hash(&buf);
    buf.extend_from_slice(checksum.as_bytes());
    let _ = lychee_core::replace_output(path, |w| w.write_all(&buf));
}

struct RegistrationsCsr {
    offsets: Vec<u32>,
    edges: Vec<u32>,
}

fn read_words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&word| u32::from_le_bytes(word))
        .collect()
}

impl RegistrationsCsr {
    const MAGIC: &'static [u8; 8] = b"LYCREG02";

    fn for_file(&self, file_id: usize) -> &[u32] {
        let Some(&start) = self.offsets.get(file_id) else {
            return &[];
        };
        let Some(&end) = self.offsets.get(file_id + 1) else {
            return &[];
        };
        &self.edges[start as usize..end as usize]
    }

    fn cache_path(digest: blake3::Hash) -> Option<PathBuf> {
        Some(src_secondary_cache_dir()?.join(format!("reg-{}.bin", digest.to_hex())))
    }

    fn load_or_build(index: &SnapshotFile) -> Self {
        let digest = index.digest();
        let persist = index.files().len() >= 128;
        if persist
            && let Some(path) = Self::cache_path(digest)
            && let Some(loaded) =
                Self::try_load(&path, digest, index.files().len(), index.edges().len())
        {
            return loaded;
        }
        let n_files = index.files().len();
        let mut counts = vec![0u32; n_files];
        let mut total = 0usize;
        for edge in index.edges().iter().filter(|e| e.kind == 1) {
            counts[edge.file.to_native() as usize] += 1;
            total += 1;
        }
        let mut offsets = Vec::with_capacity(n_files + 1);
        let mut cur = 0u32;
        offsets.push(0);
        for c in &counts {
            cur += *c;
            offsets.push(cur);
        }
        let mut edges = vec![0u32; total];
        let mut write_pos = offsets[..n_files].to_vec();
        for (id, edge) in index
            .edges()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == 1)
        {
            let fid = edge.file.to_native() as usize;
            let pos = write_pos[fid] as usize;
            edges[pos] = id as u32;
            write_pos[fid] += 1;
        }
        let csr = Self { offsets, edges };
        if persist && let Some(path) = Self::cache_path(digest) {
            csr.save(&path, digest);
        }
        csr
    }

    fn try_load(path: &Path, digest: blake3::Hash, n_files: usize, n_edges: usize) -> Option<Self> {
        let bytes = read_secondary_cache(path, Self::MAGIC, digest)?;
        let payload_len = bytes.len();
        let stored_files = u32::from_le_bytes(bytes[40..44].try_into().ok()?) as usize;
        let stored_edges = u32::from_le_bytes(bytes[44..48].try_into().ok()?) as usize;
        if stored_files != n_files || stored_edges > n_edges {
            return None;
        }
        let expected_len = 48usize
            .checked_add((stored_files + 1).checked_mul(4)?)?
            .checked_add(stored_edges.checked_mul(4)?)?;
        if payload_len != expected_len {
            return None;
        }
        let off_end = 48 + (stored_files + 1) * 4;
        let offsets: Vec<u32> = read_words(&bytes[48..off_end]);
        if *offsets.first()? != 0
            || *offsets.last()? as usize != stored_edges
            || offsets.windows(2).any(|w| w[0] > w[1])
        {
            return None;
        }
        let edges: Vec<u32> = read_words(&bytes[off_end..payload_len]);
        if edges.iter().any(|&id| (id as usize) >= n_edges) {
            return None;
        }
        Some(Self { offsets, edges })
    }

    fn save(&self, path: &Path, digest: blake3::Hash) {
        if reject_if_existing(path).is_err() {
            return;
        }
        let n_files = self.offsets.len().saturating_sub(1);
        let n_edges = self.edges.len();
        let mut buf = Vec::with_capacity(80 + self.offsets.len() * 4 + n_edges * 4);
        buf.extend_from_slice(Self::MAGIC);
        buf.extend_from_slice(digest.as_bytes());
        buf.extend_from_slice(&(n_files as u32).to_le_bytes());
        buf.extend_from_slice(&(n_edges as u32).to_le_bytes());
        for &v in self.offsets.iter().chain(&self.edges) {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        publish_secondary_cache(path, buf);
    }
}

type CandidateBlocks = Arc<[OnceLock<Vec<usize>>]>;

struct FileOrder {
    allowed: Vec<bool>,
    penalties: Vec<usize>,
    order: Vec<usize>,
    grams: Mutex<VecDeque<([u8; 8], CandidateBlocks)>>,
}

impl FileOrder {
    // A shared suffix only identifies candidate files. Each result is still matched
    // against the full literal and the live page's topic and line exclusions.
    fn candidate_blocks(&self, gram: &[u8; 8]) -> CandidateBlocks {
        let mut grams = self.grams.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, blocks)) = grams.iter().find(|(g, _)| g == gram) {
            return Arc::clone(blocks);
        }
        let blocks: CandidateBlocks = (0..self.order.len().div_ceil(64))
            .map(|_| OnceLock::new())
            .collect();
        grams.truncate(31);
        grams.push_front((*gram, Arc::clone(&blocks)));
        blocks
    }
}

// Store links in archive order. The full name is compared in the mmap on lookup,
// so neither names nor per-symbol vectors need to be copied into the index.
struct EdgeBuckets {
    hash: RandomState,
    heads: Vec<usize>,
    next: Vec<usize>,
}

impl EdgeBuckets {
    const END: usize = usize::MAX;

    fn new(index: &SnapshotFile, key: fn(&ArchivedEdgeRow) -> Option<&str>) -> Self {
        let edges = index.edges();
        let size = edges.len().div_ceil(4).next_power_of_two();
        let mut buckets = Self {
            hash: RandomState::new(),
            heads: vec![Self::END; size],
            next: vec![Self::END; edges.len()],
        };
        for (id, edge) in edges.iter().enumerate().rev() {
            if let Some(name) = key(edge) {
                let bucket = buckets.slot(name);
                buckets.next[id] = std::mem::replace(&mut buckets.heads[bucket], id);
            }
        }
        buckets
    }

    fn slot(&self, name: &str) -> usize {
        self.hash.hash_one(name) as usize & (self.heads.len() - 1)
    }

    fn bucket(&self, name: &str) -> impl Iterator<Item = usize> + '_ {
        let mut id = self.heads[self.slot(name)];
        std::iter::from_fn(move || {
            if id == Self::END {
                return None;
            }
            let current = id;
            id = self.next[id];
            Some(current)
        })
    }
}

fn named_rows<'a>(
    index: &'a SnapshotFile,
    map: &fst::Map<&[u8]>,
    name: &str,
) -> &'a [ArchivedSymbolRow] {
    map.get(name)
        .map_or(&[], |start| rows_at(index, start as usize, name.as_bytes()))
}

fn rows_at<'a>(index: &'a SnapshotFile, start: usize, name: &[u8]) -> &'a [ArchivedSymbolRow] {
    let rows = &index.symbols()[start..];
    &rows[..rows.partition_point(|row| row.name.as_bytes() == name)]
}

// Store each distinct spelling once in a contiguous search buffer. Row numbers
// still refer to the original, case-sensitive order.
type NamePostings = VecDeque<(String, Arc<[usize]>)>;

struct FoldedNames {
    text: Vec<u8>,
    starts: Vec<(usize, usize)>,
    postings: Mutex<NamePostings>,
}

impl FoldedNames {
    const MAGIC: &'static [u8; 8] = b"LYCFLD02";

    fn cache_path(digest: blake3::Hash) -> Option<PathBuf> {
        Some(src_secondary_cache_dir()?.join(format!("folded-{}.bin", digest.to_hex())))
    }

    fn new(index: &SnapshotFile) -> Self {
        let digest = index.digest();
        let persist = index.symbols().len() >= 1024;
        if persist
            && let Some(path) = Self::cache_path(digest)
            && let Some(loaded) = Self::try_load(&path, digest, index.symbols().len())
        {
            return loaded;
        }
        let mut text = Vec::new();
        let mut starts = Vec::new();
        let mut row = 0;
        for group in index.symbols().chunk_by(|a, b| a.name == b.name) {
            starts.push((text.len(), row));
            text.extend(group[0].name.as_bytes().iter().map(u8::to_ascii_lowercase));
            text.push(0);
            row += group.len();
        }
        let built = Self {
            text,
            starts,
            postings: Mutex::default(),
        };
        if persist && let Some(path) = Self::cache_path(digest) {
            built.save(&path, digest);
        }
        built
    }

    fn try_load(path: &Path, digest: blake3::Hash, n_symbols: usize) -> Option<Self> {
        let bytes = read_secondary_cache(path, Self::MAGIC, digest)?;
        let payload_len = bytes.len();
        let n_starts = u32::from_le_bytes(bytes[40..44].try_into().ok()?) as usize;
        let text_len = u32::from_le_bytes(bytes[44..48].try_into().ok()?) as usize;
        let starts_end = 48usize.checked_add(n_starts.checked_mul(8)?)?;
        if payload_len != starts_end.checked_add(text_len)? {
            return None;
        }
        let starts: Vec<(usize, usize)> = bytes[48..starts_end]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                let a = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize;
                let b = u32::from_le_bytes([c[4], c[5], c[6], c[7]]) as usize;
                (a, b)
            })
            .collect();
        let text = bytes[starts_end..payload_len].to_vec();
        if !starts.is_empty() {
            if starts[0].0 != 0 || !text.ends_with(b"\0") {
                return None;
            }
            if starts
                .iter()
                .any(|&(off, row)| off >= text_len || row >= n_symbols)
            {
                return None;
            }
            if starts
                .windows(2)
                .any(|w| w[0].0 >= w[1].0 || w[0].1 >= w[1].1)
            {
                return None;
            }
        } else if !text.is_empty() {
            return None;
        }
        Some(Self {
            text,
            starts,
            postings: Mutex::default(),
        })
    }

    fn save(&self, path: &Path, digest: blake3::Hash) {
        if reject_if_existing(path).is_err() {
            return;
        }
        let mut buf = Vec::with_capacity(80 + self.starts.len() * 8 + self.text.len());
        buf.extend_from_slice(Self::MAGIC);
        buf.extend_from_slice(digest.as_bytes());
        buf.extend_from_slice(&(self.starts.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(self.text.len() as u32).to_le_bytes());
        for &(off, row) in &self.starts {
            buf.extend_from_slice(&(off as u32).to_le_bytes());
            buf.extend_from_slice(&(row as u32).to_le_bytes());
        }
        buf.extend_from_slice(&self.text);
        publish_secondary_cache(path, buf);
    }

    fn matching(&self, folded: &str, mut visit: impl FnMut(usize)) {
        let cached = self
            .postings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(needle, _)| needle == folded)
            .map(|(_, ids)| Arc::clone(ids));
        if let Some(ids) = cached {
            ids.iter().copied().for_each(visit);
            return;
        }
        let mut ids = Vec::new();
        let finder = memchr::memmem::Finder::new(folded.as_bytes());
        let mut offset = 0;
        while let Some(pos) = finder.find(&self.text[offset..]) {
            let next = self
                .starts
                .partition_point(|&(start, _)| start <= offset + pos);
            let end = self
                .starts
                .get(next)
                .map_or(self.text.len(), |&(start, _)| start);
            // A literal NUL in a query can also match a separator.
            if offset + pos + folded.len() < end {
                let id = self.starts[next - 1].1;
                visit(id);
                if ids.len() <= 8192 {
                    ids.push(id);
                }
            }
            offset = end;
        }
        if ids.len() <= 8192 {
            let mut postings = self.postings.lock().unwrap_or_else(|e| e.into_inner());
            postings.truncate(31);
            postings.push_front((folded.into(), ids.into()));
        }
    }
}

/// Default maximum size per emitted `.d.lua` file (below LuaLS's 500 KB preload limit).
pub const DEFAULT_DEF_CHUNK_BYTES: usize = 400 * 1024;

/// A literal or regex body search preceded by symbol lookup.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Query {
    pub text: String,
    pub topic: Option<Topic>,
    pub regex: bool,
    pub offset: usize,
    pub limit: Option<usize>,
}

/// The search layer that found a hit.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MatchLayer {
    Exact,
    Prefix,
    Declaration,
    Body,
}

/// A source hit with its position and matching symbol or line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Hit {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub end_line: usize,
    pub kind: String,
    pub topic: Topic,
    pub layer: MatchLayer,
}

/// One bounded page and the indexed coverage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Page<T> {
    pub commit: String,
    pub items: Vec<T>,
    pub truncated: bool,
    pub next_offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub coverage: Coverage,
}

pub(crate) struct PageBuilder<T> {
    offset: usize,
    limit: usize,
    skipped: usize,
    items: Vec<T>,
    truncated: bool,
}

impl<T> PageBuilder<T> {
    pub(crate) fn new(offset: usize, limit: Option<usize>) -> Result<Self> {
        if offset > MAX_OFFSET {
            return Err(input_error("pagination offset exceeds 100000"));
        }
        let limit = limit.unwrap_or(50).clamp(1, MAX_PAGE);
        Ok(Self {
            offset,
            limit,
            skipped: 0,
            items: Vec::with_capacity(limit),
            truncated: false,
        })
    }

    pub(crate) fn add(&mut self, item: T) -> bool {
        if self.skipped < self.offset {
            self.skipped += 1;
        } else if self.items.len() < self.limit {
            self.items.push(item);
        } else {
            self.truncated = true;
        }
        !self.truncated
    }

    pub(crate) fn finish(self, index: &SnapshotFile) -> Page<T> {
        let next = self.offset + self.items.len();
        Page {
            commit: index.commit().into(),
            next_offset: (self.truncated && next <= MAX_OFFSET).then_some(next),
            truncated: self.truncated,
            items: self.items,
            notes: Vec::new(),
            coverage: index.coverage(),
        }
    }
}

pub(crate) fn input_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Whether a Blizzard source path is a deprecated shim, GlueXML screen, tutorial, PTR helper,
/// or non-standard event mode (`WoWHack` / `Plunderstorm` / `WoWLabs`).
pub(crate) fn is_non_gameplay_path(lower: &str) -> bool {
    lower.contains("blizzard_deprecated")
        || lower.contains("blizzard_glue")
        || lower.contains("/glues/")
        || lower.contains("blizzard_boosttutorial")
        || lower.contains("blizzard_newplayerexperience")
        || lower.contains("blizzard_ptrfeedback")
        || lower.contains("/wowhack/")
        || lower.contains("/plunderstorm/")
        || lower.contains("/wowlabs/")
        || lower.contains("blizzard_plunderstorm")
        || lower.contains("blizzard_wowlabs")
}

/// Whether a Blizzard source path belongs to `product`'s client flavor directories
/// (excluding other WoW flavors such as `/classic/` under Retail, while still allowing
/// GlueXML and same-flavor files).
pub(crate) fn path_matches_flavor(path: &str, product: ProductId) -> bool {
    let lower = path.to_ascii_lowercase();
    path_matches_flavor_lower(&lower, product)
}

fn path_matches_flavor_lower(lower: &str, product: ProductId) -> bool {
    // Expand the constant path checks so the hot lookup keeps its short-circuit order.
    macro_rules! excludes {
        ($($directory:literal),+) => { $(!lower.contains(concat!("/", $directory, "/")))&&+ };
    }
    match product {
        ProductId::Retail => excludes!(
            "classic", "vanilla", "tbc", "wrath", "cata", "mists", "camelot", "titan"
        ),
        ProductId::Forever => excludes!(
            "classic", "vanilla", "tbc", "wrath", "cata", "mists", "standard", "titan"
        ),
        ProductId::ClassicEra => excludes!(
            "mainline", "standard", "camelot", "tbc", "wrath", "cata", "mists", "titan"
        ),
        ProductId::Anniversary => excludes!(
            "mainline", "standard", "camelot", "wrath", "cata", "mists", "titan"
        ),
        ProductId::Titan => excludes!("mainline", "standard", "camelot", "cata", "mists"),
        ProductId::Classic => excludes!("mainline", "standard", "camelot", "titan"),
    }
}

/// Whether a Blizzard source path belongs to the live in-game UI for `product`.
pub(crate) fn path_matches_product(path: &str, product: ProductId) -> bool {
    let lower = path.to_ascii_lowercase();
    !is_non_gameplay_path(&lower) && path_matches_flavor_lower(&lower, product)
}

/// Filter path for `refs` and `context` queries: enforces product flavor matching when `product`
/// is known, and excludes deprecated shims and GlueXML screens by default.
pub(crate) fn path_allowed_for_query(path: &str, product: Option<ProductId>) -> bool {
    match product {
        Some(product) => path_matches_product(path, product),
        None => {
            let lower = path.to_ascii_lowercase();
            !lower.contains("blizzard_deprecated")
                && !lower.contains("blizzard_glue")
                && !lower.contains("/glues/")
        }
    }
}

/// Demote tutorial, deprecated, PTR feedback, glue, and legacy flavor paths below canonical UI files.
pub(crate) fn path_penalty(path: &str) -> usize {
    let lower = path.to_ascii_lowercase();
    if lower.contains("blizzard_boosttutorial")
        || lower.contains("blizzard_newplayerexperience")
        || lower.contains("blizzard_deprecated")
    {
        return 3;
    }
    if lower.contains("blizzard_ptrfeedback") || lower.contains("blizzard_commentator") {
        return 2;
    }
    if lower.contains("blizzard_glue")
        || lower.contains("/glues/")
        || lower.contains("/classic/")
        || lower.contains("/cata/")
        || lower.contains("/wrath/")
        || lower.contains("/tbc/")
        || lower.contains("/vanilla/")
        || lower.contains("/mists/")
    {
        return 1;
    }
    0
}

pub(crate) fn kind_rank(kind: &str) -> usize {
    match kind {
        "function" | "event" | "structure" | "enumeration" | "script_object" | "callback" => 0,
        "namespace" => 1,
        "template" | "table" => 2,
        "frame" => 3,
        "local_function" => 4,
        _ => 5,
    }
}

struct FileLines {
    starts: Vec<usize>,
    encoding: Option<EncodingWarning>,
    hash: OnceLock<String>,
}

impl FileLines {
    fn new(bytes: &[u8]) -> Self {
        let bom = usize::from(bytes.starts_with(b"\xef\xbb\xbf")) * 3;
        let starts: Vec<_> = std::iter::once(bom)
            .chain(
                memchr::memchr2_iter(b'\r', b'\n', bytes)
                    .filter(|&i| bytes[i] != b'\r' || bytes.get(i + 1) != Some(&b'\n'))
                    .map(|i| i + 1),
            )
            .collect();
        let encoding = std::str::from_utf8(&bytes[bom..]).err().map(|err| {
            let offset = bom + err.valid_up_to();
            EncodingWarning {
                line: starts.partition_point(|&start| start <= offset),
                zero_based_byte_offset: offset,
            }
        });
        Self {
            starts,
            encoding,
            hash: OnceLock::new(),
        }
    }

    fn raw<'a>(&self, bytes: &'a [u8], row: usize) -> Option<&'a [u8]> {
        let start = *self.starts.get(row)?;
        let end = self.starts.get(row + 1).copied().unwrap_or(bytes.len());
        let raw = &bytes[start..end];
        let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
        Some(raw.strip_suffix(b"\r").unwrap_or(raw))
    }
}

impl Lookups {
    fn lines(&self, index: &SnapshotFile, id: usize) -> &FileLines {
        self.lines
            .get_or_init(|| (0..index.file_count()).map(|_| OnceLock::new()).collect())[id]
            .get_or_init(|| FileLines::new(index.files()[id].bytes.as_slice()))
    }
}

/// Detect `local X = X` / `local X = SomeTable.X` upvalue caches or function-indented
/// `local X = ...` temporary variable/table declarations in Lua files.
pub(crate) fn is_local_noise_declaration(
    index: &SnapshotFile,
    file_id: usize,
    line: usize,
    name: &str,
) -> bool {
    let Some(file) = index.files().get(file_id) else {
        return false;
    };
    if Topic::from(&file.topic) != Topic::Lua {
        return false;
    }
    let lookup = lookups(index);
    let Some(raw) = line
        .checked_sub(1)
        .and_then(|row| lookup.lines(index, file_id).raw(file.bytes.as_slice(), row))
    else {
        return false;
    };
    let text = String::from_utf8_lossy(raw);
    let indented = text.starts_with([' ', '\t']);
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("local ") else {
        return false;
    };
    let Some((lhs, rhs)) = rest.split_once('=') else {
        return false;
    };
    let lhs = lhs.trim();
    let rhs = rhs.trim().trim_end_matches(';').trim();
    if indented {
        return lhs.split(',').map(str::trim).any(|var| var == name);
    }
    lhs == name && (rhs == name || rhs.ends_with(&format!(".{name}")))
}

/// Whether a symbol row is internal boilerplate (an API doc registration wrapper table,
/// an upvalue cache, or a function-scoped local variable) rather than a real symbol declaration.
pub(crate) fn is_noise_declaration(
    index: &SnapshotFile,
    row: &ArchivedSymbolRow,
    name: &str,
) -> bool {
    if Topic::from(&row.topic) == Topic::Api && row.api.is_none() && row.kind == "table" {
        return true;
    }
    matches!(row.kind.as_str(), "assignment" | "table")
        && is_local_noise_declaration(
            index,
            row.file.to_native() as usize,
            row.line.to_native() as usize,
            name,
        )
}

pub(crate) fn row_matches_product_flavor(
    index: &SnapshotFile,
    row: &ArchivedSymbolRow,
    product: Option<ProductId>,
) -> bool {
    let Some(product) = product else {
        return true;
    };
    index
        .files()
        .get(row.file.to_native() as usize)
        .is_some_and(|file| path_matches_flavor(file.path.as_str(), product))
}

fn declaration_match_rank(name: &str, needle: &str, folded_needle: &str) -> usize {
    let folded_name = name.to_ascii_lowercase();
    if folded_name == folded_needle {
        return 0;
    }
    if name
        .rsplit('.')
        .next()
        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(needle))
    {
        return 1;
    }
    if is_word_boundary_match(name, needle) {
        return 2;
    }
    3
}

fn is_word_boundary_match(haystack: &str, needle: &str) -> bool {
    let h_lower = haystack.to_ascii_lowercase();
    let n_lower = needle.to_ascii_lowercase();
    let mut start = 0;
    while let Some(pos) = h_lower[start..].find(&n_lower) {
        let idx = start + pos;
        let end = idx + n_lower.len();
        let bytes = haystack.as_bytes();
        let left_ok = idx == 0
            || matches!(bytes[idx - 1], b'.' | b'_' | b':')
            || (bytes[idx - 1].is_ascii_lowercase()
                && bytes.get(idx).is_some_and(u8::is_ascii_uppercase));
        let right_ok = end == bytes.len()
            || matches!(bytes[end], b'.' | b'_' | b':')
            || bytes[end].is_ascii_uppercase();
        if left_ok && right_ok {
            return true;
        }
        start = idx + h_lower[idx..].chars().next().map_or(1, char::len_utf8);
        if start >= h_lower.len() {
            break;
        }
    }
    false
}

pub(crate) fn api_kind_str(kind: ApiKind) -> &'static str {
    match kind {
        ApiKind::Function => "function",
        ApiKind::Event => "event",
        ApiKind::Structure => "structure",
        ApiKind::Enumeration => "enumeration",
        ApiKind::Callback => "callback",
        ApiKind::ScriptObject => "script_object",
        ApiKind::Constants => "constants",
        ApiKind::Predicate => "predicate",
    }
}

pub(crate) fn has_snapshot_api(index: &SnapshotFile, map: &fst::Map<&[u8]>, name: &str) -> bool {
    named_rows(index, map, name)
        .iter()
        .any(|row| row.api.is_some() && row.kind != "namespace")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AliasOutcome {
    Resolved(ResolvedAlias),
    MissingMember {
        prefix: &'static str,
        container: String,
        member: String,
    },
    None {
        truncated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedAlias {
    pub(crate) target: String,
    pub(crate) required_api_kind: Option<&'static str>,
    pub(crate) note: String,
    pub(crate) truncated: bool,
}

fn has_exact_declaration(
    index: &SnapshotFile,
    map: &fst::Map<&[u8]>,
    name: &str,
    product: Option<ProductId>,
) -> bool {
    named_rows(index, map, name).iter().any(|row| {
        row_matches_product_flavor(index, row, product) && !is_noise_declaration(index, row, name)
    })
}

fn resolve_prefixed_table_alias(
    index: &SnapshotFile,
    map: &fst::Map<&[u8]>,
    normalized: &str,
    prefix: &'static str,
    kind: &'static str,
) -> Result<Option<AliasOutcome>> {
    let Some(rest) = normalized
        .strip_prefix(prefix)
        .and_then(|s| s.strip_prefix('.'))
    else {
        return Ok(None);
    };
    if rest.is_empty() {
        return Ok(Some(AliasOutcome::None { truncated: false }));
    }
    let (container, member) = match rest.split_once('.') {
        Some((container, member))
            if !container.is_empty() && !member.is_empty() && !member.contains('.') =>
        {
            (container, Some(member))
        }
        Some(_) => return Ok(Some(AliasOutcome::None { truncated: false })),
        None => (rest, None),
    };
    let matching_ids: Vec<u32> = named_rows(index, map, container)
        .iter()
        .filter(|row| row.kind == kind)
        .filter_map(|row| row.api.as_ref().map(|id| id.to_native()))
        .collect();
    if matching_ids.is_empty() {
        return Ok(Some(AliasOutcome::None { truncated: false }));
    }
    if let Some(member) = member {
        let mut found_member = false;
        for id in &matching_ids {
            let record = index.api_at(*id as usize)?;
            if record.fields.iter().any(|field| field.name == member) {
                found_member = true;
                break;
            }
        }
        if !found_member {
            return Ok(Some(AliasOutcome::MissingMember {
                prefix,
                container: container.to_owned(),
                member: member.to_owned(),
            }));
        }
    }
    Ok(Some(AliasOutcome::Resolved(ResolvedAlias {
        target: container.to_owned(),
        required_api_kind: Some(kind),
        note: format!(
            "Resolved {} alias {normalized} -> {container}",
            prefix.to_ascii_lowercase()
        ),
        truncated: false,
    })))
}

/// Resolve deterministic user-facing aliases (`Enum.*`, `Constants.*`, widget methods/classes,
/// `Mixin:Method`, and inherited mixin methods) against the snapshot and builtin catalog.
fn resolve_alias(
    index: &SnapshotFile,
    lookup: &Lookups,
    map: &fst::Map<&[u8]>,
    raw: &str,
    product: Option<ProductId>,
) -> Result<AliasOutcome> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(AliasOutcome::None { truncated: false });
    }
    let normalized = trimmed.replace(':', ".");
    if let Some(outcome) =
        resolve_prefixed_table_alias(index, map, &normalized, "Enum", "enumeration")?
    {
        return Ok(outcome);
    }
    if let Some(outcome) =
        resolve_prefixed_table_alias(index, map, &normalized, "Constants", "constants")?
    {
        return Ok(outcome);
    }

    let callable = |name: &str| {
        let rows = named_rows(index, map, name);
        rows.iter().any(|r| r.api.is_some() && r.kind == "function")
            || (lookup.builtin_records(index).iter().any(|r| r.name == name)
                && !has_snapshot_api(index, map, name))
    };
    let has_any_exact = |name: &str| {
        named_rows(index, map, name).iter().any(|r| r.api.is_some())
            || lookup.has_builtin_api(index, name)
            || has_exact_declaration(index, map, name, product)
    };

    if let Some((owner, method)) = normalized.split_once('.') {
        if !method.contains('.') {
            if let Some(widget) = widgets::canonical_widget(owner)
                && let Some(qualified) = widgets::resolve_method(widget, method, callable)
            {
                return Ok(AliasOutcome::Resolved(ResolvedAlias {
                    note: format!("Resolved widget alias {normalized} -> {qualified}"),
                    target: qualified,
                    required_api_kind: None,
                    truncated: false,
                }));
            }
            if trimmed.contains(':') && has_any_exact(&normalized) {
                return Ok(AliasOutcome::Resolved(ResolvedAlias {
                    note: format!("Resolved member alias {trimmed} -> {normalized}"),
                    target: normalized,
                    required_api_kind: None,
                    truncated: false,
                }));
            }
        }
        // Mixin inheritance lookup: e.g. `EventRegistry.RegisterCallback` -> `CallbackRegistryMixin.RegisterCallback`.
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut truncated = false;
        queue.push_back(owner.to_owned());
        while let Some(current) = queue.pop_front() {
            if seen.len() >= 16 && !seen.contains(&current) {
                truncated = true;
                break;
            }
            if !seen.insert(current.clone()) {
                continue;
            }
            for id in lookup.outgoing(index, &current) {
                let edge = &index.edges()[id];
                if edge.kind != 3 {
                    continue;
                }
                let base = edge.to.as_str();
                let candidate = format!("{base}.{method}");
                if has_any_exact(&candidate) {
                    return Ok(AliasOutcome::Resolved(ResolvedAlias {
                        note: format!("Resolved inherited method {normalized} -> {candidate}"),
                        target: candidate,
                        required_api_kind: None,
                        truncated,
                    }));
                }
                queue.push_back(base.to_owned());
            }
        }
        return Ok(AliasOutcome::None { truncated });
    }

    // Bare native widget aliases (`StatusBar` -> `SimpleStatusBarAPI`) and Blizzard doc names (`SimpleStatusBar` -> `SimpleStatusBarAPI`).
    if let Some(widget) = widgets::canonical_widget(&normalized)
        && let Some(&class) = widgets::api_classes(widget).first()
        && named_rows(index, map, class)
            .iter()
            .any(|row| row.api.is_some() && row.kind == "script_object")
    {
        return Ok(AliasOutcome::Resolved(ResolvedAlias {
            note: format!("Resolved widget alias {normalized} -> {class}"),
            target: class.to_owned(),
            required_api_kind: None,
            truncated: false,
        }));
    }
    let api_class = format!("{normalized}API");
    if widgets::class_widget(&api_class).is_some()
        && named_rows(index, map, &api_class)
            .iter()
            .any(|row| row.api.is_some() && row.kind == "script_object")
    {
        return Ok(AliasOutcome::Resolved(ResolvedAlias {
            note: format!("Resolved widget alias {normalized} -> {api_class}"),
            target: api_class,
            required_api_kind: None,
            truncated: false,
        }));
    }

    Ok(AliasOutcome::None { truncated: false })
}

fn resolve_symbol_alias(
    index: &SnapshotFile,
    lookup: &Lookups,
    map: &fst::Map<&[u8]>,
    raw: &str,
    product: Option<ProductId>,
) -> Result<Option<ResolvedAlias>> {
    let trimmed = raw.trim();
    if named_rows(index, map, trimmed)
        .iter()
        .any(|r| r.api.is_some())
        || lookup.has_builtin_api(index, trimmed)
        || has_exact_declaration(index, map, trimmed, product)
    {
        return Ok(None);
    }
    match resolve_alias(index, lookup, map, trimmed, product)? {
        AliasOutcome::Resolved(resolved) => Ok(Some(resolved)),
        AliasOutcome::MissingMember { .. } | AliasOutcome::None { .. } => Ok(None),
    }
}

/// Search exact and prefix FST keys, ranked declaration names, then original text bodies.
///
/// # Errors
/// Rejects invalid regexes and pagination requests.
pub fn query(index: &SnapshotFile, request: &Query) -> Result<Page<Hit>> {
    let needle = request.text.trim();
    if needle.is_empty() || needle.len() > 4096 {
        return Err(input_error("query text must contain 1 to 4096 bytes"));
    }
    let regex = if request.regex {
        Some(
            regex::bytes::Regex::new(needle)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?,
        )
    } else {
        None
    };
    let mut page = PageBuilder::new(request.offset, request.limit)?;
    let map = index.map()?;
    let lookup = lookups(index);
    let files = lookup.files(index);
    let mut matched_lines = BTreeSet::new();
    let mut exact_matched_names = BTreeSet::new();
    let mut seen_namespaces = BTreeSet::new();
    let folded = needle.to_ascii_lowercase();
    let prefix_dot = format!("{needle}.");
    let alias = if request.regex {
        None
    } else {
        resolve_symbol_alias(index, &lookup, &map, needle, None)?
    };
    let include_builtins = request.topic.is_none_or(|t| t == Topic::Api);
    let documented = |name: &str| include_builtins && has_snapshot_api(index, &map, name);
    for layer in [
        MatchLayer::Exact,
        MatchLayer::Prefix,
        MatchLayer::Declaration,
    ] {
        let mut hits = Vec::new();
        let mut add_rows = |rows: &[ArchivedSymbolRow]| {
            for row in rows {
                let Some(h) = hit(index, row, request.topic, layer) else {
                    continue;
                };
                if layer != MatchLayer::Declaration && h.path == builtins::BUILTIN_PATH {
                    continue;
                }
                let file = row.file.to_native();
                matched_lines.insert((file, h.line));
                if h.path == builtins::BUILTIN_PATH && documented(&h.name) {
                    continue;
                }
                if layer == MatchLayer::Exact {
                    exact_matched_names.insert(h.name.clone());
                }
                let sub = match layer {
                    MatchLayer::Exact => usize::from(is_noise_declaration(index, row, &h.name)),
                    MatchLayer::Prefix => usize::from(!h.name.starts_with(&prefix_dot)),
                    _ => declaration_match_rank(&h.name, needle, &folded),
                };
                let rank = (
                    files.penalties[file as usize],
                    sub,
                    kind_rank(&h.kind),
                    h.name.len(),
                );
                hits.push((rank, h));
            }
        };
        match layer {
            MatchLayer::Exact => {
                if let Some(alias) = alias.as_ref().filter(|a| a.target != needle) {
                    let rows = named_rows(index, &map, &alias.target);
                    if let Some(kind) = alias.required_api_kind {
                        for row in rows.iter().filter(|r| r.api.is_some() && r.kind == kind) {
                            add_rows(std::slice::from_ref(row));
                        }
                    } else {
                        add_rows(rows);
                    }
                }
                add_rows(named_rows(index, &map, needle));
            }
            MatchLayer::Prefix => {
                let mut keys = map.range().gt(needle).into_stream();
                while let Some((key, start)) = keys.next() {
                    if !key.starts_with(needle.as_bytes()) {
                        break;
                    }
                    add_rows(rows_at(index, start as usize, key));
                }
            }
            MatchLayer::Declaration => {
                let names = lookup.names.get_or_init(|| FoldedNames::new(index));
                names.matching(&folded, |start| {
                    let name = index.symbols()[start].name.as_str();
                    if !name.starts_with(needle) {
                        add_rows(rows_at(index, start, name.as_bytes()));
                    }
                });
            }
            MatchLayer::Body => unreachable!(),
        }
        if include_builtins {
            let lowercase = lookup.builtin_folded.get_or_init(|| {
                lookup
                    .builtin_api(index)
                    .map(|r| r.name.to_ascii_lowercase())
                    .collect()
            });
            for (record, lower) in lookup.builtin_api(index).zip(lowercase) {
                let name = &record.name;
                let sub = match layer {
                    MatchLayer::Exact if name == needle => 0,
                    MatchLayer::Prefix if name != needle && name.starts_with(needle) => 0,
                    MatchLayer::Declaration
                        if !name.starts_with(needle) && lower.contains(&folded) =>
                    {
                        declaration_match_rank(name, needle, &folded)
                    }
                    _ => continue,
                };
                if documented(name) {
                    continue;
                }
                if layer == MatchLayer::Exact {
                    exact_matched_names.insert(name.clone());
                }
                let kind = api_kind_str(record.kind);
                hits.push((
                    (0, sub, kind_rank(kind), name.len()),
                    Hit {
                        name: name.clone(),
                        path: record.path.clone(),
                        line: 0,
                        end_line: 0,
                        kind: kind.into(),
                        topic: Topic::Api,
                        layer,
                    },
                ));
            }
        }
        hits.sort_by(|(ka, a), (kb, b)| {
            (ka, &a.name, &a.path, a.line).cmp(&(kb, &b.name, &b.path, b.line))
        });
        for (_, h) in hits {
            if h.kind == "namespace" && !seen_namespaces.insert(h.name.clone()) {
                continue;
            }
            if !page.add(h) {
                return Ok(page.finish(index));
            }
        }
    }

    // Body search ordered by canonical paths first.
    let finder = memchr::memmem::Finder::new(needle.as_bytes());
    let api_name_boilerplate = format!("Name = \"{needle}\"");
    let suffix = needle
        .as_bytes()
        .last_chunk::<8>()
        .filter(|_| regex.is_none())
        .map(|gram| {
            (
                memchr::memmem::Finder::new(gram),
                files.candidate_blocks(gram),
            )
        });
    let candidates = files.order.chunks(64).enumerate().flat_map(|(i, block)| {
        let Some((finder, blocks)) = &suffix else {
            return block;
        };
        blocks[i]
            .get_or_init(|| {
                block
                    .iter()
                    .copied()
                    .filter(|&id| {
                        let f = &index.files()[id];
                        Topic::from(&f.topic) != Topic::Asset
                            && finder.find(f.bytes.as_slice()).is_some()
                    })
                    .collect()
            })
            .as_slice()
    });
    'files: for &file_id in candidates {
        let file = &index.files()[file_id];
        let topic = Topic::from(&file.topic);
        if topic == Topic::Asset || request.topic.is_some_and(|wanted| wanted != topic) {
            continue;
        }
        let bytes = file.bytes.as_slice();
        let matches = |bytes: &[u8]| {
            regex.as_ref().map_or_else(
                || finder.find(bytes).is_some(),
                |regex| regex.is_match(bytes),
            )
        };
        if regex.is_none() && !matches(bytes) {
            continue;
        }
        let lines = lookup.lines(index, file_id);
        let mut next = 0;
        while next < lines.starts.len() {
            let row = if regex.is_some() {
                next
            } else {
                let start = lines.starts[next];
                let Some(found) = finder.find(&bytes[start..]) else {
                    break;
                };
                lines
                    .starts
                    .partition_point(|&offset| offset <= start + found)
                    - 1
            };
            next = row + 1;
            let line_no = next;
            let raw = lines.raw(bytes, row).unwrap_or_default();
            if !matches(raw) || matched_lines.contains(&(file_id as u32, line_no)) {
                continue;
            }
            let line = String::from_utf8_lossy(raw);
            if topic == Topic::Api
                && !exact_matched_names.is_empty()
                && line.contains(&api_name_boilerplate)
            {
                continue;
            }
            if !page.add(Hit {
                name: line.chars().take(512).collect(),
                path: file.path.as_str().into(),
                line: line_no,
                end_line: line_no,
                kind: "text".into(),
                topic,
                layer: MatchLayer::Body,
            }) {
                break 'files;
            }
        }
    }
    Ok(page.finish(index))
}

pub(crate) fn hit(
    index: &SnapshotFile,
    row: &crate::index::ArchivedSymbolRow,
    filter: Option<Topic>,
    layer: MatchLayer,
) -> Option<Hit> {
    let topic = Topic::from(&row.topic);
    if filter.is_some_and(|wanted| wanted != topic) {
        return None;
    }
    let file = index.files().get(row.file.to_native() as usize)?;
    Some(Hit {
        name: row.name.as_str().into(),
        path: file.path.as_str().into(),
        line: row.line.to_native() as usize,
        end_line: row.end_line.to_native() as usize,
        kind: row.kind.as_str().into(),
        topic,
        layer,
    })
}

/// Original text slice, preserving file identity and encoding evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Inspection {
    pub path: String,
    pub first_line: usize,
    pub lines: Vec<String>,
    pub hash: String,
    pub encoding: Option<EncodingWarning>,
    pub truncated: bool,
}

/// Inspect a one-based inclusive line range.
///
/// # Errors
/// Rejects invalid ranges or unavailable paths.
pub fn inspect(index: &SnapshotFile, path: &str, first: usize, last: usize) -> Result<Inspection> {
    if first == 0 || last < first {
        return Err(input_error("expected a one-based inclusive line range"));
    }
    if path.trim() == builtins::BUILTIN_PATH {
        return Err(input_error(
            "`<builtin>` is a synthetic client catalog, not a source file in the snapshot; query symbols with `source context <Symbol>`",
        ));
    }
    let id = index
        .files()
        .binary_search_by(|f| f.path.as_str().cmp(path))
        .map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("no source file {path}")))?;
    let bytes = index.files()[id].bytes.as_slice();
    let lookup = lookups(index);
    let source = lookup.lines(index, id);
    let end = last
        .min(first.saturating_add(MAX_LINES))
        .min(source.starts.len());
    let mut lines: Vec<_> = (first - 1..end)
        .filter_map(|row| source.raw(bytes, row))
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect();
    let truncated = lines.len() > MAX_LINES;
    lines.truncate(MAX_LINES);
    Ok(Inspection {
        path: path.into(),
        first_line: first,
        lines,
        hash: source
            .hash
            .get_or_init(|| blake3::hash(bytes).to_hex().to_string())
            .clone(),
        encoding: source.encoding.clone(),
        truncated,
    })
}

/// Direction for an edge search.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Incoming,
    Outgoing,
    #[default]
    Both,
}

/// Find exact or inferred relationships involving one source symbol.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct RefQuery {
    pub name: String,
    pub direction: Direction,
    pub kind: Option<RelationshipKind>,
    pub product: Option<ProductId>,
    pub offset: usize,
    pub limit: Option<usize>,
}

/// Return incoming and outgoing graph edges, with confidence on each edge.
///
/// # Errors
/// Rejects out-of-bounds pagination and invalid archive records.
pub fn refs(index: &SnapshotFile, request: &RefQuery) -> Result<Page<Relationship>> {
    let raw = request.name.trim();
    if raw.is_empty() {
        return Err(input_error("reference symbol is empty"));
    }
    let mut page = PageBuilder::new(request.offset, request.limit)?;
    let normalized = raw.replace(':', ".");
    let lookup = lookups(index);
    let map = index.map()?;
    let alias = resolve_symbol_alias(index, &lookup, &map, raw, request.product)?;
    let mut targets = BTreeSet::new();
    targets.insert(raw.to_owned());
    targets.insert(normalized.clone());
    if let Some(ref resolved) = alias {
        targets.insert(resolved.target.clone());
    }
    let edges = index.edges();
    let files = lookup.files(index);
    let mut collected = Vec::new();
    let accept = |id: usize| -> Result<bool> {
        let edge = &edges[id];
        let file = edge.file.to_native() as usize;
        if !request.product.map_or_else(
            || files.allowed[file],
            |p| path_matches_product(index.files()[file].path.as_str(), p),
        ) {
            return Ok(false);
        }
        let kind = crate::index::edge_kind(edge.kind)
            .filter(|_| crate::index::edge_confidence(edge.confidence).is_some())
            .ok_or_else(|| invalid("unknown relationship encoding"))?;
        Ok(request.kind.is_none_or(|wanted| wanted == kind))
    };
    let mut ids = Vec::new();
    for target in &targets {
        if request.direction != Direction::Outgoing {
            let start = edges.partition_point(|edge| edge.to.as_str() < target.as_str());
            let count = edges[start..].partition_point(|edge| edge.to == target.as_str());
            ids.extend(start..start + count);
        }
        if request.direction != Direction::Incoming {
            ids.extend(lookup.outgoing(index, target));
        }
    }
    // The on-disk order breaks equal-penalty ties. A self-edge may match both directions.
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if accept(id)? {
            collected.push(id);
        }
    }
    // Widget method aliases (`Frame:SetPoint`, `StatusBar:SetValue`, `SimpleScriptRegionResizingAPI.SetPoint`)
    // are invoked as `<instance>:SetPoint(...)` in Lua; fall back to matching `*.<method>` call edges
    // when no exact qualified edges exist.
    if collected.is_empty()
        && request.direction != Direction::Outgoing
        && request.kind.is_none_or(|k| k == RelationshipKind::Call)
        && let Some((owner, method)) = normalized.split_once('.')
        && !method.contains('.')
        && (widgets::canonical_widget(owner).is_some() || widgets::class_widget(owner).is_some())
    {
        for id in lookup.method_calls(index, method) {
            if accept(id)? {
                collected.push(id);
            }
        }
    }
    if request.product.is_none() {
        collected.sort_by_key(|&id| files.penalties[edges[id].file.to_native() as usize]);
    }
    for id in collected {
        let edge = &edges[id];
        let relation = decode_edge(edge, &index.files()[edge.file.to_native() as usize])
            .ok_or_else(|| invalid("unknown relationship encoding"))?;
        if !page.add(relation) {
            break;
        }
    }
    let mut finished = page.finish(index);
    if finished.items.is_empty() && request.offset == 0 {
        let resolved_name = alias
            .as_ref()
            .map_or(normalized.as_str(), |resolved| resolved.target.as_str());
        let rows: Vec<_> = named_rows(index, &map, resolved_name)
            .iter()
            .filter(|r| row_matches_product_flavor(index, r, request.product))
            .collect();
        let non_edge_kind = rows
            .iter()
            .filter(|r| {
                r.api.is_some()
                    && matches!(
                        r.kind.as_str(),
                        "structure" | "enumeration" | "constants" | "callback" | "predicate"
                    )
            })
            .map(|r| r.kind.as_str())
            .next()
            .or_else(|| {
                lookup
                    .builtin_typedefs()
                    .iter()
                    .any(|r| r.name == resolved_name)
                    .then_some("builtin structure")
            });
        let has_graph_symbol = rows.iter().any(|r| {
            !matches!(
                r.kind.as_str(),
                "structure" | "enumeration" | "constants" | "callback" | "predicate"
            ) && !is_noise_declaration(index, r, resolved_name)
        }) || lookup
            .builtin_records(index)
            .iter()
            .any(|r| r.name == resolved_name);
        if let Some(kind) = non_edge_kind
            && !has_graph_symbol
        {
            finished.notes.push(format!(
                "`{resolved_name}` is a documented {kind}; `source refs` tracks calls, event registrations, hooks, and mixin/template inheritance, not type or enum value reads. Use `lycheedev source query {raw}` for text references."
            ));
        } else if !has_graph_symbol && non_edge_kind.is_none() {
            if let Some(replacement) = builtins::removed_global_replacement(&normalized) {
                finished.notes.push(format!(
                    "{normalized} was removed in modern clients; use {replacement}"
                ));
            } else {
                finished.notes.push(format!(
                    "No symbol `{raw}` found in this snapshot or builtin catalog."
                ));
            }
        }
    }
    Ok(finished)
}

/// Emit virtual Blizzard declarations as a standalone IDE file.
///
/// # Errors
/// Fails if archived API metadata cannot be decoded.
pub fn export_defs(index: &SnapshotFile) -> Result<String> {
    Ok(export_api_definitions(&index.api()?))
}

/// Split virtual Blizzard declarations into multiple `---@meta` files, each bounded by `max_bytes`.
///
/// # Errors
/// Rejects zero `max_bytes` or unreadable archived metadata.
pub fn export_defs_files(index: &SnapshotFile, max_bytes: usize) -> Result<Vec<(String, String)>> {
    if max_bytes < 1024 {
        return Err(input_error("max_bytes must be at least 1024"));
    }
    let chunks =
        export_api_definition_chunks_for_limit(&index.api()?, max_bytes - "---@meta\n".len());
    let mut files: Vec<String> = Vec::new();
    let mut current = String::from("---@meta\n");
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let body = if idx == 0 {
            chunk.strip_prefix("---@meta\n").unwrap_or(&chunk)
        } else {
            chunk.as_str()
        };
        if current.len() + body.len() > max_bytes && current.len() > "---@meta\n".len() {
            files.push(current);
            current = String::from("---@meta\n");
        }
        if body.len() + "---@meta\n".len() > max_bytes {
            // Split oversized declarations on complete lines.
            for line in body.lines() {
                if line.len() + 1 + "---@meta\n".len() > max_bytes {
                    return Err(input_error("definition line exceeds max_bytes"));
                }
                if current.len() + line.len() + 1 > max_bytes && current.len() > "---@meta\n".len()
                {
                    files.push(current);
                    current = String::from("---@meta\n");
                }
                current.push_str(line);
                current.push('\n');
            }
        } else {
            current.push_str(body);
        }
    }
    if current.len() > "---@meta\n".len() || files.is_empty() {
        files.push(current);
    }
    Ok(files
        .into_iter()
        .enumerate()
        .map(|(i, content)| (format!("wow_api_{:03}.d.lua", i + 1), content))
        .collect())
}

/// Write split `---@meta` definition files into `dir`, each bounded by `max_bytes`.
///
/// # Errors
/// Fails on invalid chunk size or filesystem errors.
pub fn export_defs_to_dir(
    index: &SnapshotFile,
    dir: &Path,
    max_bytes: usize,
) -> Result<Vec<PathBuf>> {
    let parts = export_defs_files(index, max_bytes)?;
    fs::create_dir_all(dir)?;
    let mut written = Vec::with_capacity(parts.len());
    for (name, content) in parts {
        let path = dir.join(name);
        fs::write(&path, content.as_bytes())?;
        written.push(path);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(number) = name
            .to_str()
            .and_then(|s| s.strip_prefix("wow_api_"))
            .and_then(|s| s.strip_suffix(".d.lua"))
            .and_then(|s| s.parse::<usize>().ok())
            && number > written.len()
            && name == std::ffi::OsStr::new(&format!("wow_api_{number:03}.d.lua"))
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(written)
}

pub(crate) fn inline_unit(path: &str, script: &InlineScript) -> LuaUnit {
    let mut unit = LuaUnit::file(path.into(), script.code.as_bytes().to_vec());
    unit.inline_lines.clone_from(&script.line_map);
    if script.tag.eq_ignore_ascii_case("Script") {
        unit.namespace = path.split('/').next().map(str::to_owned);
    } else {
        unit.handler = Some(script.owner.as_ref().map_or_else(
            || script.tag.clone(),
            |owner| format!("{owner}.{}", script.tag),
        ));
        unit.owner = Some(script.owner.clone().unwrap_or_default());
    }
    unit
}

mod context;
mod diff;
mod validate;

pub use context::*;
pub use diff::*;
pub use validate::*;

#[cfg(test)]
mod boundary_tests {
    #[test]
    fn borrowed_lines_match_document_for_mixed_terminators_and_out_of_range_offsets() {
        for text in [
            "",
            "\r",
            "\n",
            "\r\n",
            "a\r\r\nb\n\n中",
            "\u{feff}a\r\n中\n",
        ] {
            let document = super::Document::new(text.as_bytes().to_vec());
            let lines = super::FileLines::new(text.as_bytes());
            for skip in 0..=text.len() + 1 {
                assert!(
                    (skip..lines.starts.len())
                        .filter_map(|i| lines.raw(text.as_bytes(), i))
                        .eq(document.lines().skip(skip).map(str::as_bytes)),
                    "skip {skip} in {text:?}"
                );
            }
        }
    }

    #[test]
    fn unicode_occurrence_inside_word() {
        assert!(!super::is_word_boundary_match("aäb", "ä"));
    }
}
