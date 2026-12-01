//! Installed CASC storage and common encoding/root resolution.

use crate::binary::{Cursor, array, hex, hex_string, product, range, u16, u32};
use crate::{Error, Result, blte, tact::Keyset};
use bytes::Bytes;
use md5::{Digest, Md5};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    future::Future,
    path::{Path, PathBuf},
};

/// A 128-bit CASC content key or encoding key.
pub type Key = [u8; 16];

/// Read immutable encoded BLTE objects by their full encoding key.
pub trait ByteSource: Send + Sync {
    fn read_encoded(
        &self,
        key: Key,
        max_bytes: usize,
    ) -> impl Future<Output = Result<Bytes>> + Send;
}

/// Active build and CDN identity, as observed in an installed or regional manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BuildInfo {
    pub product: String,
    pub region: String,
    pub version: String,
    pub build_key: Key,
    pub cdn_key: Key,
    pub cdn_path: String,
    pub cdn_hosts: Vec<String>,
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
}

#[derive(Debug)]
struct Index {
    bytes: Vec<u8>,
    segment_bits: u8,
}

impl Local {
    /// Find .build.info above the given installation path and load its active product.
    pub fn open(path: &Path, product: &str) -> Result<Self> {
        let root = path
            .ancestors()
            .find(|path| path.join(".build.info").is_file())
            .ok_or_else(|| Error::Missing("installation .build.info".into()))?
            .canonicalize()?;
        let info = parse_build_info(&fs::read_to_string(root.join(".build.info"))?, product)?;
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
            .into_iter()
            .map(|(bucket, (_, path))| {
                if fs::metadata(&path)?.len() > 64 << 20 {
                    return Err(Error::Limit("local CASC index"));
                }
                Ok((bucket, Index::parse(fs::read(path)?, bucket)?))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            root,
            info,
            indices,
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
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error
            .unwrap_or_else(|| Error::Missing(format!("local encoding key {}", hex_string(&key)))))
    }

    fn read_span(&self, archive: u64, offset: u64, size: usize, key: Key) -> Result<Bytes> {
        let mut file = File::open(
            self.root
                .join("Data/data")
                .join(format!("data.{archive:03}")),
        )?;
        let len = file.metadata()?.len();
        if size as u64 > len.saturating_sub(offset) {
            return Err(Error::Invalid("local CASC archive extent"));
        }
        let mut bytes = vec![0; size - 30];
        read_exact_at(&mut file, &mut bytes, offset + 30)?;
        if blte::encoding_key(&bytes)? != key {
            return Err(Error::Invalid("local BLTE encoding key"));
        }
        Ok(Bytes::from(bytes))
    }
}

impl ByteSource for Local {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> Result<Bytes> {
        self.read_local(key, max_bytes)
    }
}

fn read_exact_at(file: &mut File, mut buffer: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    while !buffer.is_empty() {
        #[cfg(windows)]
        let result = std::os::windows::fs::FileExt::seek_read(file, buffer, offset);
        #[cfg(unix)]
        let result = std::os::unix::fs::FileExt::read_at(file, buffer, offset);
        #[cfg(not(any(windows, unix)))]
        let result = {
            use std::io::{Read, Seek, SeekFrom};
            file.seek(SeekFrom::Start(offset))?;
            file.read(buffer)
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
        return Ok(BuildInfo {
            product: product.to_owned(),
            region: get("Branch")?.to_owned(),
            version: get("Version")?.to_owned(),
            build_key: hex(get("Build Key")?)?,
            cdn_key: hex(get("CDN Key")?)?,
            cdn_path: get("CDN Path")?.to_owned(),
            cdn_hosts: get("CDN Hosts")?
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        });
    }
    Err(Error::Missing(format!("active CASC product {product}")))
}

impl Index {
    fn parse(mut bytes: Vec<u8>, bucket: u8) -> Result<Self> {
        let header = bytes
            .get(..40)
            .ok_or(Error::Invalid("local CASC index header"))?;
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
        let expected = u32(header, 36)?;
        let span = range(40, u32(header, 32)? as usize, bytes.len())?;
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
        for (x, y, z, r) in [
            (0, 2, 1, 4),
            (1, 0, 2, 6),
            (2, 1, 0, 8),
            (0, 2, 1, 16),
            (1, 0, 2, 19),
            (2, 1, 0, 4),
        ] {
            let mut state = [a, b, c];
            state[x] = (state[x] - state[y]) ^ W(state[y].0.rotate_left(r));
            let addend = state[z];
            state[y] += addend;
            [a, b, c] = state;
        }
        bytes = &bytes[12..];
    }
    if bytes.is_empty() {
        return Ok((c.0, b.0));
    }
    let mut tail = [0; 12];
    tail[..bytes.len()].copy_from_slice(bytes);
    let mut state = [
        a + W(u32(&tail, 0)?),
        b + W(u32(&tail, 4)?),
        c + W(u32(&tail, 8)?),
    ];
    for (x, y, r) in [
        (2, 1, 14),
        (0, 2, 11),
        (1, 0, 25),
        (2, 1, 16),
        (0, 2, 4),
        (1, 0, 14),
        (2, 1, 24),
    ] {
        state[x] = (state[x] ^ state[y]) - W(state[y].0.rotate_left(r));
    }
    Ok((state[2].0, state[1].0))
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

/// A file version advertised by the selected CASC root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RootEntry {
    pub content_key: Key,
    pub locale_mask: u32,
    pub content_flags: u32,
}

#[derive(Debug)]
struct Group {
    ids: Vec<u32>,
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
        let (mut version, mut nameless) = (0, false);
        if !classic {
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
            nameless = total != named;
        }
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
            if !classic && !(nameless && flags & 0x1000_0000 != 0) {
                cursor.take(product(count, 8)?)?;
            }
            let mut next = 0_u64;
            let mut ids = Vec::with_capacity(count);
            for delta in deltas.as_chunks::<4>().0 {
                let id = next + u64::from(u32::from_le_bytes(*delta));
                ids.push(u32::try_from(id).map_err(|_| Error::Invalid("CASC root ID delta"))?);
                next = id + 1;
            }
            groups.push(Group {
                ids,
                keys,
                stride,
                locale,
                flags,
            });
        }
        Ok(Self(groups))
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
        while !cursor.rest().is_empty() {
            let count = usize::from(cursor.byte()?);
            if count == 0 {
                break;
            }
            let size = cursor.take(5)?;
            let size = u64::from_be_bytes([0, 0, 0, size[0], size[1], size[2], size[3], size[4]]);
            let current: Key = array(cursor.take(16)?, 0)?;
            let keys = cursor.take(count * 16)?.as_chunks::<16>().0;
            if current == key {
                return Ok((
                    usize::try_from(size).map_err(|_| Error::Limit("CASC decoded size"))?,
                    keys.to_vec(),
                ));
            }
        }
        Err(missing())
    }
}

