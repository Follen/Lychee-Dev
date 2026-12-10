use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use arrow::array::{Array, ListArray, RecordBatch, UInt64Array};
use bytes::Bytes;
use clap::{Args, ValueEnum};
use lychee_core::{
    ChannelId, ChannelSpec, ExitCode, ProductId, display_path, fuzzy_suggest, resolve_channel,
};
use lychee_data::{
    Error,
    asset::{self, AviFrame, AviOptions, Channel, ImageFormat, TextureOptions},
    casc::{BuildInfo, ByteSource, Data, FileSelection, Key, Local, Locale},
    cdn::{Cdn, Region, parse_key},
    db2::{self, Db2, Metadata, Scan, ScanStats, Table},
    dbd, graph, hotfix, listfile,
    remote::{self, DbdRefresh},
    sql,
    tact::Keyset,
    wago,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    cache::{self, clean_path},
    enum_value,
    error::{CliError, Result, path_io_error},
    game_roots, run, suggestions,
};

const MAX_FILE_BYTES: usize = 512 << 20;
const TACT_KEY_FID: u32 = 1_302_850;
const TACT_KEY_LOOKUP_FID: u32 = 1_302_851;

const EMBEDDED_TACT_KEY_DBD: &str = "\
COLUMNS
int ID
int Key

BUILD 8.0.1.25902
LAYOUT 45910099
$noninline,id$ID<32>
Key<u8>[16]
";

const EMBEDDED_TACT_KEY_LOOKUP_DBD: &str = "\
COLUMNS
int ID
int TACTID

BUILD 8.0.1.25902
LAYOUT 264A09F0
$noninline,id$ID<32>
TACTID<u8>[8]
";

mod online;
use online::{OnlineHotfixInput, online_hotfix, online_hotfix_hints};

commands! {
    "data", "db2 --product 正式服 SpellName --limit 5", DataCommand, DataAction;
    /// Show the selected local or CDN build identity.
    "build-info" BuildInfo(BuildInput) -> BuildInfoOutput, false, build_info[cache],
        "--product 正式服",
        "--client \"D:/Game/World of Warcraft/_classic_\"";
    /// Search the managed or local community/wow.export listfile.
    "listfile" Listfile(ListInput) -> listfile::Matches, false, listfile,
        "--extension db2 --query SpellName",
        "--file listfile.csv --extension blp --limit 20";
    /// Search Wago hotfix records and optionally decode their DBD fields.
    "online-hotfix" OnlineHotfix(OnlineHotfixInput) -> wago::Lookup, false, online_hotfix + online_hotfix_hints,
        "SpellName --record-id 1335595 --build 71346",
        "--table SpellEffect --push-id 114835 --locale enUS --decode";
    /// Decode DB2 records with managed or explicit DBD schemas and optional hotfixes.
    "db2" Db2(Db2Input) -> Db2Output, false, db2[cache],
        "--product 正式服 SpellName --limit 10",
        "--file SpellName.db2 --dbd SpellName.dbd --hotfix DBCache.bin --id 42";
    /// Traverse DBD relationships between available tables.
    "graph" Graph(GraphInput) -> graph::Expansion, false, graph[cache] + graph_hints,
        "--product 正式服 --table SpellName --id 133 --depth 1",
        "--db2 tables --dbd definitions --table SpellName --search Fireball --columns ID,Name_lang";
    /// Run a bounded read-only SQL query. With --hotfix, unqualified table names resolve to effective.
    "sql" Sql(SqlInput) -> SqlOutput, false, sql[cache],
        "--product 正式服 \"SELECT ID, Name_lang FROM ChrClasses LIMIT 5\"",
        "--db2 tables --dbd definitions --hotfix DBCache.bin \"SELECT * FROM effective.SpellName LIMIT 10\"";
}

commands! {
    "asset", "export --product 正式服 --path interface/icons/inv_misc_questionmark.blp --output icon.png", AssetCommand, AssetAction;
    /// Export a BLP2 texture or a compressed VP9 frame outside game installations.
    "export" Export(AssetInput) -> AssetOutput, true, export[cache],
        "--product 正式服 --path interface/icons/inv_misc_questionmark.blp --output icon.png",
        "--file icon.blp --format webp --output icon.webp";
}

impl From<Error> for CliError {
    fn from(error: Error) -> Self {
        let code = match error {
            Error::Io(error) => return error.into(),
            Error::Output(error) => return error.into(),
            Error::Sql { message, hints } => {
                return Self {
                    code: ExitCode::InvalidArgs,
                    message,
                    hints: suggestions("SQL name", &hints),
                };
            }
            Error::Unsupported(_) | Error::Missing(_) | Error::MissingKey(_) | Error::Limit(_) => {
                ExitCode::CapabilityOrEnv
            }
            Error::Http(ref error) if error.is_timeout() => ExitCode::Pending,
            Error::Timeout(_) => ExitCode::Pending,
            Error::Protocol(_) => ExitCode::InvalidInputOrProtocol,
            Error::Http(_) => ExitCode::ExternalOrBusinessFailure,
            Error::Invalid(_) | Error::Json(_) | Error::Arrow(_) | Error::Image(_) => {
                ExitCode::InvalidInputOrProtocol
            }
            _ => ExitCode::Internal,
        };
        Self::new(code, error.to_string())
    }
}

impl From<remote::TableLookupError> for CliError {
    fn from(error: remote::TableLookupError) -> Self {
        match error {
            remote::TableLookupError::Listfile(e) => e.into(),
            remote::TableLookupError::Unknown { name, suggestions: names } => Self {
                code: ExitCode::InvalidArgs,
                message: format!("unknown DB2 table {name:?} in listfile"),
                hints: suggestions("DB2 table", &names),
            }.with_hint("Use `--file-id <ID>` or `lycheedev data listfile --extension db2 --query <name>` to find table IDs."),
        }
    }
}

fn parse_locale(value: &str) -> std::result::Result<Locale, String> {
    Locale::parse(value).map_err(|_| {
        format!(
            "invalid locale {value:?} (expected a WoW locale such as zhCN, enUS, zhTW, koKR, deDE, frFR)"
        )
    })
}

#[derive(Args, Default, Deserialize, JsonSchema)]
struct StorageInput {
    /// Explicit Battle.net TACT product code for remote CDN access.
    #[arg(long, requires = "cdn", conflicts_with_all = ["product","client"], value_parser = tact_product)]
    #[schemars(regex(pattern = "^[A-Za-z0-9_]+$"))]
    cdn_product: Option<String>,
    /// Historical build configuration key (32 hexadecimal digits). Requires --cdn-key and --cdn.
    #[arg(long, requires_all = ["cdn","cdn_key"], conflicts_with = "client", value_parser = key_text)]
    #[schemars(regex(pattern = "^[A-Fa-f0-9]{32}$"))]
    build_key: Option<String>,
    /// Historical CDN configuration key (32 hexadecimal digits). Requires --build-key and --cdn.
    #[arg(long, requires_all = ["cdn","build_key"], conflicts_with = "client", value_parser = key_text)]
    #[schemars(regex(pattern = "^[A-Fa-f0-9]{32}$"))]
    cdn_key: Option<String>,
    /// WoW installation root or flavor subdirectory. Omit to auto-discover local WoW.
    #[arg(long)]
    client: Option<PathBuf>,
    /// WoW release channel or alias, including PTR and Beta. Defaults to the client flavor or retail.
    #[arg(long)]
    product: Option<String>,
    /// Enable Blizzard CDN access. Use --cdn=cn for a specific region (bare --cdn defaults to us).
    #[arg(long, num_args = 0..=1, default_missing_value = "us", require_equals = true, value_parser = enum_value::<Region>)]
    cdn: Option<Region>,
    /// Preferred CASC root locale (for example zhCN or enUS). Defaults to the installation/CDN locale.
    #[arg(long, value_parser = parse_locale)]
    locale: Option<Locale>,
    /// Optional TACT key file (WoW.txt or JSON) merged ahead of managed public TACT keys.
    #[arg(long)]
    keys: Option<PathBuf>,
}

fn tact_product(value: &str) -> std::result::Result<String, String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(
            "expected a TACT product code containing only letters, digits and underscores".into(),
        );
    }
    Ok(value.to_owned())
}
fn key_text(value: &str) -> std::result::Result<String, String> {
    parse_key(value)
        .map(|_| value.to_ascii_lowercase())
        .map_err(|_| "expected 32 hexadecimal digits".to_owned())
}
#[derive(Clone, Copy)]
struct StorageProduct<'a> {
    tact: &'a str,
    channel: Option<ChannelSpec>,
}

impl StorageProduct<'_> {
    fn installed_channel(self) -> Option<ChannelSpec> {
        self.channel.or_else(|| {
            lychee_core::ChannelCatalog::ALL
                .channels
                .iter()
                .copied()
                .find(|channel| channel.cdn == self.tact)
        })
    }
}

