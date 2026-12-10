use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::SystemTime,
};

use lychee_core::{
    ChannelCatalog, ChannelId, ChannelSpec, ExitCode, ProductId, display_path, replace_output,
};
use lychee_data::{
    casc::Locale,
    cdn::{CachedBuildInventory, blob_path, parse_key},
    tact::Keyset,
};
use lychee_source::{
    git_store::{GitSelection, GitStore, SourceTree},
    index::{Snapshot, SnapshotFile},
};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{CliError, Result};

const DEFAULT_SOURCE_REMOTE: &str = "https://github.com/Gethe/wow-ui-source.git";

fn environment_error(error: std::io::Error) -> CliError {
    CliError::new(ExitCode::CapabilityOrEnv, error.to_string())
}

fn home_root() -> Result<PathBuf> {
    lychee_core::lycheedev_home().map_err(environment_error)
}
pub(crate) fn cache_root() -> Result<PathBuf> {
    lychee_core::lycheedev_cache_root().map_err(environment_error)
}
fn state_root() -> Result<PathBuf> {
    lychee_core::lycheedev_state_root().map_err(environment_error)
}

commands! {
    "cache", "status", CacheCommand, CacheAction;
    /// Count cached files and show registered source snapshots and CDN builds.
    "status" Status(Empty) -> Status, false, status, "", "| jq .data.roots";
    /// Remove the contents of a named cache scope and retire its roots.
    "clean" Clean(CleanInput) -> Changes, true, clean, "--scope snapshots", "--scope cdn";
    /// Remove unreachable snapshot and CDN objects after verifying all registered roots.
    "prune" Prune(Empty) -> Changes, true, prune, "", "| jq .data.freed_bytes";
}

#[derive(clap::Args, Deserialize, JsonSchema)]
struct Empty {}
#[derive(clap::Args, Deserialize, JsonSchema)]
struct CleanInput {
    /// Managed cache scope to clear.
    #[arg(long, value_enum)]
    scope: Scope,
}
#[derive(Clone, Copy, PartialEq, clap::ValueEnum, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Cdn,
    Snapshots,
    Mirrors,
    Dbd,
    Listfile,
    Tact,
    Emulate,
    Wago,
    All,
}

#[derive(Default, Serialize, JsonSchema)]
struct Changes {
    deleted_files: u64,
    freed_bytes: u64,
    retained_snapshots: usize,
    retained_cdn_builds: usize,
}
#[derive(Serialize, JsonSchema)]
struct Status {
    home: PathBuf,
    cache: PathBuf,
    files: u64,
    bytes: u64,
    roots: Roots,
}
#[derive(Serialize, Deserialize, JsonSchema)]
struct SnapshotRoot {
    file: String,
    commit: String,
    source_ref: String,
}
#[derive(Serialize, Deserialize, JsonSchema)]
struct CdnBuildRoot {
    build_key: String,
    cdn_key: String,
}
#[derive(Serialize, Deserialize, JsonSchema)]
struct Roots {
    version: u32,
    snapshots: BTreeMap<String, SnapshotRoot>,
    cdn_builds: BTreeMap<String, CdnBuildRoot>,
}
impl Default for Roots {
    fn default() -> Self {
        Self {
            version: 1,
            snapshots: BTreeMap::new(),
            cdn_builds: BTreeMap::new(),
        }
    }
}

fn invalid(message: impl Into<String>) -> CliError {
    CliError::new(ExitCode::InvalidInputOrProtocol, message)
}

// Check each component before descending, including the scope directory itself.
fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match lychee_core::reject_symlink_or_reparse(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn check_roots(root: &Path) -> Result<Option<fs::Metadata>> {
    crate::checked_output(root, Vec::new())?;
    if let Some(game) = discover_wow_root() {
        lychee_core::safe_output_path(&game, &[root.to_owned()]).map_err(|e| match e {
            lychee_core::PathSafetyError::Forbidden(_) => {
                CliError::args(format!("cache contains game root {}", display_path(&game)))
            }
            other => other.into(),
        })?;
    }
    lychee_core::ensure_disjoint_roots(root, &state_root()?).map_err(environment_error)?;
    metadata(root)
}

pub(crate) fn state_outside_cache(path: &Path) -> Result<PathBuf> {
    let cache = cache_root()?;
    let state =
        lychee_core::safe_output_path(path, std::slice::from_ref(&cache)).map_err(|e| match e {
            lychee_core::PathSafetyError::Forbidden(_) => CliError::args(format!(
                "state directory is inside the cache: {}",
                display_path(path)
            )),
            other => other.into(),
        })?;
    lychee_core::ensure_disjoint_roots(&state, &cache)?;
    Ok(state)
}

fn lock_cache(root: &Path, exclusive: bool) -> Result<File> {
    check_roots(root)?;
    fs::create_dir_all(root)?;
    let path = root.join(".cache.lock");
    metadata(&path)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    if exclusive {
        lock.lock()?;
        check_roots(root)?;
    } else {
        lock.lock_shared()?;
    }
    Ok(lock)
}

impl Roots {
    fn load(root: &Path) -> Result<Option<Self>> {
        Ok(Self::load_with_bytes(root)?.map(|(roots, _)| roots))
    }

    fn load_with_bytes(root: &Path) -> Result<Option<(Self, Vec<u8>)>> {
        let path = root.join("gc-roots.json");
        if metadata(&path)?.is_none() {
            return Ok(None);
        }
        let bytes = fs::read(path)?;
        let mut registry: Self = serde_json::from_slice(&bytes)
            .map_err(|e| invalid(format!("invalid gc-roots.json: {e}")))?;
        if registry.version != 1 {
            return Err(invalid(format!(
                "unsupported gc-roots.json version {}",
                registry.version
            )));
        }
        // Earlier v1 registries shortened branch keys but recorded the full source ref.
        let mut snapshots = BTreeMap::new();
        for (key, snap) in registry.snapshots {
            let key = match key.strip_prefix("ref:") {
                Some(branch) if snap.source_ref.strip_prefix("refs/heads/") == Some(branch) => {
                    format!("ref:{}", snap.source_ref)
                }
                _ => key,
            };
            if snapshots.insert(key, snap).is_some() {
                return Err(invalid("duplicate snapshot ref in gc-roots.json"));
            }
        }
        registry.snapshots = snapshots;
        Ok(Some((registry, bytes)))
    }
    fn save(&self, root: &Path) -> Result<()> {
        replace_output(&root.join("gc-roots.json"), |w| {
            serde_json::to_writer(w, self).map_err(std::io::Error::from)
        })?;
        Ok(())
    }
}

enum Pending {
    Snapshot(String, SnapshotRoot),
    Cdn(String, CdnBuildRoot, [u8; 16]),
}
pub(crate) struct CacheRead {
    pending: Vec<Pending>,
}

fn existing_reader_lock(root: &Path) -> Result<Option<File>> {
    check_roots(root)?;
    let path = root.join(".cache.lock");
    if metadata(&path)?.is_some() {
        let file = File::open(&path)?;
        file.lock_shared()?;
        return Ok(Some(file));
    }
    Ok(None)
}

/// Lock a provider lookup without initializing cache storage during offline replay.
pub(crate) fn with_lookup_reader<T>(read: impl FnOnce() -> Result<T>) -> Result<T> {
    if lychee_core::is_offline() {
        let _lock = existing_reader_lock(&cache_root()?)?;
        read()
    } else {
        with_reader(|_| read())
    }
}

pub(crate) fn with_reader<T>(read: impl FnOnce(&mut CacheRead) -> Result<T>) -> Result<T> {
    let root = cache_root()?;
    let lock = if lychee_core::is_read_only_mode() {
        existing_reader_lock(&root)?
    } else {
        Some(lock_cache(&root, false)?)
    };
    let mut session = CacheRead {
        pending: Vec::new(),
    };
    let result = read(&mut session);
    drop(lock);
    if !lychee_core::is_read_only_mode() && !session.pending.is_empty() {
        let _lock = lock_cache(&root, true)?;
        let (mut roots, previous) = Roots::load_with_bytes(&root)?.unwrap_or_default();
        let mut registered = false;
        for entry in session.pending {
            match entry {
                Pending::Snapshot(selector, snap) => {
                    if checked_file(&root, &Path::new("snapshots").join(&snap.file))? {
                        roots.snapshots.insert(selector, snap);
                        registered = true;
                    }
                }
                Pending::Cdn(selector, build, encoding) => {
                    let exists = |kind, key| {
                        checked_file(&root, &Path::new("cdn").join(blob_path(kind, key, "")))
                    };
                    if exists("config", parse_key(&build.build_key)?)?
                        && exists("config", parse_key(&build.cdn_key)?)?
                        && exists("data", encoding)?
                    {
                        roots.cdn_builds.insert(selector, build);
                        registered = true;
                    }
                }
            }
        }
        if registered {
            let bytes = serde_json::to_vec(&roots).map_err(std::io::Error::from)?;
            if bytes != previous {
                replace_output(&root.join("gc-roots.json"), |w| w.write_all(&bytes))?;
            }
        }
    }
    result
}

impl CacheRead {
    pub(crate) fn cdn_build(&mut self, info: &lychee_data::casc::BuildInfo, encoding: &[u8; 16]) {
        self.pending.push(Pending::Cdn(
            format!("{}:{}", info.product, info.region),
            CdnBuildRoot {
                build_key: info.build_key_hex(),
                cdn_key: info.cdn_key_hex(),
            },
            *encoding,
        ));
    }
}

fn checked_file(root: &Path, relative: &Path) -> Result<bool> {
    let mut path = root.to_owned();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(invalid("invalid cache object path"));
        };
        path.push(name);
        if metadata(&path)?.is_none() {
            return Ok(false);
        }
    }
    Ok(path.is_file())
}

