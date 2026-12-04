use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use clap::Args;
use lychee_core::{ExitCode, ProductId, display_path, replace_output, resolve_channel};
use lychee_source::{
    git_store::{self, GitSelection, GitStore, SourceTree},
    index::{Coverage, Snapshot, SnapshotFile, Topic},
    ops::{
        self, ChangeKind, Context, DEFAULT_DEF_CHUNK_BYTES, Diff, DiffOptions, Direction, Hit,
        Inspection, Page, ValidateDetail, ValidateTarget, Validation,
    },
};
use lychee_wow_lua::analyzer::{GlobalsMode, Relationship, RelationshipKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    cache::{self, SyncedBranch, clean_path},
    checked_output, enum_value,
    error::{CliError, Result, path_io_error},
};

commands! {
    "source", "query --product 正式服 C_Spell.GetSpellInfo", SourceCommand, SourceAction;
    /// Sync the managed wow-ui-source bare Git mirror from upstream.
    "sync" Sync(SyncInput) -> SyncOutput, true, sync[cache],
        "--product retail",
        "--product 无限服";
    /// Build a snapshot from a pinned Git revision or any local source/addon directory.
    "build" Build(BuildInput) -> BuildOutput, true, build[cache],
        "--repo wow-ui.git --product retail --output retail.lycsrc",
        "--dir ./MyAddon --output myaddon.lycsrc";
    /// Search a pinned source snapshot by symbol name or text body.
    "query" Query(QueryInput) -> Page<Hit>, false, query[cache],
        "--product 正式服 C_Spell",
        "--snapshot retail.lycsrc --topic api --limit 20 GetSpellInfo";
    /// Read the selected lines of a file in a source snapshot.
    "inspect" Inspect(InspectInput) -> Inspection, false, inspect[cache],
        "--product 正式服 Interface/AddOns/Blizzard_APIDocumentationGenerated/SpellDocumentation.lua",
        "--snapshot retail.lycsrc Interface/Example.lua --first 1 --last 80";
    /// Find incoming or outgoing relationships involving a source symbol.
    "refs" Refs(RefsInput) -> Page<Relationship>, false, refs[cache],
        "--product 正式服 C_Spell.GetSpellInfo",
        "--snapshot retail.lycsrc --direction incoming C_Spell.GetSpellInfo";
    /// Collect declarations, signatures, and usage examples for a symbol.
    "context" Context(ContextInput) -> Context, false, context[cache],
        "--product 正式服 C_Spell.GetSpellInfo",
        "--snapshot retail.lycsrc --examples 5 --flow C_Spell.GetSpellInfo";
    /// Compare two pinned snapshots with optional name, topic, and change-kind filters.
    "diff" Diff(DiffInput) -> Diff, false, diff[cache],
        "--before old.lycsrc --after new.lycsrc --filter C_Spell",
        "--before-product classic --after-product retail --topic function --change added";
    /// Validate a local addon against a pinned snapshot and product.
    "validate" Validate(ValidateInput) -> Validation, false, validate[cache] => validation_status,
        "--addon MyAddon --product 正式服",
        "--addon MyAddon --snapshot retail.lycsrc --product retail --flow";
    /// Return Lua API definitions or write them to a file or split directory.
    "export-defs" ExportDefs(ExportInput) -> Definitions, true, export_defs[cache],
        "--product 正式服 --output defs/",
        "--snapshot retail.lycsrc --output wow_api.d.lua";
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = ref_arguments)]
struct SyncInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product"])]
    r#ref: Option<String>,
    /// WoW product code or alias to sync. Omit to sync all known product branches.
    #[arg(long)]
    product: Option<String>,
    /// Target bare Git mirror path. Defaults to the managed mirror cache.
    #[arg(long)]
    mirror: Option<PathBuf>,
    /// Upstream Git repository URL override.
    #[arg(long)]
    url: Option<String>,
}

#[derive(Serialize, JsonSchema)]
struct SyncOutput {
    mirror: PathBuf,
    synced: Vec<SyncedBranch>,
}

