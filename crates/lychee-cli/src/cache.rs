use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

use lychee_core::{
    ChannelCatalog, ChannelId, ChannelSpec, ExitCode, ProductId, display_path, replace_output,
};
use lychee_data::{casc::Locale, tact::Keyset};
use lychee_source::{
    git_store::{GitSelection, GitStore, SourceTree},
    index::{Snapshot, SnapshotFile},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::{CliError, Result};

const DEFAULT_SOURCE_REMOTE: &str = "https://github.com/Gethe/wow-ui-source.git";
const LISTFILE_URL: &str =
    "https://github.com/wowdev/wow-listfile/releases/latest/download/community-listfile.csv";
const DBD_RAW_BASE: &str = "https://raw.githubusercontent.com/wowdev/WoWDBDefs/master/definitions";
const DBD_TREE_API: &str =
    "https://api.github.com/repos/wowdev/WoWDBDefs/git/trees/master?recursive=1";
const TACT_KEYS_URL: &str = "https://raw.githubusercontent.com/wowdev/TACTKeys/master/WoW.txt";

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
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    let link = std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0;
    #[cfg(not(windows))]
    let link = m.file_type().is_symlink();
    if link {
        return Err(invalid(format!(
            "linked cache entry: {}",
            display_path(path)
        )));
    }
    Ok(Some(m))
}

fn check_roots(root: &Path) -> Result<Option<fs::Metadata>> {
    crate::checked_output(root, Vec::new())?;
    lychee_core::ensure_disjoint_roots(root, &state_root()?).map_err(environment_error)?;
    metadata(root)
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
        let path = root.join("gc-roots.json");
        if metadata(&path)?.is_none() {
            return Ok(None);
        }
        let registry: Self = serde_json::from_reader(File::open(path)?)
            .map_err(|e| invalid(format!("invalid gc-roots.json: {e}")))?;
        if registry.version != 1 {
            return Err(invalid(format!(
                "unsupported gc-roots.json version {}",
                registry.version
            )));
        }
        Ok(Some(registry))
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
    Cdn(String, CdnBuildRoot, String),
}
pub(crate) struct CacheRead {
    pending: Vec<Pending>,
}

pub(crate) fn with_reader<T>(read: impl FnOnce(&mut CacheRead) -> Result<T>) -> Result<T> {
    let root = cache_root()?;
    let lock = lock_cache(&root, false)?;
    let mut session = CacheRead {
        pending: Vec::new(),
    };
    let result = read(&mut session);
    drop(lock);
    if !session.pending.is_empty() {
        let _lock = lock_cache(&root, true)?;
        let mut roots = Roots::load(&root)?.unwrap_or_default();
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
                    if checked_file(&root, &blob("config", &build.build_key))?
                        && checked_file(&root, &blob("config", &build.cdn_key))?
                        && checked_file(&root, &blob("data", &encoding))?
                    {
                        roots.cdn_builds.insert(selector, build);
                        registered = true;
                    }
                }
            }
        }
        if registered {
            roots.save(&root)?;
        }
    }
    result
}

impl CacheRead {
    pub(crate) fn cdn_build(&mut self, info: &lychee_data::casc::BuildInfo, encoding: &[u8; 16]) {
        let encoding: String = encoding.iter().map(|b| format!("{b:02x}")).collect();
        self.pending.push(Pending::Cdn(
            format!("{}:{}", info.product, info.region),
            CdnBuildRoot {
                build_key: info.build_key_hex(),
                cdn_key: info.cdn_key_hex(),
            },
            encoding,
        ));
    }
}

fn blob(class: &str, hash: &str) -> PathBuf {
    Path::new("cdn")
        .join(class)
        .join(&hash[..2])
        .join(&hash[2..4])
        .join(hash)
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
    dir: bool,
}
fn walk(path: &Path, recursive: bool, out: &mut Vec<Entry>) -> Result<()> {
    for item in fs::read_dir(path)? {
        let child = item?.path();
        let Some(m) = metadata(&child)? else { continue };
        if m.is_dir() && recursive {
            walk(&child, true, out)?;
        }
        out.push(Entry {
            path: child,
            bytes: m.len(),
            dir: m.is_dir(),
        });
    }
    Ok(())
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
            let mut entries = Vec::new();
            walk(&cache, true, &mut entries)?;
            Ok((entries, roots))
        })();
        if lock.is_none() && path.try_exists()? {
            continue;
        }
        let (entries, roots) = scan?;
        status.roots = roots;
        for entry in entries
            .into_iter()
            .filter(|e| !e.dir && e.path != path && e.path != cache.join("gc-roots.json"))
        {
            status.files += 1;
            status.bytes += entry.bytes;
        }
        return Ok(status);
    }
}