impl StorageInput {
    fn resolved_product(&self) -> Result<StorageProduct<'_>> {
        if let Some(tact) = &self.cdn_product {
            return Ok(StorageProduct {
                tact,
                channel: None,
            });
        }
        let channel = if let Some(product) = &self.product {
            resolve_channel(product)?
        } else if let Some(inferred) = self
            .client
            .as_deref()
            .and_then(cache::infer_product_from_path)
        {
            inferred
        } else {
            resolve_channel("retail")?
        };
        Ok(StorageProduct {
            tact: channel.cdn,
            channel: Some(channel),
        })
    }

    fn resolved_client(&self) -> Option<PathBuf> {
        if let Some(client) = &self.client {
            return Some(client.clone());
        }
        if self.cdn.is_none() {
            return cache::discover_wow_root();
        }
        None
    }

    fn selection(&self) -> FileSelection {
        self.locale
            .map(FileSelection::with_locale)
            .unwrap_or_default()
    }

    fn local<T>(
        &self,
        read: impl FnOnce(&Path, &str) -> lychee_data::Result<T>,
    ) -> Result<(Option<T>, StorageProduct<'_>)> {
        let product = self.resolved_product()?;
        let local = self
            .resolved_client()
            .map(|path| {
                read(&path, product.tact).map_err(|error| match error {
                    Error::Io(io_err) => path_io_error(
                        "--client",
                        &path,
                        io_err,
                        "Pass a WoW installation directory containing .build.info, or use --cdn=cn.",
                    ),
                    other => {
                        let mut cli_err: CliError = other.into();
                        cli_err.hints.push(format!(
                            "Check that product {:?} is installed in {}, or use --cdn=cn.",
                            product.tact,
                            display_path(&path)
                        ));
                        cli_err
                    }
                })
            })
            .transpose()?;
        Ok((local, product))
    }

    async fn open(&self) -> Result<(SharedStorage, BuildInfo, StorageProduct<'_>)> {
        let (local, product) = self.local(Local::open)?;
        let cdn_cache = Some(cache::cache_root()?.join("cdn"));
        let cdn = match (local.as_ref(), self.cdn) {
            (Some(local), Some(_)) => {
                Some(Cdn::open_with_cache(local.info().clone(), cdn_cache).await?)
            }
            (None, Some(region)) => Some(
                Cdn::discover_pinned_with_cache(
                    region,
                    product.tact,
                    self.build_key
                        .as_deref()
                        .map(parse_key)
                        .transpose()
                        .map_err(|e| CliError::args(e.to_string()))?,
                    self.cdn_key
                        .as_deref()
                        .map(parse_key)
                        .transpose()
                        .map_err(|e| CliError::args(e.to_string()))?,
                    cdn_cache,
                )
                .await?,
            ),
            (_, None) => None,
        };
        let info = local
            .as_ref()
            .map(Local::info)
            .or_else(|| cdn.as_ref().map(Cdn::info))
            .ok_or_else(|| {
                CliError::new(
                    ExitCode::CapabilityOrEnv,
                    "no local WoW installation found and --cdn was not set",
                )
                .with_hint(
                    "Pass --client <WoW root>, set LYCHEEDEV_WOW_ROOT, or use --cdn=cn for remote CDN access.",
                )
            })?
            .clone();
        Ok((
            SharedStorage(Arc::new(Storage {
                local,
                cdn,
                used_cdn: AtomicBool::new(false),
            })),
            info,
            product,
        ))
    }

    async fn data(
        &self,
        session: &mut cache::CacheRead,
        hotfix_cache: Option<&hotfix::Cache>,
    ) -> Result<(
        Arc<Data<SharedStorage>>,
        BuildInfo,
        StorageProduct<'_>,
        Option<PathBuf>,
    )> {
        let cache_dir = cache::cache_root()?;
        let product = self.resolved_product()?;
        // Read user-supplied --keys once up front so the cache digest and parsed Keyset
        // always derive from the exact same bytes (no TOCTOU across open/read).
        let user_key_bytes = match self.keys.as_deref() {
            Some(path) => Some((path, cache::read_keyset_bytes(path)?)),
            None => None,
        };
        let cache_key = if self.cdn.is_none() && hotfix_cache.is_none() {
            let keys_digest = user_key_bytes
                .as_ref()
                .map(|(_, bytes)| *blake3::hash(bytes).as_bytes());
            self.resolved_client()
                .and_then(|c| cache::find_build_info_root(&c))
                .and_then(|root| {
                    let build_info_stamp =
                        crate::hot_cache::FileStamp::read(&root.join(".build.info"))?;
                    let idx_fingerprint = crate::hot_cache::local_idx_fingerprint(&root)?;
                    Some(crate::hot_cache::CascCacheKey {
                        build_info_stamp,
                        idx_fingerprint,
                        tact_product: product.tact.to_owned(),
                        keys_digest,
                        cache_dir: cache_dir.clone(),
                    })
                })
        } else {
            None
        };
        if let Some(ref key) = cache_key
            && let Some((data, info, local_root)) = crate::hot_cache::get_casc_data(key)
        {
            return Ok((data, info, product, local_root));
        }

        let (storage, info, product) = self.open().await?;
        validate_hotfix_build(hotfix_cache, Some(&info.version))?;
        let local_root = storage
            .0
            .local
            .as_ref()
            .map(|local| local.root().to_path_buf());
        let config = match storage.0.local.as_ref().map(Local::build_config) {
            Some(result) => result?,
            None => {
                storage
                    .0
                    .cdn
                    .as_ref()
                    .ok_or_else(|| CliError::args("select a CASC source"))?
                    .build_config()
                    .await?
            }
        };

        // 1. Parse user-supplied --keys from the exact bytes hashed above (highest precedence).
        let mut keyset = match user_key_bytes {
            Some((path, bytes)) => cache::parse_keyset_bytes(path, &bytes)?,
            None => Keyset::default(),
        };

        // 2. Merge community wowdev/TACTKeys WoW.txt (best-effort, never overriding --keys).
        if let Some(wow_txt) = remote::ensure_public_tact_keys_text(&cache_dir).await {
            remote::merge_wow_text_into(&mut keyset, &wow_txt);
        }

        // 3. Merge previously extracted per-build TACTKey.db2 + TACTKeyLookup.db2 keys.
        let build_hex = info.build_key_hex();
        let had_cached_build_keys =
            if let Some(cached_txt) = remote::read_cached_build_tact_keys(&cache_dir, &build_hex) {
                remote::merge_wow_text_into(&mut keyset, &cached_txt);
                true
            } else {
                false
            };

        let mut data = Data::open(storage.clone(), &config, keyset.clone(), MAX_FILE_BYTES).await?;

        if storage.0.used_cdn.load(Ordering::Relaxed) && self.build_key.is_none() {
            session.cdn_build(&info, &config.encoding_key);
        }
        // Extract Blizzard's built-in public keys if not cached yet
        //    or when a hotfix overlay is active (hotfixes can introduce newly published TACT keys).
        if !had_cached_build_keys || hotfix_cache.is_some() {
            let (extracted_text, added) =
                extract_builtin_tact_keys(&data, &info.version, hotfix_cache, &mut keyset).await;
            if hotfix_cache.is_none() && !extracted_text.is_empty() {
                remote::write_cached_build_tact_keys(&cache_dir, &build_hex, &extracted_text);
            }
            if added > 0 {
                data.set_keys(keyset);
            }
        }

        let data = Arc::new(data);
        if let Some(key) = cache_key {
            crate::hot_cache::put_casc_data(
                key,
                (Arc::clone(&data), info.clone(), local_root.clone()),
            );
        }
        Ok((data, info, product, local_root))
    }

    async fn data_with_hotfix(
        &self,
        session: &mut cache::CacheRead,
        hotfix_choice: HotfixChoice,
    ) -> Result<(
        Arc<Data<SharedStorage>>,
        BuildInfo,
        Option<PathBuf>,
        Option<hotfix::Cache>,
    )> {
        let product = self.resolved_product()?;
        let pre_hotfix_path = match &hotfix_choice {
            HotfixChoice::Explicit(path) => Some(path.clone()),
            HotfixChoice::Auto => self.resolved_client().as_deref().and_then(|r| {
                cache::discover_hotfix_cache(r, product.installed_channel()?, self.locale)
            }),
            HotfixChoice::None => None,
        };
        let pre_cache = read_hotfix(pre_hotfix_path.as_deref())?;
        let (data, info, product, local_root) = self.data(session, pre_cache.as_ref()).await?;
        let hotfix_path = resolve_hotfix_path(
            hotfix_choice,
            local_root.as_deref(),
            product,
            self.locale.or(info.default_locale),
        )?;
        let cache = if hotfix_path == pre_hotfix_path {
            pre_cache
        } else {
            read_hotfix(hotfix_path.as_deref())?
        };
        validate_hotfix_build(cache.as_ref(), Some(&info.version))?;
        Ok((data, info, hotfix_path, cache))
    }
}

#[derive(Clone)]
pub(crate) struct SharedStorage(Arc<Storage>);

struct Storage {
    local: Option<Local>,
    cdn: Option<Cdn>,
    used_cdn: AtomicBool,
}

impl ByteSource for SharedStorage {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> lychee_data::Result<Bytes> {
        if let Some(local) = &self.0.local {
            match local.read_local(key, max_bytes) {
                Err(Error::Missing(_)) if self.0.cdn.is_some() => {}
                result => return result,
            }
        }
        let bytes = self
            .0
            .cdn
            .as_ref()
            .ok_or_else(|| Error::Missing("CASC source".into()))?
            .read_encoded(key, max_bytes)
            .await?;
        self.0.used_cdn.store(true, Ordering::Relaxed);
        Ok(bytes)
    }

