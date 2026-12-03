use crate::{Error, Result, http::HttpClient, tact::Keyset};
use lychee_core::{display_path, replace_output};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, UNIX_EPOCH},
};

const LISTFILE_URL: &str =
    "https://github.com/wowdev/wow-listfile/releases/latest/download/community-listfile.csv";
const DBD_RAW_BASE: &str = "https://raw.githubusercontent.com/wowdev/WoWDBDefs/master/definitions";
const DBD_TREE_API: &str =
    "https://api.github.com/repos/wowdev/WoWDBDefs/git/trees/master?recursive=1";
const TACT_KEYS_URL: &str = "https://raw.githubusercontent.com/wowdev/TACTKeys/master/WoW.txt";

fn client() -> Result<&'static HttpClient> {
    static CLIENT: OnceLock<HttpClient> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = HttpClient::new(Duration::from_secs(15), Duration::from_secs(120))?;
    Ok(CLIENT.get_or_init(|| client))
}

async fn download_bytes(url: &str, max: usize) -> Result<bytes::Bytes> {
    client()?.get_bytes_with_retry(url, max, 3).await
}

/// Merge `WoW.txt`-formatted lines into `keyset` without overriding existing entries.
///
/// Returns how many new keys were added.
pub fn merge_wow_text_into(keyset: &mut Keyset, text: &str) -> usize {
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
pub async fn ensure_public_tact_keys_text(cache_dir: &Path) -> Option<String> {
    if let Ok(override_path) = env::var("LYCHEEDEV_TACT_KEYS") {
        let trimmed = override_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        return fs::read_to_string(trimmed).ok();
    }
    let dir = cache_dir.join("tact");
    let path = dir.join("WoW.txt");
    if let Ok(text) = fs::read_to_string(&path)
        && !text.is_empty()
    {
        return Some(text);
    }
    if lychee_core::is_offline() {
        return None;
    }
    let bytes = download_bytes(TACT_KEYS_URL, 8 << 20).await.ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    if Keyset::from_wow_text(text).is_err() {
        return None;
    }
    let _ = fs::create_dir_all(&dir);
    let _ = replace_output(&path, |writer| writer.write_all(text.as_bytes()));
    Some(text.to_owned())
}

/// Read cached public keys previously extracted from `TACTKey.db2` + `TACTKeyLookup.db2` for `build_key_hex`.
pub fn read_cached_build_tact_keys(cache_dir: &Path, build_key_hex: &str) -> Option<String> {
    crate::cdn::parse_key(build_key_hex).ok()?;
    let path = cache_dir
        .join("tact")
        .join(format!("build-{build_key_hex}.txt"));
    fs::read_to_string(path).ok()
}

/// Persist extracted `TACTKey.db2` + `TACTKeyLookup.db2` pairs for `build_key_hex`.
pub fn write_cached_build_tact_keys(cache_dir: &Path, build_key_hex: &str, text: &str) {
    if crate::cdn::parse_key(build_key_hex).is_err() {
        return;
    }
    let dir = cache_dir.join("tact");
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

/// Ensure a local community-listfile CSV is available (env override, cache, or on-demand download).
pub async fn ensure_listfile(cache_dir: &Path) -> Result<PathBuf> {
    if let Some(override_path) = non_empty_env("LYCHEEDEV_LISTFILE") {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(Error::Missing(format!(
            "LYCHEEDEV_LISTFILE {}",
            display_path(&path)
        )));
    }
    let dir = cache_dir.join("listfile");
    let path = dir.join("community-listfile.csv");
    if path.is_file() {
        return Ok(path);
    }
    fs::create_dir_all(&dir)?;
    let bytes = download_bytes(LISTFILE_URL, 256 << 20).await?;
    replace_output(&path, |writer| writer.write_all(&bytes))?;
    Ok(path)
}

#[derive(Serialize, Deserialize)]
struct Db2IdCache {
    source_path: String,
    source_len: u64,
    modified_unix_nanos: u128,
    entries: BTreeMap<String, u32>,
}

/// Return a fast cached map from lowercased DB2 table name -> FileDataID.
pub async fn db2_file_id_map(cache_dir: &Path) -> Result<BTreeMap<String, u32>> {
    let csv_path = ensure_listfile(cache_dir).await?;
    let meta = fs::metadata(&csv_path)?;
    let source_path = display_path(&csv_path.canonicalize()?);
    let modified_unix_nanos = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let source_len = meta.len();

    let index_dir = cache_dir.join("listfile");
    let index_path = index_dir.join("db2-ids.json");
    if let Ok(bytes) = fs::read(&index_path)
        && let Ok(cached) = serde_json::from_slice::<Db2IdCache>(&bytes)
        && cached.source_path == source_path
        && cached.source_len == source_len
        && cached.modified_unix_nanos == modified_unix_nanos
    {
        return Ok(cached.entries);
    }

    let file = File::open(&csv_path)?;
    let reader = BufReader::new(file);
    let mut entries = BTreeMap::new();
    for line in reader.lines() {
        let line = line?;
        let Some((id, lower)) = listfile_entry(&line) else {
            continue;
        };
        let Some(rest) = lower.strip_prefix("dbfilesclient/") else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".db2") else {
            continue;
        };
        if stem.contains('/') || stem.is_empty() {
            continue;
        }
        entries.insert(stem.to_owned(), id);
    }

    fs::create_dir_all(&index_dir)?;
    let payload = Db2IdCache {
        source_path,
        source_len,
        modified_unix_nanos,
        entries,
    };
    let encoded = serde_json::to_vec(&payload)?;
    let _ = replace_output(&index_path, |writer| writer.write_all(&encoded));
    Ok(payload.entries)
}

fn normalize_casc_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn listfile_entry(line: &str) -> Option<(u32, String)> {
    let (id, path) = crate::listfile::text_entry(line)?;
    let path = normalize_casc_path(&path);
    (id != 0 && !path.is_empty()).then_some((id, path))
}

/// Lookup failures distinguish an unknown table from a listfile download or I/O error.
#[derive(Debug)]
pub enum TableLookupError {
    Listfile(Error),
    Unknown {
        name: String,
        suggestions: Vec<String>,
    },
}

impl std::fmt::Display for TableLookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Listfile(e) => e.fmt(f),
            Self::Unknown { name, .. } => write!(f, "unknown DB2 table {name:?} in listfile"),
        }
    }
}

