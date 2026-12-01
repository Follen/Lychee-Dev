use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use arrow::array::RecordBatch;
use bytes::Bytes;
use clap::{Args, ValueEnum};
use lychee_core::{ExitCode, fuzzy_suggest, resolve_product};
use lychee_data::{
    Error,
    asset::{self, AviFrame, AviOptions, Channel, ImageFormat, TextureOptions},
    casc::{BuildInfo, ByteSource, Data, FileSelection, Key, Local},
    cdn::{Cdn, Region},
    db2::{self, Db2, Metadata, Scan, ScanStats, Table},
    dbd, graph, hotfix, listfile, sql,
    tact::Keyset,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    enum_value,
    error::{CliError, Result},
    game_roots, run, suggestions,
};

const MAX_FILE_BYTES: usize = 512 << 20;

commands! {
    "data", DataCommand, DataAction;
    /// Show the selected local or CDN build identity.
    "build-info" BuildInfo(BuildInput) -> BuildInfo, false, build_info, "--client WoW --product retail";
    /// Search a local community or wow.export listfile.
    "listfile" Listfile(ListInput) -> listfile::Matches, false, listfile, "--file listfile.csv --extension db2";
    /// Decode DB2 records with an exact DBD schema and optional hotfixes.
    "db2" Db2(Db2Input) -> Db2Output, false, db2, "--file SpellName.db2 --dbd SpellName.dbd --id 42";
    /// Traverse DBD relationships between available tables.
    "graph" Graph(GraphInput) -> graph::Expansion, false, graph, "--db2 tables --dbd definitions --table SpellName --id 42";
    /// Run a bounded read-only SQL query over static or effective DB2 tables.
    "sql" Sql(SqlInput) -> SqlOutput, false, sql, "--db2 tables --dbd definitions \"SELECT * FROM SpellName LIMIT 10\"";
}

commands! {
    "asset", AssetCommand, AssetAction;
    /// Export a BLP2 texture or a compressed VP9 frame outside game installations.
    "export" Export(AssetInput) -> AssetOutput, true, export, "--file icon.blp --output icon.png";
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
            Error::Http(_) => ExitCode::ExternalOrBusinessFailure,
            Error::Invalid(_) | Error::Json(_) | Error::Arrow(_) | Error::Image(_) => {
                ExitCode::InvalidInputOrProtocol
            }
            _ => ExitCode::Internal,
        };
        Self::new(code, error.to_string())
    }
}

#[derive(Args, Deserialize, JsonSchema)]
struct StorageInput {
    /// Installation root or a client subdirectory.
    #[arg(long)]
    client: Option<PathBuf>,
    /// WoW product code or alias. Defaults to retail.
    #[arg(long)]
    product: Option<String>,
    /// Enable CDN access. Use --cdn=cn to select a region without a local client.
    #[arg(long, num_args = 0..=1, default_missing_value = "us", require_equals = true, value_parser = enum_value::<Region>)]
    cdn: Option<Region>,
}

impl StorageInput {
    fn local(&self) -> Result<Option<Local>> {
        let product = resolve_product(self.product.as_deref().unwrap_or("retail"))?;
        self.client
            .as_deref()
            .map(|path| Local::open(path, product.cdn).map_err(Into::into))
            .transpose()
    }

    async fn open(&self) -> Result<(Storage, BuildInfo)> {
        let local = self.local()?;
        let cdn = match (local.as_ref(), self.cdn) {
            (Some(local), Some(_)) => Some(Cdn::open(local.info().clone()).await?),
            (None, Some(region)) => {
                let product = resolve_product(self.product.as_deref().unwrap_or("retail"))?;
                Some(Cdn::discover(region, product.cdn).await?)
            }
            (_, None) => None,
        };
        let info = local
            .as_ref()
            .map(Local::info)
            .or_else(|| cdn.as_ref().map(Cdn::info))
            .ok_or_else(|| CliError::args("select --client or --cdn for CASC access"))?
            .clone();
        Ok((Storage { local, cdn }, info))
    }

