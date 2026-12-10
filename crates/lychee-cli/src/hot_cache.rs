//! In-process bounded LRU caches shared across daemon-served CLI invocations.
//!
//! Every cached disk artifact is keyed by its canonical path plus `(len, modified_unix_nanos)`
//! so external file replacements invalidate immediately. `invalidate_all()` drops all open
//! file handles and memory mappings before `cache clean` / `cache prune` deletes files.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::UNIX_EPOCH,
};

use lychee_data::{
    casc::{BuildInfo, Data},
    dbd,
};
use lychee_source::index::SnapshotFile;

const MAX_SNAPSHOTS: usize = 4;
const MAX_CASC_DATASETS: usize = 3;
const MAX_DBDS: usize = 128;
const MAX_DESCRIBE_ENTRIES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct FileStamp {
    path: PathBuf,
    len: u64,
    mtime_nanos: u128,
}

impl FileStamp {
    pub(crate) fn read(path: &Path) -> Option<Self> {
        let canonical = path.canonicalize().ok()?;
        let meta = fs::metadata(&canonical).ok()?;
        let mtime_nanos = meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(Self {
            path: canonical,
            len: meta.len(),
            mtime_nanos,
        })
    }

    fn matches(&self, path: &Path) -> bool {
        Self::read(path).as_ref() == Some(self)
    }
}

struct Lru<K, V> {
    cap: usize,
    entries: VecDeque<(K, V)>,
}

impl<K: PartialEq, V: Clone> Lru<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            entries: VecDeque::with_capacity(cap),
        }
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, v) = self.entries.remove(pos)?;
        let out = v.clone();
        self.entries.push_front((k, v));
        Some(out)
    }

    fn insert(&mut self, key: K, value: V) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= self.cap {
            self.entries.pop_back();
        }
        self.entries.push_front((key, value));
    }

    fn clear(&mut self) {
        self.entries.clear();
    }
}

static SNAPSHOTS: OnceLock<Mutex<Lru<FileStamp, Arc<SnapshotFile>>>> = OnceLock::new();

fn snapshots() -> &'static Mutex<Lru<FileStamp, Arc<SnapshotFile>>> {
    SNAPSHOTS.get_or_init(|| Mutex::new(Lru::new(MAX_SNAPSHOTS)))
}

pub(crate) fn open_snapshot_cached(path: &Path) -> lychee_source::Result<Arc<SnapshotFile>> {
    if let Some(stamp) = FileStamp::read(path) {
        if let Some(hit) = snapshots()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&stamp)
        {
            return Ok(hit);
        }
        let opened = Arc::new(SnapshotFile::open(path)?);
        if stamp.matches(path) {
            snapshots()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(stamp, Arc::clone(&opened));
        }
        return Ok(opened);
    }
    Ok(Arc::new(SnapshotFile::open(path)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CascCacheKey {
    pub(crate) build_info_stamp: FileStamp,
    pub(crate) idx_fingerprint: [u8; 32],
    pub(crate) tact_product: String,
    pub(crate) keys_digest: Option<[u8; 32]>,
    pub(crate) cache_dir: PathBuf,
}

/// Fingerprint the latest `.idx` generation per CASC bucket (bucket, generation, len, mtime).
pub(crate) fn local_idx_fingerprint(root: &Path) -> Option<[u8; 32]> {
    let dir = root.join("Data/data");
    let mut latest = std::collections::BTreeMap::<u8, (u32, u64, u128)>::new();
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".idx")) else {
            continue;
        };
        if stem.len() != 10 || !stem.is_ascii() {
            continue;
        }
        let Ok(bucket) = u8::from_str_radix(&stem[..2], 16) else {
            continue;
        };
        let Ok(generation) = u32::from_str_radix(&stem[2..], 16) else {
            continue;
        };
        if bucket < 16 && latest.get(&bucket).is_none_or(|(g, _, _)| generation > *g) {
            let meta = entry.metadata().ok()?;
            let mtime = meta
                .modified()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_nanos();
            latest.insert(bucket, (generation, meta.len(), mtime));
        }
    }
    if latest.is_empty() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    for (bucket, (gen_num, len, mtime)) in latest {
        hasher.update(&[bucket]);
        hasher.update(&gen_num.to_le_bytes());
        hasher.update(&len.to_le_bytes());
        hasher.update(&mtime.to_le_bytes());
    }
    Some(*hasher.finalize().as_bytes())
}

type CascEntry = (
    Arc<Data<crate::data::SharedStorage>>,
    BuildInfo,
    Option<PathBuf>,
);

static CASC_DATA: OnceLock<Mutex<Lru<CascCacheKey, CascEntry>>> = OnceLock::new();

fn casc_data() -> &'static Mutex<Lru<CascCacheKey, CascEntry>> {
    CASC_DATA.get_or_init(|| Mutex::new(Lru::new(MAX_CASC_DATASETS)))
}

pub(crate) fn get_casc_data(key: &CascCacheKey) -> Option<CascEntry> {
    casc_data()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
}

pub(crate) fn put_casc_data(key: CascCacheKey, entry: CascEntry) {
    casc_data()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, entry);
}

static DBDS: OnceLock<Mutex<Lru<FileStamp, Arc<dbd::Document>>>> = OnceLock::new();

fn dbds() -> &'static Mutex<Lru<FileStamp, Arc<dbd::Document>>> {
    DBDS.get_or_init(|| Mutex::new(Lru::new(MAX_DBDS)))
}

pub(crate) fn get_dbd(stamp: &FileStamp) -> Option<Arc<dbd::Document>> {
    dbds().lock().unwrap_or_else(|e| e.into_inner()).get(stamp)
}

