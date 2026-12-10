use super::{
    Cdn, CliError, DbdRefresh, Error, ExitCode, Local, Locale, Region, Result, StorageInput, cache,
    dbd, enum_value, hotfix, parse_locale, read_dbd, remote, run, wago,
};
use clap::Args;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::{
    num::{NonZeroU8, NonZeroU32},
    path::{Path, PathBuf},
};
use wago::{BuildFilter, Decode, Filters, Freshness, Lookup, Query, UtcTimestamp};

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform=online_hotfix_arguments)]
pub(super) struct OnlineHotfixInput {
    /// Exact table name (case-insensitive).
    #[arg(value_name = "TABLE", group = "wago_table", conflicts_with = "table")]
    #[schemars(regex(pattern = "^[A-Za-z0-9_]+$"))]
    table_pos: Option<String>,
    /// Exact table name as a flag.
    #[arg(long, value_name = "NAME", group = "wago_table")]
    #[schemars(regex(pattern = "^[A-Za-z0-9_]+$"))]
    table: Option<String>,
    /// DB2 record identifier.
    #[arg(long, alias = "id")]
    record_id: Option<u32>,
    /// Signed Wago push identifier.
    #[arg(long, alias = "push", allow_hyphen_values = true)]
    push_id: Option<i32>,
    /// Wago region identifier.
    #[arg(long)]
    region_id: Option<u32>,
    /// Raw Wago status byte (1 is valid).
    #[arg(long)]
    status: Option<u8>,
    /// Exact game locale.
    #[arg(long,value_parser=parse_locale)]
    locale: Option<Locale>,
    /// Override Wago's search substring (1–512 bytes).
    #[arg(long, value_name = "TEXT")]
    #[schemars(length(min = 1, max = 512), regex(pattern = r"\S"))]
    search: Option<String>,
    /// Inclusive start (RFC 3339 or YYYY-MM-DD HH:MM:SS UTC).
    #[arg(long, value_name = "TIME")]
    from: Option<UtcTimestamp>,
    /// Inclusive end (RFC 3339 or YYYY-MM-DD HH:MM:SS UTC).
    #[arg(long, value_name = "TIME")]
    to: Option<UtcTimestamp>,
    /// Build number or full version a.b.c.d.
    #[arg(long,conflicts_with_all=["product","client","cdn"])]
    #[schemars(
        with = "Option<String>",
        regex(pattern = r"^(?:[0-9]+\.[0-9]+\.[0-9]+\.)?0*[1-9][0-9]*$")
    )]
    build: Option<BuildFilter>,
    /// Resolve the current build for this WoW release channel.
    #[arg(long, value_name = "CHANNEL")]
    product: Option<String>,
    /// Resolve the installed build from this WoW root or flavor directory.
    #[arg(long, value_name = "PATH", conflicts_with = "cdn")]
    client: Option<PathBuf>,
    /// Resolve the regional build from Blizzard versions metadata (default region us).
    #[arg(long,value_name="REGION",num_args=0..=1,default_missing_value="us",require_equals=true,value_parser=enum_value::<Region>)]
    cdn: Option<Region>,
    /// First provider page (one-based).
    #[arg(long, default_value = "1")]
    #[serde(default = "first_page")]
    page: NonZeroU32,
    /// Maximum number of pages to read (1–20).
    #[arg(long,default_value="2",value_parser=clap::value_parser!(u8).range(1..=20))]
    #[serde(default = "page_count")]
    #[schemars(range(min = 1, max = 20))]
    pages: u8,
    /// Decode raw records using a managed DBD for the selected table.
    #[arg(long, requires = "wago_table")]
    #[serde(default)]
    decode: bool,
    /// Decode using an explicit DBD file for the selected table.
    #[arg(long, value_name = "FILE", requires = "wago_table")]
    dbd: Option<PathBuf>,
    /// Fetch the Wago window again even if recently cached.
    #[arg(long)]
    #[serde(default)]
    refresh: bool,
}

fn first_page() -> NonZeroU32 {
    NonZeroU32::MIN
}
fn page_count() -> u8 {
    2
}

fn online_hotfix_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    let table = json!({"anyOf":[argument("table"),argument("table_pos")]});
    schema.insert("allOf".into(), json!([
        {"not":{"allOf":[argument("table"),argument("table_pos")]}},
        {"not":{"allOf":[argument("client"),argument("cdn")]}},
        {"if":argument("build"),"then":{"not":{"anyOf":[argument("product"),argument("client"),argument("cdn")]}}},
        {"if":{"anyOf":[argument("dbd"),{"required":["decode"],"properties":{"decode":{"const":true}}}]},"then":table}
    ]));
}

