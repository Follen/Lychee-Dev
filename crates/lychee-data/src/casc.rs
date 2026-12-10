//! Installed CASC storage and common encoding/root resolution.

use crate::binary::{Cursor, array, hex, hex_string, product, range, u16, u32};
use crate::{Error, Result, blte, tact::Keyset};
use bytes::Bytes;
use md5::{Digest, Md5};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fmt,
    fs::{self, File},
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex},
};

const CASC_CACHE_DIR: &str = "lycheedev-casc-v2";
const CASC_TABLE_CACHE_MIN_BYTES: usize = 1 << 20;
const LYCENC_MAGIC: &[u8; 8] = b"LYCENC01";
const LYCROOT_MAGIC: &[u8; 8] = b"LYCROOT2";

fn casc_cache_disabled() -> bool {
    env::var("LYCHEEDEV_NO_CASC_CACHE")
        .ok()
        .is_some_and(|v| v.trim() == "1")
}

fn casc_cache_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    #[cfg(not(windows))]
    let base = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cache"))
        })?;
    let dir = base.join(CASC_CACHE_DIR);
    if dir.exists() {
        lychee_core::reject_symlink_or_reparse(&dir).ok()?;
    } else if lychee_core::is_read_only_mode() {
        return None;
    } else {
        fs::create_dir_all(&dir).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        lychee_core::reject_symlink_or_reparse(&dir).ok()?;
    }
    Some(dir)
}

fn parallel_blake3(bytes: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    if bytes.len() >= (256 << 10) {
        hasher.update_rayon(bytes);
    } else {
        hasher.update(bytes);
    }
    hasher.finalize()
}

fn reject_if_existing(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => lychee_core::reject_symlink_or_reparse(path).map(|_| ()),
    }
}

fn open_archive_read(path: &Path) -> std::io::Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Include FILE_SHARE_WRITE so pooled read handles never block Battle.net/WoW updates.
        opts.share_mode(1 | 2 | 4);
    }
    opts.open(path)
}

fn open_shared_read(path: &Path) -> std::io::Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1 | 4);
    }
    opts.open(path)
}

fn map_readonly_file(file: &File) -> std::io::Result<memmap2::Mmap> {
    // SAFETY: Caller maps immutable local CASC files or atomically replaced cache files.
    unsafe { memmap2::Mmap::map(file) }
}

/// A 128-bit CASC content key or encoding key.
pub type Key = [u8; 16];

/// Recognized World of Warcraft CASC root locale identifiers and bitmasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Locale {
    #[serde(rename = "enUS")]
    EnUs,
    #[serde(rename = "koKR")]
    KoKr,
    #[serde(rename = "frFR")]
    FrFr,
    #[serde(rename = "deDE")]
    DeDe,
    #[serde(rename = "zhCN")]
    ZhCn,
    #[serde(rename = "esES")]
    EsEs,
    #[serde(rename = "zhTW")]
    ZhTw,
    #[serde(rename = "enGB")]
    EnGb,
    #[serde(rename = "esMX")]
    EsMx,
    #[serde(rename = "ruRU")]
    RuRu,
    #[serde(rename = "ptBR")]
    PtBr,
    #[serde(rename = "itIT")]
    ItIt,
    #[serde(rename = "ptPT")]
    PtPt,
}

impl Locale {
    /// Locale-neutral bitmask matching all locales in CASC root blocks.
    pub const ALL_MASK: u32 = 0xFFFF_FFFF;

    /// Blizzard CASC root bitmask flag for this locale.
    pub const fn mask(self) -> u32 {
        match self {
            Self::EnUs => 0x0000_0002,
            Self::KoKr => 0x0000_0004,
            Self::FrFr => 0x0000_0010,
            Self::DeDe => 0x0000_0020,
            Self::ZhCn => 0x0000_0040,
            Self::EsEs => 0x0000_0080,
            Self::ZhTw => 0x0000_0100,
            Self::EnGb => 0x0000_0200,
            Self::EsMx => 0x0000_1000,
            Self::RuRu => 0x0000_2000,
            Self::PtBr => 0x0000_4000,
            Self::ItIt => 0x0000_8000,
            Self::PtPt => 0x0001_0000,
        }
    }

    /// Canonical WoW locale code such as `zhCN` or `enUS`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EnUs => "enUS",
            Self::KoKr => "koKR",
            Self::FrFr => "frFR",
            Self::DeDe => "deDE",
            Self::ZhCn => "zhCN",
            Self::EsEs => "esES",
            Self::ZhTw => "zhTW",
            Self::EnGb => "enGB",
            Self::EsMx => "esMX",
            Self::RuRu => "ruRU",
            Self::PtBr => "ptBR",
            Self::ItIt => "itIT",
            Self::PtPt => "ptPT",
        }
    }

    /// Parse a locale code case-insensitively (e.g. `zhCN`, `enus`, `zh-CN`).
    pub fn parse(text: &str) -> Result<Self> {
        let normalized: String = text
            .trim()
            .chars()
            .filter(|c| *c != '-' && *c != '_')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "enus" => Ok(Self::EnUs),
            "kokr" => Ok(Self::KoKr),
            "frfr" => Ok(Self::FrFr),
            "dede" => Ok(Self::DeDe),
            "zhcn" => Ok(Self::ZhCn),
            "eses" => Ok(Self::EsEs),
            "zhtw" => Ok(Self::ZhTw),
            "engb" => Ok(Self::EnGb),
            "esmx" => Ok(Self::EsMx),
            "ruru" => Ok(Self::RuRu),
            "ptbr" => Ok(Self::PtBr),
            "itit" => Ok(Self::ItIt),
            "ptpt" => Ok(Self::PtPt),
            _ => Err(Error::Invalid("CASC locale")),
        }
    }

    /// Canonical default locale for a Blizzard region code.
    pub fn from_region(region: &str) -> Option<Self> {
        match region.trim().to_ascii_lowercase().as_str() {
            "cn" => Some(Self::ZhCn),
            "us" | "eu" => Some(Self::EnUs),
            "tw" => Some(Self::ZhTw),
            "kr" => Some(Self::KoKr),
            _ => None,
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Locale {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Read immutable encoded BLTE objects by their full encoding key.
pub trait ByteSource: Send + Sync {
    fn read_encoded(
        &self,
        key: Key,
        max_bytes: usize,
    ) -> impl Future<Output = Result<Bytes>> + Send;

    /// Default locale advertised by the underlying installation or CDN route.
    fn default_locale(&self) -> Option<Locale> {
        None
    }
}

/// Active build and CDN identity, as observed in an installed or regional manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BuildInfo {
    pub product: String,
    pub region: String,
    pub version: String,
    #[serde(with = "crate::binary::hex_key")]
    #[schemars(with = "String")]
    pub build_key: Key,
    #[serde(with = "crate::binary::hex_key")]
    #[schemars(with = "String")]
    pub cdn_key: Key,
    pub cdn_path: String,
    pub cdn_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_locale: Option<Locale>,
}

impl BuildInfo {
    /// Lowercase 32-character hexadecimal representation of `build_key`.
    pub fn build_key_hex(&self) -> String {
        hex_string(&self.build_key)
    }

    /// Lowercase 32-character hexadecimal representation of `cdn_key`.
    pub fn cdn_key_hex(&self) -> String {
        hex_string(&self.cdn_key)
    }
}

/// A build configuration pinned by its content digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BuildConfig {
    pub encoding_content: Key,
    pub encoding_key: Key,
    pub encoding_bytes: usize,
    pub root: Key,
}

impl BuildConfig {
    /// Parse the encoding and root references in a build config.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let file = config_fields(bytes)?;
        let entry = |name| {
            file.get(name)
                .copied()
                .ok_or_else(|| Error::Missing(format!("build config {name}")))
        };
        let mut encoding = entry("encoding")?.split_whitespace();
        let part = |value: Option<&str>| {
            value
                .ok_or(Error::Invalid("build encoding entry"))
                .and_then(hex)
        };
        let encoding_content = part(encoding.next())?;
        let encoding_key = part(encoding.next())?;
        let encoding_bytes = entry("encoding-size")?
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or(Error::Invalid("build encoding size"))?;
        Ok(Self {
            encoding_content,
            encoding_key,
            encoding_bytes,
            root: hex(entry("root")?)?,
        })
    }
}