    async fn data(&self) -> Result<(Data<Storage>, BuildInfo)> {
        let (storage, info) = self.open().await?;
        let config = match storage.local.as_ref().map(Local::build_config) {
            Some(result) => result?,
            None => {
                storage
                    .cdn
                    .as_ref()
                    .ok_or_else(|| CliError::args("select a CASC source"))?
                    .build_config()
                    .await?
            }
        };
        Ok((
            Data::open(storage, &config, Keyset::default(), MAX_FILE_BYTES).await?,
            info,
        ))
    }
}

struct Storage {
    local: Option<Local>,
    cdn: Option<Cdn>,
}

impl ByteSource for Storage {
    async fn read_encoded(&self, key: Key, max_bytes: usize) -> lychee_data::Result<Bytes> {
        if let Some(local) = &self.local {
            match local.read_local(key, max_bytes) {
                Err(Error::Missing(_)) if self.cdn.is_some() => {}
                result => return result,
            }
        }
        self.cdn
            .as_ref()
            .ok_or_else(|| Error::Missing("CASC source".into()))?
            .read_encoded(key, max_bytes)
            .await
    }
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = build_arguments)]
struct BuildInput {
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
}

fn build_info(input: BuildInput) -> Result<BuildInfo> {
    if let Some(local) = input.storage.local()? {
        return Ok(local.info().clone());
    }
    run(async { Ok(input.storage.open().await?.1) })
}

#[derive(Args, Deserialize, JsonSchema)]
struct ListInput {
    /// Local text listfile or directory of wow.export binary components.
    #[arg(long)]
    file: PathBuf,
    #[arg(long, default_value = "community-csv", value_parser = enum_value::<listfile::Format>)]
    #[serde(default = "community_csv")]
    format: listfile::Format,
    #[arg(long)]
    query: Option<String>,
    #[arg(long)]
    extension: Option<String>,
    #[arg(long)]
    path: Option<String>,
    #[arg(long, alias = "id")]
    file_id: Option<u32>,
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

fn listfile(input: ListInput) -> Result<listfile::Matches> {
    let limits = listfile::Limits::default();
    let list = if input.format == listfile::Format::WowexportBinary {
        let mut remaining = limits.bytes;
        let mut components = BTreeMap::new();
        for name in listfile::Listfile::binary_components() {
            let bytes = read_bounded(&input.file.join(name), remaining)?;
            remaining -= bytes.len();
            components.insert(name.to_owned(), bytes);
        }
        let borrowed = components
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.as_slice()))
            .collect();
        listfile::Listfile::parse_binary(&borrowed, &limits)?
    } else {
        let bytes = read_bounded(&input.file, limits.bytes)?;
        listfile::Listfile::parse_text(input.format, &bytes, &limits)?
    };
    Ok(list.search(&listfile::Query {
        query: input.query,
        extension: input.extension,
        path: input.path,
        file_id: input.file_id,
        limit: input.limit,
    }))
}

#[derive(Args, Deserialize, JsonSchema)]
struct FileInput {
    /// Direct local file, independent of CASC.
    #[arg(long, conflicts_with = "file_id", required_unless_present = "file_id")]
    file: Option<PathBuf>,
    /// CASC file-data ID.
    #[arg(long)]
    file_id: Option<u32>,
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = file_arguments)]
struct Db2Input {
    #[command(flatten)]
    #[serde(flatten)]
    input: FileInput,
    #[arg(long)]
    dbd: PathBuf,
    /// Optional build fallback if the DBD lacks this layout hash.
    #[arg(long)]
    build: Option<String>,
    /// Read effective rows from this DBCache.bin.
    #[arg(long)]
    hotfix: Option<PathBuf>,
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    columns: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    #[serde(default)]
    id: Vec<u64>,
    #[arg(long, default_value_t = db2_limit())]
    #[serde(default = "db2_limit")]
    limit: usize,
}

