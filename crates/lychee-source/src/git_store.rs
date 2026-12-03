//! Bare Git and local addon input.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use lychee_core::{ProductId, resolve_product};
use lychee_wow_lua::{encoding::Document, toc::parse_toc};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Result, invalid};

const MAX_BLOB_BYTES: usize = 128 * 1024 * 1024;

/// Select a fixed commit or resolve a product's source ref to a fixed commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GitSelection {
    Product(String),
    Commit(String),
}

/// One pinned source tree, with original blob bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceTree {
    pub commit: String,
    pub product: Option<ProductId>,
    pub files: Vec<(String, Vec<u8>)>,
}

const SKIPPED_DIRS: &[&str] = &[".git", "node_modules", "target", ".tmp"];

fn is_source_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("lua")
                || ext.eq_ignore_ascii_case("xml")
                || ext.eq_ignore_ascii_case("toc")
        })
}

fn should_skip_dir(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|s| {
        SKIPPED_DIRS
            .iter()
            .any(|skipped| s.eq_ignore_ascii_case(skipped))
    })
}

impl SourceTree {
    /// Recursively index `.lua`, `.xml`, and `.toc` files from any local directory without Git.
    ///
    /// Computes a deterministic blake3 revision digest over sorted relative paths and file bytes.
    ///
    /// # Errors
    /// Returns an I/O error if `root` is unreadable, non-directory, contains oversized files, or
    /// has no `.lua`/`.xml`/`.toc` files.
    pub fn from_directory(root: &Path) -> Result<Self> {
        let meta = fs::metadata(root)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("expected a source directory: {}", root.display()),
            ));
        }
        let root = root.canonicalize()?;
        let mut pending = vec![root.clone()];
        let mut paths = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    if !should_skip_dir(&entry.file_name()) {
                        pending.push(path);
                    }
                } else if kind.is_file() && is_source_file(&path) {
                    let relative = path
                        .strip_prefix(&root)
                        .ok()
                        .and_then(Path::to_str)
                        .ok_or_else(|| invalid("source file path cannot be represented"))?
                        .replace('\\', "/");
                    if entry.metadata()?.len() > MAX_BLOB_BYTES as u64 {
                        return Err(invalid(format!("oversized source file {relative}")));
                    }
                    paths.push((relative, path));
                }
            }
        }
        if paths.is_empty() {
            return Err(invalid(
                "source directory contains no .lua, .xml, or .toc files",
            ));
        }
        paths.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let files: Vec<_> = paths
            .into_par_iter()
            .map(|(relative, path)| Ok((relative, fs::read(path)?)))
            .collect::<Result<_>>()?;
        let mut hasher = blake3::Hasher::new();
        for (path, bytes) in &files {
            hasher.update(path.as_bytes());
            hasher.update(&[0]);
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        let commit = hasher.finalize().to_hex().to_string();
        Ok(Self {
            commit,
            product: None,
            files,
        })
    }
}

/// Reader for an existing Git object store.
#[derive(Debug, Clone)]
pub struct GitStore {
    git_dir: PathBuf,
}

impl GitStore {
    /// Use a repository already on disk.
    pub fn new(git_dir: PathBuf) -> Self {
        Self { git_dir }
    }

