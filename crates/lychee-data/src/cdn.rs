//! Regional Blizzard version discovery and authenticated CDN range reads.

use crate::binary::{array, hex, hex_string, product, u32};
use crate::{
    Error, Result, blte,
    casc::{BuildConfig, BuildInfo, ByteSource, Key, Locale, checked_config, config_fields},
};
use bytes::Bytes;
use futures::{StreamExt, stream};
use md5::{Digest, Md5};
use reqwest::{Client, StatusCode, header};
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
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

const CONFIG_MAX: usize = 4 << 20;
const FULL_INDEX_MAX: usize = 1 << 20;
const INDEX_MAX: usize = 1 << 30;
const LOOSE_CHUNK_BYTES: usize = 4 << 20;
const LOOSE_CONCURRENCY: usize = 8;
const PENALTY_TRANSIENT: u32 = 10;
const PENALTY_TRANSIENT_CAP: u32 = 50;
const PENALTY_FORBIDDEN: u32 = 100;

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
    footer: Bytes,
    toc: Bytes,
    full: Option<Bytes>,
}

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Exact configured product and regional CDN route.
#[derive(Debug)]
pub struct Cdn {
    client: Client,
    info: BuildInfo,
    bases: Vec<String>,
    host_penalties: Vec<AtomicU32>,
    archives: Vec<Key>,
    archive_group: Option<Key>,
    archive_group_unavailable: AtomicBool,
    file_index: Option<Key>,
    cache_dir: Option<PathBuf>,
    index_cache: Mutex<BTreeMap<Key, CachedIndex>>,
}