#[derive(Serialize, JsonSchema)]
struct Db2Output {
    metadata: Metadata,
    coverage: ScanStats,
    rows: Vec<hotfix::Fields>,
    truncated: bool,
}

fn db2_limit() -> usize {
    100
}

fn db2(input: Db2Input) -> Result<Db2Output> {
    let (db, build) = if let Some(path) = &input.input.file {
        (read_db2(path)?, input.build)
    } else {
        let id = file_id(&input.input)?;
        let (db, info) = run(async {
            let (data, info) = input.input.storage.data().await?;
            Ok((data.db2(id, FileSelection::default()).await?, info))
        })?;
        (db, input.build.or(Some(info.version)))
    };
    let cache = read_hotfix(input.hotfix.as_deref())?;
    let table = bind(db, &input.dbd, build.as_deref(), cache.as_ref())?;
    let projection = if input.columns.is_empty() {
        None
    } else {
        let definition = table.definition();
        let candidates: Vec<_> = definition
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        Some(
            input
                .columns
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
    let (batch, coverage) = table.scan(
        &Scan {
            projection,
            ids: (!input.id.is_empty()).then_some(input.id),
            limit: Some(input.limit.saturating_add(1)),
        },
        cache.is_some(),
    )?;
    let truncated = batch.num_rows() > input.limit;
    let batch = batch.slice(0, batch.num_rows().min(input.limit));
    Ok(Db2Output {
        metadata: table.metadata().clone(),
        coverage,
        rows: rows(&[batch])?,
        truncated,
    })
}

fn file_id(input: &FileInput) -> Result<u32> {
    input
        .file_id
        .ok_or_else(|| CliError::args("select --file or --file-id"))
}

fn read_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let file = File::open(path).map_err(|error| {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("{}: {error}", path.display()),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("file exceeds {max_bytes} bytes: {}", path.display()),
        ));
    }
    Ok(bytes)
}

fn read_db2(path: &Path) -> Result<Db2> {
    Ok(db2::parse(read_bounded(path, MAX_FILE_BYTES)?.into())?)
}

fn read_hotfix(path: Option<&Path>) -> Result<Option<hotfix::Cache>> {
    path.map(|path| {
        Ok(hotfix::parse_dbcache(
            read_bounded(path, MAX_FILE_BYTES)?.into(),
        )?)
    })
    .transpose()
}

fn bind(db: Db2, path: &Path, build: Option<&str>, cache: Option<&hotfix::Cache>) -> Result<Table> {
    let text = String::from_utf8(read_bounded(path, 16 << 20)?)
        .map_err(|_| CliError::protocol(format!("{} is not UTF-8 DBD text", path.display())))?;
    let doc = dbd::parse(&text)?;
    let definition = doc.select(Some(db.metadata().layout_hash), build)?;
    let mut table = db.bind(definition.clone())?;
    if let Some(cache) = cache {
        table.set_overlay(cache.overlay(table.metadata().table_hash, definition)?);
    }
    Ok(table)
}

fn rows(batches: &[RecordBatch]) -> Result<Vec<hotfix::Fields>> {
    let mut writer = arrow::json::WriterBuilder::new()
        .with_explicit_nulls(true)
        .build::<_, arrow::json::writer::JsonArray>(Vec::new());
    for batch in batches {
        writer.write(batch).map_err(Error::from)?;
    }
    writer.finish().map_err(Error::from)?;
    serde_json::from_slice(&writer.into_inner())
        .map_err(|error| CliError::new(ExitCode::Internal, error.to_string()))
}