impl std::error::Error for TableLookupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Listfile(e) => Some(e),
            Self::Unknown { .. } => None,
        }
    }
}

/// Resolve a DB2 table name to its FileDataID via the cached listfile index.
pub async fn resolve_db2_file_id(
    cache_dir: &Path,
    table_name: &str,
) -> std::result::Result<u32, TableLookupError> {
    let key = table_name
        .trim()
        .trim_end_matches(".db2")
        .trim_end_matches(".DB2")
        .to_ascii_lowercase();
    let map = db2_file_id_map(cache_dir)
        .await
        .map_err(TableLookupError::Listfile)?;
    if let Some(&id) = map.get(&key) {
        return Ok(id);
    }
    let candidates: Vec<&str> = map.keys().map(String::as_str).collect();
    let suggested = lychee_core::fuzzy_suggest(&key, &candidates, 3);
    Err(TableLookupError::Unknown {
        name: table_name.to_owned(),
        suggestions: suggested,
    })
}

/// Resolve any CASC path (e.g. `interface/icons/inv_misc_questionmark.blp`) to its FileDataID.
pub async fn resolve_casc_path_file_id(cache_dir: &Path, casc_path: &str) -> Result<u32> {
    let target = normalize_casc_path(casc_path);
    if target.is_empty() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "CASC --path cannot be empty").into(),
        );
    }
    if let Some(stem) = target
        .strip_prefix("dbfilesclient/")
        .and_then(|rest| rest.strip_suffix(".db2"))
        && !stem.contains('/')
        && let Some(&id) = db2_file_id_map(cache_dir).await?.get(stem)
    {
        return Ok(id);
    }
    let csv_path = ensure_listfile(cache_dir).await?;
    let file = File::open(&csv_path)?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let line = line?;
        if let Some((id, candidate)) = listfile_entry(&line)
            && candidate == target
        {
            return Ok(id);
        }
    }
    Err(Error::Missing(format!(
        "CASC path in listfile: {casc_path:?}"
    )))
}