const CDN_SCOPES: &[&str] = &["cdn/config", "cdn/index", "cdn/data"];
fn entries(root: &Path, scopes: &[&str], prune: bool) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for scope in scopes {
        let mut dir = root.to_owned();
        for part in scope.split('/') {
            dir.push(part);
            if metadata(&dir)?.is_none() {
                break;
            }
        }
        if dir == root.join(scope) && dir.try_exists()? {
            walk(&dir, !prune || *scope != "snapshots", &mut entries)?;
        }
    }
    Ok(entries)
}
fn delete(root: &Path, entries: Vec<Entry>, roots: &Roots) -> Result<Changes> {
    let canonical = root.canonicalize()?;
    let state = state_root()?;
    let mut result = Changes {
        retained_snapshots: roots.snapshots.len(),
        retained_cdn_builds: roots.cdn_builds.len(),
        ..Changes::default()
    };
    for entry in entries {
        let path = entry.path.canonicalize()?;
        if path == canonical || !path.starts_with(&canonical) {
            return Err(invalid("deletion outside cache scope"));
        }
        lychee_core::ensure_disjoint_roots(&path, &state).map_err(environment_error)?;
        if entry.dir {
            fs::remove_dir(path)?;
        } else {
            fs::remove_file(path)?;
            result.deleted_files += 1;
            result.freed_bytes += entry.bytes;
        }
    }
    Ok(result)
}
fn clean(input: CleanInput) -> Result<Changes> {
    let root = cache_root()?;
    let _lock = lock_cache(&root, true)?;
    let mut roots = Roots::load(&root)?.unwrap_or_default();
    let mut scopes = Vec::new();
    if matches!(input.scope, Scope::All | Scope::Cdn) {
        roots.cdn_builds.clear();
        scopes.extend_from_slice(CDN_SCOPES);
    }
    if matches!(input.scope, Scope::All | Scope::Snapshots) {
        roots.snapshots.clear();
        scopes.push("snapshots");
    }
    for (selected, name) in [
        (Scope::Mirrors, "mirrors"),
        (Scope::Listfile, "listfile"),
        (Scope::Dbd, "dbd"),
        (Scope::Tact, "tact"),
    ] {
        if matches!(input.scope, Scope::All) || input.scope == selected {
            scopes.push(name);
        }
    }
    let targets = entries(&root, &scopes, false)?;
    roots.save(&root)?;
    delete(&root, targets, &roots)
}
pub(crate) fn parse_key(value: &str) -> std::result::Result<[u8; 16], String> {
    if value.len() != 32 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected 32 hexadecimal digits".into());
    }
    let mut bytes = [0; 16];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}
