//! A verified memory-mapped archive for one immutable source revision.
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use fst::Map;
use lychee_wow_lua::{
    analyzer::{
        Confidence, Declaration, DeclarationKind, Location, LuaFacts, Relationship,
        RelationshipKind, scan_lua,
    },
    api_doc::{ApiKind, ApiRecord, extract_api},
    encoding::Document,
    toc::parse_toc,
    xml::parse_xml,
};
use memmap2::Mmap;
use rayon::prelude::*;
use rkyv::{
    Archive, Deserialize as RkyvDeserialize, Serialize as RkyvSerialize,
    rancor::Error as ArchiveError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Result, git_store::SourceTree, invalid};

const MAGIC: &[u8; 8] = b"LYCSRC01";
const HEADER: usize = 64;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Query category for a source file or declaration.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
    Archive,
    RkyvSerialize,
    RkyvDeserialize,
)]
#[serde(rename_all = "snake_case")]
#[rkyv(derive(Debug))]
pub enum Topic {
    Api,
    Lua,
    Xml,
    Toc,
    Asset,
}

/// The files and gaps represented by this snapshot.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Coverage {
    pub files: usize,
    pub lua_files: usize,
    pub xml_files: usize,
    pub toc_files: usize,
    pub api_records: usize,
    pub syntax_issues: usize,
    pub encoding_issues: usize,
    pub metadata_issues: usize,
}

#[derive(Debug, Archive, RkyvSerialize, RkyvDeserialize)]
struct Content {
    commit: String,
    files: Vec<IndexedFile>,
    symbols: Vec<SymbolRow>,
    edges: Vec<EdgeRow>,
    api: Vec<ApiRow>,
    fst: Vec<u8>,
}

#[derive(Debug, Archive, RkyvSerialize, RkyvDeserialize)]
pub(crate) struct IndexedFile {
    pub(crate) path: String,
    pub(crate) topic: Topic,
    pub(crate) bytes: Vec<u8>,
    pub(crate) syntax_issues: u32,
    pub(crate) metadata_issues: u32,
    pub(crate) encoding_warning: bool,
}

#[derive(Debug, Archive, RkyvSerialize, RkyvDeserialize)]
pub(crate) struct SymbolRow {
    pub(crate) name: String,
    pub(crate) file: u32,
    pub(crate) topic: Topic,
    pub(crate) line: u32,
    pub(crate) end_line: u32,
    pub(crate) kind: String,
    pub(crate) api: Option<u32>,
}

#[derive(Debug, Archive, RkyvSerialize, RkyvDeserialize)]
pub(crate) struct EdgeRow {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) file: u32,
    pub(crate) line: u32,
    pub(crate) byte: Option<u32>,
    pub(crate) kind: u8,
    pub(crate) confidence: u8,
}

#[derive(Debug, Archive, RkyvSerialize, RkyvDeserialize)]
struct ApiRow {
    json: Vec<u8>,
}

/// An unpublished archive built from a fixed source tree.
#[derive(Debug)]
pub struct Snapshot {
    content: Content,
}

impl Snapshot {
    /// Build an index from a Git source tree.
    ///
    /// # Errors
    /// Fails when the tree has invalid paths or exceeds the archive format limits.
    pub fn from_tree(tree: SourceTree) -> Result<Self> {
        Self::build(&tree.commit, tree.files)
    }

    /// Build an index directly from any local directory of `.lua`, `.xml`, and `.toc` files.
    ///
    /// # Errors
    /// Fails when the directory cannot be read, contains no source files, or exceeds archive limits.
    pub fn from_directory(root: &Path) -> Result<Self> {
        Self::from_tree(SourceTree::from_directory(root)?)
    }

    /// Re-index the archived files of an existing snapshot with the current analyzers.
    ///
    /// # Errors
    /// Fails if the archived paths cannot be represented again.
    pub fn rebuild(index: &SnapshotFile) -> Result<Self> {
        let files = index
            .files()
            .iter()
            .map(|file| {
                (
                    file.path.as_str().to_owned(),
                    file.bytes.as_slice().to_vec(),
                )
            })
            .collect();
        Self::build(index.commit(), files)
    }

