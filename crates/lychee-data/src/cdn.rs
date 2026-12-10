//! Regional Blizzard version discovery and authenticated CDN range reads.

use crate::binary::{array, hex, hex_string, product, u32};
use crate::http::{HostPool, HttpClient, read_body_bounded, remember_host_error, require_network};
use crate::{
    Error, Result, blte,
    casc::{BuildConfig, BuildInfo, ByteSource, Key, Locale, checked_config, config_fields},
};
use bytes::Bytes;
use futures::{StreamExt, stream};
use lychee_core::{read_bounded, reject_symlink_or_reparse};
use md5::{Digest, Md5};
use rayon::prelude::*;
use reqwest::{StatusCode, header};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const CONFIG_MAX: usize = 4 << 20;
const FULL_INDEX_MAX: usize = 1 << 20;
const INDEX_MAX: usize = 1 << 30;
const CACHED_DATA_MAX: usize = 512 << 20;
const LOOSE_CHUNK_BYTES: usize = 4 << 20;
const LOOSE_CONCURRENCY: usize = 8;
/// Regional identity for version and distribution manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    Cn,
    Us,
    Eu,
    Kr,
    Tw,
}

impl Region {
    fn code(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Us => "us",
            Self::Eu => "eu",
            Self::Kr => "kr",
            Self::Tw => "tw",
        }
    }

    fn version_host(self) -> String {
        if self == Self::Cn {
            "cn.version.battlenet.com.cn".into()
        } else {
            format!("{}.version.battle.net", self.code())
        }
    }
}

#[derive(Debug, Clone)]
struct CachedIndex {
    size: usize,
    layout: Index,
    toc: Bytes,
    full: Option<Bytes>,
}

/// Exact configured product and regional CDN route.
#[derive(Debug)]
pub struct Cdn {
    client: HttpClient,
    info: BuildInfo,
    hosts: HostPool,
    archives: Vec<Key>,
    archive_group: Option<Key>,
    archive_group_unavailable: AtomicBool,
    file_index: Option<Key>,
    cache_dir: Option<PathBuf>,
    index_cache: Mutex<BTreeMap<Key, CachedIndex>>,
}

impl Cdn {
    /// Read the current regional version label without opening CDN storage.
    pub async fn discover_version(region: Region, product: &str) -> Result<String> {
        validate_product(product)?;
        let bytes = manifest_document(&client()?, region, product, "versions").await?;
        Ok(resolve_version(&bytes, region, None, None)?.2)
    }

    /// Discover the current regional release and open its pinned CDN configuration.
    pub async fn discover(region: Region, product: &str) -> Result<Self> {
        Self::discover_with_cache(region, product, None).await
    }