pub(crate) fn config_fields(bytes: &[u8]) -> Result<BTreeMap<&str, &str>> {
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| Error::Invalid("CASC config text"))?
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect())
}

pub(crate) fn checked_config(bytes: &[u8], key: Key) -> Result<()> {
    if Md5::digest(bytes)[..] != key {
        return Err(Error::Invalid("CASC config content checksum"));
    }
    Ok(())
}

/// Local read-only CASC handle, scoped to the requested active product.
#[derive(Debug)]
pub struct Local {
    root: PathBuf,
    info: BuildInfo,
    indices: BTreeMap<u8, Index>,
    open_archives: Mutex<Vec<(u64, Arc<File>, u64)>>,
}

#[derive(Debug)]
struct Index {
    bytes: Vec<u8>,
    segment_bits: u8,
}

impl Local {
    /// Read the active product identity and installation root from the manifest.
    pub fn read_build_info(path: &Path, product: &str) -> Result<(PathBuf, BuildInfo)> {
        let root = path
            .ancestors()
            .find(|path| path.join(".build.info").is_file())
            .ok_or_else(|| Error::Missing("installation .build.info".into()))?
            .canonicalize()?;
        let info = parse_build_info(&fs::read_to_string(root.join(".build.info"))?, product)?;
        Ok((root, info))
    }

    /// Open the latest local index generation for each installed bucket.
    pub fn open(path: &Path, product: &str) -> Result<Self> {
        let (root, info) = Self::read_build_info(path, product)?;
        Self::from_build_info(root, info)
    }