    /// Scan source in parallel, and freeze file and symbol ordering before publication.
    ///
    /// # Errors
    /// Fails if the paths or binary index cannot be represented.
    pub fn build(commit: &str, mut files: Vec<(String, Vec<u8>)>) -> Result<Self> {
        if commit.is_empty() {
            return Err(invalid("snapshot requires a revision identity"));
        }
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if files.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(invalid("duplicate source file path"));
        }
        let parsed: Vec<_> = files
            .into_par_iter()
            .map(|(path, bytes)| parse_file(path, bytes))
            .collect();
        let mut content = Content {
            commit: commit.into(),
            files: Vec::with_capacity(parsed.len()),
            symbols: Vec::new(),
            edges: Vec::new(),
            api: Vec::new(),
            fst: Vec::new(),
        };
        let mut callable_files = BTreeMap::new();
        for parsed in parsed {
            let file = u32::try_from(content.files.len()).map_err(|_| invalid("too many files"))?;
            let (mut indexed, declarations, edges, api) = parsed?;
            content
                .symbols
                .extend(declarations.into_iter().map(|decl| SymbolRow {
                    name: decl.name,
                    file,
                    topic: indexed.topic,
                    line: line32(decl.location.line),
                    end_line: line32(decl.end_line),
                    kind: kebab(decl.kind),
                    api: None,
                }));
            for record in api {
                if record.kind.is_callable()
                    && let Some(other) =
                        callable_files.insert((record.kind, record.name.clone()), file)
                    && other != file
                {
                    indexed.metadata_issues = indexed.metadata_issues.saturating_add(1);
                }
                let index = u32::try_from(content.api.len())
                    .map_err(|_| invalid("too many API records"))?;
                let kind = kebab(record.kind);
                content.symbols.push(SymbolRow {
                    name: record.name,
                    file,
                    topic: Topic::Api,
                    line: line32(record.line),
                    end_line: line32(record.line),
                    kind,
                    api: Some(index),
                });
                if record.kind == ApiKind::Function
                    && let Some(namespace) = record.namespace
                {
                    content.symbols.push(SymbolRow {
                        name: namespace,
                        file,
                        topic: Topic::Api,
                        line: line32(record.line),
                        end_line: line32(record.line),
                        kind: "namespace".into(),
                        api: Some(index),
                    });
                }
                content.api.push(record.row);
            }
            content.edges.extend(edges.into_iter().map(|edge| EdgeRow {
                from: edge.from,
                to: edge.to,
                file,
                line: line32(edge.location.line),
                byte: edge.location.byte.and_then(|byte| u32::try_from(byte).ok()),
                kind: encode_edge(edge.kind),
                confidence: encode_confidence(edge.confidence),
            }));
            content.files.push(indexed);
        }
        let (fst, ()) = rayon::join(
            || {
                content
                    .symbols
                    .par_sort_by(|a, b| (&a.name, a.file, a.line).cmp(&(&b.name, b.file, b.line)));
                symbol_map(content.symbols.iter().map(|row| row.name.as_str()))
            },
            || {
                content
                    .edges
                    .par_sort_by(|a, b| (&a.to, a.file, a.line).cmp(&(&b.to, b.file, b.line)))
            },
        );
        content.fst = fst?;
        Ok(Self { content })
    }

    /// The fixed commit or local content identity of the built snapshot.
    pub fn commit(&self) -> &str {
        &self.content.commit
    }

    /// File counts and parser gaps in the built snapshot.
    pub fn coverage(&self) -> Coverage {
        let mut coverage = Coverage {
            files: self.content.files.len(),
            api_records: self.content.api.len(),
            ..Coverage::default()
        };
        for file in &self.content.files {
            match file.topic {
                Topic::Lua | Topic::Api => coverage.lua_files += 1,
                Topic::Xml => coverage.xml_files += 1,
                Topic::Toc => coverage.toc_files += 1,
                Topic::Asset => {}
            }
            coverage.syntax_issues += file.syntax_issues as usize;
            coverage.metadata_issues += file.metadata_issues as usize;
            coverage.encoding_issues += usize::from(file.encoding_warning);
        }
        coverage
    }

    /// Write a verified temporary artifact and publish it without replacing an existing revision.
    ///
    /// # Errors
    /// Returns an error if the archive is invalid, I/O fails or the destination differs.
    pub fn publish(&self, path: &Path) -> Result<()> {
        // Include the strings even when rkyv inlines them, so the writer can
        // serialize in one allocation without depending on its string layout.
        let content = &self.content;
        let capacity = size_of::<ArchivedContent>()
            + 64
            + content.commit.len()
            + content.fst.len()
            + content
                .files
                .iter()
                .map(|f| size_of::<ArchivedIndexedFile>() + f.path.len() + f.bytes.len())
                .sum::<usize>()
            + content
                .symbols
                .iter()
                .map(|s| size_of::<ArchivedSymbolRow>() + s.name.len() + s.kind.len())
                .sum::<usize>()
            + content
                .edges
                .iter()
                .map(|e| size_of::<ArchivedEdgeRow>() + e.from.len() + e.to.len())
                .sum::<usize>()
            + content
                .api
                .iter()
                .map(|a| size_of::<ArchivedApiRow>() + a.json.len())
                .sum::<usize>();
        let mut buffer = Vec::new();
        // The estimate may exceed the actual archive when strings are inline.
        // If it cannot be reserved, let the serializer grow its writer normally.
        let _ = buffer.try_reserve_exact(capacity);
        let payload = rkyv::api::high::to_bytes_in::<_, ArchiveError>(content, buffer)
            .map_err(|error| invalid(error.to_string()))?;
        let digest = payload_digest(&payload);
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let (temporary, file) = Temporary::new(parent, path)?;
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..16].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        header[16..48].copy_from_slice(digest.as_bytes());
        {
            // Close the writer before scratch cleanup, including on early return.
            let mut writer = file;
            writer.write_all(&header)?;
            writer.write_all(&payload)?;
            writer.sync_all()?;
        }
        let verified = SnapshotFile::open_full(&temporary.0)?;
        if verified.commit() != self.content.commit {
            return Err(invalid("snapshot revision failed verification"));
        }
        drop(verified);
        match rename_new(&temporary.0, path) {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
                ) && path.is_file() =>
            {
                let existing = SnapshotFile::open(path)?;
                if existing.digest() == digest {
                    Ok(())
                } else {
                    Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "destination already contains a different immutable snapshot",
                    ))
                }
            }
            Err(error) => Err(error),
        }
    }
}