struct Entry {
    path: PathBuf,
    bytes: u64,
    kind: fs::FileType,
}

// DirEntry::metadata does not follow links. On Windows it reuses the attributes
// and size returned by directory enumeration instead of opening every file.
fn entry_metadata(entry: &fs::DirEntry) -> Result<Option<fs::Metadata>> {
    let m = match entry.metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let linked = m.file_type().is_symlink();
    #[cfg(windows)]
    let linked = linked || std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    if linked {
        return Err(invalid(format!(
            "linked cache entry: {}",
            display_path(&entry.path())
        )));
    }
    Ok(Some(m))
}

fn walk<T: Default + Send>(
    dir: &Path,
    recursive: bool,
    visit: &(impl Fn(&mut T, &Path, &fs::DirEntry, &fs::Metadata) -> Result<()> + Sync),
    merge: &(impl Fn(&mut T, T) + Sync),
) -> Result<T> {
    let mut output = T::default();
    let mut children = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(m) = entry_metadata(&entry)? else {
            continue;
        };
        visit(&mut output, dir, &entry, &m)?;
        if recursive && m.is_dir() {
            children.push(entry.path());
        }
    }
    if children.is_empty() {
        return Ok(output);
    }
    let descend = |child: PathBuf| {
        metadata(&child)?;
        walk(&child, true, visit, merge)
    };
    for branch in children.into_par_iter().map(descend).collect::<Vec<_>>() {
        merge(&mut output, branch?);
    }
    Ok(output)
}

// A missing leaf can hide a file higher up the path, especially on Windows.
fn check_directory_or_missing(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        match fs::metadata(ancestor) {
            Ok(m) if m.is_dir() => break,
            Ok(_) => {
                return Err(CliError::new(
                    ExitCode::CapabilityOrEnv,
                    format!("not a directory: {}", display_path(ancestor)),
                ));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => return Err(environment_error(e)),
        }
    }
    Ok(())
}

fn status(_: Empty) -> Result<Status> {
    let home = home_root()?;
    let cache = cache_root()?;
    check_directory_or_missing(&home)?;
    check_directory_or_missing(&cache)?;
    let cache_exists = check_roots(&cache)?.is_some();
    let mut status = Status {
        home,
        cache: clean_path(&cache),
        files: 0,
        bytes: 0,
        roots: Roots::default(),
    };
    if !cache_exists {
        return Ok(status);
    }
    let path = cache.join(".cache.lock");
    // A pre-cutover cache can exist without a lock. Retry under the new lock if a writer arrives.
    loop {
        let lock = if metadata(&path)?.is_some() {
            let f = File::open(&path)?;
            f.lock_shared()?;
            Some(f)
        } else {
            None
        };
        let scan = (|| -> Result<_> {
            let roots = Roots::load(&cache)?.unwrap_or_default();
            let counts = walk(
                &cache,
                true,
                &|counts: &mut (u64, u64), dir, entry, m| {
                    if !m.is_dir() {
                        if dir == cache {
                            let name = entry.file_name();
                            if name == ".cache.lock" || name == "gc-roots.json" {
                                return Ok(());
                            }
                        }
                        counts.0 += 1;
                        counts.1 += m.len();
                    }
                    Ok(())
                },
                &|counts, child| {
                    counts.0 += child.0;
                    counts.1 += child.1;
                },
            )?;
            Ok((counts, roots))
        })();
        if lock.is_none() && path.try_exists()? {
            continue;
        }
        let ((files, bytes), roots) = scan?;
        status.roots = roots;
        status.files = files;
        status.bytes = bytes;
        return Ok(status);
    }
}

