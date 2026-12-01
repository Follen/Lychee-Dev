//! Regional Blizzard version discovery and authenticated CDN range reads.

use crate::binary::{array, hex, hex_string, product, u32};
use crate::{
    Error, Result, blte,
    casc::{BuildConfig, BuildInfo, ByteSource, Key, checked_config, config_fields},
};
use bytes::Bytes;
use futures::{StreamExt, stream};
use md5::{Digest, Md5};
use reqwest::{Client, StatusCode, header};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    time::Duration,
};

const CONFIG_MAX: usize = 4 << 20;
const INDEX_MAX: usize = 1 << 30;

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

/// Exact configured product and regional CDN route.
#[derive(Debug)]
pub struct Cdn {
    client: Client,
    info: BuildInfo,
    bases: Vec<String>,
    archives: Vec<Key>,
    archive_group: Option<Key>,
    file_index: Option<Key>,
}

impl Cdn {
    /// Discover the current regional release and open its pinned CDN configuration.
    pub async fn discover(region: Region, product: &str) -> Result<Self> {
        if product.is_empty()
            || !product
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(Error::Invalid("CDN product"));
        }
        let client = client()?;
        let base = format!("https://{}/{product}", region.version_host());
        let versions_url = format!("{base}/versions");
        let cdns_url = format!("{base}/cdns");
        let documents = futures::try_join!(
            get(&client, &versions_url, 1 << 20),
            get(&client, &cdns_url, 1 << 20),
        );
        let documents = match documents {
            Ok(documents) => Ok(documents),
            Err(_) => {
                let base = format!("https://{}/v2/products/{product}", region.version_host());
                let (versions, cdns) = (format!("{base}/versions"), format!("{base}/cdns"));
                futures::try_join!(
                    get(&client, &versions, 1 << 20),
                    get(&client, &cdns, 1 << 20)
                )
            }
        };
        let (versions, cdns) = match documents {
            Ok(data) => data,
            Err(_) => {
                let product = product.to_owned();
                tokio::task::spawn_blocking(move || {
                    Ok::<_, Error>((
                        ribbit(region, &product, "versions")?,
                        ribbit(region, &product, "cdns")?,
                    ))
                })
                .await
                .map_err(|_| Error::Invalid("Ribbit task"))??
            }
        };
        let versions = manifest(&versions, "Region")?;
        let cdns = manifest(&cdns, "Name")?;
        let version = versions
            .get(region.code())
            .ok_or_else(|| Error::Missing(format!("{} version route", region.code())))?;
        let route = cdns
            .get(region.code())
            .ok_or_else(|| Error::Missing(format!("{} CDN route", region.code())))?;
        let info = BuildInfo {
            product: product.into(),
            region: region.code().into(),
            version: field(version, "VersionsName")?.into(),
            build_key: hex(field(version, "BuildConfig")?)?,
            cdn_key: hex(field(version, "CDNConfig")?)?,
            cdn_path: field(route, "Path")?.into(),
            cdn_hosts: field(route, "Hosts")?
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        };
        Self::open(info).await
    }

    /// Open a route with fixed build and CDN digest references, such as .build.info.
    pub async fn open(info: BuildInfo) -> Result<Self> {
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
            client: client()?,
            info,
            bases,
            archives: Vec::new(),
            archive_group: None,
            file_index: None,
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

    /// Pinned remote product and build identity.
    pub fn info(&self) -> &BuildInfo {
        &self.info
    }

    /// Read the pinned build configuration and verify its digest.
    pub async fn build_config(&self) -> Result<BuildConfig> {
        BuildConfig::parse(&self.config(self.info.build_key).await?)
    }

    async fn config(&self, key: Key) -> Result<Bytes> {
        let mut last = Error::Missing("CDN config".into());
        for base in &self.bases {
            match get(
                &self.client,
                &object_url(base, "config", key, ""),
                CONFIG_MAX,
            )
            .await
            {
                Ok(bytes) => {
                    checked_config(&bytes, key)?;
                    return Ok(bytes);
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    async fn loose(&self, key: Key, max: usize) -> Result<Bytes> {
        let (first, length) = self.range(key, "", 0, 8, None).await?;
        if !first.starts_with(b"BLTE") {
            return Err(Error::Invalid("CDN BLTE signature"));
        }
        if length > max {
            return Err(Error::Limit("CDN encoded object"));
        }
        Ok(self.range(key, "", 0, length, Some(length)).await?.0)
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
        for base in &self.bases {
            let response = self
                .client
                .get(object_url(base, "data", key, suffix))
                .header(header::RANGE, format!("bytes={offset}-{end}"))
                .send()
                .await;
            let response = match response.and_then(reqwest::Response::error_for_status) {
                Ok(response) => response,
                Err(error) => {
                    if error.status() != Some(StatusCode::NOT_FOUND) {
                        last = error.into();
                    }
                    continue;
                }
            };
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
            let bytes = body(response, size).await?;
            if bytes.len() != size {
                return Err(Error::Invalid("CDN range body length"));
            }
            return Ok((bytes, length));
        }
        Err(last)
    }

    async fn locate(&self, key: Key, index: Key, object: Option<Key>) -> Result<Span> {
        let suffix = ".index";
        let (_, size) = self.range(index, suffix, 0, 1, None).await?;
        if !(28..=INDEX_MAX).contains(&size) {
            return Err(Error::Invalid("CDN index size"));
        }
        let (footer, _) = self.range(index, suffix, size - 28, 28, Some(size)).await?;
        let layout = Index::parse(&footer, index, size)?;
        if layout.pages == 0 {
            return Err(Error::Missing("empty CDN index".into()));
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
        let (ends, hashes) = toc.split_at(layout.pages * 16);
        let ends = ends.as_chunks::<16>().0;
        if ends.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::Invalid("CDN index directory order"));
        }
        let page_idx = ends.partition_point(|end| end < &key);
        let missing = || Error::Missing(format!("CDN indexed key {}", hex_string(&key)));
        if page_idx == layout.pages {
            return Err(missing());
        }
        let (page, _) = self
            .range(
                index,
                suffix,
                page_idx * layout.page_size,
                layout.page_size,
                Some(size),
            )
            .await?;
        if Md5::digest(&page)[..8] != hashes[page_idx * 8..][..8] {
            return Err(Error::Invalid("CDN index page checksum"));
        }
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
            return Ok(Span {
                object,
                offset,
                size,
            });
        }
        Err(missing())
    }

    async fn read_archived(&self, key: Key, max: usize) -> Result<Bytes> {
        let common = self
            .file_index
            .into_iter()
            .chain(self.archive_group)
            .map(|key| (key, None));
        let individual = self.archives.iter().copied().map(|key| (key, Some(key)));
        let mut lookups = stream::iter(common.chain(individual))
            .map(|(index, object)| self.locate(key, index, object))
            .buffered(8);
        let mut last = Error::Missing(format!("CDN encoding key {}", hex_string(&key)));
        while let Some(hit) = lookups.next().await {
            let span = match hit {
                Ok(span) => span,
                Err(Error::Missing(_)) => continue,
                Err(error) => {
                    last = error;
                    continue;
                }
            };
            if span.size > max {
                return Err(Error::Limit("CDN encoded object"));
            }
            match self
                .range(span.object, "", span.offset, span.size, None)
                .await
            {
                Ok((bytes, _)) if blte::encoding_key(&bytes)? == key => return Ok(bytes),
                Ok(_) => return Err(Error::Invalid("CDN BLTE encoding key")),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

impl ByteSource for Cdn {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> Result<Bytes> {
        match self.loose(key, max_bytes).await {
            Ok(bytes) if blte::encoding_key(&bytes)? == key => Ok(bytes),
            Ok(_) => Err(Error::Invalid("CDN loose BLTE encoding key")),
            Err(Error::Missing(_) | Error::Http(_)) => self.read_archived(key, max_bytes).await,
            Err(error) => Err(error),
        }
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

fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(40))
        .connect_timeout(Duration::from_secs(10))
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
