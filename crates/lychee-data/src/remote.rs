use crate::{Error, Result, http::HttpClient, listfile, tact::Keyset};
use lychee_core::{display_path, replace_output};
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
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
    if lychee_core::is_read_only_mode() || crate::cdn::parse_key(build_key_hex).is_err() {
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

/// Find an existing source without creating cache directories or downloading data.
pub fn cached_listfile(cache_dir: &Path) -> Result<Option<PathBuf>> {
    if let Some(override_path) = non_empty_env("LYCHEEDEV_LISTFILE") {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Ok(Some(path));
        }
        return Err(Error::Missing(format!(
            "LYCHEEDEV_LISTFILE {}",
            display_path(&path)
        )));
    }
    let path = cache_dir.join("listfile/community-listfile.csv");
    Ok(path.is_file().then_some(path))
}

/// Ensure a local community-listfile CSV is available (env override, cache, or on-demand download).
pub async fn ensure_listfile(cache_dir: &Path) -> Result<PathBuf> {
    if let Some(path) = cached_listfile(cache_dir)? {
        return Ok(path);
    }
    let bytes = download_bytes(LISTFILE_URL, 256 << 20).await?;
    let dir = cache_dir.join("listfile");
    let path = dir.join("community-listfile.csv");
    fs::create_dir_all(&dir)?;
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

    let file = File::open(csv_path)?;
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

    if !lychee_core::is_read_only_mode() {
        let _ = fs::create_dir_all(&index_dir);
        let payload = Db2IdCache {
            source_path,
            source_len,
            modified_unix_nanos,
            entries: entries.clone(),
        };
        if let Ok(encoded) = serde_json::to_vec(&payload) {
            let _ = replace_output(&index_path, |writer| writer.write_all(&encoded));
        }
    }
    Ok(entries)
}

// Both indexes are disposable snapshots. The full source fingerprint also detects
// replacements that preserve the file length and modification timestamp.
fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = datafusion_common::hash_utils::QualityRandomState::with_seed(0).build_hasher();
    hasher.write(bytes);
    hasher.finish()
}

fn index_path(dir: &Path, source: &Path, kind: &str) -> Option<PathBuf> {
    let mut hasher = DefaultHasher::new();
    source.canonicalize().ok()?.hash(&mut hasher);
    Some(
        dir.join("listfile")
            .join(format!("{kind}-{:016x}.bin", hasher.finish())),
    )
}

fn cache_index(path: &Path, bytes: &[u8]) {
    if lychee_core::is_read_only_mode() {
        return;
    }
    let Ok(safe_path) = lychee_core::safe_cache_output_path(path) else {
        return;
    };
    if let Some(cache) = OPEN_INDEX_CACHE.get() {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(k, _)| k.0 != path && k.0 != safe_path);
    }
    if let Some(dir) = safe_path.parent()
        && fs::create_dir_all(dir).is_ok()
        && lychee_core::reject_symlink_or_reparse(dir).is_ok()
    {
        let _ = replace_output(&safe_path, |writer| writer.write_all(bytes));
    }
}

#[cfg(windows)]
fn open_index(path: &Path, max: usize) -> Option<bytes::Bytes> {
    struct Snapshot {
        map: memmap2::Mmap,
        _file: File,
    }
    impl AsRef<[u8]> for Snapshot {
        fn as_ref(&self) -> &[u8] {
            &self.map
        }
    }
    use std::os::windows::fs::OpenOptionsExt;
    let file = File::options()
        .read(true)
        .share_mode(1 | 4)
        .open(path)
        .ok()?;
    if file.metadata().ok()?.len() > max as u64 {
        return None;
    }
    // SAFETY: Windows denies concurrent write handles for the lifetime of this
    // read-only mapping. Atomic replacements leave the mapped file intact.
    let map = unsafe { memmap2::MmapOptions::new().map(&file).ok()? };
    Some(bytes::Bytes::from_owner(Snapshot { map, _file: file }))
}