    pub(crate) fn from_build_info(root: PathBuf, info: BuildInfo) -> Result<Self> {
        let dir = root.join("Data/data");
        let mut files = BTreeMap::<u8, (u32, PathBuf)>::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().and_then(|name| name.strip_suffix(".idx")) else {
                continue;
            };
            if name.len() != 10 || !name.is_ascii() {
                continue;
            }
            let Ok(bucket) = u8::from_str_radix(&name[..2], 16) else {
                continue;
            };
            let Ok(generation) = u32::from_str_radix(&name[2..], 16) else {
                continue;
            };
            if bucket < 16
                && files
                    .get(&bucket)
                    .is_none_or(|(last, _)| generation > *last)
            {
                files.insert(bucket, (generation, entry.path()));
            }
        }
        if files.is_empty() {
            return Err(Error::Missing("local CASC index files".into()));
        }
        let indices = files
            .into_par_iter()
            .map(|(bucket, (_, path))| {
                if fs::metadata(&path)?.len() > 64 << 20 {
                    return Err(Error::Limit("local CASC index"));
                }
                Ok((bucket, Index::parse(fs::read(path)?, bucket)?))
            })
            .collect::<Vec<Result<_>>>()
            .into_iter()
            .collect::<Result<_>>()?;
        Ok(Self {
            root,
            info,
            indices,
            open_archives: Mutex::new(Vec::new()),
        })
    }

    /// Selected product identity.
    pub fn info(&self) -> &BuildInfo {
        &self.info
    }

    /// Resolved installation root to pass to output path validation.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Read and authenticate the selected build configuration.
    pub fn build_config(&self) -> Result<BuildConfig> {
        BuildConfig::parse(&self.config(self.info.build_key)?)
    }

    /// Read and authenticate the selected CDN configuration.
    pub fn cdn_config(&self) -> Result<Bytes> {
        self.config(self.info.cdn_key)
    }

    fn config(&self, key: Key) -> Result<Bytes> {
        let hex = hex_string(&key);
        let path = self
            .root
            .join("Data/config")
            .join(&hex[..2])
            .join(&hex[2..4])
            .join(hex);
        if fs::metadata(&path)?.len() > 4 << 20 {
            return Err(Error::Limit("CASC config"));
        }
        let bytes = fs::read(path)?;
        checked_config(&bytes, key)?;
        Ok(Bytes::from(bytes))
    }

    /// Read a local BLTE span with a positioned read and without copying the preamble.
    pub fn read_local(&self, key: Key, max_bytes: usize) -> Result<Bytes> {
        let bucket = key[..9].iter().fold(0, |acc, b| acc ^ b);
        let bucket = (bucket >> 4) ^ (bucket & 15);
        let index = self
            .indices
            .get(&bucket)
            .ok_or_else(|| Error::Missing(format!("local CASC bucket {bucket}")))?;
        let entries = index.bytes.as_chunks::<18>().0;
        let start = entries.partition_point(|e| e[..9] < key[..9]);
        let mut last_error = None;
        let mut unfetched = None;
        for entry in entries[start..].iter().take_while(|e| e[..9] == key[..9]) {
            let loc = u64::from_be_bytes([
                0, 0, 0, entry[9], entry[10], entry[11], entry[12], entry[13],
            ]);
            let segment = 1_u64 << index.segment_bits;
            let (archive, offset) = (loc >> index.segment_bits, loc & (segment - 1));
            let size = u32(entry, 14)? as usize;
            if size < 38 || archive > 4095 || size as u64 > segment - offset {
                return Err(Error::Invalid("local CASC archive span"));
            }
            if size - 30 > max_bytes {
                return Err(Error::Limit("encoded CASC object"));
            }
            match self.read_span(archive, offset, size, key) {
                Ok(bytes) => return Ok(bytes),
                Err(error @ Error::Missing(_)) => {
                    if unfetched.is_none() {
                        unfetched = Some(error);
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(unfetched
            .or(last_error)
            .unwrap_or_else(|| Error::Missing(format!("local encoding key {}", hex_string(&key)))))
    }

    fn open_archive(&self, archive: u64) -> Result<(Arc<File>, u64)> {
        #[cfg(any(windows, unix))]
        {
            if let Ok(guard) = self.open_archives.lock()
                && let Some((_, file, len)) = guard.iter().find(|(id, _, _)| *id == archive)
            {
                return Ok((Arc::clone(file), *len));
            }
        }
        let file = open_archive_read(
            &self
                .root
                .join("Data/data")
                .join(format!("data.{archive:03}")),
        )?;
        let len = file.metadata()?.len();
        let shared = Arc::new(file);
        #[cfg(any(windows, unix))]
        if let Ok(mut guard) = self.open_archives.lock()
            && !guard.iter().any(|(id, _, _)| *id == archive)
        {
            if guard.len() >= 16 {
                guard.remove(0);
            }
            guard.push((archive, Arc::clone(&shared), len));
        }
        Ok((shared, len))
    }

    fn read_span(&self, archive: u64, offset: u64, size: usize, key: Key) -> Result<Bytes> {
        let (file, len) = self.open_archive(archive)?;
        if size as u64 > len.saturating_sub(offset) {
            return Err(Error::Invalid("local CASC archive extent"));
        }
        let mut bytes = vec![0; size - 30];
        read_exact_at(&file, &mut bytes, offset + 30)?;
        blte::check_complete(&bytes, key)?;
        Ok(Bytes::from(bytes))
    }
}

impl ByteSource for Local {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> Result<Bytes> {
        self.read_local(key, max_bytes)
    }

    fn default_locale(&self) -> Option<Locale> {
        self.info.default_locale
    }
}

fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buffer.is_empty() {
        #[cfg(windows)]
        let result = std::os::windows::fs::FileExt::seek_read(file, buffer, offset);
        #[cfg(unix)]
        let result = std::os::unix::fs::FileExt::read_at(file, buffer, offset);
        #[cfg(not(any(windows, unix)))]
        let result = {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = file.try_clone()?;
            f.seek(SeekFrom::Start(offset))?;
            f.read(buffer)
        };
        match result {
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buffer = &mut buffer[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn parse_build_info(text: &str, product: &str) -> Result<BuildInfo> {
    let mut lines = text.lines();
    let header = lines.next().ok_or(Error::Invalid(".build.info header"))?;
    let names: Vec<_> = header
        .split('|')
        .map(|s| s.split('!').next().unwrap_or_default())
        .collect();
    let idx = |name| {
        names
            .iter()
            .position(|&key| key == name)
            .ok_or(Error::Invalid(".build.info column"))
    };
    let product_idx = idx("Product")?;
    let active_idx = idx("Active")?;
    for line in lines {
        let cells: Vec<_> = line.split('|').collect();
        let at = |index| {
            cells
                .get(index)
                .copied()
                .ok_or(Error::Invalid(".build.info row"))
        };
        if at(product_idx)? != product || at(active_idx)? != "1" {
            continue;
        }
        let get = |name| at(idx(name)?);
        let region = get("Branch")?.to_owned();
        let tags = idx("Tags").ok().and_then(|i| at(i).ok()).unwrap_or("");
        let default_locale = default_locale_from_build_info(&region, tags);
        return Ok(BuildInfo {
            product: product.to_owned(),
            region,
            version: get("Version")?.to_owned(),
            build_key: hex(get("Build Key")?)?,
            cdn_key: hex(get("CDN Key")?)?,
            cdn_path: get("CDN Path")?.to_owned(),
            cdn_hosts: get("CDN Hosts")?
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            default_locale,
        });
    }
    Err(Error::Missing(format!("active CASC product {product}")))
}

fn default_locale_from_build_info(region: &str, tags: &str) -> Option<Locale> {
    let mut text_locales = Vec::new();
    for segment in tags.split(':') {
        let tokens: Vec<_> = segment.split_whitespace().collect();
        let has_text = tokens
            .iter()
            .any(|token| token.eq_ignore_ascii_case("text?") || token.eq_ignore_ascii_case("text"));
        if !has_text {
            continue;
        }
        for token in tokens {
            if let Ok(locale) = Locale::parse(token.trim_end_matches('?'))
                && !text_locales.contains(&locale)
            {
                text_locales.push(locale);
            }
        }
    }
    let regional = Locale::from_region(region);
    if let Some(preferred) = regional
        && text_locales.contains(&preferred)
    {
        return Some(preferred);
    }
    text_locales.into_iter().next().or(regional)
}

impl Index {
    fn validate_header(
        header: &[u8],
        bucket: u8,
        total_len: usize,
    ) -> Result<(u8, std::ops::Range<usize>)> {
        let meta = &header[8..24];
        if u32(header, 0)? != 16
            || u16(meta, 0)? != 7
            || meta[2] != bucket
            || meta[3..7] != [0, 4, 5, 9]
            || !(1..40).contains(&meta[7])
        {
            return Err(Error::Invalid("local CASC v7 index layout"));
        }
        if lookup3(meta, 0, 0)?.0 != u32(header, 4)? {
            return Err(Error::Invalid("local CASC index header checksum"));
        }
        let segment_bits = meta[7];
        let span = range(40, u32(header, 32)? as usize, total_len)?;
        if !span.len().is_multiple_of(18) {
            return Err(Error::Invalid("local CASC index directory"));
        }
        Ok((segment_bits, span))
    }

    fn parse(mut bytes: Vec<u8>, bucket: u8) -> Result<Self> {
        let header = bytes
            .get(..40)
            .ok_or(Error::Invalid("local CASC index header"))?;
        let (segment_bits, span) = Self::validate_header(header, bucket, bytes.len())?;
        let expected = u32(header, 36)?;
        let (entries, tail) = bytes[span.clone()].as_chunks::<18>();
        if !tail.is_empty() || entries.windows(2).any(|w| w[0][..9] > w[1][..9]) {
            return Err(Error::Invalid("local CASC index directory"));
        }
        let (mut primary, mut secondary, mut alternate) = (0, 0, 0);
        for entry in entries {
            (primary, secondary) = lookup3(entry, primary, secondary)?;
            alternate = lookup3(entry, alternate, 0)?.0;
        }
        if expected != primary && expected != alternate {
            return Err(Error::Invalid("local CASC index checksum"));
        }
        bytes.truncate(span.end);
        bytes.drain(..span.start);
        Ok(Self {
            bytes,
            segment_bits,
        })
    }
}

// Bob Jenkins' public-domain lookup3, used by the local v7 index guards.
fn lookup3(mut bytes: &[u8], primary: u32, secondary: u32) -> Result<(u32, u32)> {
    use std::num::Wrapping as W;
    let mut a = W(0xdeadbeef_u32) + W(bytes.len() as u32) + W(primary);
    let mut b = a;
    let mut c = a + W(secondary);
    while bytes.len() > 12 {
        a += W(u32(bytes, 0)?);
        b += W(u32(bytes, 4)?);
        c += W(u32(bytes, 8)?);
        macro_rules! mix {
            ($x:ident, $y:ident, $z:ident, $rotation:literal) => {{
                $x = ($x - $y) ^ W($y.0.rotate_left($rotation));
                $y += $z;
            }};
        }
        mix!(a, c, b, 4);
        mix!(b, a, c, 6);
        mix!(c, b, a, 8);
        mix!(a, c, b, 16);
        mix!(b, a, c, 19);
        mix!(c, b, a, 4);
        bytes = &bytes[12..];
    }
    if bytes.is_empty() {
        return Ok((c.0, b.0));
    }
    let mut tail = [0; 12];
    tail[..bytes.len()].copy_from_slice(bytes);
    a += W(u32(&tail, 0)?);
    b += W(u32(&tail, 4)?);
    c += W(u32(&tail, 8)?);
    macro_rules! finish {
        ($x:ident, $y:ident, $rotation:literal) => {
            $x = ($x ^ $y) - W($y.0.rotate_left($rotation));
        };
    }
    finish!(c, b, 14);
    finish!(a, c, 11);
    finish!(b, a, 25);
    finish!(c, b, 16);
    finish!(a, c, 4);
    finish!(b, a, 14);
    finish!(c, b, 24);
    Ok((c.0, b.0))
}

/// Match original data or specifically the low-violence version of a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ContentVariant {
    #[default]
    Standard,
    LowViolence,
}

/// Root lookup selectors, with an explicit locale bitmask when needed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileSelection {
    pub locale_mask: u32,
    pub variant: ContentVariant,
}

impl FileSelection {
    /// Construct a file selector targeting one explicit locale.
    pub const fn with_locale(locale: Locale) -> Self {
        Self {
            locale_mask: locale.mask(),
            variant: ContentVariant::Standard,
        }
    }

    /// Override the locale bitmask on this selector.
    pub const fn locale(mut self, locale: Locale) -> Self {
        self.locale_mask = locale.mask();
        self
    }
}

/// A file version advertised by the selected CASC root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RootEntry {
    pub content_key: Key,
    pub locale_mask: u32,
    pub content_flags: u32,
}

#[derive(Debug)]
enum GroupIds {
    Owned(Vec<u32>),
    Mapped(Bytes),
}

impl GroupIds {
    fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::Mapped(b) => b.len() / 4,
        }
    }

    fn binary_search(&self, target: u32) -> std::result::Result<usize, usize> {
        match self {
            Self::Owned(v) => v.binary_search(&target),
            Self::Mapped(b) => b
                .as_chunks::<4>()
                .0
                .binary_search_by_key(&target, |chunk| u32::from_le_bytes(*chunk)),
        }
    }
}

#[derive(Debug)]
struct Group {
    ids: GroupIds,
    keys: Bytes,
    stride: usize,
    locale: u32,
    flags: u32,
}

#[derive(Debug)]
struct Root(Vec<Group>);

impl Root {
    fn parse(bytes: Bytes) -> Result<Self> {
        let mut cursor = Cursor::new(&bytes);
        let classic = !bytes.starts_with(b"TSFM");
        let mut version = 0;
        let counts = if classic {
            None
        } else {
            let header = cursor.take(12)?;
            let (second, third) = (u32(header, 4)?, u32(header, 8)?);
            let (total, named) = if matches!(second, 20 | 24) && matches!(third, 1 | 2) {
                version = third;
                let extended = cursor.take(second as usize - 12)?;
                (u32(extended, 0)?, u32(extended, 4)?)
            } else {
                (second, third)
            };
            if named > total {
                return Err(Error::Invalid("CASC root counts"));
            }
            Some((total as usize, named as usize))
        };
        let nameless = counts.is_some_and(|(total, named)| total != named);
        let (mut parsed, mut parsed_named) = (0, 0);
        let mut groups = Vec::new();
        while !cursor.rest().is_empty() {
            if groups.len() >= 65_536 {
                return Err(Error::Limit("CASC root groups"));
            }
            let header = cursor.take(if version == 2 { 17 } else { 12 })?;
            let count = u32(header, 0)? as usize;
            let (locale, flags) = if version == 2 {
                (
                    u32(header, 4)?,
                    u32(header, 8)? | u32(header, 12)? | (u32::from(header[16]) << 17),
                )
            } else {
                (u32(header, 8)?, u32(header, 4)?)
            };
            let deltas = cursor.take(product(count, 4)?)?;
            let stride = if classic { 24 } else { 16 };
            let start = cursor.pos;
            cursor.take(product(count, stride)?)?;
            let keys = bytes.slice(start..cursor.pos);
            parsed += count;
            if !classic && !(nameless && flags & 0x1000_0000 != 0) {
                cursor.take(product(count, 8)?)?;
                parsed_named += count;
            }
            let mut next = 0_u64;
            let mut ids = Vec::with_capacity(count);
            for delta in deltas.as_chunks::<4>().0 {
                let id = next + u64::from(u32::from_le_bytes(*delta));
                ids.push(u32::try_from(id).map_err(|_| Error::Invalid("CASC root ID delta"))?);
                next = id + 1;
            }
            groups.push(Group {
                ids: GroupIds::Owned(ids),
                keys,
                stride,
                locale,
                flags,
            });
        }
        if counts.is_some_and(|counts| counts != (parsed, parsed_named)) {
            return Err(Error::Invalid("CASC root counts"));
        }
        Ok(Self(groups))
    }

    fn open_cached(bytes: Bytes, expected_key: Key) -> Option<Self> {
        if bytes.len() < 60 || &bytes[..8] != LYCROOT_MAGIC || bytes[8..24] != expected_key {
            return None;
        }
        let group_count = u32::from_le_bytes(bytes[24..28].try_into().ok()?) as usize;
        if group_count > 65_536 {
            return None;
        }
        let table_end = 28usize.checked_add(group_count.checked_mul(32)?)?;
        let digest_end = table_end.checked_add(32)?;
        if bytes.len() < digest_end {
            return None;
        }
        let actual_digest = {
            let mut hasher = blake3::Hasher::new();
            hasher.update(&bytes[..table_end]);
            let body = &bytes[digest_end..];
            if body.len() >= (256 << 10) {
                hasher.update_rayon(body);
            } else {
                hasher.update(body);
            }
            hasher.finalize()
        };
        if actual_digest.as_bytes() != &bytes[table_end..digest_end] {
            return None;
        }
        let mut groups = Vec::with_capacity(group_count);
        for i in 0..group_count {
            let off = 28 + i * 32;
            let locale = u32::from_le_bytes(bytes[off..off + 4].try_into().ok()?);
            let flags = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?);
            let count = u32::from_le_bytes(bytes[off + 8..off + 12].try_into().ok()?) as usize;
            let stride = u32::from_le_bytes(bytes[off + 12..off + 16].try_into().ok()?) as usize;
            if stride != 16 && stride != 24 {
                return None;
            }
            let ids_off = u64::from_le_bytes(bytes[off + 16..off + 24].try_into().ok()?) as usize;
            let keys_off = u64::from_le_bytes(bytes[off + 24..off + 32].try_into().ok()?) as usize;
            let ids_len = count.checked_mul(4)?;
            let keys_len = count.checked_mul(stride)?;
            let ids_end = ids_off.checked_add(ids_len)?;
            let keys_end = keys_off.checked_add(keys_len)?;
            if ids_end > bytes.len() || keys_end > bytes.len() {
                return None;
            }
            groups.push(Group {
                ids: GroupIds::Mapped(bytes.slice(ids_off..ids_end)),
                keys: bytes.slice(keys_off..keys_end),
                stride,
                locale,
                flags,
            });
        }
        Some(Self(groups))
    }

    fn save_cached(&self, path: &Path, key: Key) {
        if lychee_core::is_read_only_mode() {
            return;
        }
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let group_count = self.0.len();
        let table_end = 28 + group_count * 32;
        let data_start = table_end + 32;
        let mut header = Vec::with_capacity(data_start);
        header.extend_from_slice(LYCROOT_MAGIC);
        header.extend_from_slice(&key);
        header.extend_from_slice(&(group_count as u32).to_le_bytes());
        let mut cursor = data_start as u64;
        for g in &self.0 {
            let count = g.ids.len();
            let ids_off = cursor;
            cursor += (count as u64) * 4;
            let keys_off = cursor;
            cursor += (count as u64) * (g.stride as u64);
            header.extend_from_slice(&g.locale.to_le_bytes());
            header.extend_from_slice(&g.flags.to_le_bytes());
            header.extend_from_slice(&(count as u32).to_le_bytes());
            header.extend_from_slice(&(g.stride as u32).to_le_bytes());
            header.extend_from_slice(&ids_off.to_le_bytes());
            header.extend_from_slice(&keys_off.to_le_bytes());
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(&header[..table_end]);
        for g in &self.0 {
            match &g.ids {
                GroupIds::Owned(ids) => {
                    let mut chunk = Vec::with_capacity(ids.len() * 4);
                    for &id in ids {
                        chunk.extend_from_slice(&id.to_le_bytes());
                    }
                    hasher.update(&chunk);
                }
                GroupIds::Mapped(b) => {
                    hasher.update(b);
                }
            }
            hasher.update(&g.keys);
        }
        let digest = hasher.finalize();
        header.extend_from_slice(digest.as_bytes());
        let _ = lychee_core::replace_output(path, |writer| {
            writer.write_all(&header)?;
            for g in &self.0 {
                match &g.ids {
                    GroupIds::Owned(ids) => {
                        let mut chunk = Vec::with_capacity(ids.len() * 4);
                        for &id in ids {
                            chunk.extend_from_slice(&id.to_le_bytes());
                        }
                        writer.write_all(&chunk)?;
                    }
                    GroupIds::Mapped(b) => writer.write_all(b)?,
                }
                writer.write_all(&g.keys)?;
            }
            Ok::<(), std::io::Error>(())
        });
    }
}

#[derive(Debug)]
struct Encoding {
    bytes: Bytes,
    directory: Bytes,
    start: usize,
    page_size: usize,
}

impl Encoding {
    fn parse(bytes: Bytes) -> Result<Self> {
        let header = bytes
            .get(..22)
            .ok_or(Error::Invalid("CASC encoding header"))?;
        if &header[..5] != b"EN\x01\x10\x10" {
            return Err(Error::Invalid("CASC encoding signature"));
        }
        let page_size = usize::from(u16::from_be_bytes(array(header, 5)?)) * 1024;
        let pages = u32::from_be_bytes(array(header, 9)?) as usize;
        let offset = 22 + u32::from_be_bytes(array(header, 18)?) as usize;
        let extent = range(offset, product(pages, 32)?, bytes.len())?;
        let start = extent.end;
        if page_size == 0 || page_size > 1 << 20 {
            return Err(Error::Invalid("CASC encoding page size"));
        }
        range(start, product(pages, page_size)?, bytes.len())?;
        let directory = bytes.slice(extent);
        if directory
            .as_chunks::<32>()
            .0
            .windows(2)
            .any(|w| w[0][..16] >= w[1][..16])
        {
            return Err(Error::Invalid("CASC encoding directory order"));
        }
        Ok(Self {
            bytes,
            directory,
            start,
            page_size,
        })
    }

    fn lookup(&self, key: Key) -> Result<(usize, Vec<Key>)> {
        let directory = self.directory.as_chunks::<32>().0;
        let page = directory.partition_point(|entry| entry[..16] <= key[..]);
        let missing = || Error::Missing(format!("content key {}", hex_string(&key)));
        if page == 0 {
            return Err(missing());
        }
        let pos = self.start + (page - 1) * self.page_size;
        let bytes = &self.bytes[pos..pos + self.page_size];
        if Md5::digest(bytes)[..] != directory[page - 1][16..] {
            return Err(Error::Invalid("CASC encoding page checksum"));
        }
        let mut cursor = Cursor::new(bytes);
        while let Some(entry) = EncodingEntry::next(&mut cursor)? {
            if entry.content == key {
                return Ok((entry.size, entry.keys.to_vec()));
            }
        }
        Err(missing())
    }
}

struct EncodingEntry<'a> {
    size: usize,
    content: Key,
    keys: &'a [Key],
}

