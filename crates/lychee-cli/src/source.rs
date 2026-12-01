use std::{io::Write, path::PathBuf};

use clap::Args;
use lychee_core::{ProductId, replace_output, resolve_product};
use lychee_source::{
    git_store::{self, GitSelection, GitStore},
    index::{Coverage, Snapshot, SnapshotFile, Topic},
    ops::{self, Context, Diff, Direction, Hit, Inspection, Page, Validation},
};
use lychee_wow_lua::analyzer::{Relationship, RelationshipKind};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{checked_output, enum_value, error::Result};

commands! {
    "source", SourceCommand, SourceAction;
    /// Build a snapshot from a pinned revision in a local Git object store.
    "build" Build(BuildInput) -> BuildOutput, true, build, "--repo wow-ui.git --product retail --output retail.index";
    /// Search a pinned source snapshot.
    "query" Query(QueryInput) -> Page<Hit>, false, query, "--snapshot retail.index C_Spell";
    /// Read the selected lines of a file in a snapshot.
    "inspect" Inspect(InspectInput) -> Inspection, false, inspect, "--snapshot retail.index Interface/Example.lua";
    /// Find relationships involving a source symbol.
    "refs" Refs(RefsInput) -> Page<Relationship>, false, refs, "--snapshot retail.index C_Spell.GetSpellInfo";
    /// Collect declarations, signatures and usage examples for a symbol.
    "context" Context(ContextInput) -> Context, false, context, "--snapshot retail.index C_Spell.GetSpellInfo";
    /// Compare two pinned snapshots.
    "diff" Diff(DiffInput) -> Diff, false, diff, "--before old.index --after retail.index";
    /// Validate a local addon against a pinned snapshot and product.
    "validate" Validate(ValidateInput) -> Validation, false, validate, "--addon Example --snapshot retail.index --product retail";
    /// Return Lua API definitions or write them to an output file.
    "export-defs" ExportDefs(ExportInput) -> Definitions, true, export_defs, "--snapshot retail.index";
}

#[derive(Args, Deserialize, JsonSchema)]
#[schemars(transform = build_arguments)]
struct BuildInput {
    /// Bare repository or .git directory.
    #[arg(long, alias = "git-dir")]
    repo: PathBuf,
    #[arg(long, conflicts_with = "commit", required_unless_present = "commit")]
    product: Option<String>,
    /// Full Git commit ID.
    #[arg(long)]
    commit: Option<String>,
    #[arg(long)]
    output: PathBuf,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

fn build_arguments(schema: &mut schemars::Schema) {
    crate::describe::exclusive_arguments(schema, "product", "commit");
}

#[derive(Serialize, JsonSchema)]
struct BuildOutput {
    output: PathBuf,
    commit: String,
    product: Option<ProductId>,
    coverage: Coverage,
}

fn build(input: BuildInput) -> Result<BuildOutput> {
    let selection = match input.product {
        Some(product) => GitSelection::Product(resolve_product(&product)?.id.as_str().into()),
        None => GitSelection::Commit(
            input
                .commit
                .ok_or_else(|| crate::error::CliError::args("select a product or commit"))?,
        ),
    };
    let output = checked_output(&input.output, input.game_root)?;
    if !input.repo.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "Git object store directory not found: {}",
                input.repo.display()
            ),
        )
        .into());
    }
    let tree = GitStore::new(input.repo).read(&selection)?;
    let commit = tree.commit.clone();
    let product = tree.product;
    Snapshot::from_tree(tree)?.publish(&output)?;
    Ok(BuildOutput {
        coverage: SnapshotFile::open(&output)?.coverage(),
        output,
        commit,
        product,
    })
}

#[derive(Args, Deserialize, JsonSchema)]
struct QueryInput {
    #[arg(long)]
    snapshot: PathBuf,
    text: String,
    #[arg(long, value_parser = enum_value::<Topic>)]
    topic: Option<Topic>,
    #[arg(long)]
    #[serde(default)]
    regex: bool,
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    #[arg(long)]
    limit: Option<usize>,
}

