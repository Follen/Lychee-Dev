//! A verified memory-mapped archive for one immutable source revision.
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use fst::{Map, MapBuilder};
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
                    name: record.name.clone(),
                    file,
                    topic: Topic::Api,
                    line: line32(record.line),
                    end_line: line32(record.line),
                    kind: kind.clone(),
                    api: Some(index),
                });
                if record.kind == ApiKind::Function
                    && let Some(namespace) = &record.namespace
                {
                    content.symbols.push(SymbolRow {
                        name: namespace.clone(),
                        file,
                        topic: Topic::Api,
                        line: line32(record.line),
                        end_line: line32(record.line),
                        kind: "namespace".into(),
                        api: Some(index),
                    });
                }
                content.api.push(ApiRow {
                    json: serde_json::to_vec(&record)?,
                });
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
        content
            .symbols
            .sort_by(|a, b| (&a.name, a.file, a.line).cmp(&(&b.name, b.file, b.line)));
        content
            .edges
            .sort_by(|a, b| (&a.to, a.file, a.line).cmp(&(&b.to, b.file, b.line)));
        content.fst = symbol_map(content.symbols.iter().map(|row| row.name.as_str()))?;
        Ok(Self { content })
    }

    /// Write a verified temporary artifact and publish it without replacing an existing revision.
    ///
    /// # Errors
    /// Returns an error if the archive is invalid, I/O fails or the destination differs.
    pub fn publish(&self, path: &Path) -> Result<()> {
        let payload = rkyv::to_bytes::<ArchiveError>(&self.content)
            .map_err(|error| invalid(error.to_string()))?;
        let digest = blake3::hash(&payload);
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
        let verified = SnapshotFile::open(&temporary.0)?;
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
                if existing.digest == digest {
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

fn line32(line: usize) -> u32 {
    u32::try_from(line).unwrap_or(u32::MAX)
}

fn kebab(value: impl Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

type Parsed = (
    IndexedFile,
    Vec<Declaration>,
    Vec<Relationship>,
    Vec<ApiRecord>,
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
                path: file.path.clone(),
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
    let at = |line| Location {
        path: file.path.clone(),
        line,
        byte: None,
    };
    match topic {
        Topic::Lua | Topic::Api => {
            facts = scan_lua(&file.path, &doc);
            let extraction = extract_api(&file.path, &doc);
            file.metadata_issues = line32(extraction.issues.len());
            api = extraction.records;
        }
        Topic::Xml => {
            let xml = parse_xml(&doc);
            file.syntax_issues = line32(xml.errors.len());
            for frame in xml.frames {
                let owner = frame.name.clone().or_else(|| {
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
                let found = scan_lua(&file.path, &inline);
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
        let digest = blake3::hash(payload);
        if header[16..48] != digest.as_bytes()[..] {
            return Err(invalid("index digest mismatch"));
        }
        let content = rkyv::access::<ArchivedContent, ArchiveError>(payload)
            .map_err(|error| invalid(error.to_string()))?;
        if content.symbols.iter().any(|row| {
            row.file.to_native() as usize >= content.files.len()
                || row
                    .api
                    .as_ref()
                    .is_some_and(|id| id.to_native() as usize >= content.api.len())
        }) || content
            .edges
            .iter()
            .any(|edge| edge.file.to_native() as usize >= content.files.len())
        {
            return Err(invalid("index row refers outside archive"));
        }
        // fst::Map::new checks version and root but trusts internal transition offsets.
        // Check that the archived map is exactly the one produced from the validated rows.
        if content.fst.as_slice()
            != symbol_map(content.symbols.iter().map(|row| row.name.as_str()))?
        {
            return Err(invalid("invalid index symbol map"));
        }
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
        let row = self
            .content()
            .api
            .get(index)
            .ok_or_else(|| invalid("API record missing from archive"))?;
        Ok(serde_json::from_slice(row.json.as_slice())?)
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
    const FILE_SHARE_READ: u32 = 1;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    if file.metadata()?.len() < HEADER as u64 {
        return Err(invalid("truncated index header"));
    }
    // SAFETY: The exclusive-to-read Windows share mode denies writes and deletes,
    // including conflicting existing opens. The mapping keeps that restriction alive.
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