fn prune(_: Empty) -> Result<Changes> {
    let root = cache_root()?;
    let _lock = lock_cache(&root, true)?;
    let mut scopes = CDN_SCOPES.to_vec();
    scopes.push("snapshots");
    let mut targets = entries(&root, &scopes, true)?;
    targets.retain(|e| {
        !e.dir
            && (!e.path.starts_with(root.join("snapshots"))
                || e.path.extension().is_some_and(|v| v == "lycsrc"))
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
    let mut keep = BTreeSet::new();
    for snap in roots.snapshots.values() {
        let file = Path::new(&snap.file);
        if file.file_name() != Some(file.as_os_str())
            || file.extension().is_none_or(|s| s != "lycsrc")
        {
            return Err(invalid("invalid snapshot root filename"));
        }
        let rel = Path::new("snapshots").join(file);
        let path = root.join(&rel);
        if !checked_file(&root, &rel)?
            || SnapshotFile::open(&path)
                .map_err(|e| invalid(format!("invalid snapshot root: {e}")))?
                .commit()
                != snap.commit
        {
            return Err(invalid(format!("invalid snapshot root {}", snap.file)));
        }
        keep.insert(path);
    }
    let cdn = root.join("cdn");
    for build in roots.cdn_builds.values() {
        let keys = lychee_data::cdn::collect_cached_build_keys(
            &cdn,
            parse_key(&build.build_key).map_err(invalid)?,
            parse_key(&build.cdn_key).map_err(invalid)?,
        )
        .map_err(|e| invalid(format!("invalid CDN build root: {e}")))?;
        // Registered builds always have a durable encoding blob. The generic
        // reachability API also supports config-only caches, which have none.
        if !keys.iter().any(|path| path.starts_with("data")) {
            return Err(invalid(format!(
                "missing encoding data for build {}",
                build.build_key
            )));
        }
        keep.extend(keys.into_iter().map(|p| cdn.join(p)));
    }
    targets.retain(|e| !keep.contains(&e.path));
    delete(&root, targets, &roots)
}

/// Load a user-supplied TACT key file (`WoW.txt` or JSON format) strictly.
pub(crate) fn load_keyset_file(path: &Path) -> Result<Keyset> {
    let text = fs::read_to_string(path).map_err(|error| {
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
        Ok(Keyset::from_json(&text)?)
    } else {
        Ok(Keyset::from_wow_text(&text)?)
    }
}

/// Merge `WoW.txt`-formatted lines into `keyset` without overriding existing entries.
///
/// Returns how many new keys were added.
pub(crate) fn merge_wow_text_into(keyset: &mut Keyset, text: &str) -> usize {
    let mut added = 0usize;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut fields = line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace();
        let (Some(name), Some(key)) = (fields.next(), fields.next()) else {
            continue;
        };
        let Ok(id) = u64::from_str_radix(name, 16) else {
            continue;
        };
        if !keyset.contains(id) && keyset.add(name, key).is_ok() {
            added += 1;
        }
    }
    added
}

/// Best-effort fetch/read of managed community `wowdev/TACTKeys` (`WoW.txt`).
///
/// Honors `LYCHEEDEV_TACT_KEYS` (empty string `""` disables managed key loading) and
/// `LYCHEEDEV_OFFLINE` (uses only local cache without network requests).
pub(crate) async fn ensure_public_tact_keys_text() -> Option<String> {
    if let Ok(override_path) = env::var("LYCHEEDEV_TACT_KEYS") {
        let trimmed = override_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        return fs::read_to_string(trimmed).ok();
    }
    let dir = cache_root().ok()?.join("tact");
    let path = dir.join("WoW.txt");
    if let Ok(text) = fs::read_to_string(&path)
        && !text.is_empty()
    {
        return Some(text);
    }
    if non_empty_env("LYCHEEDEV_OFFLINE").is_some() {
        return None;
    }
    let bytes = download_bytes(TACT_KEYS_URL, 8 << 20).await.ok()?;
    let text = String::from_utf8(bytes).ok()?;
    if Keyset::from_wow_text(&text).is_err() {
        return None;
    }
    let _ = fs::create_dir_all(&dir);
    let _ = replace_output(&path, |writer| writer.write_all(text.as_bytes()));
    Some(text)
}

/// Read cached public keys previously extracted from `TACTKey.db2` + `TACTKeyLookup.db2` for `build_key_hex`.
pub(crate) fn read_cached_build_tact_keys(build_key_hex: &str) -> Option<String> {
    let path = cache_root()
        .ok()?
        .join("tact")
        .join(format!("build-{build_key_hex}.txt"));
    fs::read_to_string(path).ok()
}

/// Persist extracted `TACTKey.db2` + `TACTKeyLookup.db2` pairs for `build_key_hex`.
pub(crate) fn write_cached_build_tact_keys(build_key_hex: &str, text: &str) {
    let Ok(root) = cache_root() else { return };
    let dir = root.join("tact");
    if fs::create_dir_all(&dir).is_ok() {
        let path = dir.join(format!("build-{build_key_hex}.txt"));
        let _ = replace_output(&path, |writer| writer.write_all(text.as_bytes()));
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
    if let Ok(value) = env::var("LYCHEEDEV_WOW_ROOT") {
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
    if !Command::new("git")
        .args(["check-ref-format", &full])
        .output()
        .map_err(|e| e.to_string())?
        .status
        .success()
    {
        return Err(format!("invalid Git ref {value:?}"));
    }
    Ok(full)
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
        let output = Command::new("git")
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
) -> Result<PathBuf> {
    let branch = reference
        .or_else(|| channel.map(|c| c.source_ref))
        .ok_or_else(|| CliError::args("missing source selector"))?;
    let full = normalize_ref(branch).map_err(CliError::args)?;
    let mirror = mirror_path()?;
    let commit = match exact_commit(&mirror, &full) {
        Ok(oid) => oid,
        Err(e) if non_empty_env("LYCHEEDEV_OFFLINE").is_some() => {
            return Err(e.with_hint("Supply --snapshot or sync the mirror online."));
        }
        Err(_) => {
            sync_source_mirror(Some(&mirror), channel, reference, None)?;
            exact_commit(&mirror, &full)?
        }
    };
    let file = format!("{commit}.lycsrc");
    let cached = cache_root()?.join("snapshots").join(&file);
    if !cached.is_file() || SnapshotFile::open(&cached).is_err() {
        fs::create_dir_all(cache_root()?.join("snapshots"))?;
        let tree = GitStore::new(mirror).read(&GitSelection::Commit(commit.clone()))?;
        Snapshot::from_tree(tree)?.publish(&cached)?;
    }
    let selector = channel.map_or_else(
        || format!("ref:{}", full.strip_prefix("refs/heads/").unwrap_or(&full)),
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
pub(crate) fn resolve_dir_snapshot(session: &mut CacheRead, dir: &Path) -> Result<PathBuf> {
    let tree = SourceTree::from_directory(dir).map_err(|error| {
        crate::error::path_io_error(
            "--addon",
            dir,
            error,
            "Verify the directory exists and contains .lua, .xml, or .toc files.",
        )
    })?;
    let cache_dir = cache_root()?.join("snapshots");
    let commit = tree.commit.clone();
    let file = format!("dir-{commit}.lycsrc");
    let cached = cache_dir.join(&file);
    if !cached.is_file() || SnapshotFile::open(&cached).is_err() {
        fs::create_dir_all(&cache_dir)?;
        Snapshot::from_tree(tree)?.publish(&cached)?;
    }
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

fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("lycheedev/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(120))
        .build()
        .map_err(|error| CliError::new(ExitCode::Internal, format!("HTTP client error: {error}")))
}

async fn download_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    if non_empty_env("LYCHEEDEV_OFFLINE").is_some() {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("network download disabled (LYCHEEDEV_OFFLINE): {url}"),
        ));
    }
    let mut response = http_client()?.get(url).send().await.map_err(|error| {
        let code = if error.is_timeout() {
            ExitCode::Pending
        } else {
            ExitCode::ExternalOrBusinessFailure
        };
        CliError::new(code, format!("download failed for {url}: {error}"))
    })?;
    if !response.status().is_success() {
        return Err(CliError::new(
            ExitCode::ExternalOrBusinessFailure,
            format!("HTTP {} downloading {url}", response.status()),
        ));
    }
    let too_large = || {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("download from {url} exceeds {max_bytes} bytes"),
        )
    };
    let length = response.content_length().unwrap_or(0);
    if length > max_bytes as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(length as usize);
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        let code = if error.is_timeout() {
            ExitCode::Pending
        } else {
            ExitCode::ExternalOrBusinessFailure
        };
        CliError::new(
            code,
            format!("failed reading response body from {url}: {error}"),
        )
    })? {
        if chunk.len() > max_bytes - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Ensure a local community-listfile CSV is available (env override, cache, or on-demand download).
pub(crate) async fn ensure_listfile() -> Result<PathBuf> {
    if let Some(override_path) = non_empty_env("LYCHEEDEV_LISTFILE") {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("LYCHEEDEV_LISTFILE does not exist: {}", display_path(&path)),
        ));
    }
    let dir = cache_root()?.join("listfile");
    let path = dir.join("community-listfile.csv");
    if path.is_file() {
        return Ok(path);
    }
    fs::create_dir_all(&dir)?;
    let bytes = download_bytes(LISTFILE_URL, 256 << 20)
        .await
        .map_err(|mut err| {
            err.hints.push(
                "Pass `--file <listfile.csv>` or set `LYCHEEDEV_LISTFILE` to use a local listfile."
                    .into(),
            );
            err
        })?;
    replace_output(&path, |writer| writer.write_all(&bytes))?;
    Ok(path)
}

#[derive(Serialize, Deserialize)]
struct Db2IdCache {
    source_path: String,
    source_len: u64,
    entries: BTreeMap<String, u32>,
}

/// Return a fast cached map from lowercased DB2 table name -> FileDataID.
pub(crate) async fn db2_file_id_map() -> Result<BTreeMap<String, u32>> {
    let csv_path = ensure_listfile().await?;
    let meta = fs::metadata(&csv_path)?;
    let source_path = display_path(&csv_path);
    let source_len = meta.len();

    let index_dir = cache_root()?.join("listfile");
    let index_path = index_dir.join("db2-ids.json");
    if let Ok(bytes) = fs::read(&index_path)
        && let Ok(cached) = serde_json::from_slice::<Db2IdCache>(&bytes)
        && cached.source_path == source_path
        && cached.source_len == source_len
        && !cached.entries.is_empty()
    {
        return Ok(cached.entries);
    }

    let file = File::open(&csv_path)?;
    let reader = BufReader::new(file);
    let mut entries = BTreeMap::new();
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        let Some((id_str, raw_path)) = trimmed.split_once(';') else {
            continue;
        };
        let normalized = raw_path.trim().replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("dbfilesclient/") else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".db2") else {
            continue;
        };
        if stem.contains('/') || stem.is_empty() {
            continue;
        }
        if let Ok(id) = id_str.trim().parse::<u32>() {
            entries.insert(stem.to_owned(), id);
        }
    }

    fs::create_dir_all(&index_dir)?;
    let payload = Db2IdCache {
        source_path,
        source_len,
        entries: entries.clone(),
    };
    let encoded = serde_json::to_vec(&payload)
        .map_err(|error| CliError::new(ExitCode::Internal, error.to_string()))?;
    let _ = replace_output(&index_path, |writer| writer.write_all(&encoded));
    Ok(entries)
}