fn query(input: QueryInput) -> Result<Page<Hit>> {
    Ok(ops::query(
        &SnapshotFile::open(&input.snapshot)?,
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
struct InspectInput {
    #[arg(long)]
    snapshot: PathBuf,
    path: String,
    #[arg(long, default_value_t = first_line())]
    #[serde(default = "first_line")]
    first: usize,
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

fn inspect(input: InspectInput) -> Result<Inspection> {
    Ok(ops::inspect(
        &SnapshotFile::open(&input.snapshot)?,
        &input.path,
        input.first,
        input.last,
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
struct RefsInput {
    #[arg(long)]
    snapshot: PathBuf,
    name: String,
    #[arg(long, default_value = "both", value_parser = enum_value::<Direction>)]
    #[serde(default)]
    direction: Direction,
    #[arg(long, value_parser = enum_value::<RelationshipKind>)]
    kind: Option<RelationshipKind>,
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    #[arg(long)]
    limit: Option<usize>,
}

fn refs(input: RefsInput) -> Result<Page<Relationship>> {
    Ok(ops::refs(
        &SnapshotFile::open(&input.snapshot)?,
        &ops::RefQuery {
            name: input.name,
            direction: input.direction,
            kind: input.kind,
            offset: input.offset,
            limit: input.limit,
        },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
struct ContextInput {
    #[arg(long)]
    snapshot: PathBuf,
    name: String,
    #[arg(long)]
    examples: Option<usize>,
    #[arg(long)]
    #[serde(default)]
    flow: bool,
}
fn context(input: ContextInput) -> Result<Context> {
    Ok(ops::context(
        &SnapshotFile::open(&input.snapshot)?,
        &ops::ContextQuery {
            name: input.name,
            examples: input.examples,
            flow: input.flow,
        },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
struct DiffInput {
    #[arg(long)]
    before: PathBuf,
    #[arg(long)]
    after: PathBuf,
    #[arg(long, default_value_t)]
    #[serde(default)]
    offset: usize,
    #[arg(long)]
    limit: Option<usize>,
}
fn diff(input: DiffInput) -> Result<Diff> {
    Ok(ops::diff(
        &SnapshotFile::open(&input.before)?,
        &SnapshotFile::open(&input.after)?,
        input.offset,
        input.limit,
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
struct ValidateInput {
    #[arg(long)]
    addon: PathBuf,
    #[arg(long)]
    snapshot: PathBuf,
    #[arg(long)]
    product: String,
    #[arg(long)]
    manifest: Option<String>,
    #[arg(long)]
    interface: Option<u32>,
    #[arg(long)]
    #[serde(default)]
    flow: bool,
}
fn validate(input: ValidateInput) -> Result<Validation> {
    let product = resolve_product(&input.product)?.id;
    Ok(ops::validate(
        &git_store::read_addon(&input.addon)?,
        &SnapshotFile::open(&input.snapshot)?,
        &ops::ValidateTarget {
            product,
            manifest: input.manifest,
            interface: input.interface,
        },
        &ops::ValidateOptions { flow: input.flow },
    )?)
}

#[derive(Args, Deserialize, JsonSchema)]
struct ExportInput {
    #[arg(long)]
    snapshot: PathBuf,
    #[arg(long)]
    output: Option<PathBuf>,
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Definitions {
    Lua(String),
    File(PathBuf),
}

fn export_defs(input: ExportInput) -> Result<Definitions> {
    let lua = ops::export_defs(&SnapshotFile::open(&input.snapshot)?)?;
    match input.output {
        None => Ok(Definitions::Lua(lua)),
        Some(output) => {
            let output = checked_output(&output, input.game_root)?;
            replace_output(&output, |file| file.write_all(lua.as_bytes()))?;
            Ok(Definitions::File(output))
        }
    }
}