#[cfg(not(windows))]
fn open_index(path: &Path, max: usize) -> Option<bytes::Bytes> {
    lychee_core::read_bounded(path, max).ok().map(Into::into)
}

// Full-file cryptographic BLAKE3 fingerprint (parallelized with Rayon on >= 256 KiB files).
// Authenticates every byte of the listfile source so even mid-file edits that preserve
// size and mtime invalidate the cached search index immediately.
fn parallel_blake3(bytes: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    if bytes.len() >= (256 << 10) {
        hasher.update_rayon(bytes);
    } else {
        hasher.update(bytes);
    }
    hasher.finalize()
}

fn source_fingerprint_bytes(bytes: &[u8]) -> u64 {
    let hash = parallel_blake3(bytes);
    u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap())
}

#[cfg(windows)]
fn verified_source(path: &Path, max: usize) -> Option<(File, u64)> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = File::options()
        .read(true)
        .share_mode(1 | 4)
        .open(path)
        .ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if len > max {
        return None;
    }
    if len == 0 {
        return Some((file, source_fingerprint_bytes(&[])));
    }
    if len >= (256 << 10)
        // SAFETY: Windows denies concurrent write handles while this read-only mapping lives.
        && let Ok(map) = unsafe { memmap2::MmapOptions::new().map(&file) }
    {
        return Some((file, source_fingerprint_bytes(&map)));
    }
    let mut buf = vec![0; len];
    file.read_exact(&mut buf).ok()?;
    Some((file, source_fingerprint_bytes(&buf)))
}

#[cfg(not(windows))]
fn verified_source(path: &Path, max: usize) -> Option<(File, u64)> {
    use std::io::Read;
    let mut file = File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if len > max {
        return None;
    }
    let mut buf = vec![0; len];
    file.read_exact(&mut buf).ok()?;
    Some((file, source_fingerprint_bytes(&buf)))
}

type IndexCache = Mutex<VecDeque<((PathBuf, u64), bytes::Bytes)>>;

static OPEN_INDEX_CACHE: OnceLock<IndexCache> = OnceLock::new();

fn cached_open_index(path: &Path, digest: u64, max: usize) -> Option<bytes::Bytes> {
    let cache = OPEN_INDEX_CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(4)));
    let key = (path.to_path_buf(), digest);
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, bytes)) = guard.iter().find(|(k, _)| *k == key) {
            return Some(bytes.clone());
        }
    }
    let map = open_index(path, max)?;
    // Verify both the source fingerprint at bytes[8..16] and the full trailing 32-byte BLAKE3
    // integrity trailer before pinning the mmap in RAM, so a corrupted or stale index is rejected.
    if map.len() < 48 || map.get(8..16) != Some(digest.to_le_bytes().as_slice()) {
        return None;
    }
    let payload_len = map.len() - 32;
    if parallel_blake3(&map[..payload_len]).as_bytes() != &map[payload_len..] {
        return None;
    }
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(k, _)| k.0 != key.0);
    while guard.len() >= 4 {
        guard.pop_back();
    }
    guard.push_front((key, map.clone()));
    Some(map)
}

/// Drop all in-process cached listfile index mappings (called before cache deletion/pruning).
pub fn clear_in_process_caches() {
    if let Some(cache) = OPEN_INDEX_CACHE.get() {
        cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

fn word(row: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*row.get(at..)?.first_chunk()?))
}

fn posting_hash(row: &[u8; 12]) -> u64 {
    u64::from_le_bytes(*row.first_chunk().expect("12-byte posting"))
}

fn postings(rows: &[[u8; 12]], hash: u64) -> &[[u8; 12]] {
    let start = rows.partition_point(|row| posting_hash(row) < hash);
    let tail = &rows[start..];
    &tail[..tail.partition_point(|row| posting_hash(row) == hash)]
}

fn write_postings(out: &mut Vec<u8>, postings: &mut [(u64, u32)]) {
    postings.sort_unstable();
    for &(hash, row) in postings.iter() {
        out.extend_from_slice(&hash.to_le_bytes());
        out.extend_from_slice(&row.to_le_bytes());
    }
}

