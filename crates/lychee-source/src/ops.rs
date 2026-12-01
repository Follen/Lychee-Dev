//! Agent-facing queries, version comparison, and addon validation.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
};

use fst::{IntoStreamer, Streamer};
use lychee_core::{ProductCatalog, ProductId};
use lychee_wow_lua::{
    analyzer::{Analysis, LuaUnit, Relationship, RelationshipKind, WowLuaAnalyzer},
    api_doc::{ApiKind, ApiRecord, export_api_definitions},
    encoding::{Document, EncodingWarning},
    flow::{FlowReport, analyze_flow},
    toc::{LoadClosure, LoadContext, LoadStatus, LoadStep, load_closure, parse_toc},
    xml::{Frame, InlineScript, parse_xml},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Result,
    git_store::AddonTree,
    index::{Coverage, SnapshotFile, Topic, decode_edge},
    invalid,
};

const MAX_PAGE: usize = 500;
const MAX_OFFSET: usize = 100_000;
const MAX_LINES: usize = 500;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

struct PageBuilder<T> {
    offset: usize,
    limit: usize,
    skipped: usize,
    items: Vec<T>,
    truncated: bool,
}

impl<T> PageBuilder<T> {
    fn new(offset: usize, limit: Option<usize>) -> Result<Self> {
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

    fn add(&mut self, item: T) -> bool {
        if self.skipped < self.offset {
            self.skipped += 1;
        } else if self.items.len() < self.limit {
            self.items.push(item);
        } else {
            self.truncated = true;
        }
        !self.truncated
    }

    fn finish(self, index: &SnapshotFile) -> Page<T> {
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

fn input_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Search exact and prefix FST keys, declaration names, then original text bodies.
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
    let mut keys = map.range().ge(needle).into_stream();
    let mut matched_lines = BTreeSet::new();
    while let Some((key, start)) = keys.next() {
        if !key.starts_with(needle.as_bytes()) {
            break;
        }
        let layer = if key == needle.as_bytes() {
            MatchLayer::Exact
        } else {
            MatchLayer::Prefix
        };
        for row in index
            .symbols()
            .iter()
            .skip(start as usize)
            .take_while(|row| row.name.as_bytes() == key)
        {
            if let Some(hit) = hit(index, row, request.topic, layer) {
                matched_lines.insert((row.file.to_native(), hit.line));
                if !page.add(hit) {
                    return Ok(page.finish(index));
                }
            }
        }
    }
    let folded = needle.to_lowercase();
    for row in index.symbols() {
        if row.name.as_str().starts_with(needle)
            || !row.name.as_str().to_lowercase().contains(&folded)
        {
            continue;
        }
        if let Some(hit) = hit(index, row, request.topic, MatchLayer::Declaration) {
            matched_lines.insert((row.file.to_native(), hit.line));
            if !page.add(hit) {
                return Ok(page.finish(index));
            }
        }
    }
    let finder = memchr::memmem::Finder::new(needle.as_bytes());
    'files: for (file_id, file) in index.files().iter().enumerate() {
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

fn hit(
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
    pub offset: usize,
    pub limit: Option<usize>,
}

/// Return incoming and outgoing graph edges, with confidence on each edge.
///
/// # Errors
/// Rejects out-of-bounds pagination and invalid archive records.
pub fn refs(index: &SnapshotFile, request: &RefQuery) -> Result<Page<Relationship>> {
    if request.name.trim().is_empty() {
        return Err(input_error("reference symbol is empty"));
    }
    let mut page = PageBuilder::new(request.offset, request.limit)?;
    let edges = index.edges();
    let begin = if request.direction == Direction::Incoming {
        edges.partition_point(|edge| edge.to.as_str() < request.name.as_str())
    } else {
        0
    };
    for edge in &edges[begin..] {
        let incoming = edge.to.as_str() == request.name;
        if request.direction == Direction::Incoming && !incoming {
            break;
        }
        let outgoing = edge.from.as_str() == request.name;
        let include = match request.direction {
            Direction::Incoming => incoming,
            Direction::Outgoing => outgoing,
            Direction::Both => incoming || outgoing,
        };
        if !include {
            continue;
        }
        let file = index
            .files()
            .get(edge.file.to_native() as usize)
            .ok_or_else(|| invalid("reference file is outside the archive"))?;
        let relation =
            decode_edge(edge, file).ok_or_else(|| invalid("unknown relationship encoding"))?;
        if request.kind.is_none_or(|kind| relation.kind == kind) && !page.add(relation) {
            break;
        }
    }
    Ok(page.finish(index))
}

/// Select a symbol and bound the number of usage examples.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ContextQuery {
    pub name: String,
    pub examples: Option<usize>,
    pub flow: bool,
}

/// Original source around a concrete usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    pub edge: Relationship,
    pub snippet: Inspection,
}

/// API signature, related types, and real UI usages for one concept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Context {
    pub commit: String,
    pub name: String,
    pub signatures: Vec<ApiRecord>,
    pub types: Vec<ApiRecord>,
    pub declarations: Vec<Hit>,
    pub related_events: Vec<String>,
    pub examples: Vec<Usage>,
    pub flow: Option<FlowReport>,
    pub flow_files: Vec<String>,
    pub truncated: bool,
    pub coverage: Coverage,
}