fn sync(input: SyncInput, _session: &mut cache::CacheRead) -> Result<SyncOutput> {
    let product = input.product.as_deref().map(resolve_channel).transpose()?;
    let (mirror, synced) = cache::sync_source_mirror(
        input.mirror.as_deref(),
        product,
        input.r#ref.as_deref(),
        input.url.as_deref(),
    )?;
    Ok(SyncOutput { mirror, synced })
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = build_arguments)]
struct BuildInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["dir","product","commit"])]
    r#ref: Option<String>,
    /// Bare repository, .git directory, or normal Git worktree root.
    #[arg(
        long,
        alias = "git-dir",
        conflicts_with = "dir",
        required_unless_present = "dir"
    )]
    repo: Option<PathBuf>,
    /// Local source or addon directory of .lua, .xml, and .toc files to index without Git.
    #[arg(long, conflicts_with_all = ["repo", "product", "commit"])]
    dir: Option<PathBuf>,
    /// WoW product code or alias whose source branch should be built (used with --repo).
    #[arg(
        long,
        conflicts_with = "commit",
        required_unless_present_any = ["commit", "dir", "ref"]
    )]
    product: Option<String>,
    /// Full Git commit ID to pin instead of a product branch (used with --repo).
    #[arg(long)]
    commit: Option<String>,
    /// Destination path for the compiled snapshot index file.
    #[arg(long)]
    output: PathBuf,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

fn ref_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    schema.insert("if".into(), argument("ref"));
    schema.insert(
        "then".into(),
        serde_json::json!({"not":{"anyOf":[argument("snapshot"),argument("product")]}}),
    );
}

fn query_ref_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    ref_arguments(schema);
    schema.insert("allOf".into(),serde_json::json!([
        {"if":argument("ref"),"then":{"not":argument("addon")}},
        {"if":argument("snapshot"),"then":{"not":{"anyOf":[argument("addon"),argument("product"),argument("client")]}}}
    ]));
}

fn build_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    schema.insert(
        "oneOf".into(),
        serde_json::json!([
            {
                "allOf": [
                    argument("repo"),
                    {"not": argument("dir")},
                    {"oneOf": [argument("product"), argument("commit"), argument("ref")]},
                ]
            },
            {
                "allOf": [
                    argument("dir"),
                    {"not": argument("repo")},
                    {"not": argument("product")},
                    {"not": argument("commit")},
                    {"not": argument("ref")},
                ]
            }
        ]),
    );
}

#[derive(Serialize, JsonSchema)]
struct BuildOutput {
    output: PathBuf,
    commit: String,
    product: Option<ProductId>,
    coverage: Coverage,
}

fn build(input: BuildInput, _session: &mut cache::CacheRead) -> Result<BuildOutput> {
    let output = checked_output(&input.output, input.game_root)?;
    if let Some(dir) = input.dir {
        let tree = SourceTree::from_directory(&dir).map_err(|error| {
            path_io_error(
                "--dir",
                &dir,
                error,
                "Pass a readable directory containing .lua, .xml, or .toc files.",
            )
        })?;
        let snapshot = Snapshot::from_tree(tree)?;
        snapshot.publish(&output)?;
        return Ok(BuildOutput {
            coverage: snapshot.coverage(),
            output: clean_path(&output),
            commit: snapshot.commit().to_owned(),
            product: None,
        });
    }
    let repo = input
        .repo
        .ok_or_else(|| CliError::args("select --repo <PATH> or --dir <PATH>"))?;
    let resolved_product = input.product.as_deref().map(resolve_channel).transpose()?;
    let git_dir = cache::resolve_git_dir(&repo)?;
    let store = GitStore::new(git_dir.clone());
    let commit = if let Some(spec) = resolved_product {
        let full = cache::normalize_ref(spec.source_ref).map_err(CliError::args)?;
        cache::exact_commit(&git_dir, &full)
            .or_else(|e| cache::resolve_remote_branch(&git_dir, spec.source_ref).ok_or(e))?
    } else if let Some(reference) = input.r#ref {
        cache::exact_commit(&git_dir, &reference)?
    } else {
        input
            .commit
            .ok_or_else(|| CliError::args("select --product, --ref or --commit"))?
    };
    let mut tree = store.read(&GitSelection::Commit(commit))?;
    let product = resolved_product.and_then(|c| c.product);
    tree.product = product;
    let snapshot = Snapshot::from_tree(tree)?;
    snapshot.publish(&output)?;
    Ok(BuildOutput {
        coverage: snapshot.coverage(),
        output: clean_path(&output),
        commit: snapshot.commit().to_owned(),
        product,
    })
}