fn payload_digest(bytes: &[u8]) -> blake3::Hash {
    if bytes.len() < 128 * 1024 {
        blake3::hash(bytes)
    } else {
        blake3::Hasher::new().update_rayon(bytes).finalize()
    }
}

fn line32(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

fn kebab(value: impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

struct ParsedApi {
    kind: ApiKind,
    name: String,
    namespace: Option<String>,
    line: usize,
    row: ApiRow,
}

type Parsed = (
    IndexedFile,
    Vec<Declaration>,
    Vec<Relationship>,
    Vec<ParsedApi>,
);

fn parse_file(path: String, bytes: Vec<u8>) -> Result<Parsed> {
    if path.is_empty()
        || path.contains(['\\', '\0'])
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(invalid(format!("invalid snapshot path {path:?}")));
    }
    let topic = classify(&path);
    let mut file = IndexedFile {
        path,
        topic,
        bytes: Vec::new(),
        syntax_issues: 0,
        metadata_issues: 0,
        encoding_warning: false,
    };
    if topic == Topic::Asset {
        file.bytes = bytes;
        let leaf = file.path.rsplit('/').next().unwrap_or(&file.path);
        let asset = Declaration {
            name: leaf.into(),
            kind: DeclarationKind::Assignment,
            location: Location {
                path: String::new(),
                line: 1,
                byte: None,
            },
            end_line: 1,
        };
        return Ok((file, vec![asset], Vec::new(), Vec::new()));
    }
    let doc = Document::new(bytes);
    file.encoding_warning = doc.warning().is_some();
    let mut api = Vec::new();
    let mut facts = LuaFacts::default();
    // The archive stores one path per file. Locations only contribute line and byte.
    let at = |line| Location {
        path: String::new(),
        line,
        byte: None,
    };
    match topic {
        Topic::Lua | Topic::Api => {
            facts = scan_lua("", &doc);
            let extraction = extract_api(&file.path, &doc);
            file.metadata_issues = line32(extraction.issues.len());
            for record in extraction.records {
                let json = serde_json::to_vec(&record)?;
                api.push(ParsedApi {
                    kind: record.kind,
                    name: record.name,
                    namespace: record.namespace,
                    line: record.line,
                    row: ApiRow { json },
                });
            }
        }
        Topic::Xml => {
            let xml = parse_xml(&doc);
            file.syntax_issues = line32(xml.errors.len());
            for frame in xml.frames {
                let owner = frame.name.or_else(|| {
                    Some(format!(
                        "{}.{}",
                        frame.parent.as_ref()?,
                        frame.parent_key.as_ref()?
                    ))
                });
                let Some(owner) = owner else {
                    continue;
                };
                for (bases, kind) in [
                    (&frame.inherits, RelationshipKind::XmlInheritance),
                    (&frame.mixins, RelationshipKind::Mixin),
                ] {
                    facts
                        .relationships
                        .extend(bases.iter().map(|base| Relationship {
                            parser_offset: None,
                            from: owner.clone(),
                            to: base.clone(),
                            kind,
                            confidence: Confidence::Exact,
                            location: at(frame.line),
                        }));
                }
                facts.declarations.push(Declaration {
                    name: owner,
                    kind: if frame.virtual_template && !frame.template_child {
                        DeclarationKind::Template
                    } else {
                        DeclarationKind::Frame
                    },
                    location: at(frame.line),
                    end_line: frame.end_line.max(frame.line),
                });
            }
            for handler in xml.handlers {
                let from = handler.owner.unwrap_or_else(|| file.path.clone());
                let to = if handler.method {
                    format!("{from}.{}", handler.target)
                } else {
                    handler.target
                };
                facts.relationships.push(Relationship {
                    parser_offset: None,
                    from,
                    to,
                    kind: RelationshipKind::XmlHandler,
                    confidence: if handler.method {
                        Confidence::Inferred
                    } else {
                        Confidence::Exact
                    },
                    location: at(handler.line),
                });
            }
            for script in xml.scripts {
                let inline = Document::new(script.code.into_bytes());
                let found = scan_lua("", &inline);
                for mut edge in found.relationships {
                    edge.location = at(script
                        .line_map
                        .get(edge.location.line - 1)
                        .copied()
                        .unwrap_or(script.line));
                    if edge.from == "<file>" {
                        edge.from = script.owner.as_ref().map_or_else(
                            || format!("{}:{}", file.path, script.tag),
                            |owner| format!("{owner}.{}", script.tag),
                        );
                    }
                    facts.relationships.push(edge);
                }
                for mut declaration in found.declarations {
                    declaration.end_line = script
                        .line_map
                        .get(declaration.end_line.saturating_sub(1))
                        .copied()
                        .unwrap_or(script.line);
                    declaration.location = at(script
                        .line_map
                        .get(declaration.location.line - 1)
                        .copied()
                        .unwrap_or(script.line));
                    facts.declarations.push(declaration);
                }
                file.syntax_issues = file
                    .syntax_issues
                    .saturating_add(line32(found.diagnostics.len()));
            }
            for load in xml.loads {
                facts.relationships.push(Relationship {
                    parser_offset: None,
                    from: file.path.clone(),
                    to: load.path,
                    kind: RelationshipKind::Load,
                    confidence: Confidence::Exact,
                    location: at(load.line),
                });
            }
        }
        Topic::Toc => {
            let toc = parse_toc(&doc);
            facts.declarations.push(Declaration {
                name: file.path.rsplit('/').next().unwrap_or(&file.path).into(),
                kind: DeclarationKind::Assignment,
                location: at(1),
                end_line: 1,
            });
            let files = toc.loads.iter().map(|load| (load.path.as_str(), load.line));
            let dependencies = toc
                .dependencies
                .iter()
                .chain(&toc.optional_dependencies)
                .map(|load| (load.dependency_name(), load.line));
            for (target, line) in files.chain(dependencies) {
                facts.relationships.push(Relationship {
                    parser_offset: None,
                    from: file.path.clone(),
                    to: target.into(),
                    kind: RelationshipKind::Load,
                    confidence: Confidence::Exact,
                    location: at(line),
                });
            }
        }
        Topic::Asset => {}
    }
    file.syntax_issues = file
        .syntax_issues
        .saturating_add(line32(facts.diagnostics.len()));
    file.bytes = doc.into_raw();
    Ok((file, facts.declarations, facts.relationships, api))
}

fn classify(path: &str) -> Topic {
    match path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("lua") if path.contains("APIDocumentationGenerated/") => Topic::Api,
        Some("lua") => Topic::Lua,
        Some("xml") => Topic::Xml,
        Some("toc") => Topic::Toc,
        _ => Topic::Asset,
    }
}