/// Bundle the documentation, type dependencies, and ranked Blizzard UI usage.
///
/// # Errors
/// Rejects invalid input or corrupt archive data.
pub fn context(index: &SnapshotFile, request: &ContextQuery) -> Result<Context> {
    if request.name.trim().is_empty() {
        return Err(input_error("context symbol is empty"));
    }
    let max = request.examples.unwrap_or(5).min(25);
    let wanted = request.name.as_str();
    let all = index.api()?;
    let signatures: Vec<_> = all
        .iter()
        .filter(|record| {
            record.name == wanted
                || (record.kind == ApiKind::Function && record.namespace.as_deref() == Some(wanted))
        })
        .cloned()
        .collect();
    let related_systems: BTreeSet<_> = signatures
        .iter()
        .filter_map(|record| record.system.as_deref())
        .collect();
    let catalog: BTreeMap<_, _> = all
        .iter()
        .filter(|record| {
            matches!(
                record.kind,
                ApiKind::Structure
                    | ApiKind::Enumeration
                    | ApiKind::Callback
                    | ApiKind::ScriptObject
            )
        })
        .map(|record| (record.name.as_str(), record))
        .collect();
    let mut related_events: BTreeSet<_> = all
        .iter()
        .filter(|record| {
            record.kind == ApiKind::Event
                && (record.namespace.as_deref() == Some(wanted)
                    || record
                        .system
                        .as_deref()
                        .is_some_and(|s| related_systems.contains(s)))
        })
        .map(|record| record.name.clone())
        .collect();
    let mut types = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pending: VecDeque<_> = signatures.iter().flat_map(types_used).collect();
    while let Some(name) = pending.pop_front() {
        if !seen.insert(name) {
            continue;
        }
        if let Some(record) = catalog.get(name) {
            pending.extend(types_used(record));
            types.push((*record).clone());
        }
    }
    let map = index.map()?;
    let declarations = map
        .get(wanted)
        .into_iter()
        .flat_map(|start| {
            index
                .symbols()
                .iter()
                .skip(start as usize)
                .take_while(|row| row.name.as_str() == wanted)
        })
        .filter_map(|row| hit(index, row, None, MatchLayer::Exact))
        .collect();
    let mut candidates = Vec::new();
    let start = index
        .edges()
        .partition_point(|edge| edge.to.as_str() < wanted);
    let namespace_prefix = format!("{wanted}.");
    for edge in &index.edges()[start..] {
        if edge.to.as_str() != wanted && !edge.to.as_str().starts_with(&namespace_prefix) {
            if edge.to.as_str() < namespace_prefix.as_str()
                && signatures
                    .iter()
                    .any(|record| record.namespace.as_deref() == Some(wanted))
            {
                continue;
            }
            break;
        }
        let file = index
            .files()
            .get(edge.file.to_native() as usize)
            .ok_or_else(|| invalid("reference file is outside the archive"))?;
        if Topic::from(&file.topic) == Topic::Api {
            continue;
        }
        let relation =
            decode_edge(edge, file).ok_or_else(|| invalid("unknown relationship encoding"))?;
        let rank = (
            usize::from(relation.from == "<file>"),
            usize::from(relation.kind != RelationshipKind::Call),
            usize::from(!relation.from.contains('.')),
        );
        candidates.push((rank, relation));
    }
    candidates.sort_by(|(left, a), (right, b)| (left, &a.location).cmp(&(right, &b.location)));
    candidates.dedup_by(|(_, a), (_, b)| {
        a.location.path == b.location.path && a.location.line == b.location.line
    });
    let truncated = candidates.len() > max;
    let mut examples = Vec::new();
    let mut paths = BTreeSet::new();
    for (_, edge) in candidates.into_iter().take(max) {
        let path = &edge.location.path;
        let row = edge.location.line;
        let snippet = inspect(
            index,
            path,
            row.saturating_sub(3).max(1),
            row.saturating_add(4),
        )?;
        paths.insert(path.clone());
        examples.push(Usage { edge, snippet });
    }
    for edge in index.edges() {
        if paths.contains(
            index
                .files()
                .get(edge.file.to_native() as usize)
                .map_or("", |file| file.path.as_str()),
        ) && edge.kind == 1
            && !edge.to.as_str().starts_with('<')
        {
            related_events.insert(edge.to.as_str().to_owned());
        }
    }
    let mut flow_files = Vec::new();
    let flow = request.flow.then(|| {
        let mut units = Vec::new();
        for path in paths {
            let Some(bytes) = index.file(&path) else {
                continue;
            };
            let first = units.len();
            match path
                .rsplit('.')
                .next()
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("lua") => units.push(LuaUnit::file(path.clone(), bytes.to_vec())),
                Some("xml") => units.extend(
                    parse_xml(&Document::new(bytes.to_vec()))
                        .scripts
                        .iter()
                        .map(|script| inline_unit(&path, script)),
                ),
                _ => {}
            }
            if units.len() > first {
                flow_files.push(path);
            }
        }
        let mut report = analyze_flow(&units, &all);
        report.findings.retain(|finding| {
            finding.subject.contains(wanted)
                || finding
                    .chain
                    .iter()
                    .any(|step| step.detail.contains(wanted))
        });
        report.limited |= report.findings.len() > MAX_PAGE;
        report.findings.truncate(MAX_PAGE);
        report
    });
    Ok(Context {
        commit: index.commit().into(),
        name: wanted.into(),
        signatures,
        types,
        declarations,
        related_events: related_events.into_iter().collect(),
        examples,
        flow,
        flow_files,
        truncated,
        coverage: index.coverage(),
    })
}