#[derive(Args, Deserialize, JsonSchema)]
struct CatalogInput {
    /// Directory of DB2 files or one DB2 file.
    #[arg(
        long,
        conflicts_with = "table_file_id",
        required_unless_present = "table_file_id"
    )]
    db2: Option<PathBuf>,
    /// Directory of matching DBD files or a single DBD for one table.
    #[arg(long)]
    dbd: PathBuf,
    /// CASC table name and file ID as NAME=ID. Repeat for each table.
    #[arg(long, value_parser = parse_table_id)]
    #[serde(default)]
    table_file_id: Vec<TableId>,
    #[command(flatten)]
    #[serde(flatten)]
    storage: StorageInput,
    #[arg(long)]
    build: Option<String>,
    #[arg(long)]
    hotfix: Option<PathBuf>,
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

impl CatalogInput {
    async fn load(&self) -> Result<graph::Catalog> {
        let cache = read_hotfix(self.hotfix.as_deref())?;
        let mut catalog = graph::Catalog::default();
        if let Some(path) = &self.db2 {
            let files = data_files(path, "db2")?;
            let definitions = self.definitions(files.len())?;
            for (name, path) in files {
                let definition = definition_for(&definitions, &name)?;
                catalog.insert(
                    &name,
                    bind(
                        read_db2(&path)?,
                        definition,
                        self.build.as_deref(),
                        cache.as_ref(),
                    )?,
                )?;
            }
        } else {
            let definitions = self.definitions(self.table_file_id.len())?;
            let (data, info) = self.storage.data().await?;
            let build = self.build.as_deref().or(Some(info.version.as_str()));
            for entry in &self.table_file_id {
                let definition = definition_for(&definitions, &entry.name)?;
                let db = data.db2(entry.file_id, FileSelection::default()).await?;
                catalog.insert(&entry.name, bind(db, definition, build, cache.as_ref())?)?;
            }
        }
        Ok(catalog)
    }

    fn definitions(&self, tables: usize) -> Result<Definitions<'_>> {
        if self.dbd.is_file() && tables == 1 {
            return Ok(Definitions::Single(&self.dbd));
        }
        Ok(Definitions::Directory(data_files(&self.dbd, "dbd")?))
    }
}

enum Definitions<'a> {
    Single(&'a Path),
    Directory(BTreeMap<String, PathBuf>),
}

fn definition_for<'a>(definitions: &'a Definitions<'_>, name: &str) -> Result<&'a Path> {
    match definitions {
        Definitions::Single(path) => Ok(path),
        Definitions::Directory(paths) => paths
            .get(&name.to_ascii_lowercase())
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                CliError::new(ExitCode::CapabilityOrEnv, format!("missing DBD for {name}"))
            }),
    }
}