fn suffix(path: &str) -> Option<&str> {
    path.rsplit('/')
        .next()?
        .rsplit_once('.')
        .map(|(_, ext)| ext)
}

// Each group records which 4-byte and 2-byte sequences occur in its paths. Hash collisions
// merely make the exact substring check visit an extra group.
const GROUP_ROWS: usize = 256;
const FILTER_BYTES: usize = 1024;
const BIGRAM_BYTES: usize = 128;
const SELECTIVE_EXT_LIMIT: usize = 65_536;

fn gram_bit(gram: &[u8; 4]) -> (usize, u8) {
    let bit = (u32::from_le_bytes(*gram).wrapping_mul(0x9e37_79b9) >> 19) as usize;
    (bit / 8, 1 << (bit % 8))
}

fn bigram_bit(gram: &[u8; 2]) -> (usize, u8) {
    let bit = ((u32::from(u16::from_le_bytes(*gram)).wrapping_mul(0x9e37_79b9)) >> 22) as usize;
    (bit / 8, 1 << (bit % 8))
}

// ID-ordered (id, path offset) rows, two (hash, row) posting lists, 4-gram and 2-gram filters,
// then NUL-terminated canonical paths in row order for contiguous substring search.
struct SearchIndex<'a> {
    rows: &'a [[u8; 8]],
    paths: &'a [[u8; 12]],
    extensions: &'a [[u8; 12]],
    filters: &'a [[u8; FILTER_BYTES]],
    bigrams: &'a [[u8; BIGRAM_BYTES]],
    strings: &'a [u8],
}

impl<'a> SearchIndex<'a> {
    fn open(bytes: &'a [u8], source: u64) -> Option<Self> {
        let payload_len = bytes.len().checked_sub(32)?;
        let bytes = &bytes[..payload_len];
        let bytes = bytes
            .strip_prefix(b"LYCLST05")?
            .strip_prefix(source.to_le_bytes().as_slice())?;
        let count = word(bytes, 0)? as usize;
        let extensions = word(bytes, 4)? as usize;
        let pool_len = word(bytes, 8)? as usize;
        let mut body = bytes.get(12..)?;
        let rows = body.split_off(..count.checked_mul(8)?)?.as_chunks().0;
        let paths = body.split_off(..count.checked_mul(12)?)?.as_chunks().0;
        let extensions = body.split_off(..extensions.checked_mul(12)?)?.as_chunks().0;
        let groups = count.div_ceil(GROUP_ROWS);
        let filters = body
            .split_off(..groups.checked_mul(FILTER_BYTES)?)?
            .as_chunks()
            .0;
        let bigrams = body
            .split_off(..groups.checked_mul(BIGRAM_BYTES)?)?
            .as_chunks()
            .0;
        (body.len() == pool_len).then_some(Self {
            rows,
            paths,
            extensions,
            filters,
            bigrams,
            strings: body,
        })
    }

