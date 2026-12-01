macro_rules! commands {
    ($group:literal, $command:ident, $action:ident;
     $( $(#[$about:meta])* $name:literal $variant:ident($input:ty) -> $output:ty, $mutating:literal,
        $handler:ident $(=> $classify:ident)?, $example:literal $(, $files:ident)?; )+
    ) => {
        #[derive(clap::Args, serde::Deserialize, schemars::JsonSchema)]
        pub(crate) struct $command {
            #[command(subcommand)]
            action: Option<$action>,
        }

        #[derive(clap::Subcommand, serde::Deserialize, schemars::JsonSchema)]
        #[serde(rename_all = "kebab-case")]
        enum $action {
            $( $(#[$about])* #[command(name = $name)] $variant($input), )+
        }

        impl $command {
            pub(crate) fn execute(self) -> lychee_core::ExitCode {
                match self.action {
                    None => crate::respond($group, Ok(crate::describe::group($group)), crate::complete),
                    $(Some($action::$variant(input)) => crate::respond(
                        concat!($group, " ", $name), $handler(input),
                        commands!(@classifier $($classify)?),
                    ),)+
                }
            }

            pub(crate) const CONTRACTS: &'static [crate::describe::Contract] = &[
                crate::describe::Contract::new::<Self, crate::describe::Group>(
                    $group, false, [concat!("lycheedev ", $group), concat!("lycheedev ", $group, " --help")],
                ),
                $(crate::describe::Contract::new::<$input, $output>(
                    concat!($group, " ", $name), $mutating,
                    [concat!("lycheedev ", $group, " ", $name, " ", $example), concat!("lycheedev ", $group, " ", $name, " --help")],
                )$(.with_files($files))?,)+
            ];
        }
    };
    (@classifier $classify:ident) => { $classify };
    (@classifier) => { crate::complete };
}

mod data;
mod describe;
mod error;
mod live;
#[cfg(feature = "publish")]
mod publish;
mod source;

use std::env;
use std::ffi::OsString;
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode as ProcessExitCode;

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Args, CommandFactory, Parser, Subcommand};
use lychee_core::{
    Envelope, ErrorDetail, ExitCode, ProductCatalog, fuzzy_suggest, resolve_product,
    safe_output_path,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use error::{CliError, Result};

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
    Source(source::SourceCommand),
    /// Inspect WoW game data.
    Data(data::DataCommand),
    /// Inspect or export WoW assets.
    Asset(data::AssetCommand),
    /// Interact with the local WoW workbench.
    Live(live::LiveCommand),
    /// Prepare or publish addon releases.
    #[cfg(feature = "publish")]
    Publish(publish::PublishCommand),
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
        Command::Source(command) => command.execute(),
        Command::Data(command) => command.execute(),
        Command::Asset(command) => command.execute(),
        Command::Live(command) => command.execute(),
        #[cfg(feature = "publish")]
        Command::Publish(command) => command.execute(),
    }
}

fn run<T>(future: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(future)
}

fn enum_value<T: DeserializeOwned>(value: &str) -> std::result::Result<T, serde_json::Error> {
    T::deserialize(serde::de::value::StrDeserializer::new(value))
}

fn game_roots(path: &Path, mut roots: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    let resolved = safe_output_path(path, &[])?;
    roots.extend(
        resolved
            .ancestors()
            .filter(|ancestor| {
                [
                    ".build.info",
                    "Wow.exe",
                    "WowClassic.exe",
                    "WowClassicT.exe",
                    "WowT.exe",
                ]
                .iter()
                .any(|marker| ancestor.join(marker).is_file())
            })
            .map(Path::to_path_buf),
    );
    Ok(roots)
}

fn checked_output(path: &Path, roots: Vec<PathBuf>) -> Result<PathBuf> {
    Ok(safe_output_path(path, &game_roots(path, roots)?)?)
}

fn complete<T>(_: &T) -> Option<CliError> {
    None
}

fn respond<T: Serialize>(
    command: &str,
    result: Result<T>,
    classify: impl FnOnce(&T) -> Option<CliError>,
) -> ExitCode {
    match result {
        Ok(data) => {
            let error = classify(&data);
            let mut response = Envelope::success(command, data);
            let Some(error) = error else {
                return write_envelope(response);
            };
            response.ok = false;
            response.exit_code = error.code.as_u8();
            response.error = Some(ErrorDetail {
                message: error.message,
            });
            response.hints = error.hints;
            match emit(io::stdout().lock(), &response) {
                Ok(()) => error.code,
                Err(error) => output_failure(&error),
            }
        }
        Err(error) => fail(command, error.code, error.message, error.hints),
    }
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