fn symbol_map<'a>(names: impl Iterator<Item = &'a str>) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    write_symbol_map(names, |chunk| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })?;
    bytes.extend_from_slice(&map_checksum(&bytes).to_le_bytes());
    Ok(bytes)
}

// fst v3 uses the Snappy-masked Castagnoli CRC32C as its four-byte trailer.
fn map_checksum(body: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = (crc >> 1) ^ (0x82f6_3b78 & (crc & 1).wrapping_neg());
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    let crc = body.iter().fold(u32::MAX, |crc, &b| {
        (crc >> 8) ^ TABLE[(crc as u8 ^ b) as usize]
    });
    (!crc).rotate_right(15).wrapping_add(0xa282_ead8)
}

// The v1 archive stores fst 0.4's canonical map from symbol name to first row.
// Row numbers increase with the keys. Every prefix therefore keeps the output
// of its first key, and a new branch only needs their difference. Keep one
// reusable node per prefix depth and emit each finished node in postorder.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Transition {
    byte: u8,
    output: usize,
    address: usize,
}

#[derive(Default, Clone, PartialEq, Eq)]
struct SymbolNode {
    terminal: bool,
    transitions: Vec<Transition>,
}

impl SymbolNode {
    fn bucket(&self) -> usize {
        // fst 0.4's two-entry MRU registry is part of the v1 byte format.
        const PRIME: u64 = 1_099_511_628_211;
        let mut hash = (14_695_981_039_346_656_037 ^ u64::from(self.terminal))
            .wrapping_mul(PRIME)
            .wrapping_mul(PRIME); // The final output is always zero.
        for t in &self.transitions {
            hash = (hash ^ u64::from(t.byte)).wrapping_mul(PRIME);
            hash = (hash ^ t.output as u64).wrapping_mul(PRIME);
            hash = (hash ^ t.address as u64).wrapping_mul(PRIME);
        }
        hash as usize % 10_000
    }

    fn encode(&self, start: usize, last: usize, bytes: &mut Vec<u8>) {
        fn width(value: usize) -> usize {
            ((usize::BITS - value.leading_zeros()).div_ceil(8) as usize).max(1)
        }
        fn pack(bytes: &mut Vec<u8>, value: usize, width: usize) {
            bytes.extend_from_slice(&value.to_le_bytes()[..width]);
        }
        let delta = |target| if target == 0 { 0 } else { start - target };
        if let [t] = self.transitions.as_slice()
            && !self.terminal
        {
            const COMMON: [u8; 256] = {
                let order = b"te/oasripcnw.hlm-du012g=:bf3y5&_4v9678k%?xCDASFIBEjPTzRNM+LOqHG";
                let mut codes = [0; 256];
                let mut i = 0;
                while i < order.len() {
                    codes[order[i] as usize] = i as u8 + 1;
                    i += 1;
                }
                codes
            };
            let tag = if t.address == last && t.output == 0 {
                0xc0
            } else {
                let output_width = if t.output == 0 { 0 } else { width(t.output) };
                let offset = delta(t.address);
                let address_width = width(offset);
                pack(bytes, t.output, output_width);
                pack(bytes, offset, address_width);
                bytes.push((address_width << 4 | output_width) as u8);
                0x80
            };
            let code = COMMON[t.byte as usize];
            if code == 0 {
                bytes.push(t.byte);
            }
            bytes.push(tag | code);
            return;
        }

        let ts = &self.transitions;
        let address_width = ts
            .iter()
            .map(|t| width(delta(t.address)))
            .max()
            .unwrap_or(0);
        // Siblings were inserted in rank order, relative to the same prefix.
        let max_output = ts.last().map_or(0, |t| t.output);
        let output_width = if max_output == 0 {
            0
        } else {
            width(max_output)
        };
        if self.terminal {
            pack(bytes, 0, output_width);
        }
        for t in ts.iter().rev() {
            pack(bytes, t.output, output_width);
        }
        for t in ts.iter().rev() {
            pack(bytes, delta(t.address), address_width);
        }
        bytes.extend(ts.iter().rev().map(|t| t.byte));
        if ts.len() > 32 {
            let mut positions = [255; 256];
            for (i, t) in ts.iter().enumerate() {
                positions[t.byte as usize] = i as u8;
            }
            bytes.extend_from_slice(&positions);
        }
        bytes.push((address_width << 4 | output_width) as u8);
        let count = match ts.len() {
            1..=63 => ts.len() as u8,
            n => {
                bytes.push(if n == 256 { 1 } else { n as u8 });
                0
            }
        };
        bytes.push((u8::from(self.terminal) << 6) | count);
    }
}