    fn default_locale(&self) -> Option<Locale> {
        self.0
            .local
            .as_ref()
            .and_then(|local| local.info().default_locale)
            .or_else(|| {
                self.0
                    .cdn
                    .as_ref()
                    .and_then(|cdn| cdn.info().default_locale)
            })
    }
}

async fn extract_builtin_tact_keys(
    data: &Data<SharedStorage>,
    build: &str,
    hotfix_cache: Option<&hotfix::Cache>,
    keyset: &mut Keyset,
) -> (String, usize) {
    let Ok(key_db) = data.db2(TACT_KEY_FID, FileSelection::default()).await else {
        return (String::new(), 0);
    };
    let Ok(lookup_db) = data
        .db2(TACT_KEY_LOOKUP_FID, FileSelection::default())
        .await
    else {
        return (String::new(), 0);
    };

    let key_table = match bind_builtin_tact_table(
        key_db,
        "TACTKey",
        EMBEDDED_TACT_KEY_DBD,
        build,
        hotfix_cache,
    )
    .await
    {
        Ok(table) => table,
        Err(_) => return (String::new(), 0),
    };
    let lookup_table = match bind_builtin_tact_table(
        lookup_db,
        "TACTKeyLookup",
        EMBEDDED_TACT_KEY_LOOKUP_DBD,
        build,
        hotfix_cache,
    )
    .await
    {
        Ok(table) => table,
        Err(_) => return (String::new(), 0),
    };

    let effective = hotfix_cache.is_some();
    let Ok((key_batch, _)) = key_table.scan(&Scan::default(), effective) else {
        return (String::new(), 0);
    };
    let Ok((lookup_batch, _)) = lookup_table.scan(&Scan::default(), effective) else {
        return (String::new(), 0);
    };

    let keys_by_id = extract_id_byte_arrays(&key_batch, "ID", "Key", 16);
    let lookups_by_id = extract_id_byte_arrays(&lookup_batch, "ID", "TACTID", 8);

    let mut lines = String::new();
    let mut added = 0usize;
    for (id, tact_bytes) in lookups_by_id {
        let Some(key_bytes) = keys_by_id.get(&id) else {
            continue;
        };
        let Ok(tact_arr) = <[u8; 8]>::try_from(tact_bytes.as_slice()) else {
            continue;
        };
        let key_id = u64::from_le_bytes(tact_arr);
        let name_hex = format!("{key_id:016X}");
        let mut key_hex = String::with_capacity(32);
        for byte in key_bytes {
            use std::fmt::Write;
            let _ = write!(&mut key_hex, "{byte:02X}");
        }
        lines.push_str(&name_hex);
        lines.push(' ');
        lines.push_str(&key_hex);
        lines.push('\n');
        if !keyset.contains(key_id) && keyset.add(&name_hex, &key_hex).is_ok() {
            added += 1;
        }
    }
    (lines, added)
}

async fn bind_builtin_tact_table(
    db: Db2,
    name: &str,
    fallback_dbd: &str,
    build: &str,
    hotfix_cache: Option<&hotfix::Cache>,
) -> Result<Table> {
    let layout = db.metadata().layout_hash;
    let definition = if let Ok(doc) = dbd::parse(fallback_dbd)
        && let Ok(def) = doc.select(Some(layout), Some(build))
    {
        def.clone()
    } else {
        SchemaPath::managed(name)
            .await?
            .select(layout, Some(build))
            .await?
    };
    let mut table = db.bind(definition.clone())?;
    if let Some(cache) = hotfix_cache
        && let Ok(overlay) = cache.overlay(table.metadata().table_hash, &definition)
    {
        table.set_overlay(overlay);
    }
    Ok(table)
}

fn extract_id_byte_arrays(
    batch: &RecordBatch,
    id_col: &str,
    bytes_col: &str,
    expected_len: usize,
) -> BTreeMap<u64, Vec<u8>> {
    let mut out = BTreeMap::new();
    let schema = batch.schema();
    let Some(id_idx) = schema
        .fields()
        .iter()
        .position(|f| f.name().eq_ignore_ascii_case(id_col))
    else {
        return out;
    };
    let Some(bytes_idx) = schema
        .fields()
        .iter()
        .position(|f| f.name().eq_ignore_ascii_case(bytes_col))
    else {
        return out;
    };
    let Some(list_arr) = batch.column(bytes_idx).as_any().downcast_ref::<ListArray>() else {
        return out;
    };
    let id_arr = batch.column(id_idx);
    for row in 0..batch.num_rows() {
        let id = if let Some(u) = id_arr.as_any().downcast_ref::<UInt64Array>() {
            if u.is_null(row) {
                continue;
            }
            u.value(row)
        } else if let Some(i) = id_arr.as_any().downcast_ref::<arrow::array::Int64Array>() {
            if i.is_null(row) || i.value(row) < 0 {
                continue;
            }
            i.value(row) as u64
        } else {
            continue;
        };
        if list_arr.is_null(row) {
            continue;
        }
        let values = list_arr.value(row);
        if values.len() != expected_len {
            continue;
        }
        let mut bytes = Vec::with_capacity(expected_len);
        if let Some(u) = values.as_any().downcast_ref::<UInt64Array>() {
            for i in 0..expected_len {
                if u.is_null(i) {
                    bytes.clear();
                    break;
                }
                bytes.push(u.value(i) as u8);
            }
        } else if let Some(i_arr) = values.as_any().downcast_ref::<arrow::array::Int64Array>() {
            for i in 0..expected_len {
                if i_arr.is_null(i) {
                    bytes.clear();
                    break;
                }
                bytes.push(i_arr.value(i) as u8);
            }
        }
        if bytes.len() == expected_len {
            out.insert(id, bytes);
        }
    }
    out
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = storage_arguments)]
struct BuildInput {
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
}

#[derive(Serialize, JsonSchema)]
struct BuildInfoOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    product_id: Option<ProductId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_id: Option<ChannelId>,
    product: String,
    region: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locale: Option<Locale>,
    build_key: String,
    cdn_key: String,
    cdn_path: String,
    cdn_hosts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_root: Option<PathBuf>,
}

fn build_info_output(
    info: &BuildInfo,
    channel: Option<ChannelSpec>,
    client_root: Option<&Path>,
) -> BuildInfoOutput {
    BuildInfoOutput {
        product_id: channel.and_then(|c| c.product),
        channel_id: channel.map(|c| c.id),
        product: info.product.clone(),
        region: info.region.clone(),
        version: info.version.clone(),
        locale: info.default_locale,
        build_key: info.build_key_hex(),
        cdn_key: info.cdn_key_hex(),
        cdn_path: info.cdn_path.clone(),
        cdn_hosts: info.cdn_hosts.clone(),
        client_root: client_root.map(clean_path),
    }
}

fn build_info(input: BuildInput, _session: &mut cache::CacheRead) -> Result<BuildInfoOutput> {
    let (local, product) = input.storage.local(Local::read_build_info)?;
    if let Some((root, info)) = local {
        return Ok(build_info_output(&info, product.channel, Some(&root)));
    }
    run(async {
        let (storage, info, product) = input.storage.open().await?;
        let root = storage.0.local.as_ref().map(Local::root);
        Ok(build_info_output(&info, product.channel, root))
    })
}

#[derive(Args, Deserialize, JsonSchema)]
struct ListInput {
    /// Optional positional case-insensitive substring filter over CASC paths.
    #[arg(value_name = "QUERY")]
    query_pos: Option<String>,
    /// Local text listfile or directory of wow.export binary components. Omit to use the managed listfile cache.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Listfile input format (community-csv, wowexport-text, or wowexport-binary).
    #[arg(long, default_value = "community-csv", value_parser = enum_value::<listfile::Format>)]
    #[serde(default = "community_csv")]
    format: listfile::Format,
    /// Case-insensitive substring filter over CASC paths (flag alias for positional QUERY).
    #[arg(long = "query", conflicts_with = "query_pos")]
    query: Option<String>,
    /// File extension filter without leading dot (for example db2 or blp).
    #[arg(long)]
    extension: Option<String>,
    /// Exact CASC path match.
    #[arg(long)]
    path: Option<String>,
    /// Exact CASC FileDataID filter.
    #[arg(long, alias = "id")]
    file_id: Option<u32>,
    /// Maximum number of matching entries to return.
    #[arg(long, default_value_t = list_limit())]
    #[serde(default = "list_limit")]
    limit: usize,
}

fn community_csv() -> listfile::Format {
    listfile::Format::CommunityCsv
}
fn list_limit() -> usize {
    listfile::Query::default().limit
}