/// Content resolver backed by either local archives or a regional CDN.
#[derive(Debug)]
pub struct Data<S> {
    source: S,
    encoding: Encoding,
    root: Root,
    keys: Keyset,
    max_bytes: usize,
}

impl<S: ByteSource> Data<S> {
    /// Load and authenticate the pinned encoding and root tables.
    pub async fn open(
        source: S,
        build: &BuildConfig,
        keys: Keyset,
        max_bytes: usize,
    ) -> Result<Self> {
        let encoded = source.read_encoded(build.encoding_key, max_bytes).await?;
        let encoding = decode_checked(
            encoded,
            build.encoding_key,
            build.encoding_content,
            &keys,
            build.encoding_bytes,
            max_bytes,
        )?;
        let encoding = Encoding::parse(encoding)?;
        let root = fetch_content(&source, &encoding, &keys, build.root, max_bytes).await?;
        Ok(Self {
            source,
            encoding,
            root: Root::parse(root)?,
            keys,
            max_bytes,
        })
    }

    /// Discover all root variants for one file ID.
    pub fn variants(&self, id: u32) -> impl Iterator<Item = RootEntry> + '_ {
        self.root.0.iter().filter_map(move |group| {
            let index = group.ids.binary_search(&id).ok()?;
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
        let low = selection.variant == ContentVariant::LowViolence;
        let mut matches: Vec<_> = self
            .variants(id)
            .filter(|entry| (entry.content_flags & 0x80 != 0) == low)
            .filter(|entry| {
                selection.locale_mask == 0
                    || entry.locale_mask == 0
                    || entry.locale_mask & selection.locale_mask != 0
            })
            .collect();
        matches.sort_by_key(|entry| {
            if selection.locale_mask == 0 {
                (false, 0)
            } else {
                (entry.locale_mask == 0, entry.locale_mask.count_ones())
            }
        });
        matches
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