#[derive(Clone, Default)]
struct CachedNode {
    address: usize,
    node: SymbolNode,
}

#[derive(Default)]
struct PrefixNode {
    first_row: usize,
    node: SymbolNode,
}

fn write_symbol_map<'a>(
    names: impl Iterator<Item = &'a str>,
    mut emit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    const PREFIX: [u8; 16] = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    emit(&PREFIX)?;
    let mut registry = vec![[CachedNode::default(), CachedNode::default()]; 10_000];
    let mut position = PREFIX.len();
    let mut last_address = 1;
    let mut encoded = Vec::new();
    let mut finish = |node: &SymbolNode| -> Result<usize> {
        if node.terminal && node.transitions.is_empty() {
            return Ok(0);
        }
        let bucket = &mut registry[node.bucket()];
        if bucket[0].address != 0 && bucket[0].node == *node {
            return Ok(bucket[0].address);
        }
        if bucket[1].address != 0 && bucket[1].node == *node {
            bucket.swap(0, 1);
            return Ok(bucket[0].address);
        }
        encoded.clear();
        node.encode(position, last_address, &mut encoded);
        emit(&encoded)?;
        position += encoded.len();
        last_address = position - 1;
        bucket.swap(0, 1);
        bucket[0].address = last_address;
        bucket[0].node.terminal = node.terminal;
        bucket[0].node.transitions.clone_from(&node.transitions);
        Ok(last_address)
    };

    let mut stack = vec![PrefixNode::default()];
    let mut previous: Option<&[u8]> = None;
    let mut count = 0u64;
    // The final sentinel closes the last key's pending suffix and the root.
    for (index, next) in names.map(|s| Some(s.as_bytes())).chain([None]).enumerate() {
        if previous.is_some() && next == previous {
            continue;
        }
        if let (Some(old), Some(key)) = (previous, next)
            && key < old
        {
            return Err(invalid("unsorted index symbols"));
        }
        let old = previous.unwrap_or_default();
        let key = next.unwrap_or_default();
        let shared = old.iter().zip(key).take_while(|(a, b)| a == b).count();
        for depth in (shared + 1..=old.len()).rev() {
            let address = finish(&stack[depth].node)?;
            // A non-root node was opened by the parent's last transition.
            stack[depth - 1]
                .node
                .transitions
                .last_mut()
                .expect("a non-root prefix has an incoming transition")
                .address = address;
        }
        if next.is_none() {
            let root = finish(&stack[0].node)?;
            emit(&count.to_le_bytes())?;
            emit(&(root as u64).to_le_bytes())?;
            break;
        }
        stack.resize_with(stack.len().max(key.len() + 1), Default::default);
        for (i, &byte) in key.iter().enumerate().skip(shared) {
            let parent = &mut stack[i];
            parent.node.transitions.push(Transition {
                byte,
                output: index - parent.first_row,
                address: 0,
            });
            let child = &mut stack[i + 1];
            child.first_row = index;
            child.node.terminal = false;
            child.node.transitions.clear();
        }
        stack[key.len()].node.terminal = true;
        previous = next;
        count += 1;
    }
    Ok(())
}

fn verify_symbol_map(content: &ArchivedContent) -> Result<()> {
    let bytes = content.fst.as_slice();
    let mut remaining = bytes;
    let mismatch = || invalid("invalid index symbol map");
    write_symbol_map(
        content.symbols.iter().map(|row| row.name.as_str()),
        |chunk| {
            remaining = remaining.strip_prefix(chunk).ok_or_else(mismatch)?;
            Ok(())
        },
    )?;
    if remaining.len() != 4 {
        return Err(mismatch());
    }
    // All offsets, lengths, the root and every transition matched before fst
    // sees the bytes. Its trailing CRC32C must match the canonical body too.
    fst::raw::Fst::new(bytes)
        .and_then(|map| map.verify())
        .map_err(|_| mismatch())
}

struct Temporary(PathBuf);

