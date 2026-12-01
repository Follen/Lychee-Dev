mod describe;

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode as ProcessExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory, Parser, Subcommand};
use lychee_core::{Envelope, ExitCode, ProductCatalog, fuzzy_suggest, resolve_product};
use schemars::JsonSchema;
use serde::Deserialize;

use describe::{Description, ProductOutput};

#[derive(Parser)]
#[command(
    name = "lycheedev",
    version,
    about = "Lychee Dev Toolkit",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect the command catalog or a command's machine-readable contract.
    Describe(DescribeInput),
    /// List supported WoW products or resolve an alias.
    Products(ProductsInput),
    /// Inspect pinned WoW UI and addon source.
    Source(SourceInput),
    /// Inspect WoW game data.
    Data,
    /// Inspect or export WoW assets.
    Asset,
    /// Interact with the local WoW workbench.
    Live,
    /// Prepare or publish addon releases.
    #[cfg(feature = "publish")]
    Publish,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DescribeInput {
    /// Command path, for example `source query`. Omit for a catalog.
    #[arg(value_name = "COMMAND")]
    #[serde(default)]
    path: Vec<String>,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProductsInput {
    /// Resolve a product code or alias.
    #[arg(long, value_name = "TEXT")]
    resolve: Option<String>,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SourceInput {
    #[command(subcommand)]
    action: Option<SourceAction>,
}

#[derive(Subcommand, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum SourceAction {
    /// Query a pinned source snapshot.
    Query,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NoInput {}

fn main() -> ProcessExitCode {
    let args: Vec<_> = env::args_os().collect();
    let code = match Cli::try_parse_from(&args) {
        Ok(cli) => execute(cli.command),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            match error.print() {
                Ok(()) => ExitCode::Complete,
                Err(error) => output_failure(&error),
            }
        }
        Err(error) => argument_failure(&args[1..], error),
    };
    ProcessExitCode::from(code.as_u8())
}

fn execute(command: Command) -> ExitCode {
    match command {
        Command::Describe(input) if input.path.is_empty() => write_envelope(Envelope::success(
            "describe",
            Description::Catalog(describe::catalog()),
        )),
        Command::Describe(input) => {
            let path = input.path.join(" ");
            match describe::find(&path) {
                Some(contract) => write_envelope(Envelope::success(
                    "describe",
                    Description::Detail(contract.detail()),
                )),
                None => {
                    let paths = describe::paths();
                    fail(
                        "describe",
                        ExitCode::InvalidArgs,
                        format!("unknown command path {path:?}"),
                        suggestions("command", &fuzzy_suggest(&path, &paths, 3)),
                    )
                }
            }
        }
        Command::Products(ProductsInput { resolve: None }) => write_envelope(Envelope::success(
            "products",
            ProductOutput::Catalog(ProductCatalog::ALL),
        )),
        Command::Products(ProductsInput {
            resolve: Some(input),
        }) => match resolve_product(&input) {
            Ok(product) => write_envelope(Envelope::success(
                "products",
                ProductOutput::Resolved(product),
            )),
            Err(error) => fail(
                "products",
                ExitCode::InvalidArgs,
                error.to_string(),
                suggestions("product", &error.suggestions),
            ),
        },
        Command::Source(SourceInput { action: None }) => unimplemented("source"),
        Command::Source(SourceInput {
            action: Some(SourceAction::Query),
        }) => unimplemented("source query"),
        Command::Data => unimplemented("data"),
        Command::Asset => unimplemented("asset"),
        Command::Live => unimplemented("live"),
        #[cfg(feature = "publish")]
        Command::Publish => unimplemented("publish"),
    }
}

fn unimplemented(path: &str) -> ExitCode {
    let phase = describe::find(path).and_then(|contract| contract.phase);
    let message = match phase {
        Some(phase) => format!("{path} is unimplemented until Phase {phase}"),
        None => format!("{path} is unimplemented"),
    };
    fail(
        path,
        ExitCode::CapabilityOrEnv,
        message,
        vec![format!(
            "Run lycheedev describe {path} to inspect the command contract."
        )],
    )
}

fn argument_failure(args: &[OsString], error: clap::Error) -> ExitCode {
    let tree = Cli::command();
    let mut scope = &tree;
    let mut words = Vec::new();
    for arg in args {
        let Some(command) = arg.to_str().and_then(|arg| scope.find_subcommand(arg)) else {
            break;
        };
        words.push(command.get_name());
        scope = command;
    }

    let mut hints = Vec::new();
    for key in [ContextKind::InvalidSubcommand, ContextKind::InvalidArg] {
        let Some(ContextValue::String(value)) = error.get(key) else {
            continue;
        };
        if value.starts_with('-') {
            if let Some(ContextValue::Strings(suggested)) = error.get(ContextKind::SuggestedArg)
                && !suggested.is_empty()
            {
                hints = suggestions("option", suggested);
            } else {
                let mut flags: Vec<_> = scope
                    .get_arguments()
                    .filter_map(|arg| arg.get_long())
                    .map(|flag| format!("--{flag}"))
                    .collect();
                if !flags.iter().any(|flag| flag == "--help") {
                    flags.push("--help".to_owned());
                }
                if words.is_empty() && !flags.iter().any(|flag| flag == "--version") {
                    flags.push("--version".to_owned());
                }
                let candidates: Vec<_> = flags.iter().map(String::as_str).collect();
                hints = suggestions("option", &fuzzy_suggest(value, &candidates, 3));
            }
        } else if let Some(ContextValue::Strings(suggested)) =
            error.get(ContextKind::SuggestedSubcommand)
            && !suggested.is_empty()
        {
            hints = suggestions("command", suggested);
        } else {
            let candidates: Vec<_> = scope
                .get_subcommands()
                .map(clap::Command::get_name)
                .collect();
            hints = suggestions("command", &fuzzy_suggest(value, &candidates, 3));
        }
        break;
    }

    hints.push(format!(
        "Run lycheedev describe{} for usage.",
        if words.is_empty() {
            String::new()
        } else {
            format!(" {}", words.join(" "))
        }
    ));
    fail(
        &words.join(" "),
        ExitCode::InvalidArgs,
        error.to_string(),
        hints,
    )
}

fn suggestions(kind: &str, candidates: &[String]) -> Vec<String> {
    candidates
        .iter()
        .map(|candidate| format!("Did you mean {kind} {candidate:?}?"))
        .collect()
}

fn fail(command: &str, code: ExitCode, message: String, hints: Vec<String>) -> ExitCode {
    let response = Envelope::<()>::failure(command, code, message, hints);
    match emit(io::stdout().lock(), &response) {
        Ok(()) => code,
        Err(error) => output_failure(&error),
    }
}

fn write_envelope<T: serde::Serialize>(response: Envelope<T>) -> ExitCode {
    match emit(io::stdout().lock(), &response) {
        Ok(()) => ExitCode::Complete,
        Err(error) => output_failure(&error),
    }
}

fn emit(mut output: impl Write, response: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut output, response)?;
    writeln!(output)?;
    output.flush()
}

fn output_failure(error: &io::Error) -> ExitCode {
    let response = Envelope::<()>::failure(
        "",
        ExitCode::Internal,
        format!("could not write CLI output: {error}"),
        Vec::new(),
    );
    let _ = emit(io::stderr().lock(), &response);
    ExitCode::Internal
}
