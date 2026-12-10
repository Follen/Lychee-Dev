//! Search Wago's physical hotfix records and replay verified windows offline.
mod page;
mod time;
mod window;

pub use page::{Page, parse_page};
pub use time::UtcTimestamp;

/// Maximum wall-clock duration for one Wago query, including retries.
pub const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

use crate::{Error, Result, casc::Locale, hotfix::Fields};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;
use std::{
    fmt,
    num::{NonZeroU8, NonZeroU32},
    path::Path,
    str::FromStr,
};

/// A Wago build suffix, optionally qualified with its full WoW version.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub enum BuildFilter {
    /// Only an explicit DBD endpoint can resolve the branch.
    Number(u32),
    /// Includes the branch used for strict DBD selection.
    Full([u32; 4]),
}

impl BuildFilter {
    /// Numeric build carried in Wago records.
    #[must_use]
    pub fn number(self) -> u32 {
        match self {
            Self::Number(n) | Self::Full([_, _, _, n]) => n,
        }
    }
}

impl FromStr for BuildFilter {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        if !s.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            return Err(Error::Invalid("Wago build"));
        }
        let build = if s.contains('.') {
            Self::Full(crate::dbd::parse_build(s).map_err(|_| Error::Invalid("Wago build"))?)
        } else {
            Self::Number(s.parse().map_err(|_| Error::Invalid("Wago build"))?)
        };
        if build.number() == 0 {
            return Err(Error::Invalid("Wago build"));
        }
        Ok(build)
    }
}

impl fmt::Display for BuildFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::Full([a, b, c, d]) => write!(f, "{a}.{b}.{c}.{d}"),
        }
    }
}
impl TryFrom<String> for BuildFilter {
    type Error = Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}
impl From<BuildFilter> for String {
    fn from(b: BuildFilter) -> Self {
        b.to_string()
    }
}

/// Whether to reuse a recent complete fetch of the requested window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    /// Prefer a verified window within its TTL, or any age offline.
    Cached,
    /// Fetch every requested page again.
    Refresh,
}

/// All structured filters are intersected locally after server search.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Filters {
    /// Case-insensitive exact table name.
    pub table: Option<String>,
    /// DB2 record identifier shared by related provider rows.
    pub record_id: Option<u32>,
    /// Signed hotfix push identifier.
    pub push_id: Option<i32>,
    /// Build suffix or fully qualified build.
    pub build: Option<BuildFilter>,
    /// Provider region identifier.
    pub region_id: Option<u32>,
    /// Raw hotfix status byte.
    pub status: Option<u8>,
    /// Requested game locale.
    pub locale: Option<Locale>,
    /// Inclusive lower creation-time bound.
    pub from: Option<UtcTimestamp>,
    /// Inclusive upper creation-time bound.
    pub to: Option<UtcTimestamp>,
    /// Explicit Wago search string.
    pub search: Option<String>,
}

/// A bounded window of consecutive provider pages.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Query {
    /// Exact filters and optional provider search.
    pub filters: Filters,
    /// First page to request, starting at one.
    pub first_page: NonZeroU32,
    /// Maximum pages in this window (1–20).
    pub pages: NonZeroU8,
}

impl Query {
    /// Check all constraints before opening the cache or contacting Wago.
    pub fn validate(&self) -> Result<()> {
        let f = &self.filters;
        if self.pages.get() > 20 {
            return Err(Error::Invalid("page count (1..=20)"));
        }
        if f.from.zip(f.to).is_some_and(|(a, b)| a > b) {
            return Err(Error::Invalid("time range (from > to)"));
        }
        if f.search
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 512)
        {
            return Err(Error::Invalid("search (expected 1..=512 bytes)"));
        }
        if f.table.as_ref().is_some_and(|s| {
            s.is_empty() || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        }) {
            return Err(Error::Invalid("Wago table name"));
        }
        if f.build.is_some_and(|b| b.number() == 0) {
            return Err(Error::Invalid("Wago build"));
        }
        Ok(())
    }
}

impl Filters {
    /// Choose the highest weighted contiguous span in the provider's search text.
    #[must_use]
    pub fn effective_search(&self) -> Option<String> {
        if self.search.is_some() {
            return self.search.clone();
        }
        let slots = [
            self.locale.map(|l| l.as_str().to_owned()),
            self.push_id.filter(|&n| n > 0).map(|n| n.to_string()),
            self.record_id.map(|n| n.to_string()),
            self.build.map(|b| b.number().to_string()),
            self.table.clone(),
        ];
        let mut start = 0;
        slots
            .split(|s| s.is_none())
            .filter_map(|span| {
                let i = start;
                start += span.len() + 1;
                if span.is_empty() {
                    return None;
                }
                let range = i..i + span.len();
                let score: u16 = [5, 100, 90, 30, 40][range.clone()].iter().sum();
                Some((
                    (
                        score,
                        range.contains(&2),
                        range.contains(&1),
                        span.len(),
                        std::cmp::Reverse(i),
                    ),
                    span,
                ))
            })
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, span)| {
                span.iter()
                    .filter_map(Option::as_deref)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
    }