/// Resolve a DB2 table name to its FileDataID via the cached listfile index.
pub(crate) async fn resolve_db2_file_id(table_name: &str) -> Result<u32> {
    let key = table_name
        .trim()
        .trim_end_matches(".db2")
        .trim_end_matches(".DB2")
        .to_ascii_lowercase();
    let map = db2_file_id_map().await?;
    if let Some(&id) = map.get(&key) {
        return Ok(id);
    }
    let candidates: Vec<&str> = map.keys().map(String::as_str).collect();
    let suggested = lychee_core::fuzzy_suggest(&key, &candidates, 3);
    let mut err = CliError::new(
        ExitCode::InvalidArgs,
        format!("unknown DB2 table {table_name:?} in listfile"),
    );
    for name in suggested {
        err.hints.push(format!("Did you mean DB2 table {name:?}?"));
    }
    err.hints.push(
        "Use `--file-id <ID>` or `lycheedev data listfile --extension db2 --query <name>` to find table IDs."
            .into(),
    );
    Err(err)
}

/// Resolve any CASC path (e.g. `interface/icons/inv_misc_questionmark.blp`) to its FileDataID.
pub(crate) async fn resolve_casc_path_file_id(casc_path: &str) -> Result<u32> {
    let target = casc_path
        .trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase();
    if target.is_empty() {
        return Err(CliError::args("CASC --path cannot be empty"));
    }
    if let Some(stem) = target
        .strip_prefix("dbfilesclient/")
        .and_then(|rest| rest.strip_suffix(".db2"))
        && !stem.contains('/')
        && let Ok(map) = db2_file_id_map().await
        && let Some(&id) = map.get(stem)
    {
        return Ok(id);
    }
    let csv_path = ensure_listfile().await?;
    let file = File::open(&csv_path)?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let line = line?;
        let Some((id_str, raw_path)) = line.trim().split_once(';') else {
            continue;
        };
        let candidate = raw_path
            .trim()
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if candidate == target
            && let Ok(id) = id_str.trim().parse::<u32>()
        {
            return Ok(id);
        }
    }
    let mut err = CliError::new(
        ExitCode::CapabilityOrEnv,
        format!("CASC path not found in listfile: {casc_path:?}"),
    );
    err.hints.push(
        "Run `lycheedev data listfile --query <substring>` to inspect matching CASC paths and FileDataIDs."
            .into(),
    );
    Err(err)
}