impl<'a> EncodingEntry<'a> {
    fn next(cursor: &mut Cursor<'a>) -> Result<Option<Self>> {
        if cursor.rest().is_empty() {
            return Ok(None);
        }
        let count = usize::from(cursor.byte()?);
        if count == 0 {
            return Ok(None);
        }
        let n = cursor.take(5)?;
        let size = u64::from_be_bytes([0, 0, 0, n[0], n[1], n[2], n[3], n[4]]);
        Ok(Some(Self {
            size: usize::try_from(size).map_err(|_| Error::Limit("CASC decoded size"))?,
            content: array(cursor.take(16)?, 0)?,
            keys: cursor.take(count * 16)?.as_chunks::<16>().0,
        }))
    }
}

/// Enumerate all stored representations advertised by this authenticated build encoding.
pub(crate) fn visit_build_keys(
    build: &BuildConfig,
    encoded: Bytes,
    mut visit: impl FnMut(Key),
) -> Result<()> {
    let bytes = decode_checked(
        encoded,
        build.encoding_key,
        build.encoding_content,
        &Keyset::default(),
        build.encoding_bytes,
        512 << 20,
    )?;
    let enc = Encoding::parse(bytes)?;
    for i in 0..enc.directory.len() / 32 {
        let at = enc.start + i * enc.page_size;
        let mut cursor = Cursor::new(&enc.bytes[at..at + enc.page_size]);
        while let Some(entry) = EncodingEntry::next(&mut cursor)? {
            for key in entry.keys {
                visit(*key);
            }
        }
    }
    Ok(())
}