impl Cdn {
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
        if product.is_empty()
            || !product
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(Error::Invalid("CDN product"));
        }
        let client = client()?;
        let route_file = cache_dir
            .as_ref()
            .map(|dir| dir.join("routes").join(region.code()).join(product));
        let route_doc = async {
            match manifest_document(&client, region, product, "cdns").await {
                Ok(bytes) => Ok((bytes, true)),
                Err(error) if build_key.is_some() && cdn_key.is_some() => {
                    let path = route_file.as_ref().ok_or(error)?;
                    let bytes = read_bounded(path, 1 << 20).map_err(|e| {
                        if matches!(&e, Error::Io(io) if io.kind() == std::io::ErrorKind::NotFound)
                        {
                            Error::Missing(format!("cached {} {product} CDN route", region.code()))
                        } else {
                            e
                        }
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
        let source = Self::open_with_cache(info, cache_dir).await?;
        if build_key.is_some() || cdn_key.is_some() {
            source.build_config().await?;
        }
        if fresh && let Some(path) = route_file {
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
        let host_penalties = (0..bases.len()).map(|_| AtomicU32::new(0)).collect();
        let mut out = Self {
            client: client()?,
            info,
            bases,
            host_penalties,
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

    fn cache_path(&self, class: &str, key: Key, suffix: &str) -> Option<PathBuf> {
        let dir = self.cache_dir.as_ref()?;
        Some(dir.join(blob_path(class, key, suffix)))
    }

    fn cache_read(&self, class: &str, key: Key, suffix: &str, max: usize) -> Result<Option<Bytes>> {
        let Some(path) = self.cache_path(class, key, suffix) else {
            return Ok(None);
        };
        match read_bounded(&path, max as u64) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn cache_remove(&self, class: &str, key: Key, suffix: &str) {
        if let Some(path) = self.cache_path(class, key, suffix) {
            let _ = fs::remove_file(path);
        }
    }

    fn cache_write(&self, class: &str, key: Key, suffix: &str, bytes: &[u8]) {
        let Some(path) = self.cache_path(class, key, suffix) else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(
            "{}.{}.{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("blob"),
            std::process::id(),
            seq
        ));
        if fs::write(&tmp, bytes).is_err() {
            let _ = fs::remove_file(&tmp);
            return;
        }
        if fs::rename(&tmp, &path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }

    fn ordered_bases(&self) -> Vec<(usize, &str)> {
        let mut order: Vec<(usize, u32)> = self
            .host_penalties
            .iter()
            .enumerate()
            .map(|(idx, penalty)| (idx, penalty.load(Ordering::Relaxed)))
            .collect();
        order.sort_by_key(|&(idx, penalty)| (penalty, idx));
        order
            .into_iter()
            .map(|(idx, _)| (idx, self.bases[idx].as_str()))
            .collect()
    }

    fn is_forbidden_host(&self, idx: usize) -> bool {
        self.host_penalties
            .get(idx)
            .is_some_and(|penalty| penalty.load(Ordering::Relaxed) >= PENALTY_FORBIDDEN)
    }

    fn demote_transient(&self, idx: usize) {
        if let Some(penalty) = self.host_penalties.get(idx) {
            let _ = penalty.try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                if current >= PENALTY_FORBIDDEN {
                    Some(current)
                } else {
                    Some(
                        current
                            .saturating_add(PENALTY_TRANSIENT)
                            .min(PENALTY_TRANSIENT_CAP),
                    )
                }
            });
        }
    }

    fn demote_forbidden(&self, idx: usize) {
        if let Some(penalty) = self.host_penalties.get(idx) {
            penalty.fetch_max(PENALTY_FORBIDDEN, Ordering::Relaxed);
        }
    }

    fn record_host_error(&self, idx: usize, error: &Error) {
        match error {
            Error::Http(err)
                if matches!(
                    err.status(),
                    Some(StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS)
                ) =>
            {
                self.demote_forbidden(idx);
            }
            _ => self.demote_transient(idx),
        }
    }

    async fn config(&self, key: Key) -> Result<Bytes> {
        if let Some(cached) = self.cache_read("config", key, "", CONFIG_MAX)? {
            match checked_config(&cached, key) {
                Ok(()) => return Ok(cached),
                Err(error) if offline() => return Err(error),
                Err(_) => {}
            }
            self.cache_remove("config", key, "");
        }
        require_network()?;
        let mut last = Error::Missing("CDN config".into());
        let mut saw_not_found = false;
        for (idx, base) in self.ordered_bases() {
            if saw_not_found && self.is_forbidden_host(idx) {
                continue;
            }
            match get(
                &self.client,
                &object_url(base, "config", key, ""),
                CONFIG_MAX,
            )
            .await
            {
                Ok(bytes) => match checked_config(&bytes, key) {
                    Ok(()) => {
                        self.cache_write("config", key, "", &bytes);
                        return Ok(bytes);
                    }
                    Err(error) => {
                        self.demote_transient(idx);
                        remember_host_error(&mut last, error);
                    }
                },
                Err(Error::Missing(_)) => {
                    saw_not_found = true;
                }
                Err(error) => {
                    self.record_host_error(idx, &error);
                    remember_host_error(&mut last, error);
                }
            }
        }
        if saw_not_found && is_forbidden(&last) {
            Err(Error::Missing("CDN config".into()))
        } else {
            Err(last)
        }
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
        let mut last = Error::Missing(format!("CDN object {}", hex_string(&key)));
        let mut saw_not_found = false;
        for (idx, base) in self.ordered_bases() {
            if saw_not_found && self.is_forbidden_host(idx) {
                continue;
            }
            let response = self
                .client
                .get(object_url(base, "data", key, suffix))
                .header(header::RANGE, format!("bytes={offset}-{end}"))
                .send()
                .await;
            let response = match response.and_then(reqwest::Response::error_for_status) {
                Ok(response) => response,
                Err(error) => {
                    if error.status() == Some(StatusCode::NOT_FOUND) {
                        saw_not_found = true;
                    } else {
                        let wrapped = Error::from(error);
                        self.record_host_error(idx, &wrapped);
                        remember_host_error(&mut last, wrapped);
                    }
                    continue;
                }
            };
            if response.status() != StatusCode::PARTIAL_CONTENT {
                self.demote_transient(idx);
                last = Error::Invalid("CDN range status");
                continue;
            }
            let Some(range) = response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.strip_prefix("bytes "))
                .and_then(|s| s.split_once('/'))
            else {
                self.demote_transient(idx);
                last = Error::Invalid("CDN Content-Range");
                continue;
            };
            let Some((start, stop)) = range.0.split_once('-') else {
                self.demote_transient(idx);
                last = Error::Invalid("CDN Content-Range");
                continue;
            };
            let Ok(length) = range.1.parse::<usize>() else {
                self.demote_transient(idx);
                last = Error::Invalid("CDN Content-Range length");
                continue;
            };
            if start.parse() != Ok(offset)
                || stop.parse() != Ok(end)
                || length <= end
                || total.is_some_and(|declared| declared != length)
            {
                return Err(Error::Invalid("CDN Content-Range mismatch"));
            }
            let bytes = match body(response, size).await {
                Ok(bytes) if bytes.len() == size => bytes,
                Ok(_) => {
                    self.demote_transient(idx);
                    last = Error::Invalid("CDN range body length");
                    continue;
                }
                Err(error) => {
                    self.record_host_error(idx, &error);
                    remember_host_error(&mut last, error);
                    continue;
                }
            };
            return Ok((bytes, length));
        }
        if saw_not_found && is_forbidden(&last) {
            Err(Error::Missing(format!("CDN object {}", hex_string(&key))))
        } else {
            Err(last)
        }
    }

    async fn fetch_full_index(&self, index: Key) -> Result<Bytes> {
        let mut last = Error::Missing(format!("CDN index {}", hex_string(&index)));
        let mut saw_not_found = false;
        for (idx, base) in self.ordered_bases() {
            if saw_not_found && self.is_forbidden_host(idx) {
                continue;
            }
            match get(
                &self.client,
                &object_url(base, "data", index, ".index"),
                FULL_INDEX_MAX,
            )
            .await
            {
                Ok(bytes) => return Ok(bytes),
                Err(Error::Limit(what)) => return Err(Error::Limit(what)),
                Err(Error::Missing(_)) => {
                    saw_not_found = true;
                }
                Err(error) => {
                    self.record_host_error(idx, &error);
                    remember_host_error(&mut last, error);
                }
            }
        }
        if saw_not_found && is_forbidden(&last) {
            Err(Error::Missing(format!("CDN index {}", hex_string(&index))))
        } else {
            Err(last)
        }
    }

    async fn index_meta(
        &self,
        index: Key,
        prefer_full: bool,
    ) -> Result<(usize, Index, Bytes, Option<Bytes>)> {
        if let Ok(guard) = self.index_cache.lock()
            && let Some(cached) = guard.get(&index)
            && let Ok(layout) = Index::parse(&cached.footer, index, cached.size)
        {
            return Ok((cached.size, layout, cached.toc.clone(), cached.full.clone()));
        }
        if let Some(full) = self.cache_read("index", index, ".index", FULL_INDEX_MAX)?
            && full.len() >= 28
        {
            let size = full.len();
            let footer = full.slice(size - 28..size);
            if let Ok(layout) = Index::parse(&footer, index, size)
                && layout.pages > 0
            {
                let toc_start = layout.pages * layout.page_size;
                let toc = full.slice(toc_start..toc_start + layout.pages * 24);
                if Md5::digest(&toc)[..8] == footer[..8] {
                    if let Ok(mut guard) = self.index_cache.lock() {
                        guard.insert(
                            index,
                            CachedIndex {
                                size,
                                footer,
                                toc: toc.clone(),
                                full: Some(full.clone()),
                            },
                        );
                    }
                    return Ok((size, layout, toc, Some(full)));
                }
            }
            self.cache_remove("index", index, ".index");
        }
        if let Some(meta) = self.cache_read("index", index, ".meta", 36)?
            && meta.len() == 36
        {
            let size = u64::from_le_bytes(array(&meta, 0)?) as usize;
            let footer = meta.slice(8..36);
            if let Ok(layout) = Index::parse(&footer, index, size)
                && layout.pages > 0
                && let Some(toc) =
                    self.cache_read("index", index, ".toc", layout.pages.saturating_mul(24))?
                && toc.len() == layout.pages * 24
                && Md5::digest(&toc)[..8] == footer[..8]
            {
                if let Ok(mut guard) = self.index_cache.lock() {
                    guard.insert(
                        index,
                        CachedIndex {
                            size,
                            footer: footer.clone(),
                            toc: toc.clone(),
                            full: None,
                        },
                    );
                }
                return Ok((size, layout, toc, None));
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
                        return Ok((size, layout, Bytes::new(), None));
                    }
                    let toc_start = layout.pages * layout.page_size;
                    let toc = full.slice(toc_start..toc_start + layout.pages * 24);
                    if Md5::digest(&toc)[..8] != footer[..8] {
                        return Err(Error::Invalid("CDN index directory checksum"));
                    }
                    self.cache_write("index", index, ".index", &full);
                    if let Ok(mut guard) = self.index_cache.lock() {
                        guard.insert(
                            index,
                            CachedIndex {
                                size,
                                footer,
                                toc: toc.clone(),
                                full: Some(full.clone()),
                            },
                        );
                    }
                    return Ok((size, layout, toc, Some(full)));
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
            return Ok((size, layout, Bytes::new(), None));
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
        if let Ok(mut guard) = self.index_cache.lock() {
            guard.insert(
                index,
                CachedIndex {
                    size,
                    footer,
                    toc: toc.clone(),
                    full: None,
                },
            );
        }
        Ok((size, layout, toc, None))
    }

    async fn locate(&self, key: Key, index: Key, object: Option<Key>) -> Result<Option<Span>> {
        let suffix = ".index";
        let (size, layout, toc, full) = self.index_meta(index, object.is_some()).await?;
        let (ends, hashes) = toc.split_at(layout.pages * 16);
        let ends = ends.as_chunks::<16>().0;
        if ends.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::Invalid("CDN index directory order"));
        }
        let page_idx = ends.partition_point(|end| end < &key);
        if page_idx == layout.pages {
            return Ok(None);
        }
        let expected_hash = &hashes[page_idx * 8..][..8];
        let page = if let Some(full) = full {
            let start = page_idx * layout.page_size;
            let page = full.slice(start..start + layout.page_size);
            if Md5::digest(&page)[..8] != *expected_hash {
                return Err(Error::Invalid("CDN index page checksum"));
            }
            page
        } else {
            let page_suffix = format!(".p{page_idx}");
            if let Some(cached) = self.cache_read("index", index, &page_suffix, layout.page_size)?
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
            if blte::encoding_key(&cached).ok() == Some(key) {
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
        self.cache_write("data", key, "", &bytes);
        Ok(bytes)
    }

    fn default_locale(&self) -> Option<Locale> {
        self.info.default_locale
    }
}

struct Span {
    object: Key,
    offset: usize,
    size: usize,
}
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

fn is_forbidden(error: &Error) -> bool {
    matches!(error, Error::Http(e) if matches!(e.status(), Some(StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS)))
}

fn remember_host_error(last: &mut Error, error: Error) {
    if matches!(last, Error::Missing(_))
        || (!matches!(last, Error::Invalid(_)) && !is_forbidden(&error))
    {
        *last = error;
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Bytes> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::Limit("CDN cache object size"));
    }
    Ok(bytes.into())
}

fn blob_path(class: &str, key: Key, suffix: &str) -> PathBuf {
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
    for class in ["config", "index", "data"] {
        match fs::symlink_metadata(dir.join(class)) {
            Ok(metadata) => reject_cache_link(&metadata)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut keep = BTreeSet::new();
    let mut config = |key| -> Result<Bytes> {
        let path = blob_path("config", key, "");
        let bytes = read_cache_blob(dir, &path, CONFIG_MAX as u64)?;
        checked_config(&bytes, key)?;
        keep.insert(path);
        Ok(bytes)
    };
    let build_bytes = config(build_key)?;
    let cdn_bytes = config(cdn_key)?;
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

    visit_cached_blobs(dir, "index", |key, suffix, path| {
        let page = suffix
            .strip_prefix(".p")
            .is_some_and(|n| n.parse::<usize>().is_ok());
        if indexes.contains(&key) && (page || matches!(suffix, ".index" | ".meta" | ".toc")) {
            keep.insert(path);
        }
    })?;
    let mut data = BTreeMap::new();
    let has_data = visit_cached_blobs(dir, "data", |key, suffix, path| {
        if suffix.is_empty() {
            data.insert(key, path);
        }
    })?;
    for key in indexes {
        if let Some(path) = data.remove(&key) {
            keep.insert(path);
        }
    }
    for field in config_fields(&build_bytes)?.values() {
        for word in field.split_whitespace() {
            if let Ok(key) = hex::<16>(word)
                && let Some(path) = data.remove(&key)
            {
                keep.insert(path);
            }
        }
    }
    if has_data {
        let encoded = read_cache_blob(dir, &blob_path("data", build.encoding_key, ""), 512 << 20)?;
        crate::casc::visit_build_keys(&build, encoded, |key| {
            if let Some(path) = data.remove(&key) {
                keep.insert(path);
            }
        })?;
    }
    Ok(keep)
}

fn reject_cache_link(metadata: &fs::Metadata) -> Result<()> {
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if linked {
        Err(Error::Invalid("linked CDN cache entry"))
    } else {
        Ok(())
    }
}

fn read_cache_blob(dir: &Path, relative: &Path, limit: u64) -> Result<Bytes> {
    let mut path = dir.to_owned();
    for component in relative.components() {
        path.push(component);
        reject_cache_link(&fs::symlink_metadata(&path)?)?;
    }
    read_bounded(&path, limit)
}

fn visit_cached_blobs(
    dir: &Path,
    class: &str,
    mut visit: impl FnMut(Key, &str, PathBuf),
) -> Result<bool> {
    let mut nonempty = false;
    let mut dirs = vec![PathBuf::from(class)];
    while let Some(path) = dirs.pop() {
        let entries = match fs::read_dir(dir.join(&path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            result => result?,
        };
        for entry in entries {
            let entry = entry?;
            nonempty = true;
            let metadata = entry.metadata()?;
            reject_cache_link(&metadata)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let ty = metadata.file_type();
            let relative = path.join(name);
            if ty.is_dir() && path.components().count() < 3 && hex::<1>(name).is_ok() {
                dirs.push(relative);
            } else if ty.is_file()
                && let Some((digest, suffix)) = name.split_at_checked(32)
                && let Ok(key) = hex::<16>(digest)
                && relative == blob_path(class, key, suffix)
            {
                visit(key, suffix, relative);
            }
        }
    }
    Ok(nonempty)
}

fn offline() -> bool {
    std::env::var_os("LYCHEEDEV_OFFLINE").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn require_network() -> Result<()> {
    if offline() {
        return Err(Error::Missing("CDN offline cache entry".into()));
    }
    Ok(())
}

async fn manifest_document(
    client: &Client,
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
        if let Ok(bytes) = get(client, &format!("{base}/{product}/{doc}"), 1 << 20).await {
            return Ok(bytes);
        }
    }
    let product = product.to_owned();
    tokio::task::spawn_blocking(move || ribbit(region, &product, doc))
        .await
        .map_err(|_| Error::Invalid("Ribbit task"))?
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(15))
        .build()?)
}

fn object_url(base: &str, class: &str, key: Key, suffix: &str) -> String {
    let hash = hex_string(&key);
    format!(
        "{base}/{class}/{}/{}/{hash}{suffix}",
        &hash[..2],
        &hash[2..4]
    )
}

async fn get(client: &Client, url: &str, max: usize) -> Result<Bytes> {
    let response = client.get(url).send().await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Error::Missing(url.into()));
    }
    body(response.error_for_status()?, max).await
}

async fn body(mut response: reqwest::Response, max: usize) -> Result<Bytes> {
    let content_length = response.content_length();
    if content_length.is_some_and(|len| len > max as u64) {
        return Err(Error::Limit("CDN response bytes"));
    }
    let Some(first) = response.chunk().await? else {
        return Ok(Bytes::new());
    };
    if first.len() > max {
        return Err(Error::Limit("CDN response bytes"));
    }
    let Some(second) = response.chunk().await? else {
        return Ok(first);
    };
    if second.len() > max - first.len() {
        return Err(Error::Limit("CDN response bytes"));
    }
    let hint = content_length.unwrap_or_default() as usize;
    let mut bytes = Vec::with_capacity(hint.max(first.len() + second.len()));
    bytes.extend_from_slice(&first);
    bytes.extend_from_slice(&second);
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > max - bytes.len() {
            return Err(Error::Limit("CDN response bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(bytes))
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
        let index = [42; 16];
        let cdn = format!(
            "archive-group = {}\narchives = {}\nfile-index = {}\n",
            hex_string(&index),
            hex_string(&[18; 16]),
            hex_string(&[19; 16])
        );
        let build_key = Md5::digest(&build).into();
        let cdn_key = Md5::digest(&cdn).into();
        let expected = BTreeSet::from([
            seed(dir, "config", build_key, "", build.as_bytes()),
            seed(dir, "config", cdn_key, "", cdn.as_bytes()),
            seed(dir, "data", ekey, "", &enc_blob),
            seed(dir, "data", root_ekey, "", &root_blob),
            seed(dir, "index", index, ".meta", b""),
            seed(dir, "index", index, ".toc", b""),
            seed(dir, "index", index, ".p0", b""),
            seed(dir, "data", [18; 16], "", b"archive"),
            seed(dir, "index", [18; 16], ".index", b""),
            seed(dir, "index", [19; 16], ".index", b""),
        ]);
        seed(dir, "index", [41; 16], ".index", b"");
        seed(dir, "data", [41; 16], "", b"");
        assert_eq!(
            collect_cached_build_keys(dir, build_key, cdn_key).unwrap(),
            expected
        );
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

        let payload1 = raw_blte(b"first archived record");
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
            bases: vec![bad_base, good_base],
            host_penalties: vec![AtomicU32::new(0), AtomicU32::new(0)],
            archives: vec![archive_key],
            archive_group: Some(archive_group_key),
            archive_group_unavailable: AtomicBool::new(false),
            file_index: None,
            cache_dir: None,
            index_cache: Mutex::new(BTreeMap::new()),
        };

        let got1 = cdn.read_encoded(key1, 4096).await.unwrap();
        assert_eq!(got1, payload1);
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
        cdn.bases.insert(0, corrupt_base);
        cdn.host_penalties.insert(0, AtomicU32::new(0));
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
            bases: vec![flaky_base, good_base],
            host_penalties: vec![AtomicU32::new(0), AtomicU32::new(0)],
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
            bases: vec![base],
            host_penalties: vec![AtomicU32::new(0)],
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