fn open_snapshot(
    session: &mut cache::CacheRead,
    snapshot: Option<&Path>,
    product: Option<&str>,
    reference: Option<&str>,
    flag: &str,
) -> Result<Arc<SnapshotFile>> {
    if let Some(path) = snapshot {
        return crate::hot_cache::open_snapshot_cached(path).map_err(|error| {
            path_io_error(
                flag,
                path,
                error,
                "Pass a valid .lycsrc/.index snapshot path or use --product to auto-resolve from the managed cache.",
            )
        });
    }
    let spec = if reference.is_some() {
        None
    } else {
        Some(resolve_channel(product.unwrap_or("retail"))?)
    };
    cache::resolve_product_snapshot(session, spec, reference)?.open(
        flag,
        "Run `lycheedev source sync` or rebuild the cached snapshot.",
    )
}

fn open_source_or_addon(
    session: &mut cache::CacheRead,
    snapshot: Option<&Path>,
    product: Option<&str>,
    reference: Option<&str>,
    addon: Option<&str>,
    client: Option<&Path>,
    flag: &str,
) -> Result<Arc<SnapshotFile>> {
    if let Some(addon_ref) = addon {
        let spec = resolve_channel(product.unwrap_or("retail"))?;
        let dir = cache::resolve_addon_dir(addon_ref, Some(spec), client)?;
        return cache::resolve_dir_snapshot(session, &dir)?.open(
            "--addon",
            "Rebuild the cached directory snapshot or inspect the addon folder.",
        );
    }
    open_snapshot(session, snapshot, product, reference, flag)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = query_ref_arguments)]
struct QueryInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product","snapshot","addon"])]
    r#ref: Option<String>,
    /// Prebuilt source snapshot file. Omit to resolve via --product or --addon.
    #[arg(long, conflicts_with_all = ["product", "addon", "client"])]
    snapshot: Option<PathBuf>,
    /// WoW product code or alias (used when --snapshot is omitted; defaults to retail).
    #[arg(long)]
    product: Option<String>,
    /// Local addon directory path or installed addon name under <WoW>/<product>/Interface/AddOns/.
    #[arg(long)]
    addon: Option<String>,
    /// WoW installation root or flavor directory for resolving bare --addon names.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Symbol name, prefix, or body substring (or regex with --regex).
    text: String,
    /// Restrict search hits to one source topic (api, lua, xml, toc, asset).
    #[arg(long, value_parser = enum_value::<Topic>)]
    topic: Option<Topic>,
    /// Treat the search text as a regular expression for body matching.
    #[arg(long)]
    #[serde(default)]
    regex: bool,
    /// Zero-based pagination offset into the ranked hit list.
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    /// Maximum number of hits to return (1..=500, default 50).
    #[arg(long)]
    limit: Option<usize>,
}

fn query(input: QueryInput, session: &mut cache::CacheRead) -> Result<Page<Hit>> {
    let snap = open_source_or_addon(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        input.addon.as_deref(),
        input.client.as_deref(),
        "--snapshot",
    )?;
    Ok(ops::query(
        &snap,
        &ops::Query {
            text: input.text,
            topic: input.topic,
            regex: input.regex,
            offset: input.offset,
            limit: input.limit,
        },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = query_ref_arguments)]
struct InspectInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product","snapshot","addon"])]
    r#ref: Option<String>,
    /// Prebuilt source snapshot file. Omit to resolve via --product or --addon.
    #[arg(long, conflicts_with_all = ["product", "addon", "client"])]
    snapshot: Option<PathBuf>,
    /// WoW product code or alias (used when --snapshot is omitted; defaults to retail).
    #[arg(long)]
    product: Option<String>,
    /// Local addon directory path or installed addon name under <WoW>/<product>/Interface/AddOns/.
    #[arg(long)]
    addon: Option<String>,
    /// WoW installation root or flavor directory for resolving bare --addon names.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Repository-relative source file path inside the snapshot.
    path: String,
    /// One-based starting line number (inclusive).
    #[arg(long, default_value_t = first_line())]
    #[serde(default = "first_line")]
    first: usize,
    /// One-based ending line number (inclusive).
    #[arg(long, default_value_t = last_line())]
    #[serde(default = "last_line")]
    last: usize,
}
fn first_line() -> usize {
    1
}
fn last_line() -> usize {
    100
}

