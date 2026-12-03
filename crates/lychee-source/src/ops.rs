//! Agent-facing queries, version comparison, and addon validation.
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    hash::{BuildHasher, RandomState},
    io,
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
#[derive(Default)]
struct Lookups {
    files: OnceLock<FileOrder>,
    predicates: OnceLock<bool>,
    builtins: OnceLock<Vec<ApiRecord>>,
    names: OnceLock<FoldedNames>,
    outgoing: OnceLock<EdgeBuckets>,
    methods: OnceLock<EdgeBuckets>,
    registrations: OnceLock<Vec<Vec<usize>>>,
    events: OnceLock<Vec<context::DocumentedEvent>>,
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
    recent.truncate(1);
    recent.push_front((digest, Arc::clone(&result)));
    result
}

impl Lookups {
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

    fn registrations(&self, index: &SnapshotFile) -> &[Vec<usize>] {
        self.registrations.get_or_init(|| {
            let mut files = vec![Vec::new(); index.files().len()];
            for (id, edge) in index
                .edges()
                .iter()
                .enumerate()
                .filter(|(_, e)| e.kind == 1)
            {
                files[edge.file.to_native() as usize].push(id);
            }
            files
        })
    }
}

type CandidateBlocks = Arc<[OnceLock<Vec<usize>>]>;

struct FileOrder {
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
struct FoldedNames {
    text: Vec<u8>,
    starts: Vec<(usize, usize)>,
}

impl FoldedNames {
    fn new(index: &SnapshotFile) -> Self {
        let mut text = Vec::new();
        let mut starts = Vec::new();
        let mut row = 0;
        for group in index.symbols().chunk_by(|a, b| a.name == b.name) {
            starts.push((text.len(), row));
            text.extend(group[0].name.as_bytes().iter().map(u8::to_ascii_lowercase));
            text.push(0);
            row += group.len();
        }
        Self { text, starts }
    }