pub(super) fn online_hotfix(input: OnlineHotfixInput) -> Result<Lookup> {
    let mut query = Query {
        filters: Filters {
            table: input.table.or(input.table_pos),
            record_id: input.record_id,
            push_id: input.push_id,
            build: input.build,
            region_id: input.region_id,
            status: input.status,
            locale: input.locale,
            from: input.from,
            to: input.to,
            search: input.search,
        },
        first_page: input.page,
        pages: NonZeroU8::new(input.pages)
            .ok_or_else(|| CliError::args("pages must be positive"))?,
    };
    query
        .validate()
        .map_err(|e| CliError::args(e.to_string()))?;
    let freshness = if input.refresh {
        Freshness::Refresh
    } else {
        Freshness::Cached
    };
    let execute = async {
        if input.product.is_some() || input.client.is_some() || input.cdn.is_some() {
            let storage = StorageInput {
                product: input.product,
                client: input.client,
                cdn: input.cdn,
                ..Default::default()
            };
            let version = if let Some(region) = storage.cdn {
                Cdn::discover_version(region, storage.resolved_product()?.tact).await?
            } else {
                let (local, _) = storage.local(Local::read_build_info)?;
                local
                    .ok_or_else(|| {
                        CliError::new(
                            ExitCode::CapabilityOrEnv,
                            "no WoW installation found; pass --client, --cdn or --build",
                        )
                    })?
                    .1
                    .version
            };
            query.filters.build = Some(version.parse()?);
        }
        let root = cache::cache_root()?;
        let mut lookup = wago::lookup(Some(&root), &query, freshness).await?;
        if input.decode || input.dbd.is_some() {
            let table = query
                .filters
                .table
                .as_deref()
                .ok_or_else(|| CliError::args("decoding requires a table"))?;
            decode(&mut lookup, &root, table, input.dbd.as_deref()).await?;
        }
        Ok(lookup)
    };
    cache::with_lookup_reader(|| {
        run(async {
            tokio::time::timeout(wago::QUERY_TIMEOUT, execute)
                .await
                .map_err(|_| Error::Timeout("Wago hotfix query"))?
        })
    })
}

fn definition(
    doc: &dbd::Document,
    build: Option<BuildFilter>,
    number: u32,
) -> lychee_data::Result<(String, &dbd::Definition)> {
    if let Some(full @ BuildFilter::Full(_)) = build {
        let full = full.to_string();
        let def = doc.select(None, Some(&full))?;
        Ok((full, def))
    } else {
        let (full, def) = doc.select_explicit_build_number(number)?;
        Ok((BuildFilter::Full(full).to_string(), def))
    }
}

async fn decode(
    lookup: &mut Lookup,
    root: &Path,
    table: &str,
    explicit: Option<&Path>,
) -> Result<()> {
    let valid_payloads = lookup
        .records
        .iter()
        .map(|hit| &hit.row)
        .filter(|r| r.status == 1 && !r.data.is_null());
    let doc = if let Some(path) = explicit {
        Some(read_dbd(path)?)
    } else if let Some(first) = valid_payloads.clone().next() {
        let path = remote::ensure_dbd(root, &first.table_name, DbdRefresh::Cached).await?;
        let mut doc = read_dbd(&path)?;
        if !lychee_core::is_offline()
            && std::env::var_os("LYCHEEDEV_DBD_DIR").is_none_or(|dir| dir.is_empty())
            && valid_payloads.clone().any(|r| {
                matches!(
                    definition(&doc, lookup.resolved_build, r.build),
                    Err(Error::Missing(_))
                )
            })
        {
            let fresh = remote::ensure_dbd(root, &first.table_name, DbdRefresh::Refresh).await?;
            doc = read_dbd(&fresh)?;
        }
        Some(doc)
    } else {
        None
    };
    for hit in &mut lookup.records {
        let row = &hit.row;
        hit.decode = Some(if row.status != 1 {
            Decode::NotValid
        } else if row.data.is_null() {
            Decode::NoPayload
        } else {
            let current = doc
                .as_ref()
                .ok_or_else(|| CliError::protocol("missing DBD document"))?;
            match definition(current, lookup.resolved_build, row.build) {
                Ok((full_build, schema)) => {
                    let fields = hotfix::decode_wago_fields(&row.data, row.record_id, schema)
                        .map_err(|e| {
                            CliError::protocol(format!(
                                "Wago row {} ({table} {full_build}): {e}",
                                row.id
                            ))
                        })?;
                    Decode::Fields { full_build, fields }
                }
                Err(Error::Missing(reason)) if explicit.is_none() => {
                    lookup.decode_failures += 1;
                    let build = lookup
                        .resolved_build
                        .unwrap_or(BuildFilter::Number(row.build));
                    Decode::SchemaMissing {
                        reason: format!("{table} build {build}: missing {reason}"),
                    }
                }
                Err(e) => {
                    let build = lookup
                        .resolved_build
                        .unwrap_or(BuildFilter::Number(row.build));
                    let mut error = CliError::from(e);
                    error.message =
                        format!("Wago row {} ({table} {build}): {}", row.id, error.message);
                    return Err(error);
                }
            }
        });
    }
    Ok(())
}

pub(super) fn online_hotfix_hints(lookup: &Lookup) -> Vec<String> {
    let mut hints = Vec::new();
    if let Some(next) = lookup.next_page {
        hints.push(format!("Continue with --page {next} and the same filters."));
    } else if !lookup.complete {
        hints.push(
            "Earlier pages were outside this window. Start with --page 1 for full coverage.".into(),
        );
    }
    if lookup.stale {
        hints.push("This offline Wago window is older than five minutes. Use --refresh online for current results.".into());
    }
    if lookup.decode_failures > 0 {
        hints.push("Some builds lack a managed schema. Pass a matching --dbd FILE or inspect the raw data.".into());
    }
    if lookup.records.is_empty() && lookup.rows_examined > 0 {
        hints.push("No candidate in these pages matched all exact filters.".into());
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wago_deadline_and_protocol_errors_have_distinct_exit_codes() {
        assert_eq!(
            CliError::from(Error::Timeout("Wago hotfix query")).code,
            ExitCode::Pending
        );
        assert_eq!(
            CliError::from(Error::Protocol("Wago drift".into())).code,
            ExitCode::InvalidInputOrProtocol
        );
    }
}