fn data_files(path: &Path, extension: &str) -> Result<BTreeMap<String, PathBuf>> {
    let mut paths = if path.is_dir() {
        fs::read_dir(path)?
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
            format!("no .{extension} files in {}", path.display()),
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
    #[arg(long)]
    table: String,
    #[arg(long, conflicts_with = "search", required_unless_present = "search")]
    id: Option<u64>,
    #[arg(long)]
    search: Option<String>,
    #[arg(long, default_value_t = graph_depth(), value_parser = clap::value_parser!(u8).range(1..=2))]
    #[serde(default = "graph_depth")]
    #[schemars(range(min = 1, max = 2))]
    depth: u8,
}

fn graph_depth() -> u8 {
    1
}

fn graph(input: GraphInput) -> Result<graph::Expansion> {
    let query = match input.id {
        Some(id) => graph::EntityQuery::Id(id),
        None => graph::EntityQuery::Search(
            input
                .search
                .ok_or_else(|| CliError::args("select --id or --search"))?,
        ),
    };
    run(async {
        Ok(input.catalog.load().await?.expand_entity(
            &input.table,
            &query,
            input.depth,
            input.catalog.hotfix.is_some(),
        )?)
    })
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = catalog_arguments)]
struct SqlInput {
    #[command(flatten)]
    #[serde(flatten)]
    catalog: CatalogInput,
    text: String,
    /// SQL execution and scan memory budget in bytes. Input loading and final JSON serialization are outside this budget.
    #[arg(long, default_value_t = sql_memory())]
    #[serde(default = "sql_memory")]
    memory_bytes: usize,
    #[arg(long, default_value_t = sql_limit())]
    #[serde(default = "sql_limit")]
    limit: usize,
    /// JSON object containing named scalar SQL parameters.
    #[arg(long, value_parser = parse_parameters)]
    parameters: Option<BTreeMap<String, Value>>,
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

fn sql(input: SqlInput) -> Result<SqlOutput> {
    run(async {
        let catalog = Arc::new(input.catalog.load().await?);
        let output = sql::Engine::new(catalog)
            .query(&sql::Query {
                text: input.text,
                parameters: input.parameters.unwrap_or_default(),
                memory_bytes: input.memory_bytes,
                max_rows: input.limit,
            })
            .await?;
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
    #[command(flatten)]
    #[serde(flatten)]
    input: FileInput,
    #[arg(long)]
    output: PathBuf,
    #[arg(long, default_value = "png", value_enum)]
    #[serde(default)]
    format: AssetFormat,
    #[arg(long, default_value_t)]
    #[serde(default)]
    mipmap: u8,
    #[arg(long, default_value = "rgba", value_parser = enum_value::<Channel>)]
    #[serde(default)]
    channel: Channel,
    /// Zero-based VP9 frame index.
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

fn storage_choices() -> Value {
    use crate::describe::argument;
    serde_json::json!([argument("client"), argument("cdn")])
}

fn build_arguments(schema: &mut schemars::Schema) {
    schema.insert("anyOf".into(), storage_choices());
}

fn file_arguments(schema: &mut schemars::Schema) {
    crate::describe::exclusive_arguments(schema, "file", "file_id");
    schema.insert("if".into(), crate::describe::argument("file_id"));
    schema.insert(
        "then".into(),
        serde_json::json!({"anyOf": storage_choices()}),
    );
}

fn catalog_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    let table_ids = serde_json::json!({
        "required": ["table_file_id"], "properties": {"table_file_id": {"minItems": 1}}
    });
    schema.insert(
        "oneOf".into(),
        serde_json::json!([argument("db2"), table_ids]),
    );
    schema.insert("if".into(), table_ids);
    schema.insert(
        "then".into(),
        serde_json::json!({"anyOf": storage_choices()}),
    );
}

fn graph_arguments(schema: &mut schemars::Schema) {
    catalog_arguments(schema);
    schema.insert(
        "allOf".into(),
        serde_json::json!([
            {"oneOf": [crate::describe::argument("id"), crate::describe::argument("search")]}
        ]),
    );
}

fn asset_arguments(schema: &mut schemars::Schema) {
    file_arguments(schema);
    schema.insert(
        "allOf".into(),
        serde_json::json!([{
            "if": crate::describe::argument("frame"),
            "then": {"required": ["format"], "properties": {"format": {"const": "vp9"}}}
        }]),
    );
}

fn export(input: AssetInput) -> Result<AssetOutput> {
    if input.frame.is_some() && !matches!(input.format, AssetFormat::Vp9) {
        return Err(CliError::args("--frame requires --format vp9"));
    }
    let mut roots = input.game_root;
    roots.extend(input.input.storage.client.iter().cloned());
    let roots = game_roots(&input.output, roots)?;
    let output = lychee_core::safe_output_path(&input.output, &roots)?;
    let bytes: Bytes = if let Some(path) = &input.input.file {
        read_bounded(path, MAX_FILE_BYTES)?.into()
    } else {
        let id = file_id(&input.input)?;
        run(async {
            let (data, _) = input.input.storage.data().await?;
            Ok(data.file(id, FileSelection::default()).await?)
        })?
    };
    let format = match input.format {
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
                output,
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
        output,
        width: texture.width,
        height: texture.height,
    })
}