const CDN_SCOPES: &[&str] = &["cdn/config", "cdn/index", "cdn/data"];
fn entries<S: AsRef<str>>(root: &Path, scopes: &[S], prune: bool) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for scope in scopes {
        let scope = scope.as_ref();
        let mut dir = root.to_owned();
        for part in scope.split('/') {
            dir.push(part);
            if metadata(&dir)?.is_none() {
                break;
            }
        }
        if dir == root.join(scope) && dir.try_exists()? {
            crate::checked_output(&dir, Vec::new())?;
            let branch = walk(
                &dir,
                !prune || scope != "snapshots",
                &|out: &mut Vec<Entry>, _, entry, m| {
                    out.push(Entry {
                        path: entry.path(),
                        bytes: m.len(),
                        kind: m.file_type(),
                    });
                    Ok(())
                },
                &Vec::extend,
            )?;
            entries.extend(branch);
        }
    }
    // Resolve possible game markers before retiring roots or deleting the first file.
    for entry in &entries {
        if !entry.kind.is_dir()
            && entry.path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("info")
            })
        {
            crate::checked_output(&entry.path, Vec::new())?;
        }
    }
    Ok(entries)
}

#[derive(Default)]
struct DirectoryRemoval<'a> {
    files: Vec<&'a std::ffi::OsStr>,
    remove_dir: bool,
}

fn delete(root: &Path, entries: Vec<Entry>, roots: &Roots) -> Result<Changes> {
    let canonical = root.canonicalize()?;
    let state = state_root()?;
    let mut result = Changes {
        retained_snapshots: roots.snapshots.len(),
        retained_cdn_builds: roots.cdn_builds.len(),
        ..Changes::default()
    };
    let mut groups = BTreeMap::<&Path, DirectoryRemoval>::new();
    for entry in &entries {
        if entry.kind.is_dir() {
            groups.entry(&entry.path).or_default().remove_dir = true;
        } else {
            let (Some(parent), Some(name)) = (entry.path.parent(), entry.path.file_name()) else {
                return Err(invalid("deletion outside cache scope"));
            };
            groups.entry(parent).or_default().files.push(name);
            result.deleted_files += 1;
            result.freed_bytes += entry.bytes;
        }
    }
    let batches: Vec<_> = groups.into_iter().collect();
    let directories = batches
        .into_par_iter()
        .map(|(directory, batch)| -> Result<_> {
            metadata(directory)?;
            let path = directory.canonicalize()?;
            if path == canonical || !path.starts_with(&canonical) {
                return Err(invalid("deletion outside cache scope"));
            }
            lychee_core::ensure_disjoint_roots(&path, &state).map_err(environment_error)?;
            Ok((path, batch))
        })
        .collect::<Result<Vec<_>>>()?;
    directories.par_iter().try_for_each(|(path, batch)| {
        batch
            .files
            .iter()
            .try_for_each(|name| fs::remove_file(path.join(name)))
    })?;
    // Path ordering places a parent before its descendants.
    for (directory, batch) in directories.into_iter().rev() {
        if batch.remove_dir {
            fs::remove_dir(directory)?;
        }
    }
    Ok(result)
}

fn clean(input: CleanInput) -> Result<Changes> {
    crate::hot_cache::invalidate_all();
    let root = cache_root()?;
    let _lock = lock_cache(&root, true)?;
    let existing = Roots::load(&root)?;
    let had_registry = existing.is_some();
    let mut roots = existing.unwrap_or_default();
    let mut scopes: Vec<String> = Vec::new();
    if matches!(input.scope, Scope::All | Scope::Cdn) {
        roots.cdn_builds.clear();
        scopes.extend(CDN_SCOPES.iter().map(|s| (*s).to_owned()));
    }
    if matches!(input.scope, Scope::All | Scope::Snapshots) {
        roots.snapshots.clear();
        scopes.push("snapshots".to_owned());
    }
    for (selected, name) in [
        (Scope::Mirrors, "mirrors"),
        (Scope::Listfile, "listfile"),
        (Scope::Dbd, "dbd"),
        (Scope::Tact, "tact"),
        (Scope::Emulate, "emulate"),
        (Scope::Wago, "wago"),
    ] {
        if matches!(input.scope, Scope::All) || input.scope == selected {
            scopes.push(name.to_owned());
        }
    }
    if input.scope == Scope::All {
        scopes.push("globalstrings".to_owned());
        scopes.push("validation-exports".to_owned());
        if let Ok(read_dir) = fs::read_dir(&root) {
            for entry in read_dir {
                let entry = entry?;
                let name = entry.file_name();
                if let Some(text) = name.to_str()
                    && text.starts_with("validation-exports-")
                {
                    scopes.push(text.to_owned());
                }
            }
        }
    }
    let targets = entries(&root, &scopes, false)?;
    if had_registry {
        roots.save(&root)?;
    }
    let changes = delete(&root, targets, &roots)?;
    if !had_registry && input.scope == Scope::All {
        roots.save(&root)?;
    }
    Ok(changes)
}
fn snapshot_filename(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "lycsrc" || (cfg!(windows) && ext.eq_ignore_ascii_case("lycsrc")))
}

fn prune(_: Empty) -> Result<Changes> {
    crate::hot_cache::invalidate_all();
    let root = cache_root()?;
    let _lock = lock_cache(&root, true)?;
    let mut scopes = CDN_SCOPES.to_vec();
    scopes.push("snapshots");
    let mut targets = entries(&root, &scopes, true)?;
    let cdn = root.join("cdn");
    let snapshots = root.join("snapshots");
    let mut inventory = CachedBuildInventory::default();
    for entry in &targets {
        if let Ok(relative) = entry.path.strip_prefix(&cdn) {
            inventory.record(relative, entry.kind.is_file().then_some(entry.bytes));
        }
    }
    targets.retain(|e| {
        !e.kind.is_dir() && (!e.path.starts_with(&snapshots) || snapshot_filename(&e.path))
    });
    let roots = match Roots::load(&root)? {
        Some(roots) => roots,
        None if targets.is_empty() => return Ok(Changes::default()),
        None => {
            return Err(invalid(
                "gc-roots.json missing for populated cache; run cache clean --scope ... or re-run queries to establish roots",
            ));
        }
    };
    let mut commits = BTreeMap::new();
    for snap in roots.snapshots.values() {
        let file = Path::new(&snap.file);
        if file.file_name() != Some(file.as_os_str()) || !snapshot_filename(file) {
            return Err(invalid("invalid snapshot root filename"));
        }
        let rel = Path::new("snapshots").join(file);
        if !checked_file(&root, &rel)? {
            return Err(invalid(format!("invalid snapshot root {}", snap.file)));
        }
        let path = snapshots.join(file);
        #[cfg(windows)]
        let path = path.canonicalize()?;
        let commit = match commits.entry(path) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let archive = SnapshotFile::open(entry.key())
                    .map_err(|e| invalid(format!("invalid snapshot root: {e}")))?;
                entry.insert(archive.commit().to_owned())
            }
        };
        if commit != &snap.commit {
            return Err(invalid(format!("invalid snapshot root {}", snap.file)));
        }
    }
    for build in roots.cdn_builds.values() {
        let has_encoding = inventory
            .verify_build(
                parse_key(&build.build_key)?,
                parse_key(&build.cdn_key)?,
                |relative| Ok(cdn.join(relative)),
            )
            .map_err(|e| invalid(format!("invalid CDN build root: {e}")))?;
        if !has_encoding {
            return Err(invalid(format!(
                "missing encoding data for build {}",
                build.build_key
            )));
        }
    }
    let retained = inventory.into_retained();
    // Config references and snapshot roots use registry spellings. Data and index
    // paths already carry the exact directory entry names from this scan.
    #[cfg(windows)]
    let config_root = cdn.join("config");
    #[cfg(windows)]
    let configs = retained
        .iter()
        .filter(|p| p.starts_with("config"))
        .map(|p| cdn.join(p).canonicalize())
        .collect::<std::io::Result<BTreeSet<_>>>()?;
    let mut remove = Vec::new();
    for entry in targets {
        #[cfg(windows)]
        if entry.path.starts_with(&config_root) && !configs.is_empty() {
            if !configs.contains(&entry.path.canonicalize()?) {
                remove.push(entry);
            }
            continue;
        }
        let keep = if let Ok(relative) = entry.path.strip_prefix(&cdn) {
            retained.contains(relative)
        } else {
            #[cfg(windows)]
            let path = entry.path.canonicalize()?;
            #[cfg(not(windows))]
            let path = &entry.path;
            commits.contains_key(path.as_path())
        };
        if !keep {
            remove.push(entry);
        }
    }
    delete(&root, remove, &roots)
}