    /// Discover the current regional release and open its pinned CDN configuration,
    /// optionally caching immutable hash-verified CDN configs, indices, and BLTE objects on disk.
    pub async fn discover_with_cache(
        region: Region,
        product: &str,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self> {
        Self::discover_pinned_with_cache(region, product, None, None, cache_dir).await
    }

    /// Open immutable config references. Each omitted digest follows the regional release.
    pub async fn discover_pinned_with_cache(
        region: Region,
        product: &str,
        build_key: Option<Key>,
        cdn_key: Option<Key>,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self> {
        validate_product(product)?;
        let client = client()?;
        let route_file = Path::new("routes").join(region.code()).join(product);
        let route_doc = async {
            match manifest_document(&client, region, product, "cdns").await {
                Ok(bytes) => Ok((bytes, true)),
                Err(error) if build_key.is_some() && cdn_key.is_some() => {
                    let dir = cache_dir.as_deref().ok_or(error)?;
                    let bytes =
                        read_cache_blob(dir, &route_file, 1 << 20).map_err(|e| match e {
                            Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                Error::Missing(format!(
                                    "cached {} {product} CDN route",
                                    region.code()
                                ))
                            }
                            other => other,
                        })?;
                    Ok((bytes, false))
                }
                Err(error) => Err(error),
            }
        };
        let identity = async {
            let bytes = match manifest_document(&client, region, product, "versions").await {
                Ok(bytes) => bytes,
                Err(error) => match (build_key, cdn_key) {
                    // The keys suffice to open an offline pin. Its label is unknown.
                    (Some(build), Some(cdn)) => return Ok((build, cdn, String::new())),
                    _ => return Err(error),
                },
            };
            resolve_version(&bytes, region, build_key, cdn_key)
        };
        let ((document, fresh), (build, cdn, version)) = futures::try_join!(route_doc, identity)?;
        let cdns = manifest(&document, "Name")?;
        let route = cdns
            .get(region.code())
            .ok_or_else(|| Error::Missing(format!("{} CDN route", region.code())))?;
        let info = BuildInfo {
            product: product.into(),
            region: region.code().into(),
            version,
            build_key: build,
            cdn_key: cdn,
            cdn_path: field(route, "Path")?.into(),
            cdn_hosts: field(route, "Hosts")?
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
            default_locale: Locale::from_region(region.code()),
        };
        let source = Self::open_with_client(info, cache_dir, client).await?;
        if build_key.is_some() || cdn_key.is_some() {
            source.build_config().await?;
        }
        if fresh && let Some(dir) = source.cache_dir() {
            let path = checked_cache_path(dir, &route_file)?;
            fs::create_dir_all(path.parent().expect("regional route directory"))?;
            lychee_core::replace_output(&path, |w| w.write_all(&document))?;
        }
        Ok(source)
    }

    /// Open a route with fixed build and CDN digest references, such as .build.info.
    pub async fn open(info: BuildInfo) -> Result<Self> {
        Self::open_with_cache(info, None).await
    }

    /// Open a route with fixed build and CDN digest references and an optional disk cache directory.
    pub async fn open_with_cache(info: BuildInfo, cache_dir: Option<PathBuf>) -> Result<Self> {
        Self::open_with_client(info, cache_dir, client()?).await
    }

    async fn open_with_client(
        info: BuildInfo,
        cache_dir: Option<PathBuf>,
        client: HttpClient,
    ) -> Result<Self> {
        if info.cdn_path.split('/').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }) {
            return Err(Error::Invalid("CDN path"));
        }
        let bases: Vec<_> = info
            .cdn_hosts
            .iter()
            .filter(|host| {
                !host.is_empty()
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            })
            .map(|host| format!("https://{host}/{}", info.cdn_path))
            .collect();
        if bases.is_empty() {
            return Err(Error::Missing("CDN hosts".into()));
        }
        let mut out = Self {
            client,
            info,
            hosts: HostPool::new(bases),
            archives: Vec::new(),
            archive_group: None,
            archive_group_unavailable: AtomicBool::new(false),
            file_index: None,
            cache_dir,
            index_cache: Mutex::new(BTreeMap::new()),
        };
        let config = out.config(out.info.cdn_key).await?;
        let fields = config_fields(&config)?;
        out.archives = fields
            .get("archives")
            .into_iter()
            .flat_map(|s| s.split_whitespace())
            .map(hex)
            .collect::<Result<_>>()?;
        if out.archives.len() > 8192 {
            return Err(Error::Limit("CDN archive count"));
        }
        out.archive_group = fields.get("archive-group").map(|s| hex(s)).transpose()?;
        out.file_index = fields.get("file-index").map(|s| hex(s)).transpose()?;
        Ok(out)
    }

    /// Configure or clear the persistent local disk cache directory.
    pub fn with_cache_dir(mut self, cache_dir: Option<PathBuf>) -> Self {
        self.cache_dir = cache_dir;
        self
    }

    /// Configured persistent local disk cache directory, if any.
    pub fn cache_dir(&self) -> Option<&Path> {
        self.cache_dir.as_deref()
    }

    /// Pinned remote product and build identity.
    pub fn info(&self) -> &BuildInfo {
        &self.info
    }

    /// Read the pinned build configuration and verify its digest.
    pub async fn build_config(&self) -> Result<BuildConfig> {
        BuildConfig::parse(&self.config(self.info.build_key).await?)
    }

    fn cache_read(&self, class: &str, key: Key, suffix: &str, max: usize) -> Result<Option<Bytes>> {
        let Some(root) = &self.cache_dir else {
            return Ok(None);
        };
        match read_cache_blob(root, &blob_path(class, key, suffix), max) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn cache_remove(&self, class: &str, key: Key, suffix: &str) {
        if let Some(root) = &self.cache_dir {
            let relative = blob_path(class, key, suffix);
            if let Ok(path) = checked_cache_path(root, &relative) {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn cached_index_part(&self, index: Key, suffix: &str, max: usize) -> Result<Option<Bytes>> {
        match self.cache_read("index", index, suffix, max) {
            Err(Error::Limit("CDN cache object size")) => {
                self.cache_remove("index", index, suffix);
                Ok(None)
            }
            result => result,
        }
    }

    fn cache_write(&self, class: &str, key: Key, suffix: &str, bytes: &[u8]) {
        let Some(root) = &self.cache_dir else { return };
        let Ok(path) = checked_cache_path(root, &blob_path(class, key, suffix)) else {
            return;
        };
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_ok()
        {
            let _ = lychee_core::replace_output(&path, |w| w.write_all(bytes));
        }
    }

    async fn fetch_cdn_object(&self, url: &str, max: usize) -> Result<Bytes> {
        match self.client.get_bytes(url, max).await {
            Err(Error::Http(e)) if e.status() == Some(StatusCode::NOT_FOUND) => {
                Err(Error::Missing(url.into()))
            }
            result => result,
        }
    }

    async fn config(&self, key: Key) -> Result<Bytes> {
        if let Some(cached) = self.cache_read("config", key, "", CONFIG_MAX)? {
            match checked_config(&cached, key) {
                Ok(()) => return Ok(cached),
                Err(error) if lychee_core::is_offline() => return Err(error),
                Err(_) => {}
            }
            self.cache_remove("config", key, "");
        }
        let bytes = self
            .hosts
            .try_hosts(
                "CDN config".into(),
                |_| false,
                |base| async move {
                    let bytes = self
                        .fetch_cdn_object(&object_url(base, "config", key, ""), CONFIG_MAX)
                        .await?;
                    checked_config(&bytes, key)?;
                    Ok(bytes)
                },
            )
            .await?;
        self.cache_write("config", key, "", &bytes);
        Ok(bytes)
    }

    async fn loose(&self, key: Key, max: usize) -> Result<Option<Bytes>> {
        let (first, length) = match self.range(key, "", 0, 8, None).await {
            Ok(probe) => probe,
            Err(Error::Missing(_)) => return Ok(None),
            Err(Error::Http(err)) if err.status() == Some(StatusCode::FORBIDDEN) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if !first.starts_with(b"BLTE") {
            return Err(Error::Invalid("CDN BLTE signature"));
        }
        if length > max {
            return Err(Error::Limit("CDN encoded object"));
        }
        if length <= 8 {
            return Ok(Some(first));
        }
        if length <= LOOSE_CHUNK_BYTES {
            let (bytes, _) = self
                .range_with_retry(key, "", 0, length, Some(length))
                .await?;
            return Ok(Some(bytes));
        }
        let chunks: Vec<(usize, usize)> = (0..length)
            .step_by(LOOSE_CHUNK_BYTES)
            .map(|offset| (offset, (length - offset).min(LOOSE_CHUNK_BYTES)))
            .collect();
        let mut downloads = stream::iter(chunks)
            .map(|(offset, size)| self.range_with_retry(key, "", offset, size, Some(length)))
            .buffered(LOOSE_CONCURRENCY);
        let mut out = Vec::with_capacity(length);
        while let Some(chunk) = downloads.next().await {
            let (bytes, _) = chunk?;
            out.extend_from_slice(&bytes);
        }
        Ok(Some(Bytes::from(out)))
    }

    async fn range_with_retry(
        &self,
        key: Key,
        suffix: &str,
        offset: usize,
        size: usize,
        total: Option<usize>,
    ) -> Result<(Bytes, usize)> {
        match self.range(key, suffix, offset, size, total).await {
            Ok(ok) => Ok(ok),
            Err(Error::Http(ref err)) if !err.is_status() => {
                self.range(key, suffix, offset, size, total).await
            }
            Err(Error::Invalid("CDN range body length")) => {
                self.range(key, suffix, offset, size, total).await
            }
            Err(error) => Err(error),
        }
    }

    async fn range(
        &self,
        key: Key,
        suffix: &str,
        offset: usize,
        size: usize,
        total: Option<usize>,
    ) -> Result<(Bytes, usize)> {
        let end = offset
            .checked_add(size)
            .and_then(|end| end.checked_sub(1))
            .filter(|&end| end >= offset)
            .ok_or(Error::Invalid("CDN range extent"))?;
        self.hosts
            .try_hosts(
                format!("CDN object {}", hex_string(&key)),
                |e| matches!(e, Error::Invalid("CDN Content-Range mismatch")),
                |base| async move {
                    let url = object_url(base, "data", key, suffix);
                    let response = self
                        .client
                        .request(&url)?
                        .header(header::RANGE, format!("bytes={offset}-{end}"))
                        .send()
                        .await?;
                    if response.status() == StatusCode::NOT_FOUND {
                        return Err(Error::Missing(url));
                    }
                    let response = response.error_for_status()?;
                    if response.status() != StatusCode::PARTIAL_CONTENT {
                        return Err(Error::Invalid("CDN range status"));
                    }
                    let range = response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .and_then(|s| s.to_str().ok())
                        .and_then(|s| s.strip_prefix("bytes "))
                        .and_then(|s| s.split_once('/'))
                        .ok_or(Error::Invalid("CDN Content-Range"))?;
                    let (start, stop) = range
                        .0
                        .split_once('-')
                        .ok_or(Error::Invalid("CDN Content-Range"))?;
                    let length = range
                        .1
                        .parse::<usize>()
                        .map_err(|_| Error::Invalid("CDN Content-Range length"))?;
                    if start.parse() != Ok(offset)
                        || stop.parse() != Ok(end)
                        || length <= end
                        || total.is_some_and(|declared| declared != length)
                    {
                        return Err(Error::Invalid("CDN Content-Range mismatch"));
                    }
                    let bytes = read_body_bounded(response, size).await?;
                    if bytes.len() != size {
                        return Err(Error::Invalid("CDN range body length"));
                    }
                    Ok((bytes, length))
                },
            )
            .await
    }

    async fn fetch_full_index(&self, index: Key) -> Result<Bytes> {
        self.hosts
            .try_hosts(
                format!("CDN index {}", hex_string(&index)),
                |e| matches!(e, Error::Limit(_)),
                |base| async move {
                    self.fetch_cdn_object(
                        &object_url(base, "data", index, ".index"),
                        FULL_INDEX_MAX,
                    )
                    .await
                },
            )
            .await
    }

    async fn index_meta(&self, index: Key, prefer_full: bool) -> Result<CachedIndex> {
        if let Ok(guard) = self.index_cache.lock()
            && let Some(cached) = guard.get(&index)
        {
            return Ok(cached.clone());
        }
        let cached = self.load_index_meta(index, prefer_full).await?;
        let ends = cached.toc[..cached.layout.pages * 16].as_chunks::<16>().0;
        if ends.windows(2).any(|pair| pair[0] >= pair[1]) {
            self.evict_index(index);
            return Err(Error::Invalid("CDN index directory order"));
        }
        if let Ok(mut guard) = self.index_cache.lock() {
            guard.insert(index, cached.clone());
        }
        Ok(cached)
    }

    async fn load_index_meta(&self, index: Key, prefer_full: bool) -> Result<CachedIndex> {
        if let Some(full) = self.cached_index_part(index, ".index", FULL_INDEX_MAX)? {
            let size = full.len();
            let footer = full.slice(size.saturating_sub(28)..);
            if let Ok(layout) = Index::parse(&footer, index, size)
                && layout.pages > 0
            {
                let toc_start = layout.pages * layout.page_size;
                let toc = full.slice(toc_start..toc_start + layout.pages * 24);
                if Md5::digest(&toc)[..8] == footer[..8] {
                    return Ok(CachedIndex {
                        size,
                        layout,
                        toc,
                        full: Some(full),
                    });
                }
            }
            self.cache_remove("index", index, ".index");
        }
        if let Some(meta) = self.cached_index_part(index, ".meta", 36)? {
            let size = meta
                .first_chunk::<8>()
                .map(|bytes| u64::from_le_bytes(*bytes) as usize);
            let footer = meta.slice(meta.len().min(8)..);
            if let Some(size) = size
                && let Ok(layout) = Index::parse(&footer, index, size)
                && layout.pages > 0
                && let Some(toc) =
                    self.cached_index_part(index, ".toc", layout.pages.saturating_mul(24))?
                && toc.len() == layout.pages * 24
                && Md5::digest(&toc)[..8] == footer[..8]
            {
                return Ok(CachedIndex {
                    size,
                    layout,
                    toc,
                    full: None,
                });
            }
            self.cache_remove("index", index, ".meta");
            self.cache_remove("index", index, ".toc");
        }
        if prefer_full {
            match self.fetch_full_index(index).await {
                Ok(full) => {
                    let size = full.len();
                    if !(28..=FULL_INDEX_MAX).contains(&size) {
                        return Err(Error::Invalid("CDN index size"));
                    }
                    let footer = full.slice(size - 28..size);
                    let layout = Index::parse(&footer, index, size)?;
                    if layout.pages == 0 {
                        return Ok(CachedIndex {
                            size,
                            layout,
                            toc: Bytes::new(),
                            full: None,
                        });
                    }
                    let toc_start = layout.pages * layout.page_size;
                    let toc = full.slice(toc_start..toc_start + layout.pages * 24);
                    if Md5::digest(&toc)[..8] != footer[..8] {
                        return Err(Error::Invalid("CDN index directory checksum"));
                    }
                    self.cache_write("index", index, ".index", &full);
                    return Ok(CachedIndex {
                        size,
                        layout,
                        toc,
                        full: Some(full),
                    });
                }
                Err(Error::Limit(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let suffix = ".index";
        let (_, size) = self.range(index, suffix, 0, 1, None).await?;
        if !(28..=INDEX_MAX).contains(&size) {
            return Err(Error::Invalid("CDN index size"));
        }
        let (footer, _) = self.range(index, suffix, size - 28, 28, Some(size)).await?;
        let layout = Index::parse(&footer, index, size)?;
        if layout.pages == 0 {
            return Ok(CachedIndex {
                size,
                layout,
                toc: Bytes::new(),
                full: None,
            });
        }
        let (toc, _) = self
            .range(
                index,
                suffix,
                layout.pages * layout.page_size,
                layout.pages * 24,
                Some(size),
            )
            .await?;
        if Md5::digest(&toc)[..8] != footer[..8] {
            return Err(Error::Invalid("CDN index directory checksum"));
        }
        let mut meta = Vec::with_capacity(36);
        meta.extend_from_slice(&(size as u64).to_le_bytes());
        meta.extend_from_slice(&footer);
        self.cache_write("index", index, ".meta", &meta);
        self.cache_write("index", index, ".toc", &toc);
        Ok(CachedIndex {
            size,
            layout,
            toc,
            full: None,
        })
    }

    async fn locate(&self, key: Key, index: Key, object: Option<Key>) -> Result<Option<Span>> {
        let suffix = ".index";
        let CachedIndex {
            size,
            layout,
            toc,
            full,
        } = self.index_meta(index, object.is_some()).await?;
        let (ends, hashes) = toc.split_at(layout.pages * 16);
        let ends = ends.as_chunks::<16>().0;
        let page_idx = ends.partition_point(|end| end < &key);
        if page_idx == layout.pages {
            return Ok(None);
        }
        let expected_hash = &hashes[page_idx * 8..][..8];
        let page = if let Some(full) = full {
            let start = page_idx * layout.page_size;
            let page = full.slice(start..start + layout.page_size);
            if Md5::digest(&page)[..8] != *expected_hash {
                self.evict_index(index);
                return Err(Error::Invalid("CDN index page checksum"));
            }
            page
        } else {
            let page_suffix = format!(".p{page_idx}");
            if let Some(cached) = self.cached_index_part(index, &page_suffix, layout.page_size)?
                && cached.len() == layout.page_size
                && Md5::digest(&cached)[..8] == *expected_hash
            {
                cached
            } else {
                self.cache_remove("index", index, &page_suffix);
                let (page, _) = self
                    .range(
                        index,
                        suffix,
                        page_idx * layout.page_size,
                        layout.page_size,
                        Some(size),
                    )
                    .await?;
                if Md5::digest(&page)[..8] != *expected_hash {
                    return Err(Error::Invalid("CDN index page checksum"));
                }
                self.cache_write("index", index, &page_suffix, &page);
                page
            }
        };
        let count = layout
            .per_page
            .min(layout.entries - page_idx * layout.per_page);
        for entry in page.chunks_exact(layout.stride()).take(count) {
            if entry[..16] != key {
                continue;
            }
            let size = u32::from_be_bytes(array(entry, 16)?) as usize;
            let (object, offset) = match layout.offset_bytes {
                0 => (key, 0),
                4 => (
                    object.ok_or(Error::Invalid("CDN archive index object"))?,
                    u32::from_be_bytes(array(entry, 20)?) as usize,
                ),
                n => {
                    let ordinal = if n == 5 {
                        usize::from(entry[20])
                    } else {
                        usize::from(u16::from_be_bytes(array(entry, 20)?))
                    };
                    (
                        *self
                            .archives
                            .get(ordinal)
                            .ok_or(Error::Invalid("CDN archive ordinal"))?,
                        u32::from_be_bytes(array(entry, 16 + n)?) as usize,
                    )
                }
            };
            if size < 8 {
                return Err(Error::Invalid("CDN index span size"));
            }
            return Ok(Some(Span {
                object,
                offset,
                size,
            }));
        }
        Ok(None)
    }

    fn evict_index(&self, index: Key) {
        if let Ok(mut cache) = self.index_cache.lock() {
            cache.remove(&index);
        }
        for suffix in [".index", ".meta", ".toc"] {
            self.cache_remove("index", index, suffix);
        }
    }

    async fn read_span(&self, key: Key, span: Span, max: usize) -> Result<Bytes> {
        if span.size > max {
            return Err(Error::Limit("CDN encoded object"));
        }
        let (bytes, _) = self
            .range_with_retry(span.object, "", span.offset, span.size, None)
            .await?;
        if blte::encoding_key(&bytes)? == key {
            Ok(bytes)
        } else {
            Err(Error::Invalid("CDN BLTE encoding key"))
        }
    }

    async fn read_archived(&self, key: Key, max: usize) -> Result<Bytes> {
        let mut failure = Error::Missing(format!("CDN encoding key {}", hex_string(&key)));
        if let Some(index) = self.file_index {
            match self.locate(key, index, None).await {
                Ok(Some(span)) => {
                    return self.read_span(key, span, max).await.map_err(archive_error);
                }
                Ok(None) => {}
                Err(error) => remember_host_error(&mut failure, archive_error(error)),
            }
        }
        if let Some(index) = self.archive_group
            && !self.archive_group_unavailable.load(Ordering::Relaxed)
        {
            match self.locate(key, index, None).await {
                Ok(Some(span)) => {
                    return self.read_span(key, span, max).await.map_err(archive_error);
                }
                Ok(None) => {}
                // Individual archive indexes cover an unavailable optional group index.
                Err(Error::Missing(_)) if !self.archives.is_empty() => {
                    self.archive_group_unavailable
                        .store(true, Ordering::Relaxed);
                }
                Err(error) => remember_host_error(&mut failure, archive_error(error)),
            }
        }
        let mut lookups = stream::iter(self.archives.iter().copied())
            .map(|index| self.locate(key, index, Some(index)))
            .buffer_unordered(32);
        while let Some(hit) = lookups.next().await {
            let error = match hit {
                Ok(Some(span)) => match self.read_span(key, span, max).await {
                    Ok(bytes) => return Ok(bytes),
                    Err(error @ (Error::Limit(_) | Error::Invalid(_))) => return Err(error),
                    Err(error) => error,
                },
                Ok(None) => continue,
                Err(error) => error,
            };
            remember_host_error(&mut failure, archive_error(error));
        }
        Err(failure)
    }
}

impl ByteSource for Cdn {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> Result<Bytes> {
        if let Some(cached) = self.cache_read("data", key, "", max_bytes)? {
            if verify_cached_data(key, &cached).is_ok() {
                return Ok(cached);
            }
            self.cache_remove("data", key, "");
        }
        require_network()?;
        let bytes = match self.loose(key, max_bytes).await? {
            Some(bytes) if blte::encoding_key(&bytes)? == key => bytes,
            Some(_) => return Err(Error::Invalid("CDN loose BLTE encoding key")),
            None => self.read_archived(key, max_bytes).await?,
        };
        if self.cache_dir.is_some() {
            blte::verify_chunks(&bytes)?;
            self.cache_write("data", key, "", &bytes);
        }
        Ok(bytes)
    }

    fn default_locale(&self) -> Option<Locale> {
        self.info.default_locale
    }
}

fn verify_cached_data(key: Key, bytes: &[u8]) -> Result<()> {
    if blte::encoding_key(bytes)? != key {
        return Err(Error::Invalid("cached BLTE encoding key"));
    }
    blte::verify_chunks(bytes)
}

struct Span {
    object: Key,
    offset: usize,
    size: usize,
}
#[derive(Debug, Clone, Copy)]
struct Index {
    pages: usize,
    page_size: usize,
    entries: usize,
    per_page: usize,
    offset_bytes: usize,
}

impl Index {
    fn stride(&self) -> usize {
        20 + self.offset_bytes
    }

    fn parse(footer: &[u8], index: Key, size: usize) -> Result<Self> {
        if footer.len() != 28 || Md5::digest(footer)[..] != index {
            return Err(Error::Invalid("CDN index footer checksum"));
        }
        let offset_bytes = usize::from(footer[12]);
        if footer[8..11] != [1, 0, 0]
            || footer[13..16] != [4, 16, 8]
            || !matches!(offset_bytes, 0 | 4..=6)
        {
            return Err(Error::Unsupported("CDN index layout"));
        }
        let mut checked = [0; 20];
        checked[..12].copy_from_slice(&footer[8..20]);
        if Md5::digest(checked)[..8] != footer[20..] {
            return Err(Error::Invalid("CDN index footer guard"));
        }
        let page_size = usize::from(footer[11]) * 1024;
        let per_page = page_size / (20 + offset_bytes);
        let entries = u32(footer, 16)? as usize;
        if per_page == 0 || entries > 10_000_000 {
            return Err(Error::Invalid("CDN index entries"));
        }
        let pages = entries.div_ceil(per_page);
        if product(pages, page_size + 24)? + 28 != size {
            return Err(Error::Invalid("CDN index layout size"));
        }
        Ok(Self {
            pages,
            page_size,
            entries,
            per_page,
            offset_bytes,
        })
    }
}

// A missing advertised index or span leaves the lookup incomplete.
fn archive_error(error: Error) -> Error {
    match error {
        Error::Missing(resource) => {
            Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, resource))
        }
        error => error,
    }
}

fn validate_product(product: &str) -> Result<()> {
    if product.is_empty()
        || !product
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(Error::Invalid("CDN product"));
    }
    Ok(())
}

fn resolve_version(
    bytes: &[u8],
    region: Region,
    build_key: Option<Key>,
    cdn_key: Option<Key>,
) -> Result<(Key, Key, String)> {
    let versions = manifest(bytes, "Region")?;
    let version = versions
        .get(region.code())
        .ok_or_else(|| Error::Missing(format!("{} version route", region.code())))?;
    let current_build = hex(field(version, "BuildConfig")?)?;
    let current_cdn = hex(field(version, "CDNConfig")?)?;
    let build = build_key.unwrap_or(current_build);
    let cdn = cdn_key.unwrap_or(current_cdn);
    let label = if build == current_build {
        field(version, "VersionsName")?
    } else {
        ""
    };
    Ok((build, cdn, label.to_owned()))
}

/// Parse the canonical 32 hexadecimal digits of a CASC key.
pub fn parse_key(text: &str) -> Result<Key> {
    hex(text)
}

/// Relative sharded cache path, including any index part suffix.
pub fn blob_path(class: &str, key: Key, suffix: &str) -> PathBuf {
    let hash = hex_string(&key);
    Path::new(class)
        .join(&hash[..2])
        .join(&hash[2..4])
        .join(format!("{hash}{suffix}"))
}

/// Return relative shared-CAS paths reachable from a pinned pair. An error means
/// reachability could not be established and the caller must skip pruning.
/// Both pinned config blobs are required. A nonempty data directory also requires
/// the build's verified encoding blob to establish which data objects are reachable.
pub fn collect_cached_build_keys(
    dir: &Path,
    build_key: Key,
    cdn_key: Key,
) -> Result<BTreeSet<PathBuf>> {
    cache_metadata(dir)?;
    for class in ["config", "index", "data"] {
        match cache_metadata(&dir.join(class)) {
            Ok(_) => (),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let mut inventory = CachedBuildInventory::default();
    for class in ["index", "data"] {
        let mut dirs = vec![PathBuf::from(class)];
        while let Some(path) = dirs.pop() {
            let entries = match fs::read_dir(dir.join(&path)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                result => result?,
            };
            for entry in entries {
                let entry = entry?;
                let metadata = cache_metadata(&entry.path())?;
                let name = entry.file_name();
                let relative = path.join(&name);
                inventory.record(&relative, metadata.is_file().then_some(metadata.len()));
                if metadata.is_dir()
                    && path.components().count() < 3
                    && name.to_str().is_some_and(|n| hex::<1>(n).is_ok())
                {
                    dirs.push(relative);
                }
            }
        }
    }
    inventory.verify_build(build_key, cdn_key, |rel| checked_cache_path(dir, rel))?;
    Ok(inventory.into_retained())
}

/// Reachability and verification shared by pinned builds within one locked cache scan.
#[derive(Default)]
pub struct CachedBuildInventory {
    data: BTreeMap<Key, (PathBuf, u64)>,
    index_parts: BTreeMap<Key, BTreeMap<String, PathBuf>>,
    configs: BTreeMap<Key, Bytes>,
    encodings: BTreeSet<(Key, Key, usize)>,
    retained: BTreeSet<PathBuf>,
    has_data: bool,
}

impl CachedBuildInventory {
    /// Record an entry relative to the CDN cache, including directories in the data class.
    pub fn record(&mut self, relative: &Path, file_bytes: Option<u64>) {
        let mut parts = relative.iter();
        let Some(class) = parts.next().and_then(|s| s.to_str()) else {
            return;
        };
        self.has_data |= class == "data" && parts.clone().next().is_some();
        let Some(bytes) = file_bytes else { return };
        if !matches!(class, "data" | "index") {
            return;
        }
        let (Some(first), Some(second), Some(name), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return;
        };
        let Some((digest, suffix)) = name.to_str().and_then(|name| name.split_at_checked(32))
        else {
            return;
        };
        let Ok(key) = hex::<16>(digest) else { return };
        #[cfg(windows)]
        let matches = first.eq_ignore_ascii_case(std::ffi::OsStr::new(&digest[..2]))
            && second.eq_ignore_ascii_case(std::ffi::OsStr::new(&digest[2..4]));
        #[cfg(not(windows))]
        let matches = first == &digest[..2]
            && second == &digest[2..4]
            && !digest.bytes().any(|c| c.is_ascii_uppercase());
        if !matches {
            return;
        }
        #[cfg(windows)]
        let suffix = &*suffix.to_ascii_lowercase();
        match class {
            "data" if suffix.is_empty() => {
                self.data.insert(key, (relative.to_owned(), bytes));
            }
            "index"
                if matches!(suffix, ".index" | ".meta" | ".toc")
                    || suffix
                        .strip_prefix(".p")
                        .is_some_and(|n| n.parse::<usize>().is_ok()) =>
            {
                self.index_parts
                    .entry(key)
                    .or_default()
                    .insert(suffix.to_owned(), relative.to_owned());
            }
            _ => {}
        }
    }

    fn config(&mut self, key: Key, read: &impl Fn(&Path, usize) -> Result<Bytes>) -> Result<Bytes> {
        if let Some(bytes) = self.configs.get(&key) {
            return Ok(bytes.clone());
        }
        let path = blob_path("config", key, "");
        let bytes = read(&path, CONFIG_MAX)?;
        checked_config(&bytes, key)?;
        self.retained.insert(path);
        self.configs.insert(key, bytes.clone());
        Ok(bytes)
    }

    /// Authenticate one build's configs and reachable local objects before any deletion.
    /// Resolve relative paths against the same link-checked inventory for every build.
    /// Returns whether this build's encoding was required and verified. Discard the
    /// inventory on error.
    pub fn verify_build(
        &mut self,
        build_key: Key,
        cdn_key: Key,
        resolve: impl Fn(&Path) -> Result<PathBuf> + Sync,
    ) -> Result<bool> {
        let read = |relative: &Path, limit| read_cache_file(&resolve(relative)?, limit);
        let build_bytes = self.config(build_key, &read)?;
        let cdn_bytes = self.config(cdn_key, &read)?;
        let build = BuildConfig::parse(&build_bytes)?;
        let mut indexes = BTreeSet::new();
        for (field, value) in config_fields(&cdn_bytes)? {
            if matches!(
                field.trim_start_matches("patch-"),
                "archives" | "archive-group" | "file-index"
            ) {
                for word in value.split_whitespace() {
                    indexes.insert(hex::<16>(word)?);
                }
            }
        }
        for key in &indexes {
            if let Some(parts) = self.index_parts.remove(key) {
                verify_cached_index(*key, &parts, &read)?;
                self.retained.extend(parts.into_values());
            }
        }
        let encoding_path = self.data.get(&build.encoding_key).map(|(p, _)| p.clone());
        let mut pending = BTreeMap::new();
        let mut retain = |key| {
            if key != build.encoding_key
                && let Some(path) = self.data.remove(&key)
            {
                pending.insert(key, path);
            }
        };
        for key in indexes {
            retain(key);
        }
        for field in config_fields(&build_bytes)?.values() {
            for word in field.split_whitespace() {
                if let Ok(key) = hex::<16>(word) {
                    retain(key);
                }
            }
        }
        // All three declarations participate in authentication. A different claimed
        // content digest or decoded size must still fail even if the encoding key was seen.
        if self.has_data
            && self.encodings.insert((
                build.encoding_key,
                build.encoding_content,
                build.encoding_bytes,
            ))
        {
            let Some(path) = encoding_path else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!(
                        "missing cached encoding object {}",
                        blob_path("data", build.encoding_key, "").display()
                    ),
                )
                .into());
            };
            let encoded = read(&path, CACHED_DATA_MAX)?;
            crate::casc::visit_build_keys(&build, encoded, retain)?;
            self.retained.insert(path);
        }
        let pending: Vec<_> = pending.into_iter().collect();
        let mut remaining = pending.as_slice();
        // Bound concurrent file buffers by the same byte budget as a single cache object.
        while !remaining.is_empty() {
            let mut budget = CACHED_DATA_MAX as u64;
            let count = remaining
                .iter()
                .take_while(|(_, (_, bytes))| {
                    if let Some(left) = budget.checked_sub(*bytes) {
                        budget = left;
                        true
                    } else {
                        false
                    }
                })
                .count()
                .max(1);
            let (batch, rest) = remaining.split_at(count);
            if let Some(error) = batch.par_iter().find_map_first(|(key, (path, _))| {
                read(path, CACHED_DATA_MAX)
                    .and_then(|bytes| verify_prunable_data(*key, &bytes))
                    .err()
            }) {
                return Err(error);
            }
            remaining = rest;
        }
        self.retained
            .extend(pending.into_iter().map(|(_, (path, _))| path));
        Ok(self.has_data)
    }

    /// Return the reachable relative paths after every registered build has verified.
    pub fn into_retained(self) -> BTreeSet<PathBuf> {
        self.retained
    }
}

fn verify_prunable_data(key: Key, bytes: &[u8]) -> Result<()> {
    verify_cached_data(key, bytes)?;
    // A chunked object's key covers only its header. A zero frame digest
    // permits decoding, but cannot authenticate the payload before deletion.
    let header = u32::from_be_bytes(array(bytes, 4)?) as usize;
    if header != 0
        && bytes[12..header]
            .as_chunks::<24>()
            .0
            .iter()
            .any(|frame| frame[8..] == [0; 16])
    {
        return Err(Error::Unsupported(
            "pruning cached BLTE frames without checksums",
        ));
    }
    Ok(())
}

fn verify_cached_index(
    key: Key,
    parts: &BTreeMap<String, PathBuf>,
    read_blob: &impl Fn(&Path, usize) -> Result<Bytes>,
) -> Result<()> {
    let read = |suffix: &str, limit| {
        parts
            .get(suffix)
            .map(|path| read_blob(path, limit))
            .transpose()
    };
    let full = read(".index", FULL_INDEX_MAX)?;
    let meta = read(".meta", 36)?;
    let (size, footer) = if let Some(full) = &full {
        (full.len(), &full[full.len().saturating_sub(28)..])
    } else if let Some(meta) = &meta {
        let size = usize::try_from(u64::from_le_bytes(array(meta, 0)?))
            .map_err(|_| Error::Limit("CDN index size"))?;
        (size, &meta[8..])
    } else {
        return Err(Error::Invalid("missing cached CDN index footer"));
    };
    let layout = Index::parse(footer, key, size)?;
    if let Some(meta) = &meta
        && (meta.get(..8) != Some(&(size as u64).to_le_bytes()) || meta.get(8..) != Some(footer))
    {
        return Err(Error::Invalid("cached CDN index metadata"));
    }
    let toc_size = layout.pages * 24;
    let page_bytes = layout.pages * layout.page_size;
    let full_toc = full.as_ref().map(|f| &f[page_bytes..page_bytes + toc_size]);
    let toc = read(".toc", toc_size)?;
    for bytes in [toc.as_deref(), full_toc].into_iter().flatten() {
        if bytes.len() != toc_size || Md5::digest(bytes)[..8] != footer[..8] {
            return Err(Error::Invalid("CDN index directory checksum"));
        }
    }
    let toc = toc.as_deref().or(full_toc);
    let check_page = |number: usize, bytes: &[u8]| {
        let hash = toc.and_then(|t| t[layout.pages * 16..].as_chunks::<8>().0.get(number));
        if bytes.len() != layout.page_size || !hash.is_some_and(|h| Md5::digest(bytes)[..8] == *h) {
            return Err(Error::Invalid("CDN index page checksum"));
        }
        Ok(())
    };
    if let Some(full) = &full {
        for (n, bytes) in full[..page_bytes]
            .chunks_exact(layout.page_size)
            .enumerate()
        {
            check_page(n, bytes)?;
        }
    }
    for (suffix, path) in parts {
        if let Some(page) = suffix.strip_prefix(".p").and_then(|n| n.parse().ok()) {
            check_page(page, &read_blob(path, layout.page_size)?)?;
        }
    }
    Ok(())
}

fn cache_metadata(path: &Path) -> Result<fs::Metadata> {
    reject_symlink_or_reparse(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::InvalidData => Error::Invalid("linked CDN cache entry"),
        _ => e.into(),
    })
}

fn checked_cache_path(dir: &Path, relative: &Path) -> Result<PathBuf> {
    let mut path = dir.to_owned();
    for component in std::iter::once(None).chain(relative.components().map(Some)) {
        if let Some(component) = component {
            path.push(component);
        }
        match cache_metadata(&path) {
            Ok(_) => (),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(path)
}

fn read_cache_blob(dir: &Path, relative: &Path, limit: usize) -> Result<Bytes> {
    read_cache_file(&checked_cache_path(dir, relative)?, limit)
}

fn read_cache_file(path: &Path, limit: usize) -> Result<Bytes> {
    read_bounded(path, limit)
        .map(Bytes::from)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidData => Error::Limit("CDN cache object size"),
            _ => e.into(),
        })
}

async fn manifest_document(
    client: &HttpClient,
    region: Region,
    product: &str,
    doc: &'static str,
) -> Result<Bytes> {
    require_network()?;
    let host = region.version_host();
    for base in [
        format!("https://{host}"),
        format!("https://{host}/v2/products"),
    ] {
        if let Ok(bytes) = client
            .get_bytes(&format!("{base}/{product}/{doc}"), 1 << 20)
            .await
        {
            return Ok(bytes);
        }
    }
    let product = product.to_owned();
    tokio::task::spawn_blocking(move || ribbit(region, &product, doc))
        .await
        .map_err(|_| Error::Invalid("Ribbit task"))?
}

fn client() -> Result<HttpClient> {
    HttpClient::new(Duration::from_secs(10), Duration::from_secs(15))
}

fn object_url(base: &str, class: &str, key: Key, suffix: &str) -> String {
    let hash = hex_string(&key);
    format!(
        "{base}/{class}/{}/{}/{hash}{suffix}",
        &hash[..2],
        &hash[2..4]
    )
}

fn manifest<'a>(
    bytes: &'a [u8],
    first_column: &str,
) -> Result<BTreeMap<&'a str, BTreeMap<&'a str, &'a str>>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid("CDN manifest encoding"))?;
    let prefix = format!("{first_column}!");
    let mut lines = text.lines().skip_while(|line| !line.starts_with(&prefix));
    let names: Vec<_> = lines
        .next()
        .ok_or(Error::Invalid("CDN manifest header"))?
        .split('|')
        .map(|s| s.split('!').next().unwrap_or_default())
        .collect();
    let mut out = BTreeMap::new();
    for line in lines.take_while(|line| !line.starts_with("--")) {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let cells: Vec<_> = line.split('|').collect();
        if cells.len() != names.len() {
            return Err(Error::Invalid("CDN manifest row"));
        }
        out.insert(cells[0], names.iter().copied().zip(cells).collect());
    }
    Ok(out)
}

fn ribbit(region: Region, product: &str, doc: &str) -> Result<Bytes> {
    let host = if region == Region::Cn {
        region.version_host()
    } else {
        format!("{}.ribbit.blizzard.com", region.code())
    };
    let mut last = Error::Missing("Ribbit endpoint".into());
    let timeout = Duration::from_secs(6);
    for address in (host.as_str(), 1119).to_socket_addrs()?.take(4) {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(mut socket) => {
                socket.set_read_timeout(Some(timeout))?;
                socket.set_write_timeout(Some(timeout))?;
                write!(socket, "v1/products/{product}/{doc}\r\n")?;
                let mut bytes = Vec::new();
                socket.take((1 << 20) + 1).read_to_end(&mut bytes)?;
                if bytes.len() > 1 << 20 {
                    return Err(Error::Limit("Ribbit response"));
                }
                return Ok(Bytes::from(bytes));
            }
            Err(error) => last = error.into(),
        }
    }
    Err(last)
}

