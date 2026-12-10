use super::{Freshness, Hit, Lookup, Page, Query, Source, UtcTimestamp, parse_page};
use crate::{Error, Result, http::HttpClient};
use lychee_core::{
    read_bounded, reject_symlink_or_reparse, replace_output, safe_cache_output_path,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAGIC: &[u8; 8] = b"LYCWAG01";
const PAGE_BYTES: usize = 8 << 20;
const WINDOW_BYTES: usize = 32 << 20;
const CACHE_BYTES: usize = WINDOW_BYTES + (1 << 20);
const TTL: i64 = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Identity {
    magic: String,
    parser_version: u8,
    base_url: String,
    effective_search: Option<String>,
    first_page: u32,
    pages: u8,
}

#[derive(Serialize, Deserialize)]
struct Window {
    identity: Identity,
    fetched_at_unix: i64,
    pages: Vec<Page>,
}

fn now() -> Result<i64> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Invalid("system clock"))?
        .as_secs();
    i64::try_from(seconds).map_err(|_| Error::Invalid("system clock"))
}

impl Identity {
    fn path(&self, root: &Path) -> Result<PathBuf> {
        let hash = blake3::hash(&serde_json::to_vec(self)?).to_hex();
        let path = root.join("wago").join(format!("{}.bin", &hash[..32]));
        for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            match reject_symlink_or_reparse(ancestor) {
                Ok(meta) if ancestor == path && !meta.is_file() => {
                    return Err(Error::Protocol(
                        "Wago cache entry is not a regular file".into(),
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(safe_cache_output_path(&path)?)
    }
}

fn check_sequence(
    id: &Identity,
    previous: Option<&Page>,
    page: &Page,
    seen: &mut HashSet<u64>,
) -> Result<()> {
    let expected = previous.map_or(Some(id.first_page), |p| p.current_page.checked_add(1));
    let reason = if expected != Some(page.current_page) {
        "unexpected page number"
    } else if previous.is_some_and(|p| {
        p.next_page_url.is_none()
            || p.total != page.total
            || p.last_page != page.last_page
            || p.per_page != page.per_page
            || page.current_page > page.last_page
    }) {
        "pagination changed during fetch"
    } else if page.data.iter().any(|r| !seen.insert(r.id)) {
        "duplicate Wago row id"
    } else {
        return Ok(());
    };
    Err(Error::Protocol(format!(
        "Wago window drift on page {}: {reason}",
        page.current_page
    )))
}

impl Window {
    fn read(path: &Path, id: &Identity, base: &Url) -> Result<Self> {
        let bytes = read_bounded(path, CACHE_BYTES).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => Error::Missing("cached Wago window".into()),
            io::ErrorKind::InvalidData => Error::Protocol(format!("invalid Wago cache: {e}")),
            _ => e.into(),
        })?;
        let invalid = |why: &str| Error::Protocol(format!("invalid Wago cache: {why}"));
        let (body, digest) = bytes.split_at(bytes.len().saturating_sub(32));
        if !body.starts_with(MAGIC) || blake3::hash(body).as_bytes() != digest {
            return Err(invalid("magic or checksum"));
        }
        let window: Self =
            serde_json::from_slice(&body[8..]).map_err(|e| invalid(&e.to_string()))?;
        if window.identity != *id
            || window.pages.is_empty()
            || window.pages.len() > usize::from(id.pages)
            || !(0..=now()?).contains(&window.fetched_at_unix)
        {
            return Err(invalid("identity, timestamp or page count"));
        }
        let mut previous = None;
        let mut seen = HashSet::new();
        for page in &window.pages {
            page.validate(base, id.effective_search.as_deref())?;
            check_sequence(id, previous, page, &mut seen)?;
            previous = Some(page);
        }
        if window.pages.len() < usize::from(id.pages)
            && previous.is_some_and(|p| p.next_page_url.is_some())
        {
            return Err(invalid("incomplete window"));
        }
        Ok(window)
    }

    fn save(&self, path: &Path) -> Result<()> {
        let mut body = MAGIC.to_vec();
        serde_json::to_writer(&mut body, self)?;
        if body.len() + 32 > CACHE_BYTES {
            return Err(Error::Limit("Wago cache bytes"));
        }
        let digest = blake3::hash(&body);
        fs::create_dir_all(path.parent().ok_or(Error::Invalid("Wago cache path"))?)?;
        replace_output(path, |writer| {
            writer.write_all(&body)?;
            writer.write_all(digest.as_bytes())
        })?;
        Ok(())
    }

    fn result(self, query: &Query, from_cache: bool) -> Result<Lookup> {
        let first = self.identity.first_page;
        let last = self
            .pages
            .last()
            .ok_or(Error::Invalid("empty Wago window"))?;
        let mut result = Lookup {
            source: Source::Wago,
            effective_search: self.identity.effective_search,
            resolved_build: query.filters.build,
            first_page: first,
            last_page_read: last.current_page,
            provider_last_page: last.last_page,
            per_page: last.per_page,
            candidate_total: last.total,
            rows_examined: 0,
            complete: first == 1 && last.current_page >= last.last_page,
            next_page: if last.current_page < last.last_page {
                Some(last.current_page + 1)
            } else {
                None
            },
            fetched_at: UtcTimestamp::from_seconds(self.fetched_at_unix)?,
            from_cache,
            stale: from_cache && now()? - self.fetched_at_unix > TTL,
            decode_failures: 0,
            records: Vec::new(),
        };
        for page in self.pages {
            result.rows_examined += page.data.len();
            for row in page.data {
                if query.filters.matches(&row)? {
                    result.records.push(Hit { row, decode: None });
                }
            }
        }
        Ok(result)
    }
}

async fn fetch(id: Identity, base: &Url, mut remaining: usize) -> Result<Window> {
    let http = HttpClient::new(Duration::from_secs(10), Duration::from_secs(30))?;
    for attempt in 0..2 {
        let mut pages = Vec::<Page>::new();
        let mut seen = HashSet::new();
        for number in (id.first_page..=u32::MAX).take(usize::from(id.pages)) {
            let mut url = base
                .join("/hotfixes")
                .map_err(|_| Error::Invalid("Wago URL"))?;
            if let Some(s) = &id.effective_search {
                url.query_pairs_mut().append_pair("search", s);
            }
            url.query_pairs_mut()
                .append_pair("page", &number.to_string());
            let bytes = http
                .get_bytes_in_window(
                    url.as_str(),
                    Some("text/html,application/xhtml+xml"),
                    PAGE_BYTES,
                    2,
                    &mut remaining,
                )
                .await?;
            let html = std::str::from_utf8(&bytes)
                .map_err(|_| Error::Protocol("Wago HTML is not UTF-8".into()))?;
            let page = parse_page(html, base.as_str(), id.effective_search.as_deref())?;
            if let Err(drift) = check_sequence(&id, pages.last(), &page, &mut seen) {
                if attempt == 1 {
                    return Err(drift);
                }
                break;
            }
            let end = page.next_page_url.is_none();
            pages.push(page);
            if end || pages.len() == usize::from(id.pages) {
                return Ok(Window {
                    identity: id,
                    fetched_at_unix: now()?,
                    pages,
                });
            }
        }
    }
    Err(Error::Protocol("Wago window drift".into()))
}

async fn with_deadline<T>(deadline: Duration, work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(deadline, work)
        .await
        .map_err(|_| Error::Timeout("Wago hotfix query"))?
}

pub(super) async fn lookup_with_base_url(
    root: Option<&Path>,
    query: &Query,
    freshness: Freshness,
    base_url: &str,
) -> Result<Lookup> {
    query.validate()?;
    let base = Url::parse(base_url).map_err(|_| Error::Invalid("Wago URL"))?;
    let id = Identity {
        magic: "LYCWAG01".into(),
        parser_version: 1,
        base_url: base_url.into(),
        effective_search: query.filters.effective_search(),
        first_page: query.first_page.get(),
        pages: query.pages.get(),
    };
    with_deadline(super::QUERY_TIMEOUT, async {
        let offline = lychee_core::is_offline();
        if offline && freshness == Freshness::Refresh {
            return Err(Error::Missing("online access for Wago refresh".into()));
        }
        if let Some(root) = root
            && freshness == Freshness::Cached
        {
            match Window::read(&id.path(root)?, &id, &base) {
                Ok(window) if offline || now()? - window.fetched_at_unix <= TTL => {
                    return window.result(query, true);
                }
                Ok(_) => {}
                Err(Error::Missing(_) | Error::Protocol(_)) if !offline => {}
                Err(e) => return Err(e),
            }
        }
        if offline {
            return Err(Error::Missing("cached Wago window".into()));
        }
        let window = fetch(id, &base, WINDOW_BYTES).await?;
        if let Some(root) = root
            && !lychee_core::is_read_only_mode()
        {
            window.save(&window.identity.path(root)?)?;
        }
        window.result(query, false)
    })
    .await
}

#[cfg(test)]
mod tests;