fn listfile(mut input: ListInput) -> Result<listfile::Matches> {
    let query = match (input.query_pos.take(), input.query.take()) {
        (Some(_), Some(_)) => {
            return Err(CliError::args(
                "specify either positional [QUERY] or --query <QUERY>, not both",
            ));
        }
        (Some(q), None) | (None, Some(q)) => Some(q),
        (None, None) => None,
    };
    let query = listfile::Query {
        query,
        extension: input.extension,
        path: input.path,
        file_id: input.file_id,
        limit: input.limit,
    };
    let dir = cache::cache_root()?;
    let mut acquired = false;
    let result = cache::with_reader(|_| {
        acquired = true;
        let source = match &input.file {
            Some(path) => path.clone(),
            None => run(async { Ok(remote::ensure_listfile(&dir).await?) })?,
        };
        search_listfile_file(&source, Some(&dir), input.format, &query)
    });
    if !acquired
        && let Err(error) = &result
        && error.code == ExitCode::CapabilityOrEnv
    {
        // A read-only cache cannot open the writer-capable cache lock. Existing
        // sources can still be searched without touching the cache.
        let source = match input.file {
            Some(path) => Some(path),
            None => remote::cached_listfile(&dir)?,
        };
        if let Some(path) = source {
            return search_listfile_file(&path, None, input.format, &query);
        }
    }
    result
}

fn search_listfile_file(
    file_path: &Path,
    cache_dir: Option<&Path>,
    format: listfile::Format,
    query: &listfile::Query,
) -> Result<listfile::Matches> {
    if format == listfile::Format::WowexportBinary {
        remote::search_listfile_binary(cache_dir, file_path, query).map_err(|e| match e {
            Error::Io(error) => flag_file_error(file_path, "--file", error),
            other => other.into(),
        })
    } else {
        remote::search_listfile(cache_dir, file_path, format, query).map_err(|e| match e {
            Error::Io(error) => flag_file_error(file_path, "--file", error),
            other => other.into(),
        })
    }
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = storage_arguments)]
struct Db2Input {
    /// DB2 table name (for example SpellName or ChrClasses), resolved via managed listfile and DBD caches.
    #[arg(value_name = "TABLE")]
    table_pos: Option<String>,
    /// DB2 table name flag alias for the positional TABLE argument.
    #[arg(long = "table", conflicts_with = "table_pos")]
    table: Option<String>,
    /// Direct local .db2 file path, independent of CASC.
    #[arg(long, conflicts_with_all = ["file_id","build_key","cdn_key","cdn_product"])]
    file: Option<PathBuf>,
    /// Explicit CASC FileDataID for the DB2 file.
    #[arg(long)]
    file_id: Option<u32>,
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
    /// Path to a .dbd file or directory of .dbd files. Omit to auto-resolve from the managed WoWDBDefs cache.
    #[arg(long)]
    dbd: Option<PathBuf>,
    /// Optional build version fallback if the DBD lacks this DB2 layout hash.
    #[arg(long)]
    build: Option<String>,
    /// Apply hotfixes from DBCache.bin. Pass bare --hotfix to auto-discover the client's DBCache.bin, or --hotfix=<PATH>.
    #[arg(long, num_args = 0..=1, default_missing_value = "", value_name = "PATH")]
    hotfix: Option<String>,
    /// Comma-separated list of column names to project.
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    columns: Vec<String>,
    /// Comma-separated list of numeric record IDs to fetch.
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    id: Vec<u64>,
    /// Maximum number of rows to return.
    #[arg(long, default_value_t = db2_limit())]
    #[serde(default = "db2_limit")]
    limit: usize,
    /// Include full per-section encrypted gap details instead of only compact gap_summary.
    #[arg(long)]
    #[serde(default)]
    show_gaps: bool,
}

#[derive(Serialize, JsonSchema)]
struct Db2Output {
    metadata: Metadata,
    coverage: ScanStats,
    rows: Vec<hotfix::Fields>,
    truncated: bool,
    hotfix_applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    hotfix_path: Option<PathBuf>,
}

fn db2_limit() -> usize {
    100
}

enum HotfixChoice {
    None,
    Auto,
    Explicit(PathBuf),
}

fn classify_hotfix(raw: Option<&str>) -> HotfixChoice {
    match raw {
        None => HotfixChoice::None,
        Some(text) if text.trim().is_empty() => HotfixChoice::Auto,
        Some(text) => HotfixChoice::Explicit(PathBuf::from(text)),
    }
}