/// Content resolver backed by either local archives or a regional CDN.
#[derive(Debug)]
pub struct Data<S> {
    source: S,
    encoding: Encoding,
    root: Root,
    keys: Keyset,
    max_bytes: usize,
    default_locale: Option<Locale>,
}

impl<S: ByteSource> Data<S> {
    /// Load and authenticate the pinned encoding and root tables.
    pub async fn open(
        source: S,
        build: &BuildConfig,
        keys: Keyset,
        max_bytes: usize,
    ) -> Result<Self> {
        let default_locale = source.default_locale();
        let use_cache = !casc_cache_disabled()
            && build.encoding_bytes >= CASC_TABLE_CACHE_MIN_BYTES
            && build.encoding_bytes <= max_bytes;
        let cache_dir = (use_cache).then(casc_cache_dir).flatten();
        let enc_cache_path = cache_dir.as_deref().map(|dir| {
            dir.join(format!(
                "enc-{}-{}.lycenc1",
                hex_string(&build.encoding_key),
                hex_string(&build.encoding_content)
            ))
        });
        let cached_encoding = enc_cache_path.as_deref().and_then(|path| {
            lychee_core::reject_symlink_or_reparse(path).ok()?;
            let file = open_shared_read(path).ok()?;
            let expected_len = 72usize.checked_add(build.encoding_bytes)?;
            let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
            if len != expected_len {
                return None;
            }
            let map = map_readonly_file(&file).ok()?;
            let mapped = Bytes::from_owner(map);
            if &mapped[..8] != LYCENC_MAGIC
                || mapped[8..24] != build.encoding_key
                || mapped[24..40] != build.encoding_content
            {
                return None;
            }
            let body = mapped.slice(72..);
            if parallel_blake3(&body).as_bytes() != &mapped[40..72] {
                return None;
            }
            Encoding::parse(body).ok()
        });
        let encoding = match cached_encoding {
            Some(enc) => enc,
            None => {
                let encoded = source.read_encoded(build.encoding_key, max_bytes).await?;
                let raw = decode_checked(
                    encoded,
                    build.encoding_key,
                    build.encoding_content,
                    &keys,
                    build.encoding_bytes,
                    max_bytes,
                )?;
                let enc = Encoding::parse(raw.clone())?;
                if !lychee_core::is_read_only_mode()
                    && let Some(path) = enc_cache_path.as_deref()
                    && reject_if_existing(path).is_ok()
                {
                    let digest = parallel_blake3(&raw);
                    let mut hdr = [0u8; 72];
                    hdr[..8].copy_from_slice(LYCENC_MAGIC);
                    hdr[8..24].copy_from_slice(&build.encoding_key);
                    hdr[24..40].copy_from_slice(&build.encoding_content);
                    hdr[40..72].copy_from_slice(digest.as_bytes());
                    let _ = lychee_core::replace_output(path, |w| {
                        w.write_all(&hdr)?;
                        w.write_all(&raw)
                    });
                }
                enc
            }
        };

        let root_cache_path = cache_dir
            .as_deref()
            .map(|dir| dir.join(format!("root-{}.lycroot2", hex_string(&build.root))));
        let cached_root = root_cache_path.as_deref().and_then(|path| {
            lychee_core::reject_symlink_or_reparse(path).ok()?;
            let file = open_shared_read(path).ok()?;
            let map = map_readonly_file(&file).ok()?;
            Root::open_cached(Bytes::from_owner(map), build.root)
        });
        let root = match cached_root {
            Some(root) => root,
            None => {
                let raw_root =
                    fetch_content(&source, &encoding, &keys, build.root, max_bytes).await?;
                let parsed = Root::parse(raw_root)?;
                if !lychee_core::is_read_only_mode()
                    && let Some(path) = root_cache_path.as_deref()
                    && reject_if_existing(path).is_ok()
                {
                    parsed.save_cached(path, build.root);
                }
                parsed
            }
        };

        Ok(Self {
            source,
            encoding,
            root,
            keys,
            max_bytes,
            default_locale,
        })
    }