fn inspect(input: InspectInput, session: &mut cache::CacheRead) -> Result<Inspection> {
    if input.path.trim() == lychee_wow_lua::builtins::BUILTIN_PATH {
        return Err(CliError::args(
            "`<builtin>` is a synthetic client catalog, not a source file in the snapshot",
        )
        .with_hint(
            "Query a builtin symbol directly with `lycheedev source context <Symbol>` or `lycheedev source query --topic api <Symbol>`.",
        ));
    }
    let snap = open_source_or_addon(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        input.addon.as_deref(),
        input.client.as_deref(),
        "--snapshot",
    )?;
    Ok(ops::inspect(&snap, &input.path, input.first, input.last)?)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = query_ref_arguments)]
struct RefsInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product","snapshot","addon"])]
    r#ref: Option<String>,
    /// Prebuilt source snapshot file. Omit to resolve via --product or --addon.
    #[arg(long, conflicts_with_all = ["product", "addon", "client"])]
    snapshot: Option<PathBuf>,
    /// WoW product code or alias (used when --snapshot is omitted; defaults to retail).
    #[arg(long)]
    product: Option<String>,
    /// Local addon directory path or installed addon name under <WoW>/<product>/Interface/AddOns/.
    #[arg(long)]
    addon: Option<String>,
    /// WoW installation root or flavor directory for resolving bare --addon names.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Exact symbol name to look up in the relationship graph.
    name: String,
    /// Edge traversal direction (incoming, outgoing, or both).
    #[arg(long, default_value = "both", value_parser = enum_value::<Direction>)]
    #[serde(default)]
    direction: Direction,
    /// Optional relationship kind filter (call, event_registration, hook, mixin, inherit, etc.).
    #[arg(long, value_parser = enum_value::<RelationshipKind>)]
    kind: Option<RelationshipKind>,
    /// Zero-based pagination offset into matching relationships.
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    /// Maximum number of relationships to return (1..=500, default 50).
    #[arg(long)]
    limit: Option<usize>,
}