/// Read raw bytes of a user-supplied TACT key file (`WoW.txt` or JSON format) with size cap.
pub(crate) fn read_keyset_bytes(path: &Path) -> Result<Vec<u8>> {
    lychee_core::read_bounded(path, 8 << 20).map_err(|error| {
        let mut err = CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("--keys {}: {error}", display_path(path)),
        );
        err.hints.push(
            "Pass a readable WoW.txt or JSON TACT key file to --keys, or omit it to use managed public keys."
                .into(),
        );
        err
    })
}

/// Parse a user-supplied TACT key file (`WoW.txt` or JSON format) strictly from already-read bytes.
pub(crate) fn parse_keyset_bytes(path: &Path, bytes: &[u8]) -> Result<Keyset> {
    let text = std::str::from_utf8(bytes).map_err(|error| {
        let mut err = CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("--keys {}: {error}", display_path(path)),
        );
        err.hints.push(
            "Pass a readable WoW.txt or JSON TACT key file to --keys, or omit it to use managed public keys."
                .into(),
        );
        err
    })?;
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        Ok(Keyset::from_json(text)?)
    } else {
        Ok(Keyset::from_wow_text(text)?)
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Strip Windows verbatim `\\?\` prefixes while returning a `PathBuf` for JSON fields.
pub(crate) fn clean_path(path: &Path) -> PathBuf {
    PathBuf::from(display_path(path))
}

/// Find the ancestor directory containing `.build.info`.
pub(crate) fn find_build_info_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| ancestor.join(".build.info").is_file())
        .map(Path::to_path_buf)
}

/// Auto-discover a local World of Warcraft installation root containing `.build.info`.
///
/// Honors `LYCHEEDEV_WOW_ROOT` (set to empty string `""` to disable auto-discovery).
pub(crate) fn discover_wow_root() -> Option<PathBuf> {
    let env_val = env::var("LYCHEEDEV_WOW_ROOT").ok();
    crate::hot_cache::cached_wow_root(env_val.as_deref(), || {
        if let Some(value) = env_val.as_deref() {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return None;
            }
            return find_build_info_root(Path::new(trimmed));
        }

        // Check Battle.net's product.db for custom install roots on Windows (zero extra deps).
        #[cfg(windows)]
        if let Some(found) = scan_battlenet_product_db() {
            return Some(found);
        }

        const CANDIDATES: &[&str] = &[
            r"D:\Game\World of Warcraft",
            r"C:\Program Files (x86)\World of Warcraft",
            r"C:\Program Files\World of Warcraft",
            r"C:\World of Warcraft",
            r"D:\World of Warcraft",
            r"E:\World of Warcraft",
            r"E:\Game\World of Warcraft",
            r"D:\Games\World of Warcraft",
            r"E:\Games\World of Warcraft",
            r"C:\Games\World of Warcraft",
            r"F:\World of Warcraft",
            r"F:\Game\World of Warcraft",
            r"F:\Games\World of Warcraft",
        ];
        for candidate in CANDIDATES {
            let path = Path::new(candidate);
            if path.join(".build.info").is_file() {
                return Some(path.to_path_buf());
            }
        }
        None
    })
}

#[cfg(windows)]
fn scan_battlenet_product_db() -> Option<PathBuf> {
    let db_path = Path::new(r"C:\ProgramData\Battle.net\Agent\product.db");
    let bytes = fs::read(db_path).ok()?;
    // Extract printable UTF-8 path runs containing "World of Warcraft".
    let mut start = 0;
    while start < bytes.len() {
        if bytes[start] >= 0x20 && bytes[start] < 0x7f {
            let mut end = start;
            while end < bytes.len() && bytes[end] >= 0x20 && bytes[end] < 0x7f {
                end += 1;
            }
            if let Ok(run) = std::str::from_utf8(&bytes[start..end])
                && run.contains("World of Warcraft")
            {
                let candidate = Path::new(run.trim());
                if let Some(root) = find_build_info_root(candidate) {
                    return Some(root);
                }
            }
            start = end;
        } else {
            start += 1;
        }
    }
    None
}

/// Infer a WoW product from a client path pointing inside a flavor directory (`_retail_`, etc.).
pub(crate) fn infer_product_from_path(path: &Path) -> Option<ChannelSpec> {
    for component in path.components().rev() {
        let Some(name) = component.as_os_str().to_str() else {
            continue;
        };
        if let Some(spec) = ChannelCatalog::ALL
            .channels
            .iter()
            .find(|spec| spec.folder.eq_ignore_ascii_case(name))
        {
            return Some(*spec);
        }
    }
    None
}

/// Auto-discover `<wow_root>/<product.folder>/Cache/ADB/<locale>/DBCache.bin`.
pub(crate) fn discover_hotfix_cache(
    client_root: &Path,
    product: ChannelSpec,
    preferred_locale: Option<Locale>,
) -> Option<PathBuf> {
    let root = find_build_info_root(client_root).unwrap_or_else(|| client_root.to_path_buf());
    let adb = root.join(product.folder).join("Cache").join("ADB");
    if !adb.is_dir() {
        return None;
    }
    if let Some(locale) = preferred_locale {
        let exact = adb.join(locale.as_str()).join("DBCache.bin");
        if exact.is_file() {
            return Some(exact);
        }
    }
    let mut best: Option<(SystemTime, String, PathBuf)> = None;
    for entry in fs::read_dir(&adb).ok()?.flatten() {
        let candidate = entry.path().join("DBCache.bin");
        if !candidate.is_file() {
            continue;
        }
        let modified = fs::metadata(&candidate)
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let name = entry.file_name().to_string_lossy().into_owned();
        if best
            .as_ref()
            .is_none_or(|(best_time, best_name, _)| (modified, &name) > (*best_time, best_name))
        {
            best = Some((modified, name, candidate));
        }
    }
    best.map(|(_, _, path)| path)
}

/// Accept either a bare Git repository, a `.git` directory, or a normal Git worktree root.
pub(crate) fn resolve_git_dir(repo: &Path) -> Result<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Ok(dot_git);
    }
    if dot_git.is_file() {
        let text = fs::read_to_string(&dot_git).map_err(|error| {
            CliError::new(
                ExitCode::CapabilityOrEnv,
                format!("could not read {}: {error}", display_path(&dot_git)),
            )
        })?;
        if let Some(target) = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("gitdir:"))
        {
            let target = PathBuf::from(target.trim());
            let resolved = if target.is_absolute() {
                target
            } else {
                repo.join(target)
            };
            if resolved.is_dir() {
                return Ok(resolved);
            }
        }
    }
    if repo.is_dir() {
        return Ok(repo.to_path_buf());
    }
    let mut error = CliError::new(
        ExitCode::CapabilityOrEnv,
        format!(
            "Git repository directory not found for --repo: {}",
            display_path(repo)
        ),
    );
    error.hints.push(
        "Pass a bare repository, a .git directory, or a Git worktree path with --repo.".into(),
    );
    Err(error)
}

/// Resolve `refs/remotes/origin/<branch>` to a full commit OID for normal Git clones.
pub(crate) fn resolve_remote_branch(git_dir: &Path, branch: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let oid = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())).then_some(oid)
}

fn mirror_path() -> Result<PathBuf> {
    if let Some(path) = non_empty_env("LYCHEEDEV_SOURCE_MIRROR") {
        let path = PathBuf::from(path);
        let git = resolve_git_dir(&path).map_err(|_| {
            environment_error(std::io::Error::other(format!(
                "invalid LYCHEEDEV_SOURCE_MIRROR: {}",
                display_path(&path)
            )))
        })?;
        if !git.join("HEAD").is_file() {
            return Err(CliError::args(format!(
                "invalid LYCHEEDEV_SOURCE_MIRROR: {}",
                display_path(&path)
            )));
        }
        Ok(git)
    } else {
        Ok(cache_root()?.join("mirrors/wow-ui-source.git"))
    }
}

pub(crate) fn normalize_ref(value: &str) -> std::result::Result<String, String> {
    let name = value.strip_prefix("refs/heads/").unwrap_or(value);
    if name.is_empty()
        || name.starts_with('-')
        || value.contains("..")
        || value.contains("@{")
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c))
    {
        return Err("expected a Git branch name or a fully qualified ref".into());
    }
    let full = if value.starts_with("refs/") {
        value.to_owned()
    } else {
        format!("refs/heads/{value}")
    };
    if !is_valid_git_ref_format(&full) {
        return Err(format!("invalid Git ref {value:?}"));
    }
    Ok(full)
}

fn is_valid_git_ref_format(full: &str) -> bool {
    // Matches `git check-ref-format <full>` rules for fully-qualified refs (`refs/...`).
    if full.is_empty()
        || full.starts_with('/')
        || full.ends_with('/')
        || full.ends_with('.')
        || full == "@"
        || full.contains("//")
        || full.contains("..")
        || full.contains("@{")
    {
        return false;
    }
    let mut components = 0usize;
    for part in full.split('/') {
        components += 1;
        if part.is_empty() || part.starts_with('.') || part.ends_with(".lock") {
            return false;
        }
        if part.bytes().any(|b| {
            b <= 0x20 || b == 0x7f || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        }) {
            return false;
        }
    }
    components >= 2
}

fn read_fast_branch_commit(dir: &Path, full_ref: &str) -> Option<String> {
    // Fast-path only for branch refs (`refs/heads/...`), where loose/packed OIDs are commit hashes.
    // Annotated tags (`refs/tags/...`) and symrefs fall back to `git rev-parse --verify`.
    if !full_ref.starts_with("refs/heads/") {
        return None;
    }
    let is_hex_oid = |s: &str| {
        (s.len() == 40 || s.len() == 64)
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let loose = dir.join(full_ref);
    match fs::read_to_string(&loose) {
        Ok(raw) => {
            let trimmed = raw.trim();
            return is_hex_oid(trimmed).then(|| trimmed.to_owned());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    if let Ok(packed) = fs::read_to_string(dir.join("packed-refs")) {
        for line in packed.lines() {
            if line.starts_with('#') || line.starts_with('^') {
                continue;
            }
            if let Some((oid, name)) = line.split_once(' ')
                && name.trim() == full_ref
                && is_hex_oid(oid)
            {
                return Some(oid.to_owned());
            }
        }
    }
    None
}

pub(crate) fn exact_commit(dir: &Path, reference: &str) -> Result<String> {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(dir)
        .args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ])
        .output()?;
    if !output.status.success() {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!(
                "source ref {reference} unavailable in {}",
                display_path(dir)
            ),
        )
        .with_hint("Run lycheedev source sync with the selected --product or --ref."));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct SyncedBranch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<ChannelId>,
    pub source_ref: String,
    pub commit: String,
}

/// Fetch one product branch (or all products) into the managed bare `wow-ui-source` mirror.
pub(crate) fn sync_source_mirror(
    mirror_override: Option<&Path>,
    product: Option<ChannelSpec>,
    reference: Option<&str>,
    remote_url: Option<&str>,
) -> Result<(PathBuf, Vec<SyncedBranch>)> {
    let mirror = match mirror_override {
        Some(path) => path.to_path_buf(),
        None => mirror_path()?,
    };
    check_roots(&mirror)?;
    if !mirror.exists() {
        if let Some(parent) = mirror.parent() {
            fs::create_dir_all(parent)?;
        }
        let init = Command::new("git")
            .args(["init", "--bare"])
            .arg(&mirror)
            .output()
            .map_err(|error| {
                CliError::new(
                    ExitCode::CapabilityOrEnv,
                    format!("failed to run git init --bare: {error}"),
                )
            })?;
        if !init.status.success() {
            return Err(CliError::new(
                ExitCode::CapabilityOrEnv,
                format!(
                    "git init --bare {} failed: {}",
                    display_path(&mirror),
                    String::from_utf8_lossy(&init.stderr).trim()
                ),
            ));
        }
    }
    let git_dir = resolve_git_dir(&mirror)?;
    let url = if let Some(url) = remote_url {
        url.to_owned()
    } else {
        configured_origin_url(&git_dir).unwrap_or_else(|| DEFAULT_SOURCE_REMOTE.to_owned())
    };
    let offline = lychee_core::is_offline();
    if offline && !url.starts_with("file://") && !Path::new(&url).exists() {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            "source sync requires a local repository while LYCHEEDEV_OFFLINE is set",
        ));
    }
    let targets = match (product, reference) {
        (_, Some(reference)) => vec![(None, reference)],
        (Some(channel), None) => vec![(Some(channel), channel.source_ref)],
        (None, None) => ChannelCatalog::ALL
            .channels
            .iter()
            .filter(|c| c.product.is_some())
            .map(|&c| (Some(c), c.source_ref))
            .collect(),
    };
    let mut synced = Vec::new();
    for (channel, branch) in targets {
        let full = normalize_ref(branch).map_err(CliError::args)?;
        let refspec = format!("{full}:{full}");
        let mut git = Command::new("git");
        if offline {
            // Git can rewrite even a local URL through url.*.insteadOf.
            let file_allowed = env::var_os("GIT_ALLOW_PROTOCOL").is_none_or(|allowed| {
                allowed
                    .as_encoded_bytes()
                    .split(|&b| b == b':')
                    .any(|p| p == b"file")
            });
            git.env("GIT_ALLOW_PROTOCOL", if file_allowed { "file" } else { "" });
        }
        let output = git
            .arg("--git-dir")
            .arg(&git_dir)
            .args(["fetch", "--depth=1", "--force", "--", &url, &refspec])
            .output()
            .map_err(|error| {
                CliError::new(
                    ExitCode::CapabilityOrEnv,
                    format!("failed to run git fetch: {error}"),
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(CliError::new(
                ExitCode::ExternalOrBusinessFailure,
                format!("failed to fetch {full}: {stderr}"),
            ));
        }
        synced.push(SyncedBranch {
            product: channel.and_then(|c| c.product),
            channel: channel.map(|c| c.id),
            source_ref: branch.into(),
            commit: exact_commit(&git_dir, &full)?,
        });
    }
    Ok((clean_path(&git_dir), synced))
}

fn configured_origin_url(git_dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!url.is_empty()).then_some(url)
}

/// Resolve (and if needed build/cache) the pinned source snapshot for a product.
pub(crate) fn resolve_product_snapshot(
    session: &mut CacheRead,
    channel: Option<ChannelSpec>,
    reference: Option<&str>,
) -> Result<CachedSnapshot> {
    let branch = reference
        .or_else(|| channel.map(|c| c.source_ref))
        .ok_or_else(|| CliError::args("missing source selector"))?;
    let full = normalize_ref(branch).map_err(CliError::args)?;
    let mirror = mirror_path()?;
    // Fast path: if a loose/packed branch ref already points to a commit whose verified
    // snapshot archive is cached locally, skip spawning `git rev-parse`.
    if let Some(fast_commit) = read_fast_branch_commit(&mirror, &full) {
        let root = cache_root()?;
        let file = format!("{fast_commit}.lycsrc");
        let relative = Path::new("snapshots").join(&file);
        if checked_file(&root, &relative)?
            && let Ok(archive) = crate::hot_cache::open_snapshot_cached(&root.join(&relative))
            && archive.commit() == fast_commit
        {
            let selector = channel.map_or_else(
                || format!("ref:{full}"),
                |c| format!("channel:{}", c.id.as_str()),
            );
            session.pending.push(Pending::Snapshot(
                selector,
                SnapshotRoot {
                    file,
                    commit: fast_commit,
                    source_ref: full,
                },
            ));
            return Ok(CachedSnapshot::Verified(archive));
        }
    }
    let commit = match exact_commit(&mirror, &full) {
        Ok(oid) => oid,
        Err(e) if lychee_core::is_offline() => {
            return Err(e.with_hint("Supply --snapshot or sync the mirror online."));
        }
        Err(_) => {
            sync_source_mirror(Some(&mirror), channel, reference, None)?;
            exact_commit(&mirror, &full)?
        }
    };
    let file = format!("{commit}.lycsrc");
    let cached = cached_snapshot(&file, &commit, || {
        Ok(GitStore::new(mirror).read(&GitSelection::Commit(commit.clone()))?)
    })?;
    let selector = channel.map_or_else(
        || format!("ref:{full}"),
        |c| format!("channel:{}", c.id.as_str()),
    );
    session.pending.push(Pending::Snapshot(
        selector,
        SnapshotRoot {
            file,
            commit,
            source_ref: full,
        },
    ));
    Ok(cached)
}

/// Resolve an addon argument (existing directory path OR bare installed addon name under
/// `<WoW>/<product.folder>/Interface/AddOns/<NAME>`, read-only and case-insensitive).
pub(crate) fn resolve_addon_dir(
    addon: &str,
    product: Option<ChannelSpec>,
    client: Option<&Path>,
) -> Result<PathBuf> {
    let trimmed = addon.trim();
    if trimmed.is_empty() {
        return Err(CliError::args("--addon cannot be empty"));
    }
    let direct = Path::new(trimmed);
    if direct.is_dir() {
        return Ok(direct.to_path_buf());
    }
    if direct.exists() {
        return Err(CliError::args(format!(
            "--addon expects a directory, got file {}",
            display_path(direct)
        ))
        .with_hint("Pass an addon directory path or an installed addon folder name."));
    }
    let looks_like_path = trimmed.contains(['/', '\\'])
        || trimmed.starts_with('.')
        || trimmed.as_bytes().get(1) == Some(&b':');
    if looks_like_path {
        return Err(crate::error::path_io_error(
            "--addon",
            direct,
            std::io::Error::new(std::io::ErrorKind::NotFound, "addon directory not found"),
            "Pass an existing addon directory path or an installed addon name (e.g. --addon Auctionator).",
        ));
    }

    let flavor_folder = || {
        product.map(|p|p.folder).ok_or_else(||CliError::args("For a custom --ref, pass --product to locate an installed addon, or supply the addon directory."))
    };
    let addons_dir = if let Some(client_path) = client {
        if client_path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("addons"))
            && client_path.is_dir()
        {
            client_path.to_path_buf()
        } else if client_path.join("Interface").join("AddOns").is_dir() {
            client_path.join("Interface").join("AddOns")
        } else {
            let root =
                find_build_info_root(client_path).unwrap_or_else(|| client_path.to_path_buf());
            root.join(flavor_folder()?).join("Interface").join("AddOns")
        }
    } else if let Some(root) = discover_wow_root() {
        root.join(flavor_folder()?).join("Interface").join("AddOns")
    } else {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!(
                "addon {trimmed:?} was not found locally and no WoW installation was discovered"
            ),
        )
        .with_hint(
            "Pass a local directory path to --addon, or pass --client <WoW root> / set LYCHEEDEV_WOW_ROOT.",
        ));
    };

    if !addons_dir.is_dir() {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!(
                "AddOns directory not found: {}",
                display_path(&addons_dir)
            ),
        )
        .with_hint("Verify the selected --product / --client or pass an explicit directory path to --addon."));
    }

    let mut installed = Vec::new();
    for entry in fs::read_dir(&addons_dir)? {
        let entry = entry?;
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(folder_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if folder_name.eq_ignore_ascii_case(trimmed) {
            return Ok(entry.path());
        }
        if !folder_name.starts_with('.') {
            installed.push(folder_name);
        }
    }
    let refs: Vec<&str> = installed.iter().map(String::as_str).collect();
    let mut err = CliError::new(
        ExitCode::CapabilityOrEnv,
        format!(
            "addon {trimmed:?} not found in {}",
            display_path(&addons_dir)
        ),
    );
    for suggestion in lychee_core::fuzzy_suggest(trimmed, &refs, 3) {
        err.hints
            .push(format!("Did you mean addon {suggestion:?}?"));
    }
    err.hints
        .push("Pass an existing local directory path or check the selected --product.".into());
    Err(err)
}

/// Build or reuse a content-addressed `.lycsrc` snapshot for any local source/addon directory.
pub(crate) fn resolve_dir_snapshot(session: &mut CacheRead, dir: &Path) -> Result<CachedSnapshot> {
    let tree = SourceTree::from_directory(dir).map_err(|error| {
        crate::error::path_io_error(
            "--addon",
            dir,
            error,
            "Verify the directory exists and contains .lua, .xml, or .toc files.",
        )
    })?;
    let commit = tree.commit.clone();
    let file = format!("dir-{commit}.lycsrc");
    let cached = cached_snapshot(&file, &commit, || Ok(tree))?;
    let path = display_path(&dir.canonicalize()?);
    let selector = format!("dir:{}", lychee_core::canonical_install_hash(dir)?);
    session.pending.push(Pending::Snapshot(
        selector,
        SnapshotRoot {
            file,
            commit,
            source_ref: path,
        },
    ));
    Ok(cached)
}

pub(crate) enum CachedSnapshot {
    Verified(Arc<SnapshotFile>),
    Published(PathBuf),
}

impl CachedSnapshot {
    pub(crate) fn open(self, flag: &str, hint: &str) -> Result<Arc<SnapshotFile>> {
        match self {
            Self::Verified(archive) => Ok(archive),
            Self::Published(path) => crate::hot_cache::open_snapshot_cached(&path)
                .map_err(|error| crate::error::path_io_error(flag, &path, error, hint)),
        }
    }
}

fn cached_snapshot(
    file: &str,
    commit: &str,
    tree: impl FnOnce() -> Result<SourceTree>,
) -> Result<CachedSnapshot> {
    let root = cache_root()?;
    let relative = Path::new("snapshots").join(file);
    let cached = root.join(&relative);
    let exists = checked_file(&root, &relative)?;
    let verified = || {
        crate::hot_cache::open_snapshot_cached(&cached)
            .ok()
            .filter(|archive| archive.commit() == commit)
    };
    if exists && let Some(archive) = verified() {
        return Ok(CachedSnapshot::Verified(archive));
    }
    let snapshot = Snapshot::from_tree(tree()?)?;
    if exists {
        // Explicit snapshot outputs are immutable. Only replace a damaged managed cache entry,
        // and keep the old entry in place until a verified replacement is ready.
        let nonce = lychee_live::protocol::Token::random()?;
        let replacement = cached.with_extension(format!("{}.repair", nonce.as_str()));
        snapshot.publish(&replacement)?;
        if let Err(error) = fs::rename(&replacement, &cached) {
            fs::remove_file(replacement)?;
            return verified()
                .map(CachedSnapshot::Verified)
                .ok_or_else(|| error.into());
        }
    } else {
        snapshot.publish(&cached)?;
    }
    Ok(CachedSnapshot::Published(cached))
}

/// Extract referenced DB2 table names from a read-only SQL query.
///
/// Strips `static.` / `effective.` schema prefixes, skips `meta.*` virtual metadata tables,
/// ignores string literals and comments, and skips CTE names defined in `WITH ... AS (...)`.
pub(crate) fn extract_sql_tables(sql: &str) -> Vec<String> {
    let tokens = tokenize_sql(sql);
    let mut ctes = BTreeSet::new();
    let mut tables = Vec::new();
    let mut seen = BTreeSet::new();

    // Pass 1: collect CTE names defined in WITH clauses.
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_keyword("WITH") {
            i += 1;
            if i < tokens.len() && tokens[i].is_keyword("RECURSIVE") {
                i += 1;
            }
            loop {
                if i < tokens.len()
                    && let Some(name) = tokens[i].ident()
                {
                    ctes.insert(name.to_ascii_lowercase());
                    i += 1;
                    // Optional column list `(a, b)`
                    if i < tokens.len() && tokens[i] == SqlToken::LParen {
                        i = skip_balanced_parens(&tokens, i);
                    }
                    if i < tokens.len() && tokens[i].is_keyword("AS") {
                        i += 1;
                        if i < tokens.len() && tokens[i] == SqlToken::LParen {
                            i = skip_balanced_parens(&tokens, i);
                        }
                    }
                    if i < tokens.len() && tokens[i] == SqlToken::Comma {
                        i += 1;
                        continue;
                    }
                }
                break;
            }
        } else {
            i += 1;
        }
    }

    // Pass 2: extract table identifiers after FROM / JOIN (including comma-joined tables after FROM).
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_keyword("FROM") || tokens[i].is_keyword("JOIN") {
            let is_from = tokens[i].is_keyword("FROM");
            i += 1;
            loop {
                if i >= tokens.len() {
                    break;
                }
                if tokens[i] == SqlToken::LParen {
                    // Derived table / subquery; recurse naturally on the tokens inside.
                    break;
                }
                if let Some((schema, table, next_i)) = parse_table_ref(&tokens, i) {
                    i = next_i;
                    let skip_meta = schema
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("meta"));
                    let lower = table.to_ascii_lowercase();
                    if !skip_meta
                        && (schema.is_some() || !ctes.contains(&lower))
                        && !is_sql_clause_keyword(&lower)
                        && seen.insert(lower)
                    {
                        tables.push(table);
                    }
                    if !is_from {
                        break;
                    }
                    // Skip optional table alias before checking for comma join.
                    if i < tokens.len() && tokens[i].is_keyword("AS") {
                        i += 1;
                        if i < tokens.len() && tokens[i].ident().is_some() {
                            i += 1;
                        }
                    } else if i < tokens.len()
                        && let Some(word) = tokens[i].ident()
                        && !is_sql_clause_keyword(&word.to_ascii_lowercase())
                    {
                        i += 1;
                    }
                    if i < tokens.len() && tokens[i] == SqlToken::Comma {
                        i += 1;
                        continue;
                    }
                    break;
                } else {
                    break;
                }
            }
        } else {
            i += 1;
        }
    }

    tables
}

/// Whether a read-only SQL query references `meta.tables`.
pub(crate) fn sql_references_meta_tables(sql: &str) -> bool {
    let tokens = tokenize_sql(sql);
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_keyword("FROM") || tokens[i].is_keyword("JOIN") {
            let is_from = tokens[i].is_keyword("FROM");
            i += 1;
            loop {
                if i >= tokens.len() || tokens[i] == SqlToken::LParen {
                    break;
                }
                if let Some((schema, table, next_i)) = parse_table_ref(&tokens, i) {
                    i = next_i;
                    if schema
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("meta"))
                        && table.eq_ignore_ascii_case("tables")
                    {
                        return true;
                    }
                    if !is_from {
                        break;
                    }
                    if i < tokens.len() && tokens[i].is_keyword("AS") {
                        i += 1;
                        if i < tokens.len() && tokens[i].ident().is_some() {
                            i += 1;
                        }
                    } else if i < tokens.len()
                        && let Some(word) = tokens[i].ident()
                        && !is_sql_clause_keyword(&word.to_ascii_lowercase())
                    {
                        i += 1;
                    }
                    if i < tokens.len() && tokens[i] == SqlToken::Comma {
                        i += 1;
                        continue;
                    }
                    break;
                } else {
                    break;
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

fn parse_table_ref(tokens: &[SqlToken], index: usize) -> Option<(Option<String>, String, usize)> {
    let first = tokens.get(index)?.ident()?.to_owned();
    if tokens.get(index + 1) == Some(&SqlToken::Dot)
        && let Some(second) = tokens.get(index + 2).and_then(SqlToken::ident)
    {
        return Some((Some(first), second.to_owned(), index + 3));
    }
    Some((None, first, index + 1))
}

fn skip_balanced_parens(tokens: &[SqlToken], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            SqlToken::LParen => depth += 1,
            SqlToken::RParen => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn is_sql_clause_keyword(lower: &str) -> bool {
    matches!(
        lower,
        "where"
            | "join"
            | "inner"
            | "left"
            | "right"
            | "full"
            | "cross"
            | "outer"
            | "natural"
            | "on"
            | "using"
            | "group"
            | "order"
            | "having"
            | "limit"
            | "offset"
            | "union"
            | "intersect"
            | "except"
            | "select"
            | "from"
            | "as"
            | "set"
            | "values"
            | "window"
            | "fetch"
    )
}

#[derive(Debug, PartialEq, Eq)]
enum SqlToken {
    Word(String),
    Quoted(String),
    Dot,
    Comma,
    LParen,
    RParen,
    Other,
}

impl SqlToken {
    fn is_keyword(&self, kw: &str) -> bool {
        matches!(self, Self::Word(word) if word.eq_ignore_ascii_case(kw))
    }

    fn ident(&self) -> Option<&str> {
        match self {
            Self::Word(word) | Self::Quoted(word) => Some(word.as_str()),
            _ => None,
        }
    }
}

fn tokenize_sql(sql: &str) -> Vec<SqlToken> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment --
        if b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment /* ... */
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(SqlToken::Other);
            continue;
        }
        // Quoted identifier "..." or `...`
        if b == b'"' || b == b'`' {
            let quote = b;
            i += 1;
            let mut start = i;
            let mut text = String::new();
            while i < bytes.len() {
                if bytes[i] == quote {
                    text.push_str(&sql[start..i]);
                    if bytes.get(i + 1) == Some(&quote) {
                        text.push(quote as char);
                        i += 2;
                        start = i;
                    } else {
                        i += 1;
                        start = i;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            text.push_str(&sql[start..i]);
            out.push(SqlToken::Quoted(text));
            continue;
        }
        match b {
            b'.' => {
                out.push(SqlToken::Dot);
                i += 1;
            }
            b',' => {
                out.push(SqlToken::Comma);
                i += 1;
            }
            b'(' => {
                out.push(SqlToken::LParen);
                i += 1;
            }
            b')' => {
                out.push(SqlToken::RParen);
                i += 1;
            }
            _ if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                out.push(SqlToken::Word(sql[start..i].to_owned()));
            }
            _ => {
                out.push(SqlToken::Other);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_product_from_flavor_subdirectory() {
        assert_eq!(
            infer_product_from_path(Path::new(r"D:\Game\World of Warcraft\_classic_titan_"))
                .unwrap()
                .id,
            ChannelId::Titan
        );
        assert_eq!(
            infer_product_from_path(Path::new(r"WoW/_forever_/Interface/AddOns"))
                .unwrap()
                .id,
            ChannelId::Forever
        );
        assert!(infer_product_from_path(Path::new(r"D:\Game\World of Warcraft")).is_none());
    }

    #[test]
    fn extracts_sql_table_references_cleanly() {
        assert_eq!(
            extract_sql_tables(
                r#"WITH Actor AS (SELECT * FROM static.Actor) SELECT * FROM Actor JOIN "资料""表" ON true JOIN `数``据` ON true"#
            ),
            vec!["Actor", "资料\"表", "数`据"]
        );
        assert_eq!(
            extract_sql_tables("SELECT ID, Name_lang FROM ChrClasses LIMIT 5"),
            vec!["ChrClasses"]
        );
        assert_eq!(
            extract_sql_tables(
                "SELECT a.Flags, k.Value FROM effective.Actor a JOIN static.Kind k ON a.KindID = k.ID WHERE a.ID = 2"
            ),
            vec!["Actor", "Kind"]
        );
        assert_eq!(
            extract_sql_tables(
                "WITH cte AS (SELECT ID FROM SpellName) SELECT * FROM cte LEFT JOIN SpellMisc m ON cte.ID = m.SpellID"
            ),
            vec!["SpellName", "SpellMisc"]
        );
        assert!(extract_sql_tables("SELECT * FROM meta.tables").is_empty());
        assert_eq!(
            extract_sql_tables(
                "SELECT 'FROM FakeTable' FROM \"SpellName\" -- JOIN Ignored\n /* FROM AlsoIgnored */"
            ),
            vec!["SpellName"]
        );
        assert_eq!(
            extract_sql_tables("SELECT * FROM Actor a, Kind k WHERE a.KindID = k.ID"),
            vec!["Actor", "Kind"]
        );
    }

    #[test]
    fn public_tact_keys_never_override_explicit_user_keys() {
        let mut keyset = Keyset::default();
        keyset
            .add("0123456789ABCDEF", "11111111111111111111111111111111")
            .unwrap();
        let added = lychee_data::remote::merge_wow_text_into(
            &mut keyset,
            "# comment\n0123456789ABCDEF 22222222222222222222222222222222\nFEDCBA9876543210 33333333333333333333333333333333\n",
        );
        assert_eq!(added, 1);
        assert!(keyset.contains(0x0123_4567_89AB_CDEF));
        assert!(keyset.contains(0xFEDC_BA98_7654_3210));
    }
}