    /// Use additional TACT keys for subsequent content reads.
    pub fn set_keys(&mut self, keys: Keyset) {
        self.keys = keys;
    }

    /// Default locale used when `FileSelection::locale_mask` is `0`.
    pub fn default_locale(&self) -> Option<Locale> {
        self.default_locale
    }

    /// Override the fallback locale used when `FileSelection::locale_mask` is `0`.
    pub fn with_default_locale(mut self, locale: Option<Locale>) -> Self {
        self.default_locale = locale;
        self
    }

    /// Discover all root variants for one file ID.
    pub fn variants(&self, id: u32) -> impl Iterator<Item = RootEntry> + '_ {
        self.root.0.iter().filter_map(move |group| {
            let index = group.ids.binary_search(id).ok()?;
            Some(RootEntry {
                content_key: array(&group.keys, index * group.stride).ok()?,
                locale_mask: group.locale,
                content_flags: group.flags,
            })
        })
    }

    /// Read a file ID with explicit content-variant and locale selection.
    pub async fn file(&self, id: u32, selection: FileSelection) -> Result<Bytes> {
        let mut error = Error::Missing(format!("CASC file {id} for selected content and locale"));
        for entry in self.selected(id, selection) {
            match self.content(entry.content_key).await {
                Ok(bytes) => return Ok(bytes),
                Err(last) => error = last,
            }
        }
        Err(error)
    }

    fn selected(&self, id: u32, selection: FileSelection) -> Vec<RootEntry> {
        select_root_entries(self.variants(id), selection, self.default_locale)
    }

    /// Open a DB2 with coverage gaps if authenticated BLTE frames require unavailable keys.
    pub async fn db2(&self, id: u32, selection: FileSelection) -> Result<crate::db2::Db2> {
        let mut error = Error::Missing(format!("CASC file {id} for selected content and locale"));
        let mut partial = None;
        for entry in self.selected(id, selection) {
            let (size, keys) = match self.encoding.lookup(entry.content_key) {
                Ok(value) => value,
                Err(last) => {
                    error = last;
                    continue;
                }
            };
            if size > self.max_bytes {
                return Err(Error::Limit("CASC decoded bytes"));
            }
            for key in keys {
                let result = async {
                    let encoded = self.source.read_encoded(key, self.max_bytes).await?;
                    if blte::encoding_key(&encoded)? != key {
                        return Err(Error::Invalid("BLTE encoding key"));
                    }
                    let (bytes, gaps) = blte::decode_available(encoded, &self.keys, size)?;
                    if bytes.len() != size
                        || (gaps.is_empty() && Md5::digest(&bytes)[..] != entry.content_key)
                    {
                        return Err(Error::Invalid("CASC content checksum or length"));
                    }
                    crate::db2::parse_available(bytes, &gaps)
                }
                .await;
                match result {
                    Ok(data) if data.metadata().gaps.is_empty() => return Ok(data),
                    Ok(data) if partial.is_none() => partial = Some(data),
                    Ok(_) => {}
                    Err(last) => error = last,
                }
            }
        }
        partial.ok_or(error)
    }

    /// Read and authenticate a decoded content object by content key.
    pub async fn content(&self, key: Key) -> Result<Bytes> {
        fetch_content(
            &self.source,
            &self.encoding,
            &self.keys,
            key,
            self.max_bytes,
        )
        .await
    }
}