fn refs(input: RefsInput, session: &mut cache::CacheRead) -> Result<Page<Relationship>> {
    let product = (input.snapshot.is_none() && input.addon.is_none() && input.r#ref.is_none())
        .then(|| resolve_channel(input.product.as_deref().unwrap_or("retail")))
        .transpose()?
        .and_then(|spec| spec.product);
    let snap = open_source_or_addon(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        input.addon.as_deref(),
        input.client.as_deref(),
        "--snapshot",
    )?;
    Ok(ops::refs(
        &snap,
        &ops::RefQuery {
            name: input.name,
            direction: input.direction,
            kind: input.kind,
            product,
            offset: input.offset,
            limit: input.limit,
        },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = query_ref_arguments)]
struct ContextInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product","snapshot","addon"])]
    r#ref: Option<String>,
    /// Prebuilt source snapshot file. Omit to resolve via --product or --addon.
    #[arg(long, conflicts_with_all = ["product", "addon", "client"])]
    snapshot: Option<PathBuf>,
    /// WoW product code or alias (used when --snapshot is omitted; defaults to retail).
    #[arg(long)]
    product: Option<String>,
    /// Local addon directory path or installed addon name under <WoW>/<product>/Interface/AddOns/.
    #[arg(long)]
    addon: Option<String>,
    /// WoW installation root or flavor directory for resolving bare --addon names.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Symbol name to inspect (API function, event, struct, enum, mixin, or frame).
    name: String,
    /// Maximum number of usage examples to include from Blizzard UI files.
    #[arg(long)]
    examples: Option<usize>,
    /// Include secret-value and combat-restriction flow notes on returned signatures.
    #[arg(long)]
    #[serde(default)]
    flow: bool,
}

fn context(input: ContextInput, session: &mut cache::CacheRead) -> Result<Context> {
    let product = (input.snapshot.is_none() && input.addon.is_none() && input.r#ref.is_none())
        .then(|| resolve_channel(input.product.as_deref().unwrap_or("retail")))
        .transpose()?
        .and_then(|spec| spec.product);
    let snap = open_source_or_addon(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        input.addon.as_deref(),
        input.client.as_deref(),
        "--snapshot",
    )?;
    Ok(ops::context(
        &snap,
        &ops::ContextQuery {
            name: input.name,
            product,
            examples: input.examples,
            flow: input.flow,
        },
    )?)
}

fn parse_change_kind(value: &str) -> std::result::Result<ChangeKind, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "added" => Ok(ChangeKind::Added),
        "removed" => Ok(ChangeKind::Removed),
        "modified" | "changed" => Ok(ChangeKind::Modified),
        _ => Err(format!(
            "invalid change kind {value:?} (expected added, removed, modified, or changed)"
        )),
    }
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = diff_arguments)]
struct DiffInput {
    /// Baseline snapshot file.
    #[arg(
        long,
        conflicts_with = "before_product",
        required_unless_present_any = ["before_product","before_ref"]
    )]
    before: Option<PathBuf>,
    /// Baseline release channel resolved via the managed cache (alias --from).
    #[arg(long, visible_alias = "from")]
    before_product: Option<String>,
    /// Exact Git ref for this side of the comparison.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["before","before_product"])]
    before_ref: Option<String>,
    /// Target snapshot file to compare against the baseline.
    #[arg(
        long,
        conflicts_with = "after_product",
        required_unless_present_any = ["after_product","after_ref"]
    )]
    after: Option<PathBuf>,
    /// Target release channel resolved via the managed cache (alias --to).
    #[arg(long, visible_alias = "to")]
    after_product: Option<String>,
    /// Exact Git ref for this side of the comparison.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["after","after_product"])]
    after_ref: Option<String>,
    /// Case-insensitive substring filter on changed symbol names.
    #[arg(long)]
    filter: Option<String>,
    /// Category filter (function, event, structure, enumeration, xml_template, mixin, api, xml, lua).
    #[arg(long)]
    topic: Option<String>,
    /// Filter by change kind (added, removed, modified, or changed).
    #[arg(long, value_parser = parse_change_kind)]
    change: Option<ChangeKind>,
    /// Zero-based pagination offset into the diff entries.
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    /// Maximum number of diff entries to return (1..=500, default 50).
    #[arg(long)]
    limit: Option<usize>,
}

fn diff_arguments(schema: &mut schemars::Schema) {
    use crate::describe::argument;
    schema.insert(
        "allOf".into(),
        serde_json::json!([
            {"oneOf": [argument("before"), argument("before_product"),argument("before_ref")]},
            {"oneOf": [argument("after"), argument("after_product"),argument("after_ref")]},
        ]),
    );
}

fn diff(input: DiffInput, session: &mut cache::CacheRead) -> Result<Diff> {
    let before = open_snapshot(
        session,
        input.before.as_deref(),
        input.before_product.as_deref(),
        input.before_ref.as_deref(),
        "--before",
    )?;
    let after = open_snapshot(
        session,
        input.after.as_deref(),
        input.after_product.as_deref(),
        input.after_ref.as_deref(),
        "--after",
    )?;
    Ok(ops::diff_with(
        &before,
        &after,
        &DiffOptions {
            offset: input.offset,
            limit: input.limit,
            filter: input.filter,
            topic: input.topic,
            change: input.change,
        },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = validate_arguments)]
struct ValidateInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with = "snapshot")]
    r#ref: Option<String>,
    /// Local addon directory path or installed addon name under <WoW>/<product>/Interface/AddOns/.
    #[arg(long)]
    addon: String,
    /// WoW installation root or flavor directory for resolving bare --addon names.
    #[arg(long)]
    client: Option<PathBuf>,
    /// Prebuilt source snapshot file. Omit to resolve via --product and the managed cache.
    #[arg(long)]
    snapshot: Option<PathBuf>,
    /// Target channel. With --ref, selects the TOC flavor for the specified revision.
    #[arg(long)]
    product: Option<String>,
    /// Specific .toc manifest path (addon-relative or canonical path inside --addon).
    #[arg(long)]
    manifest: Option<String>,
    /// Override the expected numeric TOC Interface version (for example 120105).
    #[arg(long)]
    interface: Option<u32>,
    /// Treat unresolved bare global variables as blocking errors instead of advisory diagnostics.
    #[arg(long)]
    #[serde(default)]
    strict_globals: bool,
    /// Run path-sensitive secret-value and combat-restriction flow analysis.
    #[arg(long)]
    #[serde(default)]
    flow: bool,
    /// Include full per-unit AST symbol/fact analysis payload (omitted by default for compact output).
    #[arg(long, alias = "verbose")]
    #[serde(default)]
    include_analysis: bool,
    /// Include unknown flow boundaries in addition to confirmed secret/combat violations.
    #[arg(long)]
    #[serde(default)]
    include_unknown: bool,
}