fn types_used(record: &ApiRecord) -> impl Iterator<Item = &str> {
    record
        .arguments
        .iter()
        .chain(&record.returns)
        .chain(&record.fields)
        .chain(&record.payload)
        .flat_map(|slot| std::iter::once(slot.lua_type.as_str()).chain(slot.inner_type.as_deref()))
}

/// Emit virtual Blizzard declarations as a standalone IDE file.
///
/// # Errors
/// Fails if archived API metadata cannot be decoded.
pub fn export_defs(index: &SnapshotFile) -> Result<String> {
    Ok(export_api_definitions(&index.api()?))
}

/// One semantic change to a declared API, template or mixin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Change {
    pub category: String,
    pub name: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub security_changed: bool,
}

/// Changes and measured coverage for both fixed snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Diff {
    pub before: String,
    pub after: String,
    pub changes: Page<Change>,
    pub before_coverage: Coverage,
}

/// Compare API signatures, security, XML templates and mixin shape across revisions.
///
/// # Errors
/// Rejects invalid pagination or unreadable archived facts.
pub fn diff(
    before: &SnapshotFile,
    after: &SnapshotFile,
    offset: usize,
    limit: Option<usize>,
) -> Result<Diff> {
    let left = semantic_manifest(before)?;
    let right = semantic_manifest(after)?;
    let keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    let mut page = PageBuilder::new(offset, limit)?;
    for (category, name) in keys {
        let key = (category.clone(), name.clone());
        let before = left.get(&key).cloned();
        let after = right.get(&key).cloned();
        if before == after {
            continue;
        }
        let security = |value: Option<&Value>| {
            value
                .and_then(|value| value.get("security"))
                .filter(|value| value.as_array().is_some_and(|entries| !entries.is_empty()))
                .cloned()
        };
        let security_changed = security(before.as_ref()) != security(after.as_ref());
        if !page.add(Change {
            category: category.clone(),
            name: name.clone(),
            before,
            after,
            security_changed,
        }) {
            break;
        }
    }
    Ok(Diff {
        before: before.commit().into(),
        after: after.commit().into(),
        changes: page.finish(after),
        before_coverage: before.coverage(),
    })
}