impl Temporary {
    fn new(parent: &Path, destination: &Path) -> Result<(Self, File)> {
        loop {
            let counter = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(
                ".lychee-source-{}-{counter}.tmp",
                std::process::id()
            ));
            if path
                .file_name()
                .zip(destination.file_name())
                .is_some_and(|(scratch, target)| scratch.eq_ignore_ascii_case(target))
            {
                continue;
            }
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let canonical_from = from.canonicalize()?;
    let parent = to
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let target = parent.join(
        to.file_name()
            .ok_or_else(|| invalid("invalid snapshot destination"))?,
    );
    let encode = |p: &Path| -> Result<Vec<u16>> {
        let mut units: Vec<_> = p.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err(invalid("NUL in snapshot path"));
        }
        units.push(0);
        Ok(units)
    };
    let from = encode(&canonical_from)?;
    let to = encode(&target)?;
    // SAFETY: Both pointers name NUL-terminated UTF-16 buffers alive throughout the call.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    // A same-directory link publishes the verified inode atomically without clobbering.
    fs::hard_link(from, to)
}

// In-process only set of 256-bit BLAKE3 payload digests already structurally validated
// by this exact process via full `rkyv::access` + row-bounds + FST verification.
// Never persisted to disk, so external/temp files can never bypass structural validation.
const VERIFIED_IN_PROCESS_MAX: usize = 64;

fn verified_in_process() -> &'static Mutex<HashSet<[u8; 32]>> {
    static VERIFIED: OnceLock<Mutex<HashSet<[u8; 32]>>> = OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn is_digest_verified_in_process(digest: blake3::Hash) -> bool {
    verified_in_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(digest.as_bytes())
}

fn record_verified_in_process(digest: blake3::Hash) {
    let mut set = verified_in_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if set.len() >= VERIFIED_IN_PROCESS_MAX && !set.contains(digest.as_bytes()) {
        set.clear();
    }
    set.insert(*digest.as_bytes());
}

/// A read-only handle to a fully verified index.
#[derive(Debug)]
pub struct SnapshotFile {
    map: Mmap,
    digest: blake3::Hash,
    _backing: File,
}

impl SnapshotFile {
    /// Validate header integrity, archive layout, and the FST before opening.
    ///
    /// # Errors
    /// Returns an error for corrupt, truncated, incompatible, or unavailable indexes.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_inner(path, false)
    }

    fn open_full(path: &Path) -> Result<Self> {
        Self::open_inner(path, true)
    }

    fn open_inner(path: &Path, force_structural: bool) -> Result<Self> {
        let (map, backing) = map_snapshot(path)?;
        let header = map
            .get(..HEADER)
            .ok_or_else(|| invalid("truncated index header"))?;
        if &header[..8] != MAGIC || header[48..].iter().any(|&byte| byte != 0) {
            return Err(invalid("unsupported index header"));
        }
        let length = u64::from_le_bytes(
            header[8..16]
                .try_into()
                .map_err(|_| invalid("invalid index length"))?,
        );
        let payload = &map[HEADER..];
        if length != payload.len() as u64 {
            return Err(invalid("index length mismatch"));
        }
        let digest = payload_digest(payload);
        if header[16..48] != digest.as_bytes()[..] {
            return Err(invalid("index digest mismatch"));
        }
        if !force_structural && is_digest_verified_in_process(digest) {
            return Ok(Self {
                map,
                digest,
                _backing: backing,
            });
        }
        let content = rkyv::access::<ArchivedContent, ArchiveError>(payload)
            .map_err(|error| invalid(error.to_string()))?;
        let bad_symbol = |row: &ArchivedSymbolRow| {
            row.file.to_native() as usize >= content.files.len()
                || row
                    .api
                    .as_ref()
                    .is_some_and(|id| id.to_native() as usize >= content.api.len())
        };
        let bad_edge =
            |edge: &ArchivedEdgeRow| edge.file.to_native() as usize >= content.files.len();
        let (invalid_rows, fst_result) = rayon::join(
            || {
                if content.symbols.len().saturating_add(content.edges.len()) > 8192 {
                    content
                        .symbols
                        .par_iter()
                        .with_min_len(4096)
                        .any(bad_symbol)
                        || content.edges.par_iter().with_min_len(4096).any(bad_edge)
                } else {
                    content.symbols.iter().any(bad_symbol) || content.edges.iter().any(bad_edge)
                }
            },
            || verify_symbol_map(content),
        );
        if invalid_rows {
            return Err(invalid("index row refers outside archive"));
        }
        fst_result?;
        record_verified_in_process(digest);
        Ok(Self {
            map,
            digest,
            _backing: backing,
        })
    }

    fn content(&self) -> &ArchivedContent {
        // SAFETY: open validated this exact byte slice. The backing mapping cannot change
        // while held. HEADER is a multiple of the archive alignment.
        unsafe { rkyv::access_unchecked(&self.map[HEADER..]) }
    }

    /// The archived fixed commit or local content identity.
    pub fn commit(&self) -> &str {
        self.content().commit.as_str()
    }

    pub(crate) fn digest(&self) -> blake3::Hash {
        self.digest
    }

    /// Number of files in this revision.
    pub fn file_count(&self) -> usize {
        self.files().len()
    }

    /// Borrow original paths and contents in normalized path order.
    pub fn iter_files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files()
            .iter()
            .map(|file| (file.path.as_str(), file.bytes.as_slice()))
    }

    /// Return the first archived spelling matching the path, ignoring ASCII case.
    pub fn lookup_case_insensitive(&self, path: &str) -> Option<(&str, &[u8])> {
        self.iter_files()
            .find(|(name, _)| name.eq_ignore_ascii_case(path))
    }

    /// Retrieve the original bytes of one file by normalized path.
    pub fn file(&self, path: &str) -> Option<&[u8]> {
        let files = self.content().files.as_slice();
        let index = files
            .binary_search_by(|file| file.path.as_str().cmp(path))
            .ok()?;
        Some(files[index].bytes.as_slice())
    }

    /// File counts and parser gaps in the archived revision.
    pub fn coverage(&self) -> Coverage {
        let mut coverage = Coverage {
            files: self.content().files.len(),
            api_records: self.content().api.len(),
            ..Coverage::default()
        };
        for file in self.content().files.iter() {
            match file.topic {
                ArchivedTopic::Lua | ArchivedTopic::Api => coverage.lua_files += 1,
                ArchivedTopic::Xml => coverage.xml_files += 1,
                ArchivedTopic::Toc => coverage.toc_files += 1,
                ArchivedTopic::Asset => {}
            }
            coverage.syntax_issues += file.syntax_issues.to_native() as usize;
            coverage.metadata_issues += file.metadata_issues.to_native() as usize;
            coverage.encoding_issues += usize::from(file.encoding_warning);
        }
        coverage
    }

    pub(crate) fn symbols(&self) -> &[ArchivedSymbolRow] {
        self.content().symbols.as_slice()
    }
    pub(crate) fn files(&self) -> &[ArchivedIndexedFile] {
        self.content().files.as_slice()
    }
    pub(crate) fn edges(&self) -> &[ArchivedEdgeRow] {
        self.content().edges.as_slice()
    }
    pub(crate) fn map(&self) -> Result<Map<&[u8]>> {
        Map::new(self.content().fst.as_slice()).map_err(|error| invalid(error.to_string()))
    }
    pub(crate) fn api_at(&self, index: usize) -> Result<ApiRecord> {
        let id = u32::try_from(index)
            .ok()
            .filter(|_| index < self.content().api.len())
            .ok_or_else(|| invalid("API record missing from archive"))?;
        Ok(serde_json::from_slice(self.api_bytes(id))?)
    }
    pub(crate) fn api_bytes(&self, index: u32) -> &[u8] {
        // SnapshotFile::open validates every symbol's API index.
        self.content().api[index as usize].json.as_slice()
    }
    /// Reconstruct all API declarations from the archive.
    ///
    /// # Errors
    /// Returns an error if a record cannot be decoded.
    pub fn api(&self) -> Result<Vec<ApiRecord>> {
        (0..self.content().api.len())
            .map(|i| self.api_at(i))
            .collect()
    }
}