#[derive(Deserialize)]
struct GitHubTree {
    tree: Vec<GitHubTreeEntry>,
}

#[derive(Deserialize)]
struct GitHubTreeEntry {
    path: String,
}

/// Resolve (or download & cache) a WoWDBDefs `.dbd` file for `table_name`.
pub(crate) async fn ensure_dbd(table_name: &str) -> Result<PathBuf> {
    let stem = table_name
        .trim()
        .trim_end_matches(".dbd")
        .trim_end_matches(".DBD")
        .trim_end_matches(".db2")
        .trim_end_matches(".DB2");
    if stem.is_empty() {
        return Err(CliError::args("DB2 table name cannot be empty"));
    }
    let key = stem.to_ascii_lowercase();

    // 1. Check optional local WoWDBDefs override directory.
    if let Some(local_dir) = non_empty_env("LYCHEEDEV_DBD_DIR")
        && let Some(found) = find_dbd_in_dir(Path::new(&local_dir), &key)
    {
        return Ok(found);
    }

    // 2. Check cached `<cache_dir>/dbd/` first (zero network I/O).
    let dir = cache_root()?.join("dbd");
    if let Some(found) = find_dbd_in_dir(&dir, &key) {
        return Ok(found);
    }

    fs::create_dir_all(&dir)?;

    // 3. Look up exact case-sensitive filename in `<cache_dir>/dbd/index.json` (or fetch once).
    let exact_filename = match dbd_index(&dir).await {
        Ok(index) => index.get(&key).cloned(),
        Err(_) => None,
    };

    let candidates: Vec<String> = match exact_filename {
        Some(name) => vec![name],
        None => {
            // Fallback when GitHub tree API is unavailable/rate-limited: probe supplied casing.
            let mut list = vec![format!("{stem}.dbd")];
            let mut chars = stem.chars();
            if let Some(first) = chars.next() {
                let cap = format!("{}{}.dbd", first.to_ascii_uppercase(), chars.as_str());
                if cap != list[0] {
                    list.push(cap);
                }
            }
            list
        }
    };

    let mut last_err = None;
    for filename in candidates {
        let url = format!("{DBD_RAW_BASE}/{filename}");
        match download_bytes(&url, 16 << 20).await {
            Ok(bytes) => {
                let target = dir.join(&filename);
                replace_output(&target, |writer| writer.write_all(&bytes))?;
                return Ok(target);
            }
            Err(err) => last_err = Some(err),
        }
    }

    let mut err = last_err.unwrap_or_else(|| {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("could not locate WoWDBDefs definition for {table_name:?}"),
        )
    });
    err.hints.push(
        "Pass `--dbd <path-or-dir>` or set `LYCHEEDEV_DBD_DIR` to use local WoWDBDefs files."
            .into(),
    );
    Err(err)
}