fn field<'a>(map: &BTreeMap<&str, &'a str>, name: &str) -> Result<&'a str> {
    map.get(name)
        .copied()
        .ok_or(Error::Invalid("CDN manifest field"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_build_digest_gets_live_version() {
        let doc = format!(
            "Region!STRING:0|BuildConfig!HEX:16|CDNConfig!HEX:16|VersionsName!String:0\nus|{}|{}|1.2.3.4\n",
            hex_string(&[1; 16]),
            hex_string(&[2; 16])
        );
        for (pin, expected) in [([1; 16], "1.2.3.4"), ([3; 16], "")] {
            let (build, cdn, label) =
                resolve_version(doc.as_bytes(), Region::Us, Some(pin), Some([4; 16])).unwrap();
            assert_eq!((build, cdn, label.as_str()), (pin, [4; 16], expected));
        }
    }

    #[test]
    fn linked_cache_classes_are_rejected_before_reading_configs() {
        for class in ["config", "index", "data"] {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("target");
            fs::create_dir(&target).unwrap();
            #[cfg(windows)]
            assert!(
                std::process::Command::new("cmd.exe")
                    .args(["/D", "/C", "mklink", "/J", class, "target"])
                    .current_dir(dir.path())
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, dir.path().join(class)).unwrap();
            assert!(matches!(
                collect_cached_build_keys(dir.path(), [1; 16], [2; 16]),
                Err(Error::Invalid("linked CDN cache entry"))
            ));
        }
    }

    fn raw_blte(payload: &[u8]) -> Bytes {
        let mut bytes = b"BLTE\0\0\0\0N".to_vec();
        bytes.extend_from_slice(payload);
        Bytes::from(bytes)
    }

    #[tokio::test]
    async fn persistent_disk_cache_serves_verified_configs_and_blte_offline() {
        let dir = tempfile::tempdir().unwrap();
        let encoded = raw_blte(b"cached payload");
        let encoded_key = blte::encoding_key(&encoded).unwrap();
        let build_cfg_bytes = format!(
            "encoding = {} {}\nencoding-size = {} {}\nroot = {}\n",
            hex_string(&Md5::digest(b"cached payload")),
            hex_string(&encoded_key),
            14,
            encoded.len(),
            hex_string(&[0xaa; 16]),
        )
        .into_bytes();
        let build_key: Key = Md5::digest(&build_cfg_bytes).into();
        let cdn_cfg_bytes = b"archives =\n".to_vec();
        let cdn_key: Key = Md5::digest(&cdn_cfg_bytes).into();

        let seed = |class: &str, key: Key, data: &[u8]| {
            let h = hex_string(&key);
            let path = dir.path().join(class).join(&h[..2]).join(&h[2..4]).join(&h);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        };
        seed("config", cdn_key, &cdn_cfg_bytes);
        seed("config", build_key, &build_cfg_bytes);
        seed("data", encoded_key, &encoded);

        // Unreachable host proves everything is served cleanly from verified disk cache.
        let info = BuildInfo {
            product: "wow".into(),
            region: "cn".into(),
            version: "12.1.5.70961".into(),
            build_key,
            cdn_key,
            cdn_path: "tpr/wow".into(),
            cdn_hosts: vec!["127.0.0.1".into()],
            default_locale: Some(Locale::ZhCn),
        };
        let cdn = Cdn::open_with_cache(info, Some(dir.path().to_path_buf()))
            .await
            .unwrap();
        assert_eq!(cdn.cache_dir(), Some(dir.path()));
        assert_eq!(cdn.default_locale(), Some(Locale::ZhCn));
        let parsed = cdn.build_config().await.unwrap();
        assert_eq!(parsed.encoding_key, encoded_key);
        let fetched = cdn.read_encoded(encoded_key, 1024).await.unwrap();
        assert_eq!(fetched, encoded);
    }

    #[tokio::test]
    async fn unordered_index_directory_is_rejected_and_evicted_on_admission() {
        let dir = tempfile::tempdir().unwrap();
        let config = b"archives =\n";
        let cdn_key = Md5::digest(config).into();
        seed(dir.path(), "config", cdn_key, "", config);
        let info = BuildInfo {
            product: "wow".into(),
            region: "us".into(),
            version: String::new(),
            build_key: [0; 16],
            cdn_key,
            cdn_path: "tpr/wow".into(),
            cdn_hosts: vec!["127.0.0.1".into()],
            default_locale: None,
        };
        let cdn = Cdn::open_with_cache(info, Some(dir.path().to_owned()))
            .await
            .unwrap();
        let mut index = vec![0u8; 2 * 4096 + 48 + 28];
        let (payload, footer) = index.split_at_mut(2 * 4096 + 48);
        let toc = &mut payload[2 * 4096..];
        toc[..16].fill(2);
        toc[16..32].fill(1);
        footer[..8].copy_from_slice(&Md5::digest(toc)[..8]);
        footer[8..16].copy_from_slice(&[1, 0, 0, 4, 4, 4, 16, 8]);
        footer[16..20].copy_from_slice(&171u32.to_le_bytes());
        let mut guard = [0; 20];
        guard[..12].copy_from_slice(&footer[8..20]);
        footer[20..].copy_from_slice(&Md5::digest(guard)[..8]);
        let key = Md5::digest(footer).into();
        let path = seed(dir.path(), "index", key, ".index", &index);
        assert!(matches!(
            cdn.locate([1; 16], key, Some(key)).await,
            Err(Error::Invalid("CDN index directory order"))
        ));
        assert!(!dir.path().join(path).exists());
    }

    fn seed(dir: &Path, class: &str, key: Key, suffix: &str, bytes: &[u8]) -> PathBuf {
        let path = blob_path(class, key, suffix);
        let file = dir.join(&path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
        path
    }

    #[tokio::test]
    async fn pinned_products_share_verified_blobs_offline() {
        // Isolate the environment switch from concurrent network tests.
        if std::env::var_os("LYCHEE_TEST_PINNED_CHILD").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "cdn::tests::pinned_products_share_verified_blobs_offline",
                ])
                .env("LYCHEEDEV_OFFLINE", "1")
                .env("LYCHEE_TEST_PINNED_CHILD", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let cdn_bytes = b"archives =\n";
        let cdn_key = Md5::digest(cdn_bytes).into();
        let blob = raw_blte(b"shared");
        let key = blte::encoding_key(&blob).unwrap();
        let build = format!(
            "encoding = {0} {1}\nencoding-size = 6 15\nroot = {0}\n",
            hex_string(&[2; 16]),
            hex_string(&key)
        );
        let build_key = Md5::digest(&build).into();
        let build_path = seed(dir, "config", build_key, "", build.as_bytes());
        seed(dir, "config", cdn_key, "", cdn_bytes);
        seed(dir, "data", key, "", &blob);
        let routes = dir.join("routes/us");
        fs::create_dir_all(&routes).unwrap();
        let open = async |product: &str| {
            Cdn::discover_pinned_with_cache(
                Region::Us,
                product,
                Some(build_key),
                Some(cdn_key),
                Some(dir.to_owned()),
            )
            .await
        };
        assert!(matches!(open("wow").await, Err(Error::Missing(_))));
        for product in ["wow", "wowt"] {
            fs::write(
                routes.join(product),
                b"Name!STRING:0|Path!STRING:0|Hosts!STRING:0\nus|tpr/wow|127.0.0.1",
            )
            .unwrap();
            let source = open(product).await.unwrap();
            assert_eq!(source.info().product, product);
            assert!(source.info().version.is_empty());
            assert_eq!(source.read_encoded(key, 100).await.unwrap(), blob);
        }
        fs::write(dir.join(build_path), b"incorrect config").unwrap();
        assert!(matches!(
            open("wow").await,
            Err(Error::Invalid("CASC config content checksum"))
        ));
    }

    #[test]
    fn cached_roots_include_encoded_content_and_index_parts() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let root_blob = raw_blte(b"root");
        let root_ckey: Key = Md5::digest(b"root").into();
        let root_ekey = blte::encoding_key(&root_blob).unwrap();
        let mut page = vec![0u8; 1024];
        page[0] = 1;
        page[5] = 4;
        page[6..22].copy_from_slice(&root_ckey);
        page[22..38].copy_from_slice(&root_ekey);
        let mut enc = vec![0u8; 22];
        enc[..7].copy_from_slice(b"EN\x01\x10\x10\0\x01");
        enc[12] = 1;
        enc.extend(root_ckey);
        enc.extend(Md5::digest(&page));
        enc.extend(page);
        let enc_blob = raw_blte(&enc);
        let ekey = blte::encoding_key(&enc_blob).unwrap();
        let build = format!(
            "encoding = {} {}\nencoding-size = {} {}\nroot = {}\n",
            hex_string(&Md5::digest(&enc)),
            hex_string(&ekey),
            enc.len(),
            enc_blob.len(),
            hex_string(&root_ckey)
        );
        let (index, index_bytes) = build_archive_index(&[(root_ekey, root_blob.len() as u32, 0)]);
        let page = &index_bytes[..4096];
        let toc = &index_bytes[4096..4096 + 24];
        let mut meta = (index_bytes.len() as u64).to_le_bytes().to_vec();
        meta.extend_from_slice(&index_bytes[4096 + 24..]);
        let archive_blob = raw_blte(b"archive");
        let archive_key = blte::encoding_key(&archive_blob).unwrap();
        let (file_index, file_index_bytes) =
            build_archive_index(&[(ekey, enc_blob.len() as u32, 0)]);
        let cdn = format!(
            "archive-group = {}\narchives = {}\nfile-index = {}\n",
            hex_string(&index),
            hex_string(&archive_key),
            hex_string(&file_index)
        );
        let build_key = Md5::digest(&build).into();
        let cdn_key = Md5::digest(&cdn).into();
        let expected = BTreeSet::from([
            seed(dir, "config", build_key, "", build.as_bytes()),
            seed(dir, "config", cdn_key, "", cdn.as_bytes()),
            seed(dir, "data", ekey, "", &enc_blob),
            seed(dir, "data", root_ekey, "", &root_blob),
            seed(dir, "index", index, ".meta", &meta),
            seed(dir, "index", index, ".toc", toc),
            seed(dir, "index", index, ".p0", page),
            seed(dir, "data", archive_key, "", &archive_blob),
            seed(dir, "index", file_index, ".index", &file_index_bytes),
        ]);
        seed(dir, "index", [41; 16], ".index", b"");
        seed(dir, "data", [41; 16], "", b"");
        assert_eq!(
            collect_cached_build_keys(dir, build_key, cdn_key).unwrap(),
            expected
        );
        for conflicting in [
            build.replace(&hex_string(&Md5::digest(&enc)), &hex_string(&[0; 16])),
            build.replace(
                &format!("encoding-size = {}", enc.len()),
                "encoding-size = 1",
            ),
        ] {
            let mut inventory = CachedBuildInventory::default();
            for path in &expected {
                inventory.record(path, Some(dir.join(path).metadata().unwrap().len()));
            }
            assert!(
                inventory
                    .verify_build(build_key, cdn_key, |rel| checked_cache_path(dir, rel))
                    .unwrap()
            );
            let other = Md5::digest(&conflicting).into();
            seed(dir, "config", other, "", conflicting.as_bytes());
            assert!(
                inventory
                    .verify_build(other, cdn_key, |rel| checked_cache_path(dir, rel))
                    .is_err()
            );
        }
        for (key, suffix, bytes) in [
            (index, ".meta", meta.as_slice()),
            (index, ".toc", toc),
            (index, ".p0", page),
            (file_index, ".index", &file_index_bytes[..]),
        ] {
            let mut damaged = bytes.to_vec();
            damaged[0] ^= 1;
            seed(dir, "index", key, suffix, &damaged);
            assert!(
                collect_cached_build_keys(dir, build_key, cdn_key).is_err(),
                "{suffix}"
            );
            seed(dir, "index", key, suffix, bytes);
        }
        let mut unchecked = b"BLTE\0\0\0\x24\x0f\0\0\x01".to_vec();
        unchecked.extend(5_u32.to_be_bytes());
        unchecked.extend(4_u32.to_be_bytes());
        unchecked.extend([0; 16]);
        unchecked.extend(b"Nroot");
        let unchecked_key = blte::encoding_key(&unchecked).unwrap();
        let config = format!("archives = {}\n", hex_string(&unchecked_key));
        let config_key = Md5::digest(&config).into();
        seed(dir, "config", config_key, "", config.as_bytes());
        seed(dir, "data", unchecked_key, "", &unchecked);
        assert!(matches!(
            collect_cached_build_keys(dir, build_key, config_key),
            Err(Error::Unsupported(
                "pruning cached BLTE frames without checksums"
            ))
        ));
        for (class, key, contents) in [
            ("config", build_key, build.as_bytes()),
            ("config", cdn_key, cdn.as_bytes()),
            ("data", ekey, &enc_blob[..]),
        ] {
            fs::remove_file(dir.join(blob_path(class, key, ""))).unwrap();
            assert!(
                matches!(collect_cached_build_keys(dir, build_key, cdn_key), Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound)
            );
            seed(dir, class, key, "", contents);
        }
    }

    fn build_archive_index(entries: &[(Key, u32, u32)]) -> (Key, Bytes) {
        let mut sorted = entries.to_vec();
        sorted.sort_by_key(|(k, _, _)| *k);
        let page_size = 4096usize;
        let stride = 24usize;
        let mut page = vec![0u8; page_size];
        for (i, (key, size, offset)) in sorted.iter().enumerate() {
            let at = i * stride;
            page[at..at + 16].copy_from_slice(key);
            page[at + 16..at + 20].copy_from_slice(&size.to_be_bytes());
            page[at + 20..at + 24].copy_from_slice(&offset.to_be_bytes());
        }
        let last_key = sorted.last().map(|(k, _, _)| *k).unwrap_or([0; 16]);
        let page_hash = Md5::digest(&page);
        let mut toc = Vec::with_capacity(24);
        toc.extend_from_slice(&last_key);
        toc.extend_from_slice(&page_hash[..8]);
        let toc_hash = Md5::digest(&toc);

        let mut footer = [0u8; 28];
        footer[..8].copy_from_slice(&toc_hash[..8]);
        footer[8..16].copy_from_slice(&[1, 0, 0, 4, 4, 4, 16, 8]);
        footer[16..20].copy_from_slice(&(sorted.len() as u32).to_le_bytes());
        let mut checked = [0u8; 20];
        checked[..12].copy_from_slice(&footer[8..20]);
        let guard = Md5::digest(checked);
        footer[20..28].copy_from_slice(&guard[..8]);

        let index_key: Key = Md5::digest(footer).into();
        let mut raw = Vec::with_capacity(page_size + toc.len() + footer.len());
        raw.extend_from_slice(&page);
        raw.extend_from_slice(&toc);
        raw.extend_from_slice(&footer);
        (index_key, Bytes::from(raw))
    }

    fn spawn_mock_http(
        handler: impl Fn(&str, Option<(usize, usize)>) -> Vec<u8> + Send + Sync + 'static,
    ) -> String {
        use std::io::BufRead;
        use std::net::TcpListener;
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = req_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                            && let Some((a, b)) = rest.trim().split_once('-')
                            && let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>())
                        {
                            range = Some((start, end));
                        }
                    }
                    let resp = handler(&path, range);
                    let _ = stream.write_all(&resp);
                    let _ = stream.flush();
                });
            }
        });
        format!("http://127.0.0.1:{port}/tpr/wow")
    }

    fn http_response(status: &str, body: &[u8], range: Option<(usize, usize)>) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some((start, end)) = range {
            let slice = &body[start..=end];
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                slice.len()
            );
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(slice);
        } else {
            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            out.extend_from_slice(header.as_bytes());
            out.extend_from_slice(body);
        }
        out
    }

    #[tokio::test]
    async fn demotes_forbidden_host_and_falls_back_past_missing_archive_group() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let chunk = b"Nfirst archived record";
        let mut payload1 = b"BLTE\0\0\0\x24\x0f\0\0\x01".to_vec();
        payload1.extend((chunk.len() as u32).to_be_bytes());
        payload1.extend((chunk.len() as u32 - 1).to_be_bytes());
        payload1.extend(Md5::digest(chunk));
        payload1.extend(chunk);
        let payload1 = Bytes::from(payload1);
        let payload2 = raw_blte(b"second archived record");
        let key1 = blte::encoding_key(&payload1).unwrap();
        let key2 = blte::encoding_key(&payload2).unwrap();
        let missing_key = [0xfe; 16];
        let archive_group_key = [0x51; 16];

        let mut archive_blob = Vec::new();
        archive_blob.extend_from_slice(&payload1);
        let offset2 = archive_blob.len() as u32;
        archive_blob.extend_from_slice(&payload2);
        let archive_blob = Bytes::from(archive_blob);

        let (archive_key, index_bytes) = build_archive_index(&[
            (key1, payload1.len() as u32, 0),
            (key2, payload2.len() as u32, offset2),
        ]);

        let bad_hits = Arc::new(AtomicUsize::new(0));
        let bad_hits_clone = Arc::clone(&bad_hits);
        let bad_base = spawn_mock_http(move |_path, _range| {
            bad_hits_clone.fetch_add(1, Ordering::Relaxed);
            http_response("403 Forbidden", b"forbidden", None)
        });

        let index_path = format!(
            "/tpr/wow/data/{}/{}/{}.index",
            &hex_string(&archive_key)[..2],
            &hex_string(&archive_key)[2..4],
            hex_string(&archive_key)
        );
        let data_path = format!(
            "/tpr/wow/data/{}/{}/{}",
            &hex_string(&archive_key)[..2],
            &hex_string(&archive_key)[2..4],
            hex_string(&archive_key)
        );
        let mut corrupt_index = index_bytes.to_vec();
        corrupt_index[0] ^= 1;
        let good_base = spawn_mock_http(move |path, range| {
            if path == index_path {
                http_response("200 OK", &index_bytes, range)
            } else if path == data_path {
                http_response("200 OK", &archive_blob, range)
            } else {
                http_response("404 Not Found", b"not found", None)
            }
        });

        let mut cdn = Cdn {
            client: client().unwrap(),
            info: BuildInfo {
                product: "wow".into(),
                region: "us".into(),
                version: "12.1.7.71238".into(),
                build_key: [0; 16],
                cdn_key: [0; 16],
                cdn_path: "tpr/wow".into(),
                cdn_hosts: vec!["level3.blizzard.com".into(), "us.cdn.blizzard.com".into()],
                default_locale: Some(Locale::EnUs),
            },
            hosts: HostPool::new(vec![bad_base, good_base.clone()]),
            archives: vec![archive_key],
            archive_group: Some(archive_group_key),
            archive_group_unavailable: AtomicBool::new(false),
            file_index: None,
            cache_dir: None,
            index_cache: Mutex::new(BTreeMap::new()),
        };

        let dir = tempfile::tempdir().unwrap();
        cdn.cache_dir = Some(dir.path().to_owned());
        let index_path = dir.path().join(seed(
            dir.path(),
            "index",
            archive_key,
            ".index",
            &corrupt_index,
        ));
        assert!(matches!(
            cdn.locate(key1, archive_key, Some(archive_key)).await,
            Err(Error::Invalid("CDN index page checksum"))
        ));
        assert!(!index_path.exists());
        let mut corrupt_payload = payload1.to_vec();
        *corrupt_payload.last_mut().unwrap() ^= 1;
        let path = dir
            .path()
            .join(seed(dir.path(), "data", key1, "", &corrupt_payload));
        let got1 = cdn.read_encoded(key1, 4096).await.unwrap();
        assert_eq!(got1, payload1);
        assert_eq!(fs::read(path).unwrap(), &payload1[..]);
        assert!(index_path.is_file());
        let hits_after_first = bad_hits.load(Ordering::Relaxed);
        assert!(
            hits_after_first <= 1,
            "bad 403 host must be demoted immediately after first 403, got {hits_after_first} hits"
        );

        let got2 = cdn.read_encoded(key2, 4096).await.unwrap();
        assert_eq!(got2, payload2);
        assert_eq!(
            bad_hits.load(Ordering::Relaxed),
            hits_after_first,
            "demoted 403 host must not be hit again on subsequent requests"
        );

        let err = cdn.read_encoded(missing_key, 4096).await.unwrap_err();
        assert!(
            matches!(err, Error::Missing(_)),
            "healthy host 404 must return Error::Missing, not masked 403; got {err:?}"
        );
        assert_eq!(
            bad_hits.load(Ordering::Relaxed),
            hits_after_first,
            "404 on healthy host must not retry demoted 403 host"
        );
        let bad_index = [0x37; 16];
        let corrupt_base = spawn_mock_http(move |path, _| {
            if path.contains(&hex_string(&bad_index)) {
                http_response("200 OK", b"corrupt index", None)
            } else {
                http_response("200 OK", b"corrupt config", None)
            }
        });
        cdn.hosts = HostPool::new(vec![corrupt_base, good_base]);
        assert!(matches!(
            cdn.config([9; 16]).await,
            Err(Error::Invalid("CASC config content checksum"))
        ));
        cdn.archives.push(bad_index);
        assert!(matches!(
            cdn.read_archived(missing_key, 4096).await,
            Err(Error::Invalid("CDN index size"))
        ));
    }

    #[tokio::test]
    async fn truncated_range_body_fails_over_to_healthy_host() {
        let payload = raw_blte(b"full loose blte payload for failover check");
        let key = blte::encoding_key(&payload).unwrap();
        let data_path = format!(
            "/tpr/wow/data/{}/{}/{}",
            &hex_string(&key)[..2],
            &hex_string(&key)[2..4],
            hex_string(&key)
        );
        let payload_flaky = payload.clone();
        let flaky_path = data_path.clone();
        let flaky_base = spawn_mock_http(move |path, range| {
            if path != flaky_path {
                return http_response("404 Not Found", b"not found", None);
            }
            if let Some((start, end)) = range {
                let slice = &payload_flaky[start..=end];
                if slice.len() > 8 {
                    // Advertise full Content-Range but truncate body mid-stream.
                    let header = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload_flaky.len(),
                        slice.len()
                    );
                    let mut out = header.into_bytes();
                    out.extend_from_slice(&slice[..slice.len() / 2]);
                    return out;
                }
            }
            http_response("200 OK", &payload_flaky, range)
        });
        let payload_good = payload.clone();
        let good_base = spawn_mock_http(move |path, range| {
            if path == data_path {
                http_response("200 OK", &payload_good, range)
            } else {
                http_response("404 Not Found", b"not found", None)
            }
        });

        let cdn = Cdn {
            client: client().unwrap(),
            info: BuildInfo {
                product: "wow".into(),
                region: "us".into(),
                version: "12.1.7.71238".into(),
                build_key: [0; 16],
                cdn_key: [0; 16],
                cdn_path: "tpr/wow".into(),
                cdn_hosts: vec!["level3.blizzard.com".into(), "us.cdn.blizzard.com".into()],
                default_locale: Some(Locale::EnUs),
            },
            hosts: HostPool::new(vec![flaky_base, good_base]),
            archives: Vec::new(),
            archive_group: None,
            archive_group_unavailable: AtomicBool::new(false),
            file_index: None,
            cache_dir: None,
            index_cache: Mutex::new(BTreeMap::new()),
        };

        let got = cdn.read_encoded(key, 4096).await.unwrap();
        assert_eq!(got, payload);
    }

    #[tokio::test]
    async fn chunked_large_loose_download_assembles_verified_payload() {
        let mut raw = vec![0x5Au8; LOOSE_CHUNK_BYTES + 123_456];
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = (i as u8).wrapping_mul(31).wrapping_add(7);
        }
        let payload = raw_blte(&raw);
        let key = blte::encoding_key(&payload).unwrap();
        let data_path = format!(
            "/tpr/wow/data/{}/{}/{}",
            &hex_string(&key)[..2],
            &hex_string(&key)[2..4],
            hex_string(&key)
        );
        let payload_clone = payload.clone();
        let base = spawn_mock_http(move |path, range| {
            if path == data_path {
                http_response("200 OK", &payload_clone, range)
            } else {
                http_response("404 Not Found", b"not found", None)
            }
        });
        let cdn = Cdn {
            client: client().unwrap(),
            info: BuildInfo {
                product: "wow".into(),
                region: "us".into(),
                version: "12.1.7.71238".into(),
                build_key: [0; 16],
                cdn_key: [0; 16],
                cdn_path: "tpr/wow".into(),
                cdn_hosts: vec!["us.cdn.blizzard.com".into()],
                default_locale: Some(Locale::EnUs),
            },
            hosts: HostPool::new(vec![base]),
            archives: Vec::new(),
            archive_group: None,
            archive_group_unavailable: AtomicBool::new(false),
            file_index: None,
            cache_dir: None,
            index_cache: Mutex::new(BTreeMap::new()),
        };
        let got = cdn.read_encoded(key, payload.len() + 64).await.unwrap();
        assert_eq!(got, payload);
    }
}