fn looks_like_table_name(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !Path::new(trimmed).exists()
        && !trimmed.contains(['/', '\\', '.'])
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn looks_like_sql(value: &str) -> bool {
    let trimmed = value.trim();
    if Path::new(trimmed).exists() {
        return false;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.starts_with("SELECT ")
        || upper.starts_with("WITH ")
        || upper.starts_with("EXPLAIN ")
        || trimmed.contains(' ')
}

fn resolve_hotfix_path(
    choice: HotfixChoice,
    client_root: Option<&Path>,
    product: StorageProduct<'_>,
    preferred_locale: Option<Locale>,
) -> Result<Option<PathBuf>> {
    match choice {
        HotfixChoice::None => Ok(None),
        HotfixChoice::Explicit(path) => Ok(Some(path)),
        HotfixChoice::Auto => {
            let product = product.installed_channel().ok_or_else(|| {
                CliError::args(format!(
                    "No installed flavor is known for TACT product {:?}. Pass --hotfix=<PATH>.",
                    product.tact
                ))
            })?;
            let root = client_root
                .map(Path::to_path_buf)
                .or_else(cache::discover_wow_root)
                .ok_or_else(|| {
                    CliError::new(
                        ExitCode::CapabilityOrEnv,
                        "could not auto-discover DBCache.bin because no local WoW installation was found",
                    )
                    .with_hint("Pass --hotfix=<path/to/DBCache.bin> or --client <WoW root>.")
                })?;
            cache::discover_hotfix_cache(&root, product, preferred_locale)
                .map(Some)
                .ok_or_else(|| {
                    CliError::new(
                        ExitCode::CapabilityOrEnv,
                        format!(
                            "no DBCache.bin found under {}/{}/Cache/ADB",
                            display_path(&root),
                            product.folder
                        ),
                    )
                    .with_hint(
                        "Launch the client once to populate DBCache.bin, or pass an explicit --hotfix=<PATH>.",
                    )
                })
        }
    }
}

fn db2(mut input: Db2Input, session: &mut cache::CacheRead) -> Result<Db2Output> {
    // Disambiguate `--hotfix SpellName --id 16814` (bare --hotfix before positional TABLE).
    let mut table_name = input.table_pos.take().or(input.table.take());
    if table_name.is_none()
        && input.file.is_none()
        && input.file_id.is_none()
        && let Some(ref candidate) = input.hotfix
        && looks_like_table_name(candidate)
    {
        table_name = input.hotfix.replace(String::new());
    }

    if table_name.is_none() && input.file.is_none() && input.file_id.is_none() {
        return Err(
            CliError::args("select a DB2 table name, --file <PATH>, or --file-id <ID>")
                .with_hint("Example: lycheedev data db2 --product 正式服 SpellName --limit 10"),
        );
    }

    let hotfix_choice = classify_hotfix(input.hotfix.as_deref());

    let (table, hotfix_path) = run(async {
        let (db, build, name, hotfix_path, cache) = if let Some(path) = &input.file {
            let name = table_name.as_deref().or_else(|| path.file_stem()?.to_str());
            let hotfix_path = resolve_hotfix_path(
                hotfix_choice,
                input.storage.resolved_client().as_deref(),
                input.storage.resolved_product()?,
                input.storage.locale,
            )?;
            let cache = read_hotfix(hotfix_path.as_deref())?;
            (read_db2(path)?, input.build, name, hotfix_path, cache)
        } else {
            let (data, info, hotfix_path, cache) = input
                .storage
                .data_with_hotfix(session, hotfix_choice)
                .await?;
            let name = table_name.as_deref();
            let fid = match input.file_id {
                Some(id) => id,
                None => {
                    let name = name.ok_or_else(|| {
                        CliError::args("specify a DB2 table name, --file, or --file-id")
                    })?;
                    let map = cached_db2_file_id_map(&cache::cache_root()?).await?;
                    remote::lookup_db2_file_id(&map, name)?
                }
            };
            let db = data.db2(fid, input.storage.selection()).await?;
            (
                db,
                input.build.or(Some(info.version)),
                name,
                hotfix_path,
                cache,
            )
        };
        let path = Definitions::new(input.dbd.as_deref(), 1)?
            .resolve(name)
            .await?;
        Ok((
            bind(db, &path, build.as_deref(), cache.as_ref()).await?,
            hotfix_path,
        ))
    })?;

    scan_db2_table(
        table,
        hotfix_path.as_deref(),
        &input.columns,
        input.id,
        input.limit,
        input.show_gaps,
    )
}

fn scan_db2_table(
    table: Table,
    hotfix_path: Option<&Path>,
    columns: &[String],
    ids: Vec<u64>,
    limit: usize,
    show_gaps: bool,
) -> Result<Db2Output> {
    let projection = if columns.is_empty() {
        None
    } else {
        let definition = table.definition();
        let candidates: Vec<_> = definition
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        Some(
            columns
                .iter()
                .map(|name| {
                    definition.column(name).ok_or_else(|| CliError {
                        code: ExitCode::InvalidArgs,
                        message: format!("unknown DB2 column {name:?}"),
                        hints: suggestions("column", &fuzzy_suggest(name, &candidates, 3)),
                    })
                })
                .collect::<Result<_>>()?,
        )
    };
    let scan = Scan {
        projection,
        ids: (!ids.is_empty()).then_some(ids),
        limit: Some(limit),
    };
    let (batch, coverage) = if show_gaps {
        table.scan_with_gaps(&scan, hotfix_path.is_some())?
    } else {
        table.scan(&scan, hotfix_path.is_some())?
    };
    let truncated = coverage.truncated;
    Ok(Db2Output {
        metadata: table.metadata().clone(),
        coverage,
        rows: rows(&[batch])?,
        truncated,
        hotfix_applied: hotfix_path.is_some(),
        hotfix_path: hotfix_path.map(clean_path),
    })
}

fn read_flag_file(path: &Path, max_bytes: usize, flag: &str) -> Result<Vec<u8>> {
    lychee_core::read_bounded(path, max_bytes).map_err(|error| flag_file_error(path, flag, error))
}

fn flag_file_error(path: &Path, flag: &str, error: std::io::Error) -> CliError {
    if error.kind() == std::io::ErrorKind::InvalidData {
        CliError::new(ExitCode::CapabilityOrEnv, error.to_string())
    } else {
        path_io_error(
            flag,
            path,
            error,
            format!("Verify the path passed to {flag} exists and is readable."),
        )
    }
}

fn read_db2(path: &Path) -> Result<Db2> {
    Ok(db2::parse(
        read_flag_file(path, MAX_FILE_BYTES, "--file")?.into(),
    )?)
}

pub(crate) fn read_hotfix(path: Option<&Path>) -> Result<Option<hotfix::Cache>> {
    path.map(|path| {
        Ok(hotfix::parse_dbcache(
            read_flag_file(path, MAX_FILE_BYTES, "--hotfix")?.into(),
        )?)
    })
    .transpose()
}

async fn cached_db2_file_id_map(cache_dir: &Path) -> Result<Arc<BTreeMap<String, u32>>> {
    let csv_path = remote::ensure_listfile(cache_dir).await?;
    let stamp = crate::hot_cache::FileStamp::read(&csv_path);
    if let Some(map) = stamp.as_ref().and_then(crate::hot_cache::get_db2_id_map) {
        return Ok(map);
    }
    let map = Arc::new(remote::db2_file_id_map(cache_dir).await?);
    crate::hot_cache::put_db2_id_map(&csv_path, stamp, Arc::clone(&map));
    Ok(map)
}

fn read_dbd(path: &Path) -> Result<Arc<dbd::Document>> {
    let stamp = crate::hot_cache::FileStamp::read(path);
    if let Some(doc) = stamp.as_ref().and_then(crate::hot_cache::get_dbd) {
        return Ok(doc);
    }
    let text = String::from_utf8(read_flag_file(path, 4 << 20, "--dbd")?)
        .map_err(|_| CliError::protocol(format!("{} is not UTF-8 DBD text", display_path(path))))?;
    let doc = Arc::new(dbd::parse(&text)?);
    crate::hot_cache::put_dbd(path, stamp, Arc::clone(&doc));
    Ok(doc)
}

enum SchemaPath {
    Managed(PathBuf),
    Explicit(PathBuf),
}

impl SchemaPath {
    async fn managed(name: &str) -> Result<Self> {
        Ok(Self::Managed(
            remote::ensure_dbd(&cache::cache_root()?, name, DbdRefresh::Cached).await?,
        ))
    }

    async fn select(&self, layout: u32, build: Option<&str>) -> Result<dbd::Definition> {
        let path = match self {
            Self::Managed(path) | Self::Explicit(path) => path,
        };
        let mut doc = read_dbd(path)?;
        if matches!(self, Self::Managed(_))
            && !doc.variants.iter().any(|v| v.layouts.contains(&layout))
            && !lychee_core::is_env_offline()
            && std::env::var("LYCHEEDEV_DBD_DIR").map_or(true, |s| s.trim().is_empty())
        {
            if lychee_core::is_read_only_mode() {
                return Err(Error::Missing(
                    "offline cache entry (LYCHEEDEV_OFFLINE): managed DBD layout refresh required"
                        .into(),
                )
                .into());
            }
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| CliError::protocol("invalid managed DBD filename"))?;
            let fresh =
                remote::ensure_dbd(&cache::cache_root()?, name, DbdRefresh::Refresh).await?;
            doc = read_dbd(&fresh)?;
        }
        Ok(doc.select(Some(layout), build)?.clone())
    }
}

pub(crate) fn validate_hotfix_build(
    cache: Option<&hotfix::Cache>,
    version: Option<&str>,
) -> Result<()> {
    let Some(cache) = cache.filter(|cache| cache.build != 0) else {
        return Ok(());
    };
    let build = version.and_then(|value| {
        let value = value.trim();
        let number = match value.split('.').count() {
            1 => value,
            4 => value.rsplit('.').next()?,
            _ => return None,
        };
        number.parse::<u32>().ok()
    });
    if let Some(build) = build.filter(|&build| build != 0 && build != cache.build) {
        return Err(CliError::args(format!(
            "DBCache build {} differs from DB2 build {build}",
            cache.build
        )));
    }
    Ok(())
}

async fn bind(
    db: Db2,
    path: &SchemaPath,
    build: Option<&str>,
    cache: Option<&hotfix::Cache>,
) -> Result<Table> {
    validate_hotfix_build(cache, build)?;
    let definition = path.select(db.metadata().layout_hash, build).await?;
    Ok(bind_definition(db, definition, cache)?)
}

fn bind_definition(
    db: Db2,
    definition: dbd::Definition,
    cache: Option<&hotfix::Cache>,
) -> lychee_data::Result<Table> {
    let mut table = db.bind(definition.clone())?;
    if let Some(cache) = cache {
        table.set_overlay(cache.overlay(table.metadata().table_hash, &definition)?);
    }
    Ok(table)
}

fn rows(batches: &[RecordBatch]) -> Result<Vec<hotfix::Fields>> {
    let mut rows = Vec::with_capacity(batches.iter().map(RecordBatch::num_rows).sum());
    for batch in batches {
        let start = rows.len();
        rows.resize_with(start + batch.num_rows(), hotfix::Fields::new);
        for (field, array) in batch.schema().fields().iter().zip(batch.columns()) {
            let mut index = start;
            column_values(field, array.as_ref(), &mut |value| {
                rows[index].insert(field.name().clone(), value);
                index += 1;
            })?;
        }
    }
    Ok(rows)
}

fn column_values(
    field: &arrow::datatypes::FieldRef,
    array: &dyn Array,
    push: &mut dyn FnMut(Value),
) -> Result<()> {
    use arrow::array::AsArray;
    use arrow::datatypes::{
        DataType, Int8Type, Int16Type, Int32Type, Int64Type, UInt8Type, UInt16Type, UInt32Type,
        UInt64Type,
    };

    macro_rules! primitive {
        ($ty:ty) => {
            array
                .as_primitive::<$ty>()
                .iter()
                .for_each(|v| push(Value::from(v)))
        };
    }
    match array.data_type() {
        DataType::Int8 => primitive!(Int8Type),
        DataType::Int16 => primitive!(Int16Type),
        DataType::Int32 => primitive!(Int32Type),
        DataType::Int64 => primitive!(Int64Type),
        DataType::UInt8 => primitive!(UInt8Type),
        DataType::UInt16 => primitive!(UInt16Type),
        DataType::UInt32 => primitive!(UInt32Type),
        DataType::UInt64 => primitive!(UInt64Type),
        DataType::Boolean => array.as_boolean().iter().for_each(|v| push(Value::from(v))),
        DataType::Utf8 => array
            .as_string::<i32>()
            .iter()
            .for_each(|v| push(Value::from(v))),
        DataType::LargeUtf8 => array
            .as_string::<i64>()
            .iter()
            .for_each(|v| push(Value::from(v))),
        DataType::Utf8View => array
            .as_string_view()
            .iter()
            .for_each(|v| push(Value::from(v))),
        DataType::List(child) => {
            let list = array.as_list::<i32>();
            let offsets = list.value_offsets();
            let start = offsets[0] as usize;
            let len = offsets[list.len()] as usize - start;
            let values = list.values().slice(start, len);
            let mut elements = Vec::with_capacity(len);
            column_values(child, values.as_ref(), &mut |value| elements.push(value))?;
            let mut elements = elements.into_iter();
            for (i, span) in offsets.windows(2).enumerate() {
                let values = elements.by_ref().take((span[1] - span[0]) as usize);
                if list.is_null(i) {
                    values.for_each(drop);
                    push(Value::Null);
                } else {
                    push(Value::Array(values.collect()));
                }
            }
        }
        _ => {
            // Arrow defines the wire spelling of floating point, decimal and temporal values.
            let options = arrow::json::writer::EncoderOptions::default().with_explicit_nulls(true);
            let mut encoder =
                arrow::json::writer::make_encoder(field, array, &options).map_err(Error::from)?;
            let mut bytes = Vec::new();
            for row in 0..array.len() {
                if encoder.is_null(row) {
                    push(Value::Null);
                } else {
                    bytes.clear();
                    encoder.encode(row, &mut bytes);
                    push(
                        serde_json::from_slice(&bytes)
                            .map_err(|e| CliError::new(ExitCode::Internal, e.to_string()))?,
                    );
                }
            }
        }
    }
    Ok(())
}

#[derive(Args, Deserialize, JsonSchema)]
struct CatalogInput {
    /// Directory of local .db2 files or a single .db2 file. Omit to resolve tables from CASC automatically.
    #[arg(long, conflicts_with_all = ["table_file_id","build_key","cdn_key","cdn_product"])]
    db2: Option<PathBuf>,
    /// Directory of .dbd files or a single .dbd file. Omit to auto-resolve from the managed WoWDBDefs cache.
    #[arg(long)]
    dbd: Option<PathBuf>,
    /// Explicit CASC table name and FileDataID as NAME=ID. Repeat for each table.
    #[arg(long, value_parser = parse_table_id)]
    #[serde(default)]
    table_file_id: Vec<TableId>,
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
    /// Optional build version fallback if a DBD lacks the table's layout hash.
    #[arg(long)]
    build: Option<String>,
    /// Apply hotfixes from DBCache.bin. Pass bare --hotfix to auto-discover, or --hotfix=<PATH>.
    #[arg(long, num_args = 0..=1, default_missing_value = "", value_name = "PATH")]
    hotfix: Option<String>,
}

#[derive(Clone, Deserialize, JsonSchema)]
struct TableId {
    name: String,
    file_id: u32,
}

fn parse_table_id(text: &str) -> std::result::Result<TableId, String> {
    let (name, id) = text.split_once('=').ok_or("expected NAME=ID")?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err("expected an alphanumeric DB2 table name".into());
    }
    Ok(TableId {
        name: name.to_owned(),
        file_id: id.parse().map_err(|_| "expected a numeric file ID")?,
    })
}