#[cfg(windows)]
fn map_snapshot(path: &Path) -> Result<(Mmap, File)> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ_DELETE: u32 = 1 | 4;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_DELETE)
        .open(path)?;
    if file.metadata()?.len() < HEADER as u64 {
        return Err(invalid("truncated index header"));
    }
    // SAFETY: Windows denies concurrent write handles for the lifetime of this
    // read-only mapping. Atomic replacements leave the mapped file intact.
    let map = unsafe { memmap2::MmapOptions::new().map(&file)? };
    Ok((map, file))
}

#[cfg(not(windows))]
fn map_snapshot(path: &Path) -> Result<(Mmap, File)> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let length =
        usize::try_from(file.metadata()?.len()).map_err(|_| invalid("index is too large"))?;
    if length < HEADER {
        return Err(invalid("truncated index header"));
    }
    // On platforms without mandatory read-only sharing, an owned anonymous mapping
    // protects callers from external truncation or modification.
    let mut copy = memmap2::MmapOptions::new().len(length).map_anon()?;
    file.read_exact(&mut copy)?;
    Ok((copy.make_read_only()?, file))
}

fn encode_edge(kind: RelationshipKind) -> u8 {
    match kind {
        RelationshipKind::Call => 0,
        RelationshipKind::EventRegistration => 1,
        RelationshipKind::Hook => 2,
        RelationshipKind::Mixin => 3,
        RelationshipKind::XmlInheritance => 4,
        RelationshipKind::XmlHandler => 5,
        RelationshipKind::Load => 6,
    }
}

fn encode_confidence(value: Confidence) -> u8 {
    match value {
        Confidence::Exact => 0,
        Confidence::Inferred => 1,
        Confidence::Ambiguous => 2,
    }
}

pub(crate) fn decode_edge(
    edge: &ArchivedEdgeRow,
    file: &ArchivedIndexedFile,
) -> Option<Relationship> {
    let kind = match edge.kind {
        0 => RelationshipKind::Call,
        1 => RelationshipKind::EventRegistration,
        2 => RelationshipKind::Hook,
        3 => RelationshipKind::Mixin,
        4 => RelationshipKind::XmlInheritance,
        5 => RelationshipKind::XmlHandler,
        6 => RelationshipKind::Load,
        _ => return None,
    };
    let confidence = match edge.confidence {
        0 => Confidence::Exact,
        1 => Confidence::Inferred,
        2 => Confidence::Ambiguous,
        _ => return None,
    };
    Some(Relationship {
        parser_offset: None,
        from: edge.from.as_str().into(),
        to: edge.to.as_str().into(),
        kind,
        confidence,
        location: Location {
            path: file.path.as_str().into(),
            line: edge.line.to_native() as usize,
            byte: edge.byte.as_ref().map(|byte| byte.to_native() as usize),
        },
    })
}