fn semantic_manifest(index: &SnapshotFile) -> Result<BTreeMap<(String, String), Value>> {
    let mut api = BTreeMap::<(String, String), Vec<ApiRecord>>::new();
    for record in index.api()? {
        let category = serde_json::to_value(record.kind)?
            .as_str()
            .unwrap_or("api")
            .to_owned();
        api.entry((category, record.name.clone()))
            .or_default()
            .push(record);
    }
    let mut manifest = BTreeMap::new();
    for (key, entries) in api {
        let mut entries: Vec<_> = entries
            .into_iter()
            .map(|mut entry| {
                entry.path.clear();
                entry.line = 0;
                entry.documentation.clear();
                serde_json::to_value(entry)
            })
            .collect::<serde_json::Result<_>>()?;
        entries.sort_by_key(Value::to_string);
        entries.dedup();
        let mut security = Vec::new();
        let has_flags = |flags: &Value| flags.as_object().is_some_and(|map| !map.is_empty());
        for entry in &entries {
            if has_flags(&entry["security"]) {
                security.push(serde_json::json!({ "security": entry["security"] }));
            }
            for section in ["arguments", "returns", "payload", "fields"] {
                for (index, slot) in entry[section].as_array().into_iter().flatten().enumerate() {
                    if has_flags(&slot["security"]) {
                        security.push(serde_json::json!({
                            "section": section,
                            "index": index,
                            "name": slot["name"],
                            "security": slot["security"],
                        }));
                    }
                }
            }
        }
        security.sort_by_key(Value::to_string);
        manifest.insert(
            key,
            serde_json::json!({"declarations": entries, "security": security}),
        );
    }
    let mut templates = BTreeMap::<String, Vec<Value>>::new();
    for file in index
        .files()
        .iter()
        .filter(|file| Topic::from(&file.topic) == Topic::Xml)
    {
        let doc = Document::new(file.bytes.as_slice().to_vec());
        let xml = lychee_wow_lua::xml::parse_xml(&doc);
        for mut frame in xml
            .frames
            .into_iter()
            .filter(|frame| frame.virtual_template)
        {
            if let Some(name) = frame.name.clone() {
                frame.line = 0;
                templates
                    .entry(name)
                    .or_default()
                    .push(serde_json::to_value(frame)?);
            }
        }
    }
    for (name, mut variants) in templates {
        variants.sort_by_key(Value::to_string);
        variants.dedup();
        manifest.insert(("xml_template".into(), name), Value::Array(variants));
    }
    let mut mixins = BTreeMap::<String, BTreeSet<String>>::new();
    for row in index
        .symbols()
        .iter()
        .filter(|row| Topic::from(&row.topic) == Topic::Lua)
    {
        let name = row.name.as_str();
        let (base, member) = name.split_once('.').unwrap_or((name, ""));
        if base.ends_with("Mixin") && row.kind.as_str() != "assignment" {
            let fields = mixins.entry(base.into()).or_default();
            if !member.is_empty() {
                fields.insert(format!("member:{member}"));
            }
        }
    }
    for row in index.edges().iter().filter(|edge| edge.kind == 3) {
        if row.from.as_str() != "<file>" {
            mixins
                .entry(row.from.as_str().into())
                .or_default()
                .insert(format!("inherits:{}", row.to.as_str()));
        }
    }
    for (name, shape) in mixins {
        manifest.insert(("mixin".into(), name), serde_json::to_value(shape)?);
    }
    Ok(manifest)
}