    fn git(&self) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--no-replace-objects")
            .arg("--git-dir")
            .arg(&self.git_dir);
        command.env("GIT_NO_LAZY_FETCH", "1");
        command
    }

    /// Resolve the revision before reading any tree entries.
    ///
    /// # Errors
    /// Fails if the selection, Git object, or repository is unavailable.
    pub fn resolve(&self, selection: &GitSelection) -> Result<(String, Option<ProductId>)> {
        let (revision, product) = match selection {
            GitSelection::Product(name) => {
                let product = resolve_product(name)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                (
                    format!("refs/heads/{}", product.source_ref),
                    Some(product.id),
                )
            }
            GitSelection::Commit(commit) if valid_oid(commit) => (commit.clone(), None),
            GitSelection::Commit(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected a full commit object id",
                ));
            }
        };
        let output = checked(
            self.git()
                .args(["rev-parse", "--verify", "--end-of-options"])
                .arg(format!("{revision}^{{commit}}")),
        )?;
        let commit = String::from_utf8(output)
            .map_err(|error| invalid(error.to_string()))?
            .trim()
            .to_owned();
        if !valid_oid(&commit) {
            return Err(invalid("Git returned an invalid commit id"));
        }
        Ok((commit, product))
    }

    /// Read blobs directly using one Git batch process.
    ///
    /// # Errors
    /// Fails on invalid tree records, missing blobs or I/O failure.
    pub fn read(&self, selection: &GitSelection) -> Result<SourceTree> {
        let (commit, product) = self.resolve(selection)?;
        let raw = checked(self.git().args(["ls-tree", "-r", "-z", &commit]))?;
        let entries = parse_tree(&raw)?;
        let files = self.read_blobs(entries)?;
        Ok(SourceTree {
            commit,
            product,
            files,
        })
    }

    fn read_blobs(&self, entries: Vec<(String, String)>) -> Result<Vec<(String, Vec<u8>)>> {
        let mut child = self
            .git()
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(input) = child.stdin.take() else {
            return Err(io::Error::other("missing Git batch input"));
        };
        let Some(output) = child.stdout.take() else {
            return Err(io::Error::other("missing Git batch output"));
        };
        let mut output = BufReader::new(output);
        thread::scope(|scope| {
            let requests = &entries;
            let writer = scope.spawn(move || -> Result<()> {
                let mut input = io::BufWriter::new(input);
                for (_, oid) in requests {
                    writeln!(input, "{oid}")?;
                }
                input.flush()
            });
            let read = entries
                .iter()
                .map(|(path, oid)| read_blob(&mut output, oid).map(|bytes| (path.clone(), bytes)))
                .collect();
            if Result::<Vec<_>>::is_err(&read) {
                let _ = child.kill();
            }
            let sent = writer
                .join()
                .map_err(|_| io::Error::other("Git batch input worker failed"));

            let status = child.wait();
            let files = read?;
            sent??;
            if !status?.success() {
                return Err(io::Error::other("Git batch process failed"));
            }
            Ok(files)
        })
    }
}

fn valid_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn checked(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(output.stdout)
}

fn parse_tree(raw: &[u8]) -> Result<Vec<(String, String)>> {
    if !raw.is_empty() && raw.last() != Some(&0) {
        return Err(invalid("incomplete Git tree listing"));
    }
    let mut entries = Vec::new();
    for entry in raw
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let entry = std::str::from_utf8(entry).map_err(|error| invalid(error.to_string()))?;
        let (header, path) = entry
            .split_once('\t')
            .ok_or_else(|| invalid("invalid Git tree entry"))?;
        let mut fields = header.split_ascii_whitespace();
        let mode = fields.next();
        let kind = fields.next();
        let oid = fields
            .next()
            .filter(|id| valid_oid(id))
            .ok_or_else(|| invalid("invalid Git blob object id"))?;
        if !matches!(mode, Some("100644" | "100755")) || kind != Some("blob") {
            continue;
        }
        entries.push((path.to_owned(), oid.into()));
    }
    Ok(entries)
}

fn read_blob(reader: &mut impl BufRead, expected: &str) -> Result<Vec<u8>> {
    let mut header = String::new();
    if reader.take(128).read_line(&mut header)? == 0 || !header.ends_with('\n') {
        return Err(invalid("missing or incomplete Git batch blob header"));
    }
    let mut fields = header.split_ascii_whitespace();
    if fields.next() != Some(expected) || fields.next() != Some("blob") {
        return Err(invalid(format!("Git did not return blob {expected}")));
    }
    let size: usize = fields
        .next()
        .and_then(|size| size.parse().ok())
        .filter(|&size| size <= MAX_BLOB_BYTES)
        .ok_or_else(|| invalid(format!("invalid or oversized Git blob {expected}")))?;
    let mut data = vec![0; size];
    reader.read_exact(&mut data)?;
    let mut delimiter = [0];
    reader.read_exact(&mut delimiter)?;
    if &delimiter != b"\n" {
        return Err(invalid("invalid Git batch blob delimiter"));
    }
    Ok(data)
}