    fn search(&self, query: &listfile::Query) -> Option<listfile::Matches> {
        let normalize = |s: &str| s.trim().replace('\\', "/").to_lowercase();
        let needle = query.query.as_deref().map(normalize).unwrap_or_default();
        let path = query.path.as_deref().map(normalize);
        let ext = query
            .extension
            .as_deref()
            .map(|s| s.trim_start_matches('.').to_lowercase());
        let mut matches = listfile::Matches {
            entries: Vec::new(),
            truncated: false,
        };
        let offset = |row: &[u8; 8]| u32::from_le_bytes([row[4], row[5], row[6], row[7]]) as usize;
        let finder = (!needle.is_empty()).then(|| memchr::memmem::Finder::new(needle.as_bytes()));
        let mut visit = |i: usize| {
            let row = self.rows.get(i)?;
            let start = offset(row);
            let end = self.rows.get(i + 1).map_or(self.strings.len(), offset);
            let name_bytes = self.strings.get(start..end)?.strip_suffix(&[0])?;
            let id = word(row, 0)?;
            if query.file_id.is_some_and(|wanted| wanted != id) {
                return Some(true);
            }
            if let Some(ref f) = finder
                && f.find(name_bytes).is_none()
            {
                return Some(true);
            }
            let name = std::str::from_utf8(name_bytes).ok()?;
            if path.as_deref().is_none_or(|p| name == p)
                && ext.as_deref().is_none_or(|e| suffix(name) == Some(e))
            {
                if matches.entries.len() == query.limit {
                    matches.truncated = true;
                    return Some(false);
                }
                matches.entries.push(listfile::Entry {
                    id,
                    path: name.to_owned(),
                });
            }
            Some(true)
        };
        if let Some(id) = query.file_id {
            let start = self.rows.partition_point(|row| word(row, 0) < Some(id));
            for (i, row) in self.rows.iter().enumerate().skip(start) {
                if word(row, 0) != Some(id) || !visit(i)? {
                    break;
                }
            }
        } else if let Some(p) = path.as_ref() {
            for posting in postings(self.paths, fingerprint(p.as_bytes())) {
                if !visit(word(posting, 8)? as usize)? {
                    break;
                }
            }
        } else if let Some(e) = ext.as_ref()
            && (needle.is_empty()
                || postings(self.extensions, fingerprint(e.as_bytes())).len()
                    <= SELECTIVE_EXT_LIMIT)
        {
            for posting in postings(self.extensions, fingerprint(e.as_bytes())) {
                if !visit(word(posting, 8)? as usize)? {
                    break;
                }
            }
        } else if needle.is_empty() {
            for i in 0..self.rows.len() {
                if !visit(i)? {
                    break;
                }
            }
        } else if !needle.contains('\0') {
            let finder = finder.as_ref()?;
            let needle_bytes = needle.as_bytes();
            let mut quad_bits: Vec<(usize, u8)> = Vec::new();
            let mut bi_bits: Vec<(usize, u8)> = Vec::new();
            if needle_bytes.len() >= 4 {
                quad_bits = needle_bytes
                    .array_windows::<4>()
                    .step_by(needle_bytes.len().div_ceil(32).max(1))
                    .map(gram_bit)
                    .collect();
                quad_bits.sort_unstable();
                quad_bits.dedup();
            } else if needle_bytes.len() >= 2 {
                bi_bits = needle_bytes.array_windows::<2>().map(bigram_bit).collect();
                bi_bits.sort_unstable();
                bi_bits.dedup();
            }
            for group in 0..self.filters.len() {
                if !quad_bits.is_empty() {
                    let filter = &self.filters[group];
                    if quad_bits.iter().any(|&(at, mask)| filter[at] & mask == 0) {
                        continue;
                    }
                } else if !bi_bits.is_empty() {
                    let filter = &self.bigrams[group];
                    if bi_bits.iter().any(|&(at, mask)| filter[at] & mask == 0) {
                        continue;
                    }
                }
                let first = group * GROUP_ROWS;
                let end_row = (first + GROUP_ROWS).min(self.rows.len());
                let rows = &self.rows[first..end_row];
                let start = offset(rows.first()?);
                let end = self.rows.get(end_row).map_or(self.strings.len(), offset);
                let block = self.strings.get(start..end)?;
                let mut pos = 0;
                while let Some(found) = finder.find(block.get(pos..)?) {
                    let i = rows
                        .partition_point(|row| offset(row) <= start + pos + found)
                        .checked_sub(1)?;
                    if !visit(first + i)? {
                        return Some(matches);
                    }
                    let next = rows.get(i + 1).map_or(end, offset);
                    if next <= start + pos + found {
                        return None;
                    }
                    pos = next - start;
                }
            }
        }
        Some(matches)
    }
}

struct SearchIndexBuilder {
    rows: Vec<u8>,
    strings: Vec<u8>,
    filters: Vec<[u8; FILTER_BYTES]>,
    bigrams: Vec<[u8; BIGRAM_BYTES]>,
    paths: Vec<(u64, u32)>,
    extensions: Vec<(u64, u32)>,
}

