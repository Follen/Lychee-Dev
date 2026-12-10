use std::collections::BTreeMap;

use clap::{ArgAction, CommandFactory};
use lychee_core::{Envelope, ExitCode, ProductCatalog, ProductId, ProductSpec};
use schemars::{JsonSchema, schema_for};
use serde::Serialize;
use serde_json::{Value, json};

use crate::data::{AssetCommand, DataCommand};
#[cfg(feature = "emulate")]
use crate::emulate::EmulateCommand;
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
pub(crate) struct CliArg {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    flag: Option<String>,
    positional: bool,
    required: bool,
    requires_equals: bool,
    repeatable: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    possible_values: Vec<String>,
    description: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Detail {
    command: CommandSummary,
    cli_args: Vec<CliArg>,
    input_schema: Value,
    output_schema: Value,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    file_schemas: BTreeMap<&'static str, Value>,
    examples: [&'static str; 2],
}

pub(crate) struct Contract {
    path: &'static str,
    mutating: bool,
    schemas: fn(bool) -> (Value, Value),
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
            schemas: |full| {
                let input = schema_for!(I).to_value();
                let output = if full {
                    schema_for!(Envelope<O>).to_value()
                } else {
                    compact_output_schema::<O>()
                };
                (input, output)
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

    fn find_clap_command<'a>(&self, tree: &'a clap::Command) -> Option<&'a clap::Command> {
        self.path
            .split_whitespace()
            .try_fold(tree, |parent, word| parent.find_subcommand(word))
    }

    fn summary(&self, tree: &clap::Command) -> CommandSummary {
        let command = self.find_clap_command(tree);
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

    pub(crate) fn detail(&self, full: bool) -> Detail {
        let tree = Cli::command();
        let (input_schema, output_schema) = (self.schemas)(full);
        let cli_args = self
            .find_clap_command(&tree)
            .map(|command| extract_cli_args(command, &input_schema))
            .unwrap_or_default();
        Detail {
            command: self.summary(&tree),
            cli_args,
            input_schema,
            output_schema,
            file_schemas: (self.file_schemas)(),
            examples: self.examples,
        }
    }
}

fn compact_output_schema<O: JsonSchema>() -> Value {
    let payload = schema_for!(O).to_value();
    let title = payload
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Payload");
    let mut data_schema = serde_json::Map::new();
    data_schema.insert("title".into(), json!(title));
    data_schema.insert(
        "description".into(),
        json!("Command payload (pass --full to `describe` for the expanded JSON Schema)."),
    );
    if payload.get("type").and_then(Value::as_str) == Some("object") {
        data_schema.insert("type".into(), json!(["object", "null"]));
        if let Some(props) = payload.get("properties").and_then(Value::as_object) {
            let names: Vec<&str> = props.keys().map(String::as_str).collect();
            data_schema.insert("x-fields".into(), json!(names));
        }
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("Envelope_for_{title}"),
        "description": "Standard lycheedev.result.v2 envelope. Run `lycheedev describe --full <command>` for the full expanded output schema.",
        "type": "object",
        "required": ["schema", "ok", "exit_code", "hints", "meta"],
        "properties": {
            "schema": { "const": "lycheedev.result.v2" },
            "ok": { "type": "boolean" },
            "exit_code": { "type": "integer", "minimum": 0, "maximum": 255 },
            "data": Value::Object(data_schema),
            "error": {
                "type": ["object", "null"],
                "properties": { "message": { "type": "string" } }
            },
            "hints": { "type": "array", "items": { "type": "string" } },
            "meta": {
                "type": "object",
                "required": ["command"],
                "properties": { "command": { "type": "string" } }
            }
        }
    })
}

fn extract_cli_args(command: &clap::Command, input_schema: &Value) -> Vec<CliArg> {
    let mut args = Vec::new();
    for arg in command.get_arguments() {
        let id = arg.get_id().as_str();
        if matches!(id, "help" | "version") {
            continue;
        }
        let flag = arg.get_long().map(|long| format!("--{long}"));
        let positional = arg.is_positional();
        let required = arg.is_required_set() || schema_requires_property(input_schema, id);
        let requires_equals = arg.is_require_equals_set();
        let repeatable =
            matches!(arg.get_action(), ArgAction::Append) || arg.get_value_delimiter().is_some();
        let possible_values = if !arg.get_action().takes_values() {
            Vec::new()
        } else {
            let mut values: Vec<String> = arg
                .get_possible_values()
                .into_iter()
                .filter(|v| !v.is_hide_set())
                .map(|v| v.get_name().to_owned())
                .collect();
            if values.is_empty() {
                values = schema_enum_values(input_schema, id);
            }
            values
        };
        let description = arg.get_help().map(ToString::to_string).unwrap_or_default();
        args.push(CliArg {
            name: id.to_owned(),
            flag,
            positional,
            required,
            requires_equals,
            repeatable,
            possible_values,
            description,
        });
    }
    args
}

fn schema_requires_property(input_schema: &Value, prop_name: &str) -> bool {
    let has_in = |obj: &Value| {
        obj.get("required")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(prop_name)))
    };
    if has_in(input_schema) {
        return true;
    }
    input_schema
        .get("allOf")
        .and_then(Value::as_array)
        .is_some_and(|entries| entries.iter().any(has_in))
}

fn schema_enum_values(input_schema: &Value, prop_name: &str) -> Vec<String> {
    let Some(prop) = input_schema
        .get("properties")
        .and_then(|props| props.get(prop_name))
    else {
        return Vec::new();
    };
    let defs = input_schema.get("$defs").and_then(Value::as_object);
    collect_enum_strings(prop, defs)
}

fn collect_enum_strings(
    schema: &Value,
    defs: Option<&serde_json::Map<String, Value>>,
) -> Vec<String> {
    if let Some(items) = schema.get("enum").and_then(Value::as_array) {
        return items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
        && let Some(name) = reference.strip_prefix("#/$defs/")
        && let Some(target) = defs.and_then(|map| map.get(name))
    {
        return collect_enum_strings(target, defs);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(variants) = schema.get(key).and_then(Value::as_array) {
            let mut values = Vec::new();
            for variant in variants {
                if variant.get("type").and_then(Value::as_str) == Some("null") {
                    continue;
                }
                values.extend(collect_enum_strings(variant, defs));
            }
            if !values.is_empty() {
                return values;
            }
        }
    }
    Vec::new()
}

const CONTRACTS: &[&[Contract]] = &[
    &[
        Contract::new::<DescribeInput, Description>(
            "describe",
            false,
            ["lycheedev describe", "lycheedev describe --full data db2"],
        ),
        Contract::new::<ProductsInput, ProductOutput>(
            "products",
            false,
            ["lycheedev products", "lycheedev products --resolve 时光服"],
        ),
    ],
    crate::cache::CacheCommand::CONTRACTS,
    SourceCommand::CONTRACTS,
    DataCommand::CONTRACTS,
    AssetCommand::CONTRACTS,
    LiveCommand::CONTRACTS,
    #[cfg(feature = "publish")]
    PublishCommand::CONTRACTS,
    #[cfg(feature = "emulate")]
    EmulateCommand::CONTRACTS,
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