async fn fetch_content(
    source: &impl ByteSource,
    encoding: &Encoding,
    keys: &Keyset,
    content: Key,
    max: usize,
) -> Result<Bytes> {
    let (size, alternatives) = encoding.lookup(content)?;
    let mut error = Error::Missing(format!("CASC encoding {}", hex_string(&content)));
    if size > max {
        return Err(Error::Limit("CASC decoded bytes"));
    }
    for key in alternatives {
        let result = match source.read_encoded(key, max).await {
            Ok(encoded) => decode_checked(encoded, key, content, keys, size, max),
            Err(error) => Err(error),
        };
        match result {
            Ok(bytes) => return Ok(bytes),
            Err(last) => error = last,
        }
    }
    Err(error)
}

fn decode_checked(
    encoded: Bytes,
    key: Key,
    content: Key,
    keys: &Keyset,
    size: usize,
    max: usize,
) -> Result<Bytes> {
    if size > max {
        return Err(Error::Limit("CASC decoded bytes"));
    }
    if blte::encoding_key(&encoded)? != key {
        return Err(Error::Invalid("BLTE encoding key"));
    }
    let bytes = blte::decode(encoded, keys, size)?;
    if bytes.len() != size || Md5::digest(&bytes)[..] != content {
        return Err(Error::Invalid("CASC content checksum or length"));
    }
    Ok(bytes)
}