enum Definitions<'a> {
    Single(&'a Path),
    Directory(BTreeMap<String, PathBuf>),
    Managed,
}

impl<'a> Definitions<'a> {
    fn new(explicit: Option<&'a Path>, tables: usize) -> Result<Self> {
        match explicit {
            None => Ok(Self::Managed),
            Some(path) if path.is_file() && tables == 1 => Ok(Self::Single(path)),
            Some(path) if path.exists() => Ok(Self::Directory(data_files(path, "dbd")?)),
            Some(path) => Err(path_io_error(
                "--dbd",
                path,
                std::io::ErrorKind::NotFound.into(),
                "Pass an existing .dbd file or directory, or omit --dbd to use the managed WoWDBDefs cache.",
            )),
        }
    }

    async fn resolve(&self, name: Option<&str>) -> Result<SchemaPath> {
        if let Self::Single(path) = self {
            return Ok(SchemaPath::Explicit((*path).to_owned()));
        }
        let name = name.ok_or_else(|| {
            CliError::args("specify a DB2 table name or --dbd <FILE> so the schema can be resolved")
        })?;
        if let Self::Directory(paths) = self {
            return paths.get(&name.to_ascii_lowercase()).cloned().map(SchemaPath::Explicit).ok_or_else(|| {
                CliError::new(ExitCode::CapabilityOrEnv, format!("missing DBD for {name}"))
                    .with_hint("Pass the exact .dbd file path or omit --dbd to use the managed WoWDBDefs cache.")
            });
        }
        SchemaPath::managed(name).await
    }
}

// Catalog loaders return data errors. Keep CLI path hints and the original exit code
// across DataFusion's error wrapping and the graph's handling of unavailable neighbors.
#[derive(Clone, Default)]
struct LocalLoadErrors(Arc<Mutex<BTreeMap<String, CliError>>>);

impl LocalLoadErrors {
    fn finish<T>(&self, result: lychee_data::Result<T>) -> Result<T> {
        if let Some((_, error)) = self.0.lock().unwrap_or_else(|e| e.into_inner()).pop_first() {
            return Err(error);
        }
        Ok(result?)
    }
}

async fn register_local_table(
    catalog: &mut graph::Catalog,
    name: &str,
    path: PathBuf,
    schema: SchemaPath,
    build: Option<&str>,
    cache: Option<Arc<hotfix::Cache>>,
    errors: LocalLoadErrors,
) -> Result<()> {
    // A single explicit definition supplies catalog metadata without opening the DB2.
    // Multi-layout DBDs need only the layout hash from the WDC header for selection.
    let doc = match &schema {
        SchemaPath::Explicit(path) => Some(read_dbd(path)?),
        SchemaPath::Managed(_) => None,
    };
    let definition = if let Some([variant]) = doc.as_ref().map(|d| d.variants.as_slice()) {
        variant.definition.clone()
    } else {
        let mut header = Vec::with_capacity(160);
        fs::File::open(&path)?.take(160).read_to_end(&mut header)?;
        let offset = if header.starts_with(b"WDC5") { 156 } else { 24 };
        let layout = match header.get(offset..).and_then(|s| s.first_chunk::<4>()) {
            Some(bytes) if matches!(header.get(..4), Some(b"WDC3" | b"WDC4" | b"WDC5")) => {
                u32::from_le_bytes(*bytes)
            }
            _ => read_db2(&path)?.metadata().layout_hash,
        };
        match &doc {
            Some(doc) => doc.select(Some(layout), build)?.clone(),
            None => schema.select(layout, build).await?,
        }
    };
    let build = build.map(str::to_owned);
    let table_name = name.to_owned();
    let registered = definition.clone();
    Ok(catalog.register(name, definition, move || {
        let load = || -> Result<Table> {
            let db = read_db2(&path)?;
            let selected = match &doc {
                Some(doc) => doc.select(Some(db.metadata().layout_hash), build.as_deref())?,
                None => &registered,
            };
            Ok(bind_definition(db, selected.clone(), cache.as_deref())?)
        };
        load().map_err(|error| {
            errors
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(table_name.clone(), error);
            Error::Invalid("local DB2 table")
        })
    })?)
}

impl CatalogInput {
    async fn load_explicit_or_tables(
        &self,
        session: &mut cache::CacheRead,
        auto_tables: &[String],
        include_all_names: bool,
        errors: &LocalLoadErrors,
    ) -> Result<(graph::Catalog, bool)> {
        let hotfix_choice = classify_hotfix(self.hotfix.as_deref());
        if let Some(path) = &self.db2 {
            let product = self.storage.resolved_product()?;
            let hotfix_path = resolve_hotfix_path(
                hotfix_choice,
                self.storage.resolved_client().as_deref(),
                product,
                self.storage.locale,
            )?;
            let cache = read_hotfix(hotfix_path.as_deref())?;
            let files = data_files(path, "db2")?;
            let definitions = Definitions::new(self.dbd.as_deref(), files.len())?;
            let mut catalog = graph::Catalog::default();
            if !path.is_dir() {
                for (name, path) in files {
                    let db = read_db2(&path)?;
                    let schema = definitions.resolve(Some(&name)).await?;
                    catalog.insert(
                        &name,
                        bind(db, &schema, self.build.as_deref(), cache.as_ref()).await?,
                    )?;
                }
                return Ok((catalog, cache.is_some()));
            }
            validate_hotfix_build(cache.as_ref(), self.build.as_deref())?;
            let cache = cache.map(Arc::new);
            for (name, db2_path) in files {
                let schema = definitions.resolve(Some(&name)).await?;
                register_local_table(
                    &mut catalog,
                    &name,
                    db2_path,
                    schema,
                    self.build.as_deref(),
                    cache.clone(),
                    errors.clone(),
                )
                .await?;
            }
            return Ok((catalog, cache.is_some()));
        }

        let (data, info, _, cache) = self
            .storage
            .data_with_hotfix(session, hotfix_choice)
            .await?;
        let build = self.build.as_deref().or(Some(info.version.as_str()));
        let selection = self.storage.selection();

        let mut catalog = graph::Catalog::default();
        let entries: Vec<TableId> = if !self.table_file_id.is_empty() {
            self.table_file_id.clone()
        } else if auto_tables.is_empty() {
            Vec::new()
        } else {
            let map = cached_db2_file_id_map(&cache::cache_root()?).await?;
            if include_all_names {
                for name in map.keys() {
                    catalog.register_table_name(name);
                }
            }
            let mut resolved = Vec::with_capacity(auto_tables.len());
            for name in auto_tables {
                let fid = remote::lookup_db2_file_id(&map, name)?;
                resolved.push(TableId {
                    name: name.clone(),
                    file_id: fid,
                });
            }
            resolved
        };

        let definitions = Definitions::new(self.dbd.as_deref(), entries.len())?;
        for entry in &entries {
            let dbd_path = definitions.resolve(Some(&entry.name)).await?;
            let db = data.db2(entry.file_id, selection).await?;
            catalog.insert(
                &entry.name,
                bind(db, &dbd_path, build, cache.as_ref()).await?,
            )?;
        }
        Ok((catalog, cache.is_some()))
    }