impl SearchIndexBuilder {
    fn new(source: u64) -> Self {
        let mut rows = b"LYCLST05".to_vec();
        rows.extend_from_slice(&source.to_le_bytes());
        rows.extend_from_slice(&[0; 12]);
        Self {
            rows,
            strings: Vec::new(),
            filters: Vec::new(),
            bigrams: Vec::new(),
            paths: Vec::new(),
            extensions: Vec::new(),
        }
    }

    fn push(&mut self, id: u32, path: &str) -> Option<()> {
        let i = u32::try_from(self.paths.len()).ok()?;
        let start = self.strings.len();
        self.rows.extend_from_slice(&id.to_le_bytes());
        self.rows
            .extend_from_slice(&u32::try_from(start).ok()?.to_le_bytes());
        if path.is_ascii() && !path.contains('\\') {
            self.strings.extend_from_slice(path.as_bytes());
            self.strings[start..].make_ascii_lowercase();
        } else {
            self.strings
                .extend_from_slice(path.replace('\\', "/").to_lowercase().as_bytes());
        }
        let name = &self.strings[start..];
        if self.paths.len().is_multiple_of(GROUP_ROWS) {
            self.filters.push([0; FILTER_BYTES]);
            self.bigrams.push([0; BIGRAM_BYTES]);
        }
        let filter = self.filters.last_mut()?;
        for gram in name.array_windows::<4>() {
            let (at, mask) = gram_bit(gram);
            filter[at] |= mask;
        }
        let bigram = self.bigrams.last_mut()?;
        for gram in name.array_windows::<2>() {
            let (at, mask) = bigram_bit(gram);
            bigram[at] |= mask;
        }
        self.paths.push((fingerprint(name), i));
        if let Some(dot) = name.iter().rposition(|b| matches!(b, b'.' | b'/'))
            && name[dot] == b'.'
        {
            self.extensions.push((fingerprint(&name[dot + 1..]), i));
        }
        self.strings.push(0);
        Some(())
    }

    fn finish(mut self) -> Vec<u8> {
        self.rows[16..20].copy_from_slice(&(self.paths.len() as u32).to_le_bytes());
        self.rows[20..24].copy_from_slice(&(self.extensions.len() as u32).to_le_bytes());
        self.rows[24..28].copy_from_slice(&(self.strings.len() as u32).to_le_bytes());
        self.rows.reserve(
            self.paths.len() * 12
                + self.extensions.len() * 12
                + self.filters.len() * (FILTER_BYTES + BIGRAM_BYTES)
                + self.strings.len(),
        );
        write_postings(&mut self.rows, &mut self.paths);
        write_postings(&mut self.rows, &mut self.extensions);
        self.rows.extend_from_slice(self.filters.as_flattened());
        self.rows.extend_from_slice(self.bigrams.as_flattened());
        self.rows.extend_from_slice(&self.strings);
        let checksum = parallel_blake3(&self.rows);
        self.rows.extend_from_slice(checksum.as_bytes());
        self.rows
    }

    // Community releases are normally in strictly increasing ID order. Stream
    // that case into the string pool; the importer handles rejected or unordered rows.
    fn sorted_text(bytes: &[u8], limits: &listfile::Limits, source: u64) -> Option<Vec<u8>> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut builder = Self::new(source);
        let mut previous = 0;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (id, path) = listfile::text_entry(line)?;
            let name = path.trim();
            if id <= previous
                || name.is_empty()
                || path.len() > limits.path_bytes
                || name.contains('\0')
                || builder.paths.len() >= limits.entries
            {
                return None;
            }
            builder.push(id, name)?;
            previous = id;
        }
        (previous != 0).then(|| builder.finish())
    }
}

