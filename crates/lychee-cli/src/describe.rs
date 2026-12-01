use std::collections::BTreeMap;

use clap::CommandFactory;
use lychee_core::{Envelope, ExitCode, ProductCatalog, ProductId, ProductSpec};
use schemars::{JsonSchema, Schema, schema_for};
use serde::Serialize;
use serde_json::{Value, json};

use crate::data::{AssetCommand, DataCommand};
use crate::live::LiveCommand;
#[cfg(feature = "publish")]
use crate::publish::PublishCommand;
use crate::source::SourceCommand;
use crate::{Cli, DescribeInput, ProductsInput};

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ProductOutput {
    Catalog(ProductCatalog),
    Resolved(ProductSpec),
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum Description {
    Catalog(Catalog),
    Detail(Detail),
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Catalog {
    commands: Vec<CommandSummary>,
    exit_codes: Vec<ExitCodeSummary>,
    products: Vec<ProductAliases>,
}

#[derive(Serialize, JsonSchema)]
struct CommandSummary {
    path: &'static str,
    summary: String,
    mutating: bool,
    implemented: bool,
}

#[derive(Serialize, JsonSchema)]
struct ExitCodeSummary {
    code: u8,
    name: String,
}

#[derive(Serialize, JsonSchema)]
struct ProductAliases {
    id: ProductId,
    aliases: &'static [&'static str],
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Detail {
    command: CommandSummary,
    input_schema: Value,
    output_schema: Value,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    file_schemas: BTreeMap<&'static str, Value>,
    examples: [&'static str; 2],
}

pub(crate) struct Contract {
    path: &'static str,
    mutating: bool,
    schemas: fn() -> (Value, Value),
    file_schemas: fn() -> BTreeMap<&'static str, Value>,
    examples: [&'static str; 2],
}

impl Contract {
    pub(crate) const fn new<I: JsonSchema, O: JsonSchema>(
        path: &'static str,
        mutating: bool,
        examples: [&'static str; 2],
    ) -> Self {
        Self {
            path,
            mutating,
            schemas: || {
                (
                    schema_for!(I).to_value(),
                    schema_for!(Envelope<O>).to_value(),
                )
            },
            file_schemas: BTreeMap::new,
            examples,
        }
    }

    #[cfg(feature = "publish")]
    pub(crate) const fn with_files(
        mut self,
        schemas: fn() -> BTreeMap<&'static str, Value>,
    ) -> Self {
        self.file_schemas = schemas;
        self
    }

    fn summary(&self, tree: &clap::Command) -> CommandSummary {
        let command = self
            .path
            .split_whitespace()
            .try_fold(tree, |parent, word| parent.find_subcommand(word));
        CommandSummary {
            path: self.path,
            summary: command
                .and_then(clap::Command::get_about)
                .map(ToString::to_string)
                .unwrap_or_default(),
            mutating: self.mutating,
            implemented: true,
        }
    }

    pub(crate) fn detail(&self) -> Detail {
        let (input_schema, output_schema) = (self.schemas)();
        Detail {
            command: self.summary(&Cli::command()),
            input_schema,
            output_schema,
            file_schemas: (self.file_schemas)(),
            examples: self.examples,
        }
    }
}

const CONTRACTS: &[&[Contract]] = &[
    &[
        Contract::new::<DescribeInput, Description>(
            "describe",
            false,
            ["lycheedev describe", "lycheedev describe products"],
        ),
        Contract::new::<ProductsInput, ProductOutput>(
            "products",
            false,
            ["lycheedev products", "lycheedev products --resolve 时光服"],
        ),
    ],
    SourceCommand::CONTRACTS,
    DataCommand::CONTRACTS,
    AssetCommand::CONTRACTS,
    LiveCommand::CONTRACTS,
    #[cfg(feature = "publish")]
    PublishCommand::CONTRACTS,
];

fn contracts() -> impl Iterator<Item = &'static Contract> {
    CONTRACTS.iter().flat_map(|group| group.iter())
}

pub(crate) fn find(path: &str) -> Option<&'static Contract> {
    contracts().find(|contract| contract.path == path)
}

pub(crate) fn paths() -> Vec<&'static str> {
    contracts().map(|contract| contract.path).collect()
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Group {
    commands: Vec<CommandSummary>,
}

pub(crate) fn group(path: &str) -> Group {
    let tree = Cli::command();
    let prefix = format!("{path} ");
    Group {
        commands: contracts()
            .filter(|command| command.path.starts_with(&prefix))
            .map(|command| command.summary(&tree))
            .collect(),
    }
}

pub(crate) fn catalog() -> Catalog {
    let tree = Cli::command();
    Catalog {
        commands: contracts()
            .map(|contract| contract.summary(&tree))
            .collect(),
        exit_codes: ExitCode::ALL
            .into_iter()
            .map(|code| ExitCodeSummary {
                code: code.as_u8(),
                name: format!("{code:?}"),
            })
            .collect(),
        products: ProductCatalog::ALL
            .products
            .iter()
            .map(|product| ProductAliases {
                id: product.id,
                aliases: product.aliases,
            })
            .collect(),
    }
}

/// A condition only matches when the argument is present and non-null.
pub(crate) fn argument(name: &str) -> Value {
    json!({"required": [name], "properties": {(name): {"not": {"type": "null"}}}})
}

pub(crate) fn exclusive_arguments(schema: &mut Schema, left: &str, right: &str) {
    schema.insert("oneOf".into(), json!([argument(left), argument(right)]));
}