    fn matches(&self, r: &Row) -> Result<bool> {
        if self
            .table
            .as_ref()
            .is_some_and(|v| !r.table_name.eq_ignore_ascii_case(v))
            || self.push_id.is_some_and(|v| r.push_id != v)
            || self.record_id.is_some_and(|v| r.record_id != v)
            || self.build.is_some_and(|v| r.build != v.number())
            || self.region_id.is_some_and(|v| r.region_id != Some(v))
            || self.status.is_some_and(|v| r.status != v)
            || self.locale.is_some_and(|v| {
                !r.locale
                    .as_ref()
                    .is_some_and(|l| l.eq_ignore_ascii_case(v.as_str()))
            })
        {
            return Ok(false);
        }
        if self.from.is_some() || self.to.is_some() {
            let t = r.created_at.parse::<UtcTimestamp>()?;
            return Ok(self.from.is_none_or(|v| t >= v) && self.to.is_none_or(|v| t <= v));
        }
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Numeric {
    Signed(i64),
    Unsigned(u64),
    Text(String),
}

impl Numeric {
    fn parse<T: TryFrom<i128>>(self) -> Option<T> {
        let n = match self {
            Self::Signed(n) => i128::from(n),
            Self::Unsigned(n) => i128::from(n),
            Self::Text(s) => s.parse().ok()?,
        };
        T::try_from(n).ok()
    }
}

fn numeric<'de, D: Deserializer<'de>, T: TryFrom<i128>>(d: D) -> std::result::Result<T, D::Error> {
    Numeric::deserialize(d)?
        .parse()
        .ok_or_else(|| de::Error::custom("Wago integer out of range"))
}
fn optional_numeric<'de, D: Deserializer<'de>, T: TryFrom<i128>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    Option::<Numeric>::deserialize(d)?
        .map(|n| {
            n.parse()
                .ok_or_else(|| de::Error::custom("Wago integer out of range"))
        })
        .transpose()
}

/// One physical Wago record, including its unmodified payload.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Row {
    /// Unique provider row number.
    #[serde(deserialize_with = "numeric")]
    pub id: u64,
    /// Signed provider push identifier.
    #[serde(deserialize_with = "numeric")]
    pub push_id: i32,
    /// Game record identifier.
    #[serde(deserialize_with = "numeric")]
    pub record_id: u32,
    /// Raw hotfix status code.
    #[serde(deserialize_with = "numeric")]
    pub status: u8,
    /// Trailing game build number.
    #[serde(deserialize_with = "numeric")]
    pub build: u32,
    /// Provider table name.
    pub table_name: String,
    /// Region attached to this provider row.
    #[serde(default, deserialize_with = "optional_numeric")]
    pub region_id: Option<u32>,
    /// Locale attached to this provider row.
    pub locale: Option<String>,
    /// Original creation timestamp.
    pub created_at: String,
    /// Original provider payload.
    pub data: Value,
}

/// Optional interpretation of a single raw record.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decode {
    /// Selected DBD version and normalized values.
    Fields {
        /// Exact version of this layout.
        full_build: String,
        /// Typed DBD fields by canonical name.
        fields: Fields,
    },
    /// The valid record had no payload.
    NoPayload,
    /// The provider status is not valid (1).
    NotValid,
    /// The managed schema lacks the requested build.
    SchemaMissing {
        /// Diagnostic for the unavailable schema.
        reason: String,
    },
}

/// A provider row and its optional decoded view.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Hit {
    /// Original row, serialized inline.
    #[serde(flatten)]
    pub row: Row,
    /// Present only when decoding was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode: Option<Decode>,
}

/// Origin of the records.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Wago Tools' hotfix listing.
    Wago,
}

/// Records and coverage for one query window.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Lookup {
    /// Source of the records.
    pub source: Source,
    /// Actual provider substring, if any.
    pub effective_search: Option<String>,
    /// Build used by the local filters.
    pub resolved_build: Option<BuildFilter>,
    /// First requested page.
    pub first_page: u32,
    /// Last fetched page, including an empty out-of-range page.
    pub last_page_read: u32,
    /// Last page advertised by Wago.
    pub provider_last_page: u32,
    /// Provider page size.
    pub per_page: u32,
    /// Number of candidates before exact filtering.
    pub candidate_total: u64,
    /// Number of rows in the requested window before exact filtering.
    pub rows_examined: usize,
    /// Whether this window covered all candidates from page one.
    pub complete: bool,
    /// First remaining provider page, if any.
    pub next_page: Option<u32>,
    /// UTC completion time of the original network fetch.
    pub fetched_at: UtcTimestamp,
    /// Whether the window was replayed from disk.
    pub from_cache: bool,
    /// Whether the cached window exceeded its online TTL.
    pub stale: bool,
    /// Number of records lacking a managed schema.
    pub decode_failures: usize,
    /// All matching physical rows in provider order.
    pub records: Vec<Hit>,
}

/// Look up physical records on Wago, optionally caching a whole verified window.
pub async fn lookup(
    cache_dir: Option<&Path>,
    query: &Query,
    freshness: Freshness,
) -> Result<Lookup> {
    window::lookup_with_base_url(cache_dir, query, freshness, "https://wago.tools").await
}