/// Search a text listfile, using a content-validated index when its cache is available.
pub fn search_listfile(
    cache_dir: Option<&Path>,
    source: &Path,
    format: listfile::Format,
    query: &listfile::Query,
) -> Result<listfile::Matches> {
    let limits = listfile::Limits::default();
    let cache = cache_dir.and_then(|dir| index_path(dir, source, "search-v5"));
    if let Some(path) = &cache
        && format != listfile::Format::WowexportBinary
        && let Ok(meta) = fs::metadata(source)
        && let Ok(size) = usize::try_from(meta.len())
        && let Some((_source, digest)) = verified_source(source, limits.bytes)
        && let Some(map) = cached_open_index(
            path,
            digest,
            size.min(limits.bytes)
                .saturating_mul(16)
                .saturating_add(60 + FILTER_BYTES + BIGRAM_BYTES),
        )
        && let Some(index) = SearchIndex::open(&map, digest)
        && let Some(matches) = index.search(query)
    {
        return Ok(matches);
    }
    let bytes = lychee_core::read_bounded(source, limits.bytes)?;
    let Some(path) = cache.filter(|_| format != listfile::Format::WowexportBinary) else {
        return Ok(listfile::Listfile::parse_text(format, &bytes, &limits)?.search(query));
    };
    let digest = source_fingerprint_bytes(&bytes);
    if let Some(encoded) = SearchIndexBuilder::sorted_text(&bytes, &limits, digest)
        && let Some(matches) =
            SearchIndex::open(&encoded, digest).and_then(|index| index.search(query))
    {
        cache_index(&path, &encoded);
        return Ok(matches);
    }
    let list = listfile::Listfile::parse_text(format, &bytes, &limits)?;
    let matches = list.search(query);
    let rows = list.search(&listfile::Query {
        limit: usize::MAX,
        ..Default::default()
    });
    drop(list);
    let mut builder = SearchIndexBuilder::new(digest);
    for row in rows.entries {
        if builder.push(row.id, &row.path).is_none() {
            return Ok(matches);
        }
    }
    cache_index(&path, &builder.finish());
    Ok(matches)
}

/// Search a `wow.export` binary listfile directory using a cached `LYCLST05` index when available.
pub fn search_listfile_binary(
    cache_dir: Option<&Path>,
    dir_path: &Path,
    query: &listfile::Query,
) -> Result<listfile::Matches> {
    let limits = listfile::Limits::default();
    let mut total_size = 0usize;
    let mut digest_hasher = blake3::Hasher::new();
    let mut all_verified = true;
    for name in listfile::Listfile::binary_components() {
        let comp = dir_path.join(name);
        if let Ok(meta) = fs::metadata(&comp)
            && let Ok(sz) = usize::try_from(meta.len())
            && let Some((_, d)) = verified_source(&comp, limits.bytes.saturating_sub(total_size))
        {
            total_size = total_size.saturating_add(sz);
            digest_hasher.update(name.as_bytes());
            digest_hasher.update(&d.to_le_bytes());
        } else {
            all_verified = false;
            break;
        }
    }
    let digest = u64::from_le_bytes(digest_hasher.finalize().as_bytes()[..8].try_into().unwrap());
    let cache = cache_dir.and_then(|dir| index_path(dir, dir_path, "search-bin-v5"));
    if all_verified
        && let Some(path) = &cache
        && let Some(map) = cached_open_index(
            path,
            digest,
            total_size
                .min(limits.bytes)
                .saturating_mul(16)
                .saturating_add(60 + FILTER_BYTES + BIGRAM_BYTES),
        )
        && let Some(index) = SearchIndex::open(&map, digest)
        && let Some(matches) = index.search(query)
    {
        return Ok(matches);
    }

    let mut remaining = limits.bytes;
    let mut components = BTreeMap::new();
    let mut built_hasher = blake3::Hasher::new();
    for name in listfile::Listfile::binary_components() {
        let bytes = lychee_core::read_bounded(&dir_path.join(name), remaining)?;
        remaining -= bytes.len();
        built_hasher.update(name.as_bytes());
        built_hasher.update(&source_fingerprint_bytes(&bytes).to_le_bytes());
        components.insert(name.to_owned(), bytes);
    }
    let built_digest =
        u64::from_le_bytes(built_hasher.finalize().as_bytes()[..8].try_into().unwrap());
    let borrowed = components
        .iter()
        .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
        .collect();
    let list = listfile::Listfile::parse_binary(&borrowed, &limits)?;
    let matches = list.search(query);
    if let Some(path) = cache {
        let rows = list.search(&listfile::Query {
            limit: usize::MAX,
            ..Default::default()
        });
        drop(list);
        let mut builder = SearchIndexBuilder::new(built_digest);
        for row in rows.entries {
            if builder.push(row.id, &row.path).is_none() {
                return Ok(matches);
            }
        }
        cache_index(&path, &builder.finish());
    }
    Ok(matches)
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
    let map = db2_file_id_map(cache_dir)
        .await
        .map_err(TableLookupError::Listfile)?;
    lookup_db2_file_id(&map, table_name)
}