fn normalize_manifest_arg(addon: &Path, raw: &str) -> String {
    let candidate = Path::new(raw);
    if let (Ok(addon_canon), Ok(manifest_canon)) = (addon.canonicalize(), candidate.canonicalize())
        && let Ok(relative) = manifest_canon.strip_prefix(&addon_canon)
    {
        let folder = addon_canon
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let rel = relative.to_string_lossy().replace('\\', "/");
        if !folder.is_empty() && !rel.is_empty() {
            return format!("{folder}/{rel}");
        }
    }
    let normalized = raw.replace('\\', "/");
    let addon_norm = display_path(addon).replace('\\', "/");
    let trimmed_addon = addon_norm.trim_end_matches('/');
    if let Some(rest) = normalized
        .strip_prefix(trimmed_addon)
        .and_then(|r| r.strip_prefix('/'))
    {
        let folder = addon
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if !folder.is_empty() {
            return format!("{folder}/{rest}");
        }
    }
    normalized
}

fn validate_arguments(schema: &mut schemars::Schema) {
    schema.insert("not".into(),serde_json::json!({"allOf":[crate::describe::argument("ref"),crate::describe::argument("snapshot")]}));
}

fn validate(input: ValidateInput, session: &mut cache::CacheRead) -> Result<Validation> {
    let spec = if let Some(product) = &input.product {
        Some(resolve_channel(product)?)
    } else if let Some(reference) = &input.r#ref {
        lychee_core::ChannelCatalog::ALL
            .channels
            .iter()
            .copied()
            .find(|c| Some(c.source_ref) == reference.strip_prefix("refs/heads/"))
            .or_else(|| {
                input
                    .client
                    .as_deref()
                    .and_then(cache::infer_product_from_path)
            })
            .or_else(|| cache::infer_product_from_path(Path::new(&input.addon)))
    } else {
        Some(resolve_channel("retail")?)
    };
    let addon_dir = cache::resolve_addon_dir(&input.addon, spec, input.client.as_deref())?;
    let addon_tree = git_store::read_addon(&addon_dir).map_err(|error| {
        path_io_error(
            "--addon",
            &addon_dir,
            error,
            "Pass an existing addon directory containing a .toc manifest, or an installed addon name.",
        )
    })?;
    let snap = open_snapshot(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        "--snapshot",
    )?;
    let manifest = input
        .manifest
        .as_deref()
        .map(|raw| normalize_manifest_arg(&addon_dir, raw));
    let client_root = input
        .client
        .as_deref()
        .unwrap_or_else(|| Path::new(&input.addon))
        .canonicalize()
        .ok()
        .and_then(|path| cache::find_build_info_root(&path));
    let text_locale = spec
        .zip(client_root.as_deref())
        .and_then(|(channel, root)| {
            lychee_data::casc::Local::read_build_info(root, channel.cdn)
                .ok()
                .and_then(|(_, info)| info.default_locale)
                .map(|locale| locale.as_str().to_owned())
        });
    let global_strings = spec
        .zip(client_root.as_deref())
        .and_then(|(channel, root)| {
            let cache_root = cache::cache_root().ok()?;
            crate::run(async {
                Ok(
                    lychee_data::remote::load_local_global_strings(root, channel.cdn, &cache_root)
                        .await?,
                )
            })
            .ok()
        })
        .unwrap_or_default();
    Ok(ops::validate_with_interfaces(
        &addon_tree,
        &snap,
        &ValidateTarget {
            product: spec.map_or(ProductId::Retail, |channel| channel.source_family()),
            manifest,
            interface: input.interface,
        },
        &ValidateDetail {
            global_strings,
            text_locale,
            globals_mode: if input.strict_globals {
                GlobalsMode::Strict
            } else {
                GlobalsMode::Advisory
            },
            flow: input.flow,
            include_analysis: input.include_analysis,
            include_unknown_flow: input.include_unknown,
        },
        if input.r#ref.is_some() {
            &[]
        } else {
            spec.map_or(&[], |channel| channel.interfaces)
        },
    )?)
}