/// Files discovered for one addon and its sibling dependencies.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AddonTree {
    pub manifests: Vec<String>,
    pub files: BTreeMap<String, Vec<u8>>,
    /// Lowercased sibling addon names discovered in the parent `AddOns/` folder.
    #[serde(default)]
    pub sibling_addons: BTreeSet<String>,
}

/// Read an addon directory, its libraries, and named sibling addon dependencies.
///
/// # Errors
/// Returns an I/O error or fails if the addon has no top-level TOC.
pub fn read_addon(root: &Path) -> Result<AddonTree> {
    let root = root.canonicalize()?;
    let parent = root
        .parent()
        .ok_or_else(|| invalid("expected an addon directory with a parent"))?;
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("addon path is not UTF-8"))?;
    let siblings: BTreeMap<_, _> = fs::read_dir(parent)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            entry
                .file_type()
                .ok()?
                .is_dir()
                .then(|| (name.to_ascii_lowercase(), (name, entry.path())))
        })
        .collect();
    let mut sibling_addons = BTreeSet::new();
    for (folder_lower, (_, sibling_dir)) in &siblings {
        if *sibling_dir == root || should_skip_dir(std::ffi::OsStr::new(folder_lower)) {
            continue;
        }
        let Ok(entries) = fs::read_dir(sibling_dir) else {
            continue;
        };
        if entries.flatten().any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toc"))
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        }) {
            sibling_addons.insert(folder_lower.clone());
        }
    }
    let mut tree = AddonTree {
        manifests: Vec::new(),
        files: BTreeMap::new(),
        sibling_addons,
    };
    let mut pending = vec![(name.to_owned(), root.clone(), true)];
    let mut visited = BTreeSet::new();
    while let Some((addon, directory, is_primary)) = pending.pop() {
        if !visited.insert(addon.to_ascii_lowercase()) {
            continue;
        }
        let prefix = format!("{addon}/");
        let files = walk_addon(parent, &directory)?;
        for (path, bytes) in files {
            if let Some(leaf) = path.strip_prefix(&prefix)
                && !leaf.contains('/')
                && leaf.to_ascii_lowercase().ends_with(".toc")
            {
                if is_primary {
                    tree.manifests.push(path.clone());
                }
                let toc = parse_toc(&Document::new(bytes.clone()));
                // Always follow required dependencies; follow optional dependencies only from
                // the primary addon so we don't pull the entire AddOns/ directory transitively.
                let deps = toc.dependencies.into_iter().chain(if is_primary {
                    toc.optional_dependencies
                } else {
                    Vec::new()
                });
                for dep in deps {
                    if let Some((dep_name, dep_dir)) =
                        siblings.get(&dep.dependency_name().to_ascii_lowercase())
                    {
                        pending.push((dep_name.clone(), dep_dir.clone(), false));
                    }
                }
            }
            tree.files.insert(path, bytes);
        }
    }
    tree.manifests.sort();
    if tree.manifests.is_empty() {
        return Err(invalid("addon directory has no top-level TOC"));
    }
    Ok(tree)
}

fn walk_addon(parent: &Path, directory: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut pending = vec![directory.to_owned()];
    let mut files = BTreeMap::new();
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if !should_skip_dir(&entry.file_name()) {
                    pending.push(path);
                }
            } else if kind.is_file() && is_source_file(&path) {
                let relative = path
                    .strip_prefix(parent)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(|| invalid("addon file path cannot be represented"))?
                    .replace('\\', "/");
                if entry.metadata()?.len() > MAX_BLOB_BYTES as u64 {
                    return Err(invalid(format!("oversized addon file {relative}")));
                }
                files.insert(relative, fs::read(path)?);
            }
        }
    }
    Ok(files)
}