/// Pin one product, optional TOC and interface in a validation request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ValidateTarget {
    pub product: ProductId,
    pub manifest: Option<String>,
    pub interface: Option<u32>,
}

/// Shared validation switches for one target or a product matrix.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ValidateOptions {
    pub flow: bool,
}

/// One compatibility issue tied to the affected input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ValidationIssue {
    pub code: String,
    pub path: String,
    pub line: usize,
    pub detail: String,
}

/// Addon validation for one client against a fixed revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Validation {
    pub product: ProductId,
    pub commit: String,
    pub manifest: String,
    pub closure: LoadClosure,
    pub analysis: Analysis,
    pub issues: Vec<ValidationIssue>,
    pub unresolved: Vec<Relationship>,
    pub flow: Option<FlowReport>,
    pub coverage: Coverage,
}

/// Validate all effective load units against one client or repeat for a matrix.
///
/// # Errors
/// Rejects invalid manifest selection or unreadable metadata.
pub fn validate(
    addon: &AddonTree,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateOptions,
) -> Result<Validation> {
    let docs = addon
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), Document::new(bytes.clone())))
        .collect();
    validate_prepared(addon, &docs, index, target, options)
}

/// Validate a product matrix with a separately pinned snapshot per product.
///
/// # Errors
/// Returns an error if a target's chosen manifest or snapshot is invalid.
pub fn validate_matrix(
    addon: &AddonTree,
    targets: &[(&ValidateTarget, &SnapshotFile)],
    options: &ValidateOptions,
) -> Result<Vec<Validation>> {
    let docs = addon
        .files
        .iter()
        .map(|(path, bytes)| (path.clone(), Document::new(bytes.clone())))
        .collect();
    targets
        .iter()
        .map(|(target, index)| validate_prepared(addon, &docs, index, target, options))
        .collect()
}

fn choose_toc(addon: &AddonTree, target: &ValidateTarget, context: &LoadContext) -> Result<String> {
    if let Some(requested) = &target.manifest {
        return addon
            .manifests
            .iter()
            .find(|path| {
                path.eq_ignore_ascii_case(requested)
                    || path
                        .rsplit('/')
                        .next()
                        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(requested))
            })
            .cloned()
            .ok_or_else(|| input_error("the selected TOC is outside the addon"));
    }
    for suffix in [
        format!("_{}.toc", context.game),
        format!("_{}.toc", context.family),
    ] {
        let candidates: Vec<_> = addon
            .manifests
            .iter()
            .filter(|path| {
                path.to_ascii_lowercase()
                    .ends_with(&suffix.to_ascii_lowercase())
            })
            .collect();
        match candidates.as_slice() {
            [path] => return Ok((*path).clone()),
            [] => {}
            _ => return Err(input_error("multiple TOCs match the selected product")),
        }
    }
    let base = addon.manifests.iter().find(|path| {
        let Some((folder, leaf)) = path.rsplit_once('/') else {
            return false;
        };
        let folder = folder.rsplit('/').next().unwrap_or(folder);
        leaf.eq_ignore_ascii_case(&format!("{folder}.toc"))
    });
    if let Some(base) = base {
        return Ok(base.clone());
    }
    Err(input_error(
        "no default or product-matching TOC; select one explicitly",
    ))
}