    fn matching(&self, folded: &str, mut visit: impl FnMut(usize)) {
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
                visit(self.starts[next - 1].1);
            }
            offset = end;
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

/// Whether a Blizzard source path belongs to the live in-game UI for `product`.
pub(crate) fn path_matches_product(path: &str, product: ProductId) -> bool {
    let lower = path.to_ascii_lowercase();
    if is_non_gameplay_path(&lower) {
        return false;
    }
    match product {
        // Retail (`live`, 12.x): Mainline + Standard.
        ProductId::Retail => {
            !lower.contains("/classic/")
                && !lower.contains("/vanilla/")
                && !lower.contains("/tbc/")
                && !lower.contains("/wrath/")
                && !lower.contains("/cata/")
                && !lower.contains("/mists/")
                && !lower.contains("/camelot/")
                && !lower.contains("/titan/")
        }
        // Forever (`forever`, 1.60.x): Mainline + Camelot.
        ProductId::Forever => {
            !lower.contains("/classic/")
                && !lower.contains("/vanilla/")
                && !lower.contains("/tbc/")
                && !lower.contains("/wrath/")
                && !lower.contains("/cata/")
                && !lower.contains("/mists/")
                && !lower.contains("/standard/")
                && !lower.contains("/titan/")
        }
        // Classic Era (`classic_era`, 1.15.x): Classic + Vanilla.
        ProductId::ClassicEra => {
            !lower.contains("/mainline/")
                && !lower.contains("/standard/")
                && !lower.contains("/camelot/")
                && !lower.contains("/tbc/")
                && !lower.contains("/wrath/")
                && !lower.contains("/cata/")
                && !lower.contains("/mists/")
                && !lower.contains("/titan/")
        }
        // Anniversary (`classic_anniversary`, 2.5.x): Classic + Vanilla + TBC.
        ProductId::Anniversary => {
            !lower.contains("/mainline/")
                && !lower.contains("/standard/")
                && !lower.contains("/camelot/")
                && !lower.contains("/wrath/")
                && !lower.contains("/cata/")
                && !lower.contains("/mists/")
                && !lower.contains("/titan/")
        }
        // Titan (`classic_titan`, 3.80.x): Classic + Vanilla + TBC + Wrath (+ Titan).
        ProductId::Titan => {
            !lower.contains("/mainline/")
                && !lower.contains("/standard/")
                && !lower.contains("/camelot/")
                && !lower.contains("/cata/")
                && !lower.contains("/mists/")
        }
        // Classic Mists (`classic`, 5.5.x): Classic + Vanilla + TBC + Wrath + Cata + Mists.
        ProductId::Classic => {
            !lower.contains("/mainline/")
                && !lower.contains("/standard/")
                && !lower.contains("/camelot/")
                && !lower.contains("/titan/")
        }
    }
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

/// Detect `local X = X` or `local X = SomeTable.X` upvalue caches in Lua files.
pub(crate) fn is_upvalue_cache(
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
    let doc = Document::new(file.bytes.as_slice().to_vec());
    let Some(text) = doc.lines().nth(line.saturating_sub(1)) else {
        return false;
    };
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("local ") else {
        return false;
    };
    let Some((lhs, rhs)) = rest.split_once('=') else {
        return false;
    };
    let lhs = lhs.trim();
    let rhs = rhs.trim().trim_end_matches(';').trim();
    lhs == name && (rhs == name || rhs.ends_with(&format!(".{name}")))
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

/// Normalize user-facing aliases (`Frame:SetPoint` -> `SimpleScriptRegionResizingAPI.SetPoint`,
/// `Enum.InventoryType` -> `InventoryType`, `Constants.X` -> `X`, `Mixin:Method` -> `Mixin.Method`)
/// against the snapshot's FST symbol map.
fn resolve_symbol_alias(index: &SnapshotFile, raw: &str) -> Result<Option<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let normalized = trimmed.replace(':', ".");
    let map = index.map()?;
    if let Some(enum_name) = normalized
        .strip_prefix("Enum.")
        .and_then(|rest| rest.split('.').next())
        && !enum_name.is_empty()
        && map.get(enum_name).is_some()
    {
        return Ok(Some(enum_name.to_owned()));
    }
    if let Some(const_name) = normalized
        .strip_prefix("Constants.")
        .and_then(|rest| rest.split('.').next())
        && !const_name.is_empty()
        && map.get(const_name).is_some()
    {
        return Ok(Some(const_name.to_owned()));
    }
    if let Some((owner, method)) = normalized.split_once('.')
        && !method.contains('.')
    {
        if let Some(widget) = widgets::canonical_widget(owner)
            && let Some(qualified) =
                widgets::resolve_method(widget, method, |q| map.get(q).is_some())
        {
            return Ok(Some(qualified));
        }
        if trimmed.contains(':') && map.get(normalized.as_str()).is_some() {
            return Ok(Some(normalized));
        }
    }
    Ok(None)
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
        resolve_symbol_alias(index, needle)?
    };
    let builtins = if request.topic.is_none_or(|t| t == Topic::Api) {
        lookup.builtin_records(index)
    } else {
        &[]
    };
    let documented = |name: &str| {
        request.topic.is_none_or(|t| t == Topic::Api)
            && named_rows(index, &map, name).iter().any(|r| {
                Topic::from(&r.topic) == Topic::Api
                    && index.files()[r.file.to_native() as usize].path != builtins::BUILTIN_PATH
            })
    };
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
                    MatchLayer::Exact => usize::from(
                        h.kind == "assignment"
                            && is_upvalue_cache(index, file as usize, h.line, &h.name),
                    ),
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
                if let Some(alias) = alias.as_deref().filter(|a| *a != needle) {
                    add_rows(named_rows(index, &map, alias));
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
        for record in builtins {
            let name = &record.name;
            let sub = match layer {
                MatchLayer::Exact if name == needle => 0,
                MatchLayer::Prefix if name != needle && name.starts_with(needle) => 0,
                MatchLayer::Declaration
                    if !name.starts_with(needle) && name.to_ascii_lowercase().contains(&folded) =>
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
            hits.push((
                (0, sub, 0, name.len()),
                Hit {
                    name: name.clone(),
                    path: record.path.clone(),
                    line: 0,
                    end_line: 0,
                    kind: "function".into(),
                    topic: Topic::Api,
                    layer,
                },
            ));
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
        let doc = Document::new(bytes.to_vec());
        for (row, line) in doc.lines().enumerate() {
            let line_no = row + 1;
            let raw_start = doc.raw_offset(doc.line_start(line_no).unwrap_or(0));
            let raw_end = doc
                .line_start(line_no + 1)
                .map_or(doc.raw().len(), |start| doc.raw_offset(start));
            let raw = &doc.raw()[raw_start..raw_end];
            let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
            let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
            if !matches(raw) || matched_lines.contains(&(file_id as u32, line_no)) {
                continue;
            }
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
    let bytes = index
        .file(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no source file {path}")))?;
    let doc = Document::new(bytes.to_vec());
    let mut lines = doc
        .lines()
        .skip(first - 1)
        .take(last.saturating_sub(first).saturating_add(1))
        .take(MAX_LINES + 1)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let truncated = lines.len() > MAX_LINES;
    lines.truncate(MAX_LINES);
    Ok(Inspection {
        path: path.into(),
        first_line: first,
        lines,
        hash: doc.hash(),
        encoding: doc.warning(),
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
    let alias = resolve_symbol_alias(index, raw)?;
    let mut targets = BTreeSet::new();
    targets.insert(raw.to_owned());
    targets.insert(normalized.clone());
    if let Some(ref resolved) = alias {
        targets.insert(resolved.clone());
    }
    let edges = index.edges();
    let mut collected: Vec<(usize, Relationship)> = Vec::new();
    let push_edge = |edge: &crate::index::ArchivedEdgeRow,
                     collected: &mut Vec<(usize, Relationship)>|
     -> Result<()> {
        let file = index
            .files()
            .get(edge.file.to_native() as usize)
            .ok_or_else(|| invalid("reference file is outside the archive"))?;
        if !path_allowed_for_query(file.path.as_str(), request.product) {
            return Ok(());
        }
        let relation =
            decode_edge(edge, file).ok_or_else(|| invalid("unknown relationship encoding"))?;
        if request.kind.is_none_or(|kind| relation.kind == kind) {
            let penalty = path_penalty(&relation.location.path);
            collected.push((penalty, relation));
        }
        Ok(())
    };
    let lookup = lookups(index);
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
        push_edge(&edges[id], &mut collected)?;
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
            push_edge(&edges[id], &mut collected)?;
        }
    }
    if request.product.is_none() {
        collected.sort_by_key(|(penalty, _)| *penalty);
    }
    for (_, relation) in collected {
        if !page.add(relation) {
            break;
        }
    }
    Ok(page.finish(index))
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
    fn unicode_occurrence_inside_word() {
        assert!(!super::is_word_boundary_match("aäb", "ä"));
    }
}