fn select_root_entries(
    variants: impl Iterator<Item = RootEntry>,
    selection: FileSelection,
    default_locale: Option<Locale>,
) -> Vec<RootEntry> {
    let low = selection.variant == ContentVariant::LowViolence;
    let effective_mask = if selection.locale_mask != 0 {
        selection.locale_mask
    } else {
        default_locale.map_or(0, Locale::mask)
    };
    let mut matches: Vec<_> = variants
        .filter(|entry| (entry.content_flags & 0x80 != 0) == low)
        .filter(|entry| {
            effective_mask == 0
                || entry.locale_mask == 0
                || entry.locale_mask == Locale::ALL_MASK
                || (entry.locale_mask & effective_mask) != 0
        })
        .collect();
    matches.sort_by_key(|entry| {
        if effective_mask != 0 {
            let tier = if entry.locale_mask == effective_mask {
                0_u8
            } else if entry.locale_mask != 0
                && entry.locale_mask != Locale::ALL_MASK
                && (entry.locale_mask & effective_mask) != 0
            {
                1_u8
            } else if entry.locale_mask == Locale::ALL_MASK {
                2_u8
            } else {
                3_u8
            };
            (tier, entry.locale_mask.count_ones())
        } else {
            let tier = if entry.locale_mask == Locale::ALL_MASK || entry.locale_mask == 0 {
                0_u8
            } else if entry.locale_mask & Locale::EnUs.mask() != 0 {
                1_u8
            } else {
                2_u8
            };
            (tier, entry.locale_mask.count_ones())
        }
    });
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_root_checks_declared_total_and_named_record_counts() {
        for version in [0, 1, 2] {
            let mut root = b"TSFM".to_vec();
            if version != 0 {
                root.extend(20_u32.to_le_bytes());
                root.extend((version as u32).to_le_bytes());
            }
            let counts = root.len();
            root.extend(2_u32.to_le_bytes());
            root.extend(1_u32.to_le_bytes());
            assert!(matches!(
                Root::parse(root.clone().into()),
                Err(Error::Invalid("CASC root counts"))
            ));
            for (id, flags) in [(3_u32, 0_u32), (4, 0x1000_0000)] {
                root.extend(1_u32.to_le_bytes());
                if version == 2 {
                    root.extend(0_u32.to_le_bytes());
                    root.extend(flags.to_le_bytes());
                    root.extend([0; 5]);
                } else {
                    root.extend(flags.to_le_bytes());
                    root.extend(0_u32.to_le_bytes());
                }
                root.extend(id.to_le_bytes());
                root.extend([0; 16]);
                if flags == 0 {
                    root.extend([0; 8]);
                }
            }
            assert!(Root::parse(root.clone().into()).is_ok());
            root[counts + 4..counts + 8].copy_from_slice(&0_u32.to_le_bytes());
            assert!(matches!(
                Root::parse(root.into()),
                Err(Error::Invalid("CASC root counts"))
            ));
        }
    }

    #[test]
    fn locale_bitmasks_parsing_and_region_defaults() {
        let cases = [
            ("enUS", Locale::EnUs, 0x0000_0002),
            ("koKR", Locale::KoKr, 0x0000_0004),
            ("frFR", Locale::FrFr, 0x0000_0010),
            ("deDE", Locale::DeDe, 0x0000_0020),
            ("zhCN", Locale::ZhCn, 0x0000_0040),
            ("esES", Locale::EsEs, 0x0000_0080),
            ("zhTW", Locale::ZhTw, 0x0000_0100),
            ("enGB", Locale::EnGb, 0x0000_0200),
            ("esMX", Locale::EsMx, 0x0000_1000),
            ("ruRU", Locale::RuRu, 0x0000_2000),
            ("ptBR", Locale::PtBr, 0x0000_4000),
            ("itIT", Locale::ItIt, 0x0000_8000),
            ("ptPT", Locale::PtPt, 0x0001_0000),
        ];
        for (name, locale, mask) in cases {
            assert_eq!(locale.mask(), mask, "{name}");
            assert_eq!(locale.as_str(), name);
            assert_eq!(Locale::parse(name).unwrap(), locale);
            assert_eq!(Locale::parse(&name.to_ascii_lowercase()).unwrap(), locale);
        }
        assert_eq!(Locale::from_region("cn"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_region("us"), Some(Locale::EnUs));
        assert_eq!(Locale::from_region("eu"), Some(Locale::EnUs));
        assert_eq!(Locale::from_region("tw"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_region("kr"), Some(Locale::KoKr));
    }

    #[test]
    fn headerless_sparse_local_span_requests_fallback_but_corruption_fails() {
        let dir = tempfile::tempdir().unwrap();
        let archives = dir.path().join("Data/data");
        fs::create_dir_all(&archives).unwrap();
        let local = Local {
            root: dir.path().to_owned(),
            info: BuildInfo {
                product: "wow".into(),
                region: "us".into(),
                version: String::new(),
                build_key: [0; 16],
                cdn_key: [0; 16],
                cdn_path: String::new(),
                cdn_hosts: Vec::new(),
                default_locale: None,
            },
            indices: BTreeMap::new(),
            open_archives: Mutex::new(Vec::new()),
        };
        let original = b"BLTE\0\0\0\0Nhi";
        let key = Md5::digest(original).into();
        let mut archive = Vec::new();
        for payload in [b"\0\0\0", b"Nxx", b"Nhi"] {
            archive.extend([0; 30]);
            archive.extend(&original[..8]);
            archive.extend(payload);
        }
        fs::write(archives.join("data.000"), archive).unwrap();
        let size = 30 + original.len();
        assert!(matches!(
            local.read_span(0, 0, size, key),
            Err(Error::Missing(_))
        ));
        assert!(matches!(
            local.read_span(0, size as u64, size, key),
            Err(Error::Invalid(_))
        ));
        assert_eq!(
            local
                .read_span(0, 2 * size as u64, size, key)
                .unwrap()
                .as_ref(),
            original
        );
    }

    #[test]
    fn complete_unchecked_chunks_require_both_casc_keys_and_size() {
        let mut frame = b"BLTE\0\0\0\x24\x0f\0\0\x01".to_vec();
        frame.extend(5_u32.to_be_bytes());
        frame.extend(4_u32.to_be_bytes());
        frame.extend([0; 16]);
        frame.extend(b"Ndata");
        let ekey = Md5::digest(&frame[..36]).into();
        let ckey = Md5::digest(b"data").into();
        let read = |bytes: &[u8], encoding, content, size, limit| {
            decode_checked(
                Bytes::copy_from_slice(bytes),
                encoding,
                content,
                &Keyset::default(),
                size,
                limit,
            )
        };
        assert_eq!(read(&frame, ekey, ckey, 4, 4).unwrap().as_ref(), b"data");
        assert!(matches!(
            read(&frame, [7; 16], ckey, 4, 4),
            Err(Error::Invalid("BLTE encoding key"))
        ));
        assert!(matches!(
            read(&frame, ekey, ckey, 5, 5),
            Err(Error::Invalid("CASC content checksum or length"))
        ));
        assert!(matches!(
            read(&frame, ekey, ckey, 4, 3),
            Err(Error::Limit(_))
        ));
        *frame.last_mut().unwrap() = b'X';
        assert!(matches!(
            read(&frame, ekey, ckey, 4, 4),
            Err(Error::Invalid("CASC content checksum or length"))
        ));
    }

    #[test]
    fn build_info_derives_default_locale_and_serializes_hex_keys() {
        let text = "\
Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|CDN Key!HEX:16|CDN Path!STRING:0|CDN Hosts!STRING:0|Tags!STRING:0|Version!STRING:0|Product!STRING:0
cn|1|505802ef9c3ac9cfbaea9006ce9e464c|b85eba039eae898d6aa4ab6199e87db8|tpr/wow|cdn.example|Windows enUS text?:Windows zhCN text?|12.1.5.70961|wow
eu|1|505802ef9c3ac9cfbaea9006ce9e464c|b85eba039eae898d6aa4ab6199e87db8|tpr/wow|cdn.example|Windows deDE text?|12.1.5.70961|wow_de
";
        let cn = parse_build_info(text, "wow").unwrap();
        assert_eq!(cn.default_locale, Some(Locale::ZhCn));
        assert_eq!(cn.build_key_hex(), "505802ef9c3ac9cfbaea9006ce9e464c");
        assert_eq!(cn.cdn_key_hex(), "b85eba039eae898d6aa4ab6199e87db8");
        let encoded = serde_json::to_value(&cn).unwrap();
        assert_eq!(encoded["build_key"], "505802ef9c3ac9cfbaea9006ce9e464c");
        assert_eq!(encoded["cdn_key"], "b85eba039eae898d6aa4ab6199e87db8");
        assert_eq!(encoded["default_locale"], "zhCN");
        let roundtrip: BuildInfo = serde_json::from_value(encoded).unwrap();
        assert_eq!(roundtrip, cn);

        let de = parse_build_info(text, "wow_de").unwrap();
        assert_eq!(de.default_locale, Some(Locale::DeDe));
    }

    #[test]
    fn root_selection_prefers_requested_or_default_locale_and_matches_neutral() {
        let entry = |tag: u8, locale_mask: u32| RootEntry {
            content_key: [tag; 16],
            locale_mask,
            content_flags: 0,
        };
        let localized = [
            entry(1, Locale::KoKr.mask()),
            entry(2, Locale::ZhCn.mask()),
            entry(3, Locale::EnUs.mask() | Locale::EnGb.mask()),
            entry(4, Locale::ALL_MASK),
        ];

        // Default selection with zhCN default_locale chooses zhCN first, never koKR.
        let cn = select_root_entries(
            localized.iter().copied(),
            FileSelection::default(),
            Some(Locale::ZhCn),
        );
        assert_eq!(cn[0].content_key, [2; 16]);
        assert!(cn.iter().all(|e| e.content_key != [1; 16]));
        assert!(cn.iter().any(|e| e.content_key == [4; 16]));

        // Default selection with enUS default_locale matches enUS|enGB (0x202) before All.
        let us = select_root_entries(
            localized.iter().copied(),
            FileSelection::default(),
            Some(Locale::EnUs),
        );
        assert_eq!(us[0].content_key, [3; 16]);
        assert!(us.iter().all(|e| e.content_key != [1; 16]));

        // Explicit FileSelection overrides default_locale.
        let explicit = select_root_entries(
            localized.iter().copied(),
            FileSelection::with_locale(Locale::KoKr),
            Some(Locale::ZhCn),
        );
        assert_eq!(explicit[0].content_key, [1; 16]);

        // Locale-neutral assets (All or 0) still match any explicit locale.
        let neutral = [entry(9, Locale::ALL_MASK), entry(10, 0)];
        let picked = select_root_entries(
            neutral.iter().copied(),
            FileSelection::with_locale(Locale::ZhCn),
            None,
        );
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].content_key, [9; 16]);

        // Even with no default_locale and locale_mask=0, enUS beats koKR.
        let fallback = select_root_entries(
            [
                entry(1, Locale::KoKr.mask()),
                entry(3, Locale::EnUs.mask() | Locale::EnGb.mask()),
            ]
            .into_iter(),
            FileSelection::default(),
            None,
        );
        assert_eq!(fallback[0].content_key, [3; 16]);
    }
}