impl From<&ArchivedTopic> for Topic {
    fn from(topic: &ArchivedTopic) -> Self {
        match topic {
            ArchivedTopic::Api => Self::Api,
            ArchivedTopic::Lua => Self::Lua,
            ArchivedTopic::Xml => Self::Xml,
            ArchivedTopic::Toc => Self::Toc,
            ArchivedTopic::Asset => Self::Asset,
        }
    }
}

#[cfg(test)]
mod index_validation {
    use super::*;
    use fst::MapBuilder;

    fn reference_map<'a>(names: impl Iterator<Item = &'a str>) -> Result<Vec<u8>> {
        let mut builder = MapBuilder::memory();
        let mut previous = None;
        for (index, name) in names.enumerate() {
            if previous == Some(name) {
                continue;
            }
            builder
                .insert(name, index as u64)
                .map_err(|error| invalid(error.to_string()))?;
            previous = Some(name);
        }
        builder
            .into_inner()
            .map_err(|error| invalid(error.to_string()))
    }

    #[test]
    fn files_expose_original_paths_and_bytes_without_folding_unicode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index");
        let snapshot = Snapshot::build(
            "files",
            vec![
                ("Addon/É.lua".into(), b"-- two".to_vec()),
                ("Addon/A.lua".into(), b"-- one".to_vec()),
            ],
        )
        .unwrap();
        snapshot.publish(&path).unwrap();
        let index = SnapshotFile::open(&path).unwrap();
        let first = ("Addon/A.lua", b"-- one".as_slice());
        let second = ("Addon/É.lua", b"-- two".as_slice());
        assert_eq!(index.file_count(), 2);
        assert_eq!(index.iter_files().collect::<Vec<_>>(), [first, second]);
        assert_eq!(index.lookup_case_insensitive("ADDON/a.LUA"), Some(first));
        assert_eq!(index.lookup_case_insensitive("addon/É.LUA"), Some(second));
        assert_eq!(index.lookup_case_insensitive("addon/é.LUA"), None);
    }

    #[test]
    fn ordinal_map_matches_fst_builder_bytes() {
        let mut names = vec![String::new(), String::new(), "x".repeat(4096)];
        for byte in 0..=127u8 {
            names.push(format!("prefix{}", char::from(byte)));
        }
        // Exercise registry collisions and eviction, Unicode, duplicate rows,
        // shared suffixes and outputs spanning more than one byte.
        for key in ["a", "ab", "abc", "abd", "abcd", "ax", "b", "ba"] {
            names.push(key.to_owned());
        }
        names.extend(std::iter::repeat_n("a".to_owned(), 65_536));
        for n in 0..25_000u32 {
            let key = format!("{:08x}/♥/中/{:02x}", n.wrapping_mul(2_654_435_761), n % 37);
            names.push(key.clone());
            names.push(key);
        }
        names.sort();
        for keys in [&names[..0], &names[..1], names.as_slice()] {
            let reference = reference_map(keys.iter().map(String::as_str)).unwrap();
            let actual = symbol_map(keys.iter().map(String::as_str)).unwrap();
            assert_eq!(actual, reference);
        }
        assert!(write_symbol_map(["b", "a"].into_iter(), |_| Ok(())).is_err());
    }

    #[test]
    fn matching_payload_digest_does_not_excuse_a_different_fst() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("changed.lychee");
        let mut snapshot = Snapshot::build(
            "revision",
            vec![("x.lua".into(), b"function Known() end".to_vec())],
        )
        .unwrap();
        let mut other = MapBuilder::memory();
        other.insert("Known", 1).unwrap();
        snapshot.content.fst = other.into_inner().unwrap();
        assert_eq!(
            snapshot.publish(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut equivalent = fst::raw::Builder::new_type(Vec::new(), 42).unwrap();
        equivalent.insert("Known", 0).unwrap();
        snapshot.content.fst = equivalent.into_inner().unwrap();
        assert_eq!(
            snapshot.publish(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        snapshot.content.fst =
            symbol_map(snapshot.content.symbols.iter().map(|row| row.name.as_str())).unwrap();
        *snapshot.content.fst.last_mut().unwrap() ^= 1;
        assert_eq!(
            snapshot.publish(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn out_of_range_symbol_links_fail_verification() {
        let dir = tempfile::tempdir().unwrap();
        let mut snapshot = Snapshot::build(
            "index",
            vec![("test.lua".into(), b"function Known() end".to_vec())],
        )
        .unwrap();
        snapshot.content.symbols[0].api = Some(u32::MAX);
        assert_eq!(
            snapshot
                .publish(&dir.path().join("bad-api"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        snapshot.content.symbols[0].api = None;
        snapshot.content.symbols[0].file = u32::MAX;
        assert_eq!(
            snapshot
                .publish(&dir.path().join("bad-file"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