fn validate_prepared(
    addon: &AddonTree,
    docs: &BTreeMap<String, Document>,
    index: &SnapshotFile,
    target: &ValidateTarget,
    options: &ValidateOptions,
) -> Result<Validation> {
    let context = LoadContext::from(target.product);
    let manifest = choose_toc(addon, target, &context)?;
    let closure = load_closure(&manifest, docs, &context);
    let api = index.api()?;
    let mut issues = Vec::new();
    let mut issue = |code: &str, path: &str, line, detail: String| {
        issues.push(ValidationIssue {
            code: code.into(),
            path: path.into(),
            line,
            detail,
        });
    };
    for trace in &closure.trace {
        if matches!(
            trace.status,
            LoadStatus::Loaded | LoadStatus::Excluded | LoadStatus::OptionalMissing
        ) {
            continue;
        }
        let code = match trace.status {
            LoadStatus::Cycle => "load-cycle",
            LoadStatus::Duplicate => "duplicate-load",
            LoadStatus::Missing => "missing-load",
            _ => "unresolved-load",
        };
        issue(code, &trace.from, trace.line, trace.requested.clone());
    }
    let interfaces: &[u32] = target
        .interface
        .as_ref()
        .map(std::slice::from_ref)
        .or_else(|| {
            ProductCatalog::ALL
                .products
                .iter()
                .find(|spec| spec.id == target.product)
                .map(|spec| spec.interfaces)
        })
        .unwrap_or_default();
    for path in &closure.files {
        let Some(doc) = docs.get(path) else {
            continue;
        };
        if let Some(warning) = doc.warning() {
            issue(
                "invalid-utf8",
                path,
                warning.line,
                format!(
                    "first malformed byte at offset {}",
                    warning.zero_based_byte_offset
                ),
            );
        }
        if path.to_ascii_lowercase().ends_with(".toc") && !interfaces.is_empty() {
            let toc = parse_toc(doc);
            if !toc
                .interfaces
                .iter()
                .any(|version| interfaces.contains(version))
            {
                let line = toc
                    .headers
                    .iter()
                    .find(|header| header.key.eq_ignore_ascii_case("interface"))
                    .map_or(1, |header| header.line);
                issue(
                    "interface-mismatch",
                    path,
                    line,
                    format!("declared {:?}, selected {:?}", toc.interfaces, interfaces),
                );
            }
        }
    }
    let mut frames = Vec::new();
    let templates: BTreeSet<_> = closure
        .xml
        .values()
        .flat_map(|xml| &xml.frames)
        .filter(|frame| frame.virtual_template)
        .filter_map(|frame| frame.name.as_deref())
        .chain(
            index
                .symbols()
                .iter()
                .filter(|row| {
                    Topic::from(&row.topic) == Topic::Xml && row.kind.as_str() == "template"
                })
                .map(|row| row.name.as_str()),
        )
        .collect();
    for path in &closure.files {
        if let Some(xml) = closure.xml.get(path) {
            for error in &xml.errors {
                issue("xml-syntax", path, error.line, error.message.clone());
            }
            check_templates(&xml.frames, &templates, path, &mut issue);
            frames.extend(xml.frames.iter().cloned());
        }
    }
    let frame_files: BTreeSet<_> = index
        .symbols()
        .iter()
        .filter(|row| {
            Topic::from(&row.topic) == Topic::Xml
                && matches!(row.kind.as_str(), "frame" | "template")
        })
        .map(|row| row.file.to_native() as usize)
        .collect();
    for file in frame_files {
        let file = index
            .files()
            .get(file)
            .ok_or_else(|| invalid("XML frame file is outside the archive"))?;
        let doc = Document::new(file.bytes.as_slice().to_vec());
        frames.extend(parse_xml(&doc).frames);
    }
    let units: Vec<_> = closure
        .steps
        .iter()
        .filter_map(|step| match step {
            LoadStep::Lua(path) => Some(LuaUnit {
                namespace: path.split('/').next().map(str::to_owned),
                ..LuaUnit::file(path.clone(), docs.get(path)?.raw().to_vec())
            }),
            LoadStep::Inline { path, script } => Some(inline_unit(
                path,
                closure.xml.get(path)?.scripts.get(*script)?,
            )),
        })
        .collect();
    let analysis = WowLuaAnalyzer::new(api.clone(), frames).analyze(&units);
    let mut unresolved = analysis.unresolved.clone();
    let events: BTreeSet<_> = api
        .iter()
        .filter(|record| record.kind == ApiKind::Event)
        .map(|record| record.name.as_str())
        .collect();
    let calls: BTreeSet<_> = api
        .iter()
        .filter(|record| record.kind == ApiKind::Function)
        .map(|record| record.name.as_str())
        .collect();
    let addon_paths: BTreeSet<_> = units.iter().map(|unit| unit.path.as_str()).collect();
    let addon_bindings: BTreeSet<_> = analysis
        .symbols
        .iter()
        .filter(|symbol| {
            symbol
                .definition
                .as_ref()
                .is_some_and(|definition| addon_paths.contains(definition.path.as_str()))
        })
        .map(|symbol| (&symbol.location, symbol.name.as_str()))
        .collect();
    for edge in analysis.facts.iter().flat_map(|facts| &facts.relationships) {
        let code = match edge.kind {
            RelationshipKind::EventRegistration if edge.to.starts_with('<') => None,
            RelationshipKind::EventRegistration
                if !events.is_empty() && !events.contains(edge.to.as_str()) =>
            {
                Some("event-unavailable")
            }
            RelationshipKind::Call
                if let Some((receiver, _)) = edge.to.split_once('.')
                    && !addon_bindings.contains(&(&edge.location, receiver))
                    && !addon_bindings.contains(&(&edge.location, edge.to.as_str()))
                    && receiver.starts_with("C_")
                    && !calls.is_empty()
                    && !calls.contains(edge.to.as_str()) =>
            {
                Some("api-unavailable")
            }
            _ => None,
        };
        if let Some(code) = code {
            issue(
                code,
                &edge.location.path,
                edge.location.line,
                edge.to.clone(),
            );
        }
    }
    unresolved.sort_by(|a, b| (&a.location, &a.to, a.kind).cmp(&(&b.location, &b.to, b.kind)));
    unresolved.dedup();
    let flow = options.flow.then(|| analyze_flow(&units, &api));
    Ok(Validation {
        product: target.product,
        commit: index.commit().into(),
        manifest,
        closure,
        analysis,
        issues,
        unresolved,
        flow,
        coverage: index.coverage(),
    })
}

fn inline_unit(path: &str, script: &InlineScript) -> LuaUnit {
    LuaUnit {
        path: path.into(),
        bytes: script.code.as_bytes().to_vec(),
        namespace: None,
        inline_lines: script.line_map.clone(),
        handler: Some(script.owner.as_ref().map_or_else(
            || script.tag.clone(),
            |owner| format!("{owner}.{}", script.tag),
        )),
        owner: Some(script.owner.clone().unwrap_or_default()),
    }
}

fn check_templates(
    frames: &[Frame],
    known: &BTreeSet<&str>,
    path: &str,
    issue: &mut impl FnMut(&str, &str, usize, String),
) {
    for frame in frames {
        for template in frame
            .inherits
            .iter()
            .filter(|base| !known.contains(base.as_str()))
        {
            issue("template-unavailable", path, frame.line, template.clone());
        }
    }
}