    async fn load_for_graph(
        &self,
        session: &mut cache::CacheRead,
        root_table: &str,
        depth: u8,
        include_tables: &[String],
        direction: Option<&graph::Direction>,
        errors: &LocalLoadErrors,
    ) -> Result<(graph::Catalog, bool)> {
        if self.db2.is_some() || !self.table_file_id.is_empty() {
            return self
                .load_explicit_or_tables(session, &[], false, errors)
                .await;
        }
        // Auto-resolve root table plus its DBD outgoing foreign-key targets up to `depth`.
        let hotfix_choice = classify_hotfix(self.hotfix.as_deref());
        let (data, info, _, cache) = self
            .storage
            .data_with_hotfix(session, hotfix_choice)
            .await?;
        let build = self.build.as_deref().or(Some(info.version.as_str()));
        let selection = self.storage.selection();
        let definitions = Definitions::new(self.dbd.as_deref(), 2)?;

        let allow_filter: Option<BTreeSet<String>> = (!include_tables.is_empty()).then(|| {
            include_tables
                .iter()
                .map(|name| name.to_ascii_lowercase())
                .collect()
        });
        let traverse_outgoing = !matches!(direction, Some(graph::Direction::Incoming));

        let mut catalog = graph::Catalog::default();
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        visited.insert(root_table.to_ascii_lowercase());
        queue.push_back((root_table.to_owned(), 0u8));

        // If user explicitly listed --include-tables, seed them too (supports incoming hops!).
        for name in include_tables {
            let key = name.to_ascii_lowercase();
            if visited.insert(key) {
                queue.push_back((name.clone(), 1));
            }
        }

        const MAX_AUTO_GRAPH_TABLES: usize = 32;
        let map = cached_db2_file_id_map(&cache::cache_root()?).await?;
        while let Some((name, level)) = queue.pop_front() {
            let is_root = level == 0;
            let fid = match remote::lookup_db2_file_id(&map, &name) {
                Ok(fid) => fid,
                Err(err) if is_root => return Err(err.into()),
                Err(_) => continue,
            };
            let dbd_path = match definitions.resolve(Some(&name)).await {
                Ok(path) => path,
                Err(err) if is_root => return Err(err),
                Err(_) => continue,
            };
            let db = match data.db2(fid, selection).await {
                Ok(db) => db,
                Err(err) if is_root => return Err(err.into()),
                Err(_) => continue,
            };
            let table = match bind(db, &dbd_path, build, cache.as_ref()).await {
                Ok(table) => table,
                Err(err) if is_root => return Err(err),
                Err(_) => continue,
            };

            if traverse_outgoing && level < depth && visited.len() < MAX_AUTO_GRAPH_TABLES {
                for field in &table.definition().fields {
                    if let Some(fk) = &field.foreign_key {
                        let target_key = fk.table.to_ascii_lowercase();
                        if allow_filter
                            .as_ref()
                            .is_some_and(|allowed| !allowed.contains(&target_key))
                        {
                            continue;
                        }
                        if visited.len() < MAX_AUTO_GRAPH_TABLES && visited.insert(target_key) {
                            queue.push_back((fk.table.clone(), level + 1));
                        }
                    }
                }
            }
            let _ = catalog.insert(&name, table);
        }

        Ok((catalog, cache.is_some()))
    }
}

fn data_files(path: &Path, extension: &str) -> Result<BTreeMap<String, PathBuf>> {
    let mut paths = if path.is_dir() {
        fs::read_dir(path)
            .map_err(|error| {
                path_io_error(
                    if extension == "dbd" { "--dbd" } else { "--db2" },
                    path,
                    error,
                    format!("Verify the directory containing .{extension} files exists."),
                )
            })?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<std::io::Result<Vec<_>>>()?
    } else {
        vec![path.to_owned()]
    };
    paths.sort();
    let mut files = BTreeMap::new();
    for path in paths {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| CliError::args("expected a UTF-8 table filename"))?;
            if files.insert(name.to_ascii_lowercase(), path).is_some() {
                return Err(CliError::args("duplicate table filename"));
            }
        }
    }
    if files.is_empty() {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("no .{extension} files in {}", display_path(path)),
        ));
    }
    Ok(files)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = graph_arguments)]
struct GraphInput {
    #[command(flatten)]
    #[serde(flatten)]
    catalog: CatalogInput,
    /// Root DB2 table name to start graph traversal from.
    #[arg(long)]
    table: String,
    /// Exact numeric record ID in the root table (provide --id or --search).
    #[arg(long, conflicts_with = "search")]
    id: Option<u64>,
    /// Case-insensitive substring search in the root table's string fields (provide --id or --search).
    #[arg(long)]
    search: Option<String>,
    /// Maximum foreign-key traversal depth (1 to 3).
    #[arg(long, default_value_t = graph_depth(), value_parser = clap::value_parser!(u8).range(1..=3))]
    #[serde(default = "graph_depth")]
    #[schemars(range(min = 1, max = 3))]
    depth: u8,
    /// Comma-separated list of column names (or `Table.Column` pairs) to keep on emitted entities.
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    columns: Vec<String>,
    /// Comma-separated allowlist of related table names to traverse.
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    include_tables: Vec<String>,
    /// Restrict traversal direction to outgoing or incoming foreign keys.
    #[arg(long, value_parser = enum_value::<graph::Direction>)]
    direction: Option<graph::Direction>,
    /// Include full per-section encrypted gap details instead of only compact gap_summary.
    #[arg(long)]
    #[serde(default)]
    show_gaps: bool,
}

fn graph_depth() -> u8 {
    1
}

fn graph_hints(expansion: &graph::Expansion) -> Vec<String> {
    expansion
        .unmatched_columns
        .iter()
        .map(|name| format!("Column {name:?} did not match any expanded table."))
        .collect()
}

fn graph(input: GraphInput, session: &mut cache::CacheRead) -> Result<graph::Expansion> {
    let query = match input.id {
        Some(id) => graph::EntityQuery::Id(id),
        None => graph::EntityQuery::Search(input.search.ok_or_else(|| {
            CliError::args("select --id <ID> or --search <TEXT>")
                .with_hint("Pass --id <ID> or --search <TEXT>, e.g. --id 8 or --search 法师")
        })?),
    };
    let options = graph::ExpandOptions {
        columns: (!input.columns.is_empty()).then_some(input.columns),
        include_tables: (!input.include_tables.is_empty()).then_some(input.include_tables.clone()),
        direction: input.direction.clone(),
        include_gaps: input.show_gaps,
    };
    run(async {
        let errors = LocalLoadErrors::default();
        let (catalog, effective) = input
            .catalog
            .load_for_graph(
                session,
                &input.table,
                input.depth,
                &input.include_tables,
                input.direction.as_ref(),
                &errors,
            )
            .await?;
        errors.finish(catalog.expand_entity_with_options(
            &input.table,
            &query,
            input.depth,
            effective,
            &options,
        ))
    })
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = storage_arguments)]
struct SqlInput {
    #[command(flatten)]
    #[serde(flatten)]
    catalog: CatalogInput,
    /// Read-only SELECT or EXPLAIN SQL query over static/effective DB2 tables.
    #[arg(value_name = "TEXT", required_unless_present = "hotfix")]
    #[schemars(required)]
    text: Option<String>,
    /// SQL execution and scan memory budget in bytes. Input loading and final JSON serialization are outside this budget.
    #[arg(long, default_value_t = sql_memory())]
    #[serde(default = "sql_memory")]
    memory_bytes: usize,
    /// Maximum number of output rows to collect.
    #[arg(long, default_value_t = sql_limit())]
    #[serde(default = "sql_limit")]
    limit: usize,
    /// JSON object containing named scalar SQL parameters.
    #[arg(long, value_parser = parse_parameters)]
    parameters: Option<BTreeMap<String, Value>>,
    /// Include full per-section encrypted gap details in scan reports instead of only compact gap_summary.
    #[arg(long)]
    #[serde(default)]
    show_gaps: bool,
}

fn sql_memory() -> usize {
    sql::Query::default().memory_bytes
}
fn sql_limit() -> usize {
    sql::Query::default().max_rows
}

fn parse_parameters(text: &str) -> serde_json::Result<BTreeMap<String, Value>> {
    serde_json::from_str(text)
}

#[derive(Serialize, JsonSchema)]
struct SqlOutput {
    columns: Vec<String>,
    rows: Vec<hotfix::Fields>,
    scans: Vec<sql::ScanReport>,
}