pub(crate) fn put_dbd(path: &Path, before: Option<FileStamp>, doc: Arc<dbd::Document>) {
    if let Some(stamp) = before.filter(|stamp| stamp.matches(path)) {
        dbds()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(stamp, doc);
    }
}

type Db2IdMapEntry = (FileStamp, Arc<BTreeMap<String, u32>>);
static DB2_ID_MAP: OnceLock<Mutex<Option<Db2IdMapEntry>>> = OnceLock::new();

pub(crate) fn get_db2_id_map(stamp: &FileStamp) -> Option<Arc<BTreeMap<String, u32>>> {
    let guard = DB2_ID_MAP
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .filter(|(s, _)| s == stamp)
        .map(|(_, map)| Arc::clone(map))
}

pub(crate) fn put_db2_id_map(
    csv_path: &Path,
    before: Option<FileStamp>,
    map: Arc<BTreeMap<String, u32>>,
) {
    if let Some(stamp) = before.filter(|stamp| stamp.matches(csv_path)) {
        *DB2_ID_MAP
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((stamp, map));
    }
}

static DESCRIBE_CATALOG_JSON: OnceLock<Vec<u8>> = OnceLock::new();
static PRODUCTS_CATALOG_JSON: OnceLock<Vec<u8>> = OnceLock::new();
type DescribeDetailMap = HashMap<(String, bool), Arc<Vec<u8>>>;
static DESCRIBE_DETAIL_JSON: OnceLock<Mutex<DescribeDetailMap>> = OnceLock::new();

pub(crate) fn describe_catalog_json(build: impl FnOnce() -> Vec<u8>) -> &'static [u8] {
    DESCRIBE_CATALOG_JSON.get_or_init(build).as_slice()
}

pub(crate) fn products_catalog_json(build: impl FnOnce() -> Vec<u8>) -> &'static [u8] {
    PRODUCTS_CATALOG_JSON.get_or_init(build).as_slice()
}

pub(crate) fn describe_detail_json(
    path: &str,
    full: bool,
    build: impl FnOnce() -> Vec<u8>,
) -> Arc<Vec<u8>> {
    let map = DESCRIBE_DETAIL_JSON.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (path.to_owned(), full);
    if let Some(hit) = map.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Arc::clone(hit);
    }
    let bytes = Arc::new(build());
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_DESCRIBE_ENTRIES {
        guard.clear();
    }
    guard.insert(key, Arc::clone(&bytes));
    bytes
}

static DISCOVERED_WOW_ROOT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

pub(crate) fn cached_wow_root(
    env_val: Option<&str>,
    compute: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    // Explicit paths need only an ancestor walk in this request's working directory.
    if env_val.is_some() {
        return compute();
    }
    let slot = DISCOVERED_WOW_ROOT.get_or_init(|| Mutex::new(None));
    {
        let guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached_root) = guard.as_ref()
            && cached_root.join(".build.info").is_file()
        {
            return Some(cached_root.clone());
        }
    }
    let found = compute();
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone_from(&found);
    found
}

/// Drop all cached file handles and mmaps before cache deletion/pruning.
pub(crate) fn invalidate_all() {
    lychee_data::remote::clear_in_process_caches();
    snapshots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    casc_data()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    dbds().lock().unwrap_or_else(|e| e.into_inner()).clear();
    if let Some(slot) = DB2_ID_MAP.get() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    if let Some(slot) = DISCOVERED_WOW_ROOT.get() {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbd_replacement_during_parse_is_not_cached_as_the_new_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Actor.dbd");
        fs::write(&path, "COLUMNS\nuint ID\n\nBUILD 1.2.3.4\n$id$ID<u8>\n").unwrap();
        let before = FileStamp::read(&path).unwrap();
        assert!(get_dbd(&before).is_none());
        let parsed = Arc::new(dbd::parse(&fs::read_to_string(&path).unwrap()).unwrap());
        fs::write(&path, "COLUMNS\nuint ID\n\nBUILD 1.2.3.40\n$id$ID<u16>\n").unwrap();
        put_dbd(&path, Some(before), parsed);
        let after = FileStamp::read(&path).unwrap();
        assert!(get_dbd(&after).is_none());
        let fresh = Arc::new(dbd::parse(&fs::read_to_string(&path).unwrap()).unwrap());
        put_dbd(&path, Some(after.clone()), Arc::clone(&fresh));
        assert!(Arc::ptr_eq(&get_dbd(&after).unwrap(), &fresh));
    }

    #[test]
    fn listfile_replacement_during_parse_is_not_cached_as_the_new_map() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("listfile.csv");
        fs::write(&path, b"1;dbfilesclient/actor.db2").unwrap();
        let before = FileStamp::read(&path).unwrap();
        assert!(get_db2_id_map(&before).is_none());
        let parsed = Arc::new(BTreeMap::from([("actor".to_owned(), 1)]));
        fs::write(&path, b"99;dbfilesclient/actor.db2").unwrap();
        put_db2_id_map(&path, Some(before), parsed);
        let after = FileStamp::read(&path).unwrap();
        assert!(get_db2_id_map(&after).is_none());
        let fresh = Arc::new(BTreeMap::from([("actor".to_owned(), 99)]));
        put_db2_id_map(&path, Some(after.clone()), Arc::clone(&fresh));
        assert!(Arc::ptr_eq(&get_db2_id_map(&after).unwrap(), &fresh));
    }

    #[test]
    fn discovery_retries_after_a_missing_installation_appears() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        let key = path.to_str();
        let discover = || path.join(".build.info").is_file().then(|| path.to_owned());
        assert_eq!(cached_wow_root(key, discover), None);
        fs::write(path.join(".build.info"), b"build").unwrap();
        assert_eq!(cached_wow_root(key, discover).as_deref(), Some(path));
    }
}