#[derive(Deserialize)]
struct GitHubTree {
    tree: Vec<GitHubTreeEntry>,
}

#[derive(Deserialize)]
struct GitHubTreeEntry {
    path: String,
}

/// Select whether an existing managed definition may satisfy the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbdRefresh {
    Cached,
    Refresh,
}

/// Resolve (or download & cache) a WoWDBDefs `.dbd` file for `table_name`.
pub async fn ensure_dbd(
    cache_dir: &Path,
    table_name: &str,
    refresh: DbdRefresh,
) -> Result<PathBuf> {
    let stem = table_name
        .trim()
        .trim_end_matches(".dbd")
        .trim_end_matches(".DBD")
        .trim_end_matches(".db2")
        .trim_end_matches(".DB2");
    if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid DB2 table name").into());
    }
    let key = stem.to_ascii_lowercase();

    if let Some(local_dir) = non_empty_env("LYCHEEDEV_DBD_DIR")
        && let Some(found) = find_dbd_in_dir(Path::new(&local_dir), &key)
    {
        return Ok(found);
    }

    let dir = cache_dir.join("dbd");
    let cached = find_dbd_in_dir(&dir, &key);
    if refresh == DbdRefresh::Cached
        && let Some(found) = cached
    {
        return Ok(found);
    }

    fs::create_dir_all(&dir)?;

    // GitHub raw URLs are case-sensitive; resolve the exact filename from the tree index.
    let exact_filename = match dbd_index(&dir).await {
        Ok(index) => index
            .get(&key)
            .filter(|name| name.eq_ignore_ascii_case(&format!("{stem}.dbd")))
            .cloned(),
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
        match download_bytes(&url, 4 << 20).await {
            Ok(bytes) => {
                let target = cached.unwrap_or_else(|| dir.join(&filename));
                replace_output(&target, |writer| writer.write_all(&bytes))?;
                return Ok(target);
            }
            Err(Error::Http(err)) if err.status() == Some(reqwest::StatusCode::NOT_FOUND) => {
                last_err = Some(Error::Http(err))
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_err
        .unwrap_or_else(|| Error::Missing(format!("WoWDBDefs definition for {table_name:?}"))))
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
            && path.is_file()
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
    let tree: GitHubTree = serde_json::from_slice(&bytes)?;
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

/// Return known DB2 table names from the managed listfile index (or local DBD cache fallback).
pub async fn known_db2_table_names(cache_dir: &Path) -> Vec<String> {
    if let Ok(map) = db2_file_id_map(cache_dir).await
        && !map.is_empty()
    {
        return map.into_keys().collect();
    }
    let mut names = BTreeSet::new();
    for dir in non_empty_env("LYCHEEDEV_DBD_DIR")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::iter::once(cache_dir.join("dbd")))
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

const GLOBAL_STRINGS_DBD: &str = "COLUMNS
int ID
string BaseTag
locstring TagText_lang
int Flags

LAYOUT D40F6D96
$noninline,id$ID<32>
BaseTag
TagText_lang
Flags<32>
";

fn lua_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
        && !matches!(
            name,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

/// Cache the valid Lua names in locally readable GlobalStrings rows for this build.
/// Encrypted sections unavailable in the installation contribute no names.
pub async fn load_local_global_strings(
    client_root: &Path,
    product: &str,
    cache_dir: &Path,
) -> Result<BTreeSet<String>> {
    use crate::{
        casc::{Data, FileSelection, Local},
        db2::Scan,
        dbd,
    };
    use arrow::array::StringArray;

    let local = Local::open(client_root, product)?;
    let dir = cache_dir.join("globalstrings");
    let path = dir.join(format!("{}.txt", local.info().build_key_hex()));
    if let Ok(text) = fs::read_to_string(&path)
        && !text.is_empty()
        && text.lines().all(lua_identifier)
    {
        return Ok(text.lines().map(str::to_owned).collect());
    }
    let game_roots = [local.root().to_owned()];
    let path = lychee_core::safe_output_path(&path, &game_roots)?;
    let build = local.info().version.clone();
    let config = local.build_config()?;
    let data = Data::open(local, &config, Keyset::default(), 512 << 20).await?;
    let db = data.db2(1_394_440, FileSelection::default()).await?;
    let layout = Some(db.metadata().layout_hash);
    let embedded = dbd::parse(GLOBAL_STRINGS_DBD)?;
    let doc = if embedded.select(layout, None).is_ok() {
        embedded
    } else {
        lychee_core::safe_output_path(&cache_dir.join("dbd"), &game_roots)?;
        let schema = ensure_dbd(cache_dir, "GlobalStrings", DbdRefresh::Cached).await?;
        let text = lychee_core::read_bounded(&schema, 4 << 20)?;
        dbd::parse(std::str::from_utf8(&text).map_err(|_| Error::Invalid("UTF-8 DBD"))?)?
    };
    let definition = doc.select(layout, Some(&build))?;
    let column = definition
        .column("BaseTag")
        .ok_or(Error::Invalid("GlobalStrings BaseTag column"))?;
    let table = db.bind(definition.clone())?;
    let (batch, _) = table.scan(
        &Scan {
            projection: Some(vec![column]),
            ..Default::default()
        },
        false,
    )?;
    let tags = batch
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .ok_or(Error::Invalid("GlobalStrings BaseTag type"))?;
    let names: BTreeSet<String> = tags
        .iter()
        .flatten()
        .filter(|name| lua_identifier(name))
        .map(str::to_owned)
        .collect();
    fs::create_dir_all(&dir)?;
    replace_output(&path, |writer| {
        names.iter().try_for_each(|name| writeln!(writer, "{name}"))
    })?;
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_global_names_match_lua_identifiers() {
        for name in ["_", "SPELL_NAME", "Tag1", "_2"] {
            assert!(lua_identifier(name));
        }
        for name in ["", "12", "local", "a b", "spell-name", "Tag.1", "Name\n"] {
            assert!(!lua_identifier(name));
        }
        let schema = crate::dbd::parse(GLOBAL_STRINGS_DBD).unwrap();
        assert!(
            schema
                .select(Some(0xd40f6d96), None)
                .unwrap()
                .column("BaseTag")
                .is_some()
        );
    }

    #[tokio::test]
    async fn same_size_listfile_edits_invalidate_the_id_index() {
        let cache = tempfile::tempdir().unwrap();
        let dir = cache.path().join("listfile");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("community-listfile.csv");
        for id in [41, 42] {
            fs::write(
                &path,
                format!("\u{feff}{id},\"DBFilesClient\\Test.db2\"\n77;Interface/Icons/Test.blp\n"),
            )
            .unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(UNIX_EPOCH + Duration::new(1_700_000_000, id * 1_000))
                .unwrap();
            assert_eq!(resolve_db2_file_id(cache.path(), "Test").await.unwrap(), id);
            assert_eq!(
                resolve_casc_path_file_id(cache.path(), "/interface\\icons/test.blp")
                    .await
                    .unwrap(),
                77
            );
        }
    }
}