fn validation_status(validation: &Validation) -> Option<CliError> {
    let issues = validation.issues.len();
    let errors = validation
        .diagnostics
        .iter()
        .filter(|diag| diag.severity == Some(1))
        .count();
    let confirmed_flow = validation.flow.as_ref().map_or(0, |report| {
        report
            .findings
            .iter()
            .filter(|finding| finding.is_confirmed())
            .count()
    });
    if issues == 0 && errors == 0 && confirmed_flow == 0 {
        return None;
    }
    let mut parts = Vec::new();
    if issues > 0 {
        parts.push(format!("{issues} compatibility issue(s)"));
    }
    if errors > 0 {
        parts.push(format!("{errors} error diagnostic(s)"));
    }
    if confirmed_flow > 0 {
        parts.push(format!(
            "{confirmed_flow} confirmed secret/combat violation(s)"
        ));
    }
    Some(CliError::new(
        ExitCode::ExternalOrBusinessFailure,
        format!("addon validation failed: {}", parts.join(", ")),
    ))
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = ref_arguments)]
struct ExportInput {
    /// Exact Git branch or fully qualified ref.
    #[arg(long, value_parser = cache::normalize_ref, conflicts_with_all = ["product","snapshot"])]
    r#ref: Option<String>,
    /// Prebuilt source snapshot file. Omit to resolve via --product and the managed cache.
    #[arg(long, conflicts_with = "product")]
    snapshot: Option<PathBuf>,
    /// WoW product code or alias (used when --snapshot is omitted; defaults to retail).
    #[arg(long)]
    product: Option<String>,
    /// Destination .lua file or output directory for split <400 KB LuaLS definition files.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Force splitting definitions into bounded <400 KB files inside the --output directory.
    #[arg(long)]
    #[serde(default)]
    split: bool,
    /// Maximum byte size per split definition file (defaults to 409600 bytes).
    #[arg(long)]
    max_bytes: Option<usize>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Definitions {
    Lua(String),
    File(PathBuf),
    Directory {
        directory: PathBuf,
        files: Vec<PathBuf>,
    },
}

fn export_defs(input: ExportInput, session: &mut cache::CacheRead) -> Result<Definitions> {
    let snap = open_snapshot(
        session,
        input.snapshot.as_deref(),
        input.product.as_deref(),
        input.r#ref.as_deref(),
        "--snapshot",
    )?;
    match input.output {
        None => Ok(Definitions::Lua(ops::export_defs(&snap)?)),
        Some(raw_output) => {
            let split_to_dir = input.split
                || raw_output.is_dir()
                || !raw_output
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"));
            let output = checked_output(&raw_output, input.game_root)?;
            if split_to_dir {
                let max_bytes = input.max_bytes.unwrap_or(DEFAULT_DEF_CHUNK_BYTES);
                let files = ops::export_defs_to_dir(&snap, &output, max_bytes)?;
                Ok(Definitions::Directory {
                    directory: clean_path(&output),
                    files: files.into_iter().map(|path| clean_path(&path)).collect(),
                })
            } else {
                let lua = ops::export_defs(&snap)?;
                replace_output(&output, |file| file.write_all(lua.as_bytes()))?;
                Ok(Definitions::File(clean_path(&output)))
            }
        }
    }
}