fn sql(mut input: SqlInput, session: &mut cache::CacheRead) -> Result<SqlOutput> {
    // Disambiguate `--hotfix "SELECT ..."` where bare --hotfix precedes positional SQL text.
    let mut text = input.text.take();
    if text.is_none()
        && let Some(ref candidate) = input.catalog.hotfix
        && looks_like_sql(candidate)
    {
        text = input.catalog.hotfix.replace(String::new());
    }
    let text = text.ok_or_else(|| {
        CliError::args("missing required SQL query <TEXT>")
            .with_hint("Pass the SQL query as a positional argument, for example: lycheedev data sql --product 正式服 \"SELECT ID, Name_lang FROM ChrClasses LIMIT 5\"")
    })?;

    let auto_mode = input.catalog.db2.is_none() && input.catalog.table_file_id.is_empty();
    let auto_tables = if auto_mode {
        cache::extract_sql_tables(&text)
    } else {
        Vec::new()
    };
    let wants_meta_tables = auto_mode && cache::sql_references_meta_tables(&text);

    run(async {
        let errors = LocalLoadErrors::default();
        let (mut catalog, effective) = if wants_meta_tables && auto_tables.is_empty() {
            (graph::Catalog::default(), false)
        } else {
            input
                .catalog
                .load_explicit_or_tables(session, &auto_tables, wants_meta_tables, &errors)
                .await?
        };
        if wants_meta_tables && auto_tables.is_empty() {
            for name in remote::known_db2_table_names(&cache::cache_root()?).await {
                catalog.register_table_name(&name);
            }
        }
        let engine = sql::Engine::new(Arc::new(catalog)).with_default_effective(effective);
        let query = sql::Query {
            text,
            parameters: input.parameters.unwrap_or_default(),
            memory_bytes: input.memory_bytes,
            max_rows: input.limit,
        };
        let output = errors.finish(if input.show_gaps {
            engine.query_with_gaps(&query).await
        } else {
            engine.query(&query).await
        })?;
        let mut names = std::collections::HashSet::new();
        for field in output.schema.fields() {
            if !names.insert(field.name()) {
                let mut error =
                    CliError::args(format!("duplicate SQL output column {:?}", field.name()));
                error
                    .hints
                    .push("Assign distinct output aliases with AS.".into());
                return Err(error);
            }
        }
        Ok(SqlOutput {
            columns: output
                .schema
                .fields()
                .iter()
                .map(|field| field.name().clone())
                .collect(),
            rows: rows(&output.batches)?,
            scans: output.scans,
        })
    })
}

/// Output encoding for an exported texture or video frame.
#[derive(Clone, Copy, Default, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum AssetFormat {
    #[default]
    Png,
    Webp,
    Rgba,
    Vp9,
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = asset_arguments)]
struct AssetInput {
    /// Direct local BLP2 or AVI file path, independent of CASC.
    #[arg(long, conflicts_with_all = ["file_id", "path","build_key","cdn_key","cdn_product"])]
    file: Option<PathBuf>,
    /// Explicit CASC FileDataID of the asset to export.
    #[arg(long, conflicts_with = "path")]
    file_id: Option<u32>,
    /// CASC asset path (resolved to FileDataID via the managed listfile, for example interface/icons/inv_misc_questionmark.blp).
    #[arg(id = "path", long = "path")]
    #[serde(rename = "path")]
    casc_path: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
    /// Destination file path outside any WoW game installation.
    #[arg(long)]
    output: PathBuf,
    /// Output image or video frame encoding format (png, webp, rgba, vp9). Omit to infer from --output extension or --frame.
    #[arg(long, value_enum)]
    format: Option<AssetFormat>,
    /// Zero-based BLP2 mipmap level to decode (0 is full resolution).
    #[arg(long, default_value_t)]
    #[serde(default)]
    mipmap: u8,
    /// Color channel extraction mode for BLP2 textures (rgba, red, green, blue, alpha).
    #[arg(long, default_value = "rgba", value_parser = enum_value::<Channel>)]
    #[serde(default)]
    channel: Channel,
    /// Zero-based VP9 frame index (implies --format vp9 when --format is omitted).
    #[arg(long)]
    frame: Option<usize>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum AssetOutput {
    Texture {
        output: PathBuf,
        width: u32,
        height: u32,
    },
    Video {
        output: PathBuf,
        width: u32,
        height: u32,
        frame: AviFrame,
        frame_count: usize,
    },
}

fn storage_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    schema.insert(
        "dependentSchemas".into(),
        serde_json::json!({
            "build_key":{"if":argument("build_key"),"then":{"allOf":[argument("cdn"),argument("cdn_key")]}},
            "cdn_key":{"if":argument("cdn_key"),"then":{"allOf":[argument("cdn"),argument("build_key")]}},
            "cdn_product":{"if":argument("cdn_product"),"then":argument("cdn")}
        }),
    );
    let conflicts = ["file", "db2", "client"]
        .into_iter()
        .flat_map(|field| {
            ["build_key", "cdn_key", "cdn_product"]
                .map(move |option| serde_json::json!({"allOf":[argument(field),argument(option)]}))
        })
        .chain(std::iter::once(
            serde_json::json!({"allOf":[argument("product"),argument("cdn_product")]}),
        ))
        .collect::<Vec<_>>();
    schema.insert("not".into(), serde_json::json!({"anyOf":conflicts}));
}

fn graph_arguments(schema: &mut schemars::Schema) {
    storage_arguments(schema);
    schema.insert(
        "allOf".into(),
        serde_json::json!([
            {"oneOf": [crate::describe::argument("id"), crate::describe::argument("search")]}
        ]),
    );
}

fn asset_arguments(schema: &mut schemars::Schema) {
    storage_arguments(schema);
    use crate::describe::argument;
    schema.insert(
        "allOf".into(),
        serde_json::json!([
            {"oneOf": [argument("file"), argument("file_id"), argument("path")]},
            {
                "if": {"allOf": [argument("frame"), argument("format")]},
                "then": {"properties": {"format": {"const": "vp9"}}}
            }
        ]),
    );
}

fn infer_asset_format(input: &AssetInput) -> Result<AssetFormat> {
    if let Some(explicit) = input.format {
        if input.frame.is_some() && !matches!(explicit, AssetFormat::Vp9) {
            return Err(CliError::args("--frame requires --format vp9")
                .with_hint("Use --format vp9 or omit --format when passing --frame."));
        }
        return Ok(explicit);
    }
    if input.frame.is_some() {
        return Ok(AssetFormat::Vp9);
    }
    if let Some(ext) = input.output.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "webp" => return Ok(AssetFormat::Webp),
            "rgba" | "raw" => return Ok(AssetFormat::Rgba),
            "vp9" => return Ok(AssetFormat::Vp9),
            "png" => return Ok(AssetFormat::Png),
            _ => {}
        }
    }
    Ok(AssetFormat::Png)
}

fn export(input: AssetInput, session: &mut cache::CacheRead) -> Result<AssetOutput> {
    let selected_format = infer_asset_format(&input)?;
    if input.file.is_none() && input.file_id.is_none() && input.casc_path.is_none() {
        return Err(
            CliError::args("select --file <PATH>, --file-id <ID>, or --path <CASC_PATH>")
                .with_hint(
                    "Example: lycheedev asset export --product 正式服 --path interface/icons/inv_misc_questionmark.blp --output icon.png",
                ),
        );
    }
    let mut roots = input.game_root;
    roots.extend(input.storage.client.iter().cloned());
    let roots = game_roots(&input.output, roots)?;
    let output = lychee_core::safe_output_path(&input.output, &roots)?;
    let bytes: Bytes = if let Some(path) = &input.file {
        read_flag_file(path, MAX_FILE_BYTES, "--file")?.into()
    } else {
        run(async {
            let id = match input.file_id {
                Some(id) => id,
                None => {
                    let casc_path = input
                        .casc_path
                        .as_deref()
                        .ok_or_else(|| CliError::args("select --file, --file-id, or --path"))?;
                    remote::resolve_casc_path_file_id(&cache::cache_root()?, casc_path).await?
                }
            };
            let (data, _, _, _) = input.storage.data(session, None).await?;
            Ok(data.file(id, input.storage.selection()).await?)
        })?
    };
    let format = match selected_format {
        AssetFormat::Png => ImageFormat::Png,
        AssetFormat::Webp => ImageFormat::Webp,
        AssetFormat::Rgba => ImageFormat::Rgba,
        AssetFormat::Vp9 => {
            let avi = asset::demux_avi(bytes.clone(), &AviOptions::default())?;
            let index = input.frame.unwrap_or(0);
            let frame = avi
                .frames
                .get(index)
                .ok_or_else(|| CliError::args(format!("VP9 frame {index} is out of range")))?;
            let output = asset::export_raw(&frame.payload(&bytes)?, &output, &roots)?;
            return Ok(AssetOutput::Video {
                output: clean_path(&output),
                width: avi.width,
                height: avi.height,
                frame: frame.clone(),
                frame_count: avi.frames.len(),
            });
        }
    };
    let texture = asset::decode_blp2(
        &bytes,
        &TextureOptions {
            mipmap: input.mipmap,
            channel: input.channel,
            ..Default::default()
        },
    )?;
    let output = asset::export_texture(&texture, format, &output, &roots)?;
    Ok(AssetOutput::Texture {
        output: clean_path(&output),
        width: texture.width,
        height: texture.height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotfix_accepts_matching_or_unknown_builds_and_rejects_conflicts() {
        let mut cache = hotfix::Cache {
            build: 71238,
            version: 9,
            layout: 9,
            entries: Default::default(),
        };
        for version in [
            None,
            Some(""),
            Some("0"),
            Some("12.1.7.0"),
            Some("12.1.7.71238"),
            Some("71238"),
        ] {
            validate_hotfix_build(Some(&cache), version).unwrap();
        }
        for version in ["12.1.7.71239", "71239"] {
            let error = validate_hotfix_build(Some(&cache), Some(version)).unwrap_err();
            assert!(error.message.contains("71238") && error.message.contains("71239"));
        }
        cache.build = 0;
        validate_hotfix_build(Some(&cache), Some("12.1.7.71239")).unwrap();
    }
}