/// Resolve a table using the listfile snapshot shared by one command.
pub fn lookup_db2_file_id(
    map: &BTreeMap<String, u32>,
    table_name: &str,
) -> std::result::Result<u32, TableLookupError> {
    let key = table_name
        .trim()
        .trim_end_matches(".db2")
        .trim_end_matches(".DB2")
        .to_ascii_lowercase();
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

// For assets, offsets point into the original CSV: a hash collision is checked
// against the actual path and duplicate paths keep their first source occurrence.
fn indexed_casc_id(cache_dir: &Path, source: &Path, target: &str) -> Option<Option<u32>> {
    let path = index_path(cache_dir, source, "casc-path-v5")?;
    let limit = listfile::Limits::default().bytes;
    let meta = fs::metadata(source).ok()?;
    let size = usize::try_from(meta.len()).ok()?;
    let key = fingerprint(target.as_bytes());
    if let Some((file, digest)) = verified_source(source, limit)
        && let Some(map) = cached_open_index(
            &path,
            digest,
            size.min(limit).saturating_mul(4).saturating_add(48),
        )
        && let Some(payload) = map.get(..map.len().saturating_sub(32))
        && let Some(body) = payload
            .strip_prefix(b"LYCPTH05")
            .and_then(|b| b.strip_prefix(digest.to_le_bytes().as_slice()))
        && let (rows, []) = body.as_chunks::<12>()
    {
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        for posting in postings(rows, key) {
            reader
                .seek(SeekFrom::Start(u64::from(word(posting, 8)?)))
                .ok()?;
            line.clear();
            reader.read_line(&mut line).ok()?;
            let (id, name) = listfile_entry(&line)?;
            if name == target {
                return Some(Some(id));
            }
        }
        return Some(None);
    }
    let bytes = lychee_core::read_bounded(source, limit).ok()?;
    let digest = source_fingerprint_bytes(&bytes);
    let text = std::str::from_utf8(&bytes).ok()?;
    let mut entries = Vec::new();
    let mut found = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if let Some((id, name)) = listfile_entry(line) {
            if found.is_none() && name == target {
                found = Some(id);
            }
            entries.push((fingerprint(name.as_bytes()), u32::try_from(offset).ok()?));
        }
        offset += line.len();
    }
    let mut index = b"LYCPTH05".to_vec();
    index.extend_from_slice(&digest.to_le_bytes());
    write_postings(&mut index, &mut entries);
    let checksum = parallel_blake3(&index);
    index.extend_from_slice(checksum.as_bytes());
    cache_index(&path, &index);
    Some(found)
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
    lookup_cached_casc_path(cache_dir, &csv_path, &target)
}