fn find_dbd_in_dir(dir: &Path, lower_stem: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dbd"))
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(lower_stem))
        {
            return Some(path);
        }
    }
    None
}

async fn dbd_index(dir: &Path) -> Result<BTreeMap<String, String>> {
    let index_path = dir.join("index.json");
    if let Ok(bytes) = fs::read(&index_path)
        && let Ok(map) = serde_json::from_slice::<BTreeMap<String, String>>(&bytes)
        && !map.is_empty()
    {
        return Ok(map);
    }
    let bytes = download_bytes(DBD_TREE_API, 32 << 20).await?;
    let tree: GitHubTree = serde_json::from_slice(&bytes)
        .map_err(|error| CliError::protocol(format!("invalid WoWDBDefs tree JSON: {error}")))?;
    let mut map = BTreeMap::new();
    for entry in tree.tree {
        if let Some(filename) = entry.path.strip_prefix("definitions/")
            && !filename.contains('/')
            && let Some(stem) = filename
                .strip_suffix(".dbd")
                .or_else(|| filename.strip_suffix(".DBD"))
        {
            map.insert(stem.to_ascii_lowercase(), filename.to_owned());
        }
    }
    if !map.is_empty()
        && let Ok(encoded) = serde_json::to_vec(&map)
    {
        let _ = replace_output(&index_path, |writer| writer.write_all(&encoded));
    }
    Ok(map)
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
                        && !ctes.contains(&lower)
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

/// Return known DB2 table names from the managed listfile index (or local DBD cache fallback).
pub(crate) async fn known_db2_table_names() -> Vec<String> {
    if let Ok(map) = db2_file_id_map().await
        && !map.is_empty()
    {
        return map.into_keys().collect();
    }
    let mut names = BTreeSet::new();
    for dir in non_empty_env("LYCHEEDEV_DBD_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(cache_root().ok().map(|p| p.join("dbd")))
    {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dbd"))
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    names.insert(stem.to_ascii_lowercase());
                }
            }
        }
    }
    names.into_iter().collect()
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
            let start = i;
            let mut text = String::new();
            while i < bytes.len() {
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        text.push(quote as char);
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    text.push(bytes[i] as char);
                    i += 1;
                }
            }
            if !text.is_empty() || start < i {
                out.push(SqlToken::Quoted(text));
            }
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
        let added = merge_wow_text_into(
            &mut keyset,
            "# comment\n0123456789ABCDEF 22222222222222222222222222222222\nFEDCBA9876543210 33333333333333333333333333333333\n",
        );
        assert_eq!(added, 1);
        assert!(keyset.contains(0x0123_4567_89AB_CDEF));
        assert!(keyset.contains(0xFEDC_BA98_7654_3210));
    }
}
