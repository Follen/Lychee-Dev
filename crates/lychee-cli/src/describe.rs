use clap::CommandFactory;
use lychee_core::{Envelope, ExitCode, ProductCatalog, ProductId, ProductSpec};
use schemars::{JsonSchema, schema_for};
use serde::Serialize;
use serde_json::Value;

use crate::{Cli, DescribeInput, NoInput, ProductsInput, SourceInput};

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
    examples: [&'static str; 2],
}

pub(crate) struct Contract {
    path: &'static str,
    pub(crate) phase: Option<u8>,
    schemas: fn() -> (Value, Value),
    examples: [&'static str; 2],
}

impl Contract {
    const fn new<I: JsonSchema, O: JsonSchema>(
        path: &'static str,
        phase: Option<u8>,
        examples: [&'static str; 2],
    ) -> Self {
        Self {
            path,
            phase,
            schemas: || {
                (
                    schema_for!(I).to_value(),
                    schema_for!(Envelope<O>).to_value(),
                )
            },
            examples,
        }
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
            mutating: false,
            implemented: self.phase.is_none(),
        }
    }

    pub(crate) fn detail(&self) -> Detail {
        let (input_schema, output_schema) = (self.schemas)();
        Detail {
            command: self.summary(&Cli::command()),
            input_schema,
            output_schema,
            examples: self.examples,
        }
    }
}

const CONTRACTS: &[Contract] = &[
    Contract::new::<DescribeInput, Description>(
        "describe",
        None,
        ["lycheedev describe", "lycheedev describe products"],
    ),
    Contract::new::<ProductsInput, ProductOutput>(
        "products",
        None,
        ["lycheedev products", "lycheedev products --resolve 时光服"],
    ),
    Contract::new::<SourceInput, ()>(
        "source",
        Some(2),
        ["lycheedev source", "lycheedev source --help"],
    ),
    Contract::new::<NoInput, ()>(
        "source query",
        Some(2),
        ["lycheedev source query", "lycheedev source query --help"],
    ),
    Contract::new::<NoInput, ()>("data", Some(3), ["lycheedev data", "lycheedev data --help"]),
    Contract::new::<NoInput, ()>(
        "asset",
        Some(3),
        ["lycheedev asset", "lycheedev asset --help"],
    ),
    Contract::new::<NoInput, ()>("live", Some(4), ["lycheedev live", "lycheedev live --help"]),
    #[cfg(feature = "publish")]
    Contract::new::<NoInput, ()>(
        "publish",
        Some(5),
        ["lycheedev publish", "lycheedev publish --help"],
    ),
];

pub(crate) fn find(path: &str) -> Option<&'static Contract> {
    CONTRACTS.iter().find(|contract| contract.path == path)
}

pub(crate) fn paths() -> Vec<&'static str> {
    CONTRACTS.iter().map(|contract| contract.path).collect()
}

pub(crate) fn catalog() -> Catalog {
    let tree = Cli::command();
    Catalog {
        commands: CONTRACTS
            .iter()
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