/// Look up a virtual path in an existing local listfile without fetching a listfile.
pub fn lookup_cached_casc_path(cache_dir: &Path, csv_path: &Path, casc_path: &str) -> Result<u32> {
    let target = normalize_casc_path(casc_path);
    if let Some(id) = indexed_casc_id(cache_dir, csv_path, &target) {
        return id.ok_or_else(|| Error::Missing(format!("CASC path in listfile: {casc_path:?}")));
    }
    let file = File::open(csv_path)?;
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
    if lychee_core::is_offline() {
        return Err(Error::Missing(
            "offline cache entry (LYCHEEDEV_OFFLINE)".into(),
        ));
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

    let (root, info) = Local::read_build_info(client_root, product)?;
    let dir = cache_dir.join("globalstrings");
    let path = dir.join(format!("{}.txt", info.build_key_hex()));
    if let Ok(text) = fs::read_to_string(&path)
        && !text.is_empty()
        && text.lines().all(lua_identifier)
    {
        return Ok(text.lines().map(str::to_owned).collect());
    }
    let local = Local::from_build_info(root, info)?;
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
    if !lychee_core::is_read_only_mode() {
        fs::create_dir_all(&dir)?;
        replace_output(&path, |writer| {
            names.iter().try_for_each(|name| writeln!(writer, "{name}"))
        })?;
    }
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

    #[test]
    fn cached_listfile_preserves_search_and_source_order() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("custom.csv");
        let bytes =
            "8;Ä/ICON.BLP\n4;ä\\icon.blp\n5;B/icon.blp\n4;Ä/icon.blp\n0;bad\ninvalid\n".as_bytes();
        fs::write(&source, bytes).unwrap();
        let format = listfile::Format::CommunityCsv;
        let reference = listfile::Listfile::parse_text(format, bytes, &Default::default()).unwrap();
        for query in [
            listfile::Query::default(),
            listfile::Query {
                file_id: Some(4),
                ..Default::default()
            },
            listfile::Query {
                query: Some("/Ic".into()),
                extension: Some(".BLP".into()),
                limit: 2,
                ..Default::default()
            },
            listfile::Query {
                path: Some(" Ä\\iCON.bLP ".into()),
                limit: 0,
                ..Default::default()
            },
            listfile::Query {
                extension: Some("blp".into()),
                ..Default::default()
            },
        ] {
            assert_eq!(
                search_listfile(Some(dir.path()), &source, format, &query).unwrap(),
                reference.search(&query)
            );
        }
        assert_eq!(
            indexed_casc_id(dir.path(), &source, "Ä/icon.blp"),
            Some(Some(8))
        );
        assert_eq!(
            indexed_casc_id(dir.path(), &source, "Ä/icon.blp"),
            Some(Some(8))
        );
        let modified = fs::metadata(&source).unwrap().modified().unwrap();
        let changed = String::from_utf8(bytes.to_vec())
            .unwrap()
            .replace("8;", "9;");
        fs::write(&source, &changed).unwrap();
        File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            indexed_casc_id(dir.path(), &source, "Ä/icon.blp"),
            Some(Some(9))
        );
        let query = listfile::Query {
            file_id: Some(9),
            ..Default::default()
        };
        assert_eq!(
            search_listfile(Some(dir.path()), &source, format, &query)
                .unwrap()
                .entries[0]
                .id,
            9
        );
    }

    #[test]
    fn substring_groups_match_the_importer_across_boundaries() {
        use std::fmt::Write;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("groups.csv");
        let mut csv = String::new();
        for id in 1..=800 {
            let stem = if id % 256 <= 1 { "界Élan" } else { "Spell" };
            writeln!(csv, "{id};Icons\\{stem}_{id:06}.blp").unwrap();
        }
        fs::write(&source, &csv).unwrap();
        let format = listfile::Format::CommunityCsv;
        let reference =
            listfile::Listfile::parse_text(format, csv.as_bytes(), &Default::default()).unwrap();
        for needle in [
            "界é",
            "éLAN_00025",
            "s/",
            "spell_000799",
            "no match",
            "P\0icons",
        ] {
            for limit in [0, 1, 12] {
                let q = listfile::Query {
                    query: Some(needle.to_owned()),
                    limit,
                    ..Default::default()
                };
                assert_eq!(
                    search_listfile(Some(dir.path()), &source, format, &q).unwrap(),
                    reference.search(&q)
                );
            }
        }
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
