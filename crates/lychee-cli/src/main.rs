macro_rules! commands {
    ($group:literal, $group_example:literal, $command:ident, $action:ident;
     $( $(#[$about:meta])* $name:literal $variant:ident($input:ty) -> $output:ty, $mutating:literal,
        $handler:ident $([$reader:ident])? $(=> $classify:ident)? $(+ $hints:ident)?, $example1:literal, $example2:literal $(, $files:ident)?; )+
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
                    None => crate::respond($group, Ok(crate::describe::group($group)), crate::complete, |_| Vec::new()),
                    $(Some($action::$variant(input)) => crate::respond(
                        concat!($group, " ", $name), commands!(@run $handler input $($reader)?),
                        commands!(@classifier $($classify)?),
                        commands!(@hints $($hints)?),
                    ),)+
                }
            }

            pub(crate) const CONTRACTS: &'static [crate::describe::Contract] = &[
                crate::describe::Contract::new::<Self, crate::describe::Group>(
                    $group,
                    false,
                    [concat!("lycheedev ", $group), concat!("lycheedev ", $group, " ", $group_example)],
                ),
                $(crate::describe::Contract::new::<$input, $output>(
                    concat!($group, " ", $name),
                    $mutating,
                    [
                        concat!("lycheedev ", $group, " ", $name, " ", $example1),
                        concat!("lycheedev ", $group, " ", $name, " ", $example2),
                    ],
                )$(.with_files($files))?,)+
            ];
        }
    };
    (@run $handler:ident $input:ident cache) => { crate::cache::with_reader(|session| $handler($input, session)) };
    (@run $handler:ident $input:ident) => { $handler($input) };
    (@hints $hints:ident) => { $hints };
    (@hints) => { |_| Vec::new() };
    (@classifier $classify:ident) => { $classify };
    (@classifier) => { crate::complete };
}

mod cache;
mod daemon;
mod data;
mod describe;
#[cfg(feature = "emulate")]
mod emulate;
mod error;
mod hot_cache;
mod live;
#[cfg(feature = "publish")]
mod publish;
mod source;

use std::cell::RefCell;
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

use error::{CliError, Result, product_hints};

use describe::{Description, ProductOutput};

#[derive(Parser)]
#[command(
    name = "lycheedev",
    version,
    about = "Lychee Dev Toolkit",
    disable_help_subcommand = true
)]
struct Cli {
    /// Bypass the local background daemon and execute directly in-process.
    #[arg(long, global = true)]
    no_daemon: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect the command catalog or a command's machine-readable contract.
    Describe(DescribeInput),
    /// List supported WoW products or resolve an alias.
    Products(ProductsInput),
    /// Inspect, clean or prune the managed cache.
    Cache(cache::CacheCommand),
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
    /// Emulate WoW 2D UI addons offline (headless or native Windows workbench).
    #[cfg(feature = "emulate")]
    Emulate(emulate::EmulateCommand),
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DescribeInput {
    /// Command path, for example `source query`. Omit for a catalog.
    #[arg(value_name = "COMMAND")]
    #[serde(default)]
    path: Vec<String>,
    /// Return the complete expanded Envelope JSON Schema instead of the compact summary.
    #[arg(long)]
    #[serde(default)]
    full: bool,
}

#[derive(Args, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProductsInput {
    /// Resolve a product code or alias.
    #[arg(long, value_name = "TEXT")]
    resolve: Option<String>,
}

struct CapturedOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

thread_local! {
    static OUTPUT_CAPTURE: RefCell<Option<CapturedOutput>> = const { RefCell::new(None) };
}

fn main() -> ProcessExitCode {
    if env::var_os("LYCHEEDEV_DAEMON_SERVE").is_some() {
        return ProcessExitCode::from(daemon::serve_forever().as_u8());
    }
    let args: Vec<_> = env::args_os().collect();
    #[cfg(feature = "emulate")]
    if args.get(1).and_then(|s| s.to_str()) == Some("__emulate-host-serve") {
        return ProcessExitCode::from(emulate::serve_host_args(&args[2..]).as_u8());
    }
    if env::var("LYCHEEDEV_DAEMON_WAIT")
        .ok()
        .is_none_or(|v| v.trim() != "1")
        && let Some(code) = fast_static_dispatch(&args)
    {
        return ProcessExitCode::from(code.as_u8());
    }
    if let Some(code) = daemon::try_proxy(&args) {
        return ProcessExitCode::from(code.as_u8());
    }
    let code = dispatch_local(&args);
    ProcessExitCode::from(code.as_u8())
}

pub(crate) fn dispatch_captured(args: &[OsString]) -> (ExitCode, Vec<u8>, Vec<u8>) {
    OUTPUT_CAPTURE.with(|slot| {
        *slot.borrow_mut() = Some(CapturedOutput {
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    });
    let code = dispatch_local(args);
    let captured = OUTPUT_CAPTURE
        .with(|slot| slot.borrow_mut().take())
        .unwrap_or(CapturedOutput {
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    (code, captured.stdout, captured.stderr)
}

fn fast_static_dispatch(args: &[OsString]) -> Option<ExitCode> {
    let mut filtered = Vec::with_capacity(args.len().saturating_sub(1));
    for raw in args.get(1..)? {
        let text = raw.to_str()?;
        if text == "--no-daemon" {
            continue;
        }
        filtered.push(text);
    }
    match filtered.as_slice() {
        ["products"] => {
            let bytes = hot_cache::products_catalog_json(|| {
                let mut buf = Vec::with_capacity(2048);
                let _ = serde_json::to_writer(
                    &mut buf,
                    &Envelope::success("products", ProductOutput::Catalog(ProductCatalog::ALL)),
                );
                buf.push(b'\n');
                buf
            });
            Some(write_raw_stdout(bytes))
        }
        ["describe"] => {
            let bytes = hot_cache::describe_catalog_json(|| {
                let mut buf = Vec::with_capacity(8192);
                let _ = serde_json::to_writer(
                    &mut buf,
                    &Envelope::success("describe", Description::Catalog(describe::catalog())),
                );
                buf.push(b'\n');
                buf
            });
            Some(write_raw_stdout(bytes))
        }
        _ => None,
    }
}

fn dispatch_local(args: &[OsString]) -> ExitCode {
    if let Some(code) = fast_static_dispatch(args) {
        return code;
    }
    match Cli::try_parse_from(args) {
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
    }
}

fn execute(command: Command) -> ExitCode {
    match command {
        Command::Describe(input) if input.path.is_empty() => {
            let bytes = hot_cache::describe_catalog_json(|| {
                let mut buf = Vec::with_capacity(8192);
                let _ = serde_json::to_writer(
                    &mut buf,
                    &Envelope::success("describe", Description::Catalog(describe::catalog())),
                );
                buf.push(b'\n');
                buf
            });
            write_raw_stdout(bytes)
        }
        Command::Describe(input) => {
            let path = input.path.join(" ");
            match describe::find(&path) {
                Some(contract) => {
                    let bytes = hot_cache::describe_detail_json(&path, input.full, || {
                        let mut buf = Vec::with_capacity(4096);
                        let _ = serde_json::to_writer(
                            &mut buf,
                            &Envelope::success(
                                "describe",
                                Description::Detail(contract.detail(input.full)),
                            ),
                        );
                        buf.push(b'\n');
                        buf
                    });
                    write_raw_stdout(&bytes)
                }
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
        Command::Products(ProductsInput { resolve: None }) => {
            let bytes = hot_cache::products_catalog_json(|| {
                let mut buf = Vec::with_capacity(2048);
                let _ = serde_json::to_writer(
                    &mut buf,
                    &Envelope::success("products", ProductOutput::Catalog(ProductCatalog::ALL)),
                );
                buf.push(b'\n');
                buf
            });
            write_raw_stdout(bytes)
        }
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
                product_hints(&error.suggestions),
            ),
        },
        Command::Cache(command) => command.execute(),
        Command::Source(command) => command.execute(),
        Command::Data(command) => command.execute(),
        Command::Asset(command) => command.execute(),
        Command::Live(command) => command.execute(),
        #[cfg(feature = "publish")]
        Command::Publish(command) => command.execute(),
        #[cfg(feature = "emulate")]
        Command::Emulate(command) => command.execute(),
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
    roots.extend(lychee_core::detected_game_roots(path)?);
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
    success_hints: impl FnOnce(&T) -> Vec<String>,
) -> ExitCode {
    match result {
        Ok(data) => {
            let error = classify(&data);
            let hints = success_hints(&data);
            let mut response = Envelope::success(command, data);
            response.hints = hints;
            let Some(error) = error else {
                return write_envelope(response);
            };
            response.ok = false;
            response.exit_code = error.code.as_u8();
            response.error = Some(ErrorDetail {
                message: error.message,
            });
            response.hints = error.hints;
            match emit_stdout(&response) {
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

    let raw_args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut hints = Vec::new();

    if words == ["source", "diff"] && error.kind() == ErrorKind::MissingRequiredArgument {
        hints.push("Select the baseline with --before, --before-product (--from), or --before-ref and the target with --after, --after-product (--to), or --after-ref.".into());
    }
    match error.kind() {
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            // Never suggest flag typos for value parsing/validation errors.
            let invalid_arg = match error.get(ContextKind::InvalidArg) {
                Some(ContextValue::String(s)) => s.as_str(),
                _ => "",
            };
            if invalid_arg.contains("--interface") {
                hints.push(
                    "Use a numeric TOC interface like 120105 (not dotted strings like 12.1.5)."
                        .into(),
                );
            } else if invalid_arg.contains("--depth") {
                hints.push("Use --depth between 1 and 3.".into());
            } else if invalid_arg.contains("--cdn-product") {
                hints.push("Use a TACT product code containing letters, digits, or underscores with --cdn.".into());
            } else if invalid_arg.contains("--build-key") || invalid_arg.contains("--cdn-key") {
                hints.push(
                    "Pass both 32-digit hexadecimal keys from data build-info with --cdn.".into(),
                );
            } else if invalid_arg.contains("--cdn") {
                hints.push("Use --cdn=cn (with '=') or bare --cdn for default us. Valid regions: cn, us, eu, kr, tw.".into());
            } else if invalid_arg.contains("--locale") {
                hints.push("Use a WoW locale code like zhCN, enUS, zhTW, koKR, deDE, frFR.".into());
            } else if invalid_arg.contains("--change") {
                hints.push("Use --change added, removed, modified, or changed.".into());
            } else if invalid_arg.contains("--direction") {
                hints.push(
                    "Use a valid direction value (check `lycheedev describe` for allowed values)."
                        .into(),
                );
            } else if let Some(ContextValue::Strings(valid)) = error.get(ContextKind::ValidValue)
                && !valid.is_empty()
            {
                hints.push(format!("Valid values: {}.", valid.join(", ")));
            }
        }
        _ => {
            // Detect space-separated `--cdn <region>` (e.g. `--cdn cn` instead of `--cdn=cn`).
            if let Some(region) = space_separated_cdn_region(&raw_args) {
                hints.push(format!(
                    "Use --cdn={region} with '=' (not space-separated `--cdn {region}`)."
                ));
            } else {
                for key in [ContextKind::InvalidSubcommand, ContextKind::InvalidArg] {
                    let Some(ContextValue::String(value)) = error.get(key) else {
                        continue;
                    };
                    if value.starts_with('-') {
                        // Detect positional argument passed as a flag (e.g. `--text`).
                        if let Some(pos_hint) = positional_as_flag_hint(scope, value) {
                            hints.push(pos_hint);
                        } else if let Some(ContextValue::Strings(suggested)) =
                            error.get(ContextKind::SuggestedArg)
                        {
                            let filtered: Vec<String> = suggested
                                .iter()
                                .filter(|flag| *flag != "--help" && *flag != "--version")
                                .cloned()
                                .collect();
                            hints.extend(suggestions("option", &filtered));
                        } else {
                            let flags: Vec<_> = scope
                                .get_arguments()
                                .filter_map(|arg| arg.get_long())
                                .filter(|flag| *flag != "help" && *flag != "version")
                                .map(|flag| format!("--{flag}"))
                                .collect();
                            let candidates: Vec<_> = flags.iter().map(String::as_str).collect();
                            hints.extend(suggestions(
                                "option",
                                &fuzzy_suggest(value, &candidates, 3),
                            ));
                        }
                    } else if let Some(ContextValue::Strings(suggested)) =
                        error.get(ContextKind::SuggestedSubcommand)
                        && !suggested.is_empty()
                    {
                        hints.extend(suggestions("command", suggested));
                    } else if scope.has_subcommands() {
                        let subcommands: Vec<_> = scope
                            .get_subcommands()
                            .map(clap::Command::get_name)
                            .collect();
                        let mut matched = if words.is_empty() {
                            // Top-level unknown command: search full command paths (e.g. "doctor" -> "live doctor").
                            let full_paths = describe::paths();
                            fuzzy_suggest(value, &full_paths, 3)
                        } else {
                            fuzzy_suggest(value, &subcommands, 3)
                        };
                        if matched.is_empty() && !words.is_empty() {
                            let full_paths = describe::paths();
                            matched = fuzzy_suggest(value, &full_paths, 3);
                        }
                        hints.extend(suggestions("command", &matched));
                    } else if matches!(value.to_ascii_lowercase().as_str(), "true" | "false") {
                        hints.push(format!(
                            "Boolean flags do not take a value; omit {value:?}."
                        ));
                    }
                    break;
                }
            }
        }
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

fn space_separated_cdn_region(args: &[String]) -> Option<&str> {
    for pair in args.windows(2) {
        if pair[0] == "--cdn" {
            let candidate = pair[1].as_str();
            if matches!(
                candidate.to_ascii_lowercase().as_str(),
                "cn" | "us" | "eu" | "kr" | "tw"
            ) {
                return Some(candidate);
            }
        }
    }
    None
}

fn positional_as_flag_hint(scope: &clap::Command, raw_flag: &str) -> Option<String> {
    let stripped = raw_flag.strip_prefix("--")?;
    let normalized = stripped.replace('-', "_");
    for arg in scope.get_arguments() {
        if !arg.is_positional() {
            continue;
        }
        let id = arg.get_id().as_str();
        if id.eq_ignore_ascii_case(&normalized) || id.eq_ignore_ascii_case(stripped) {
            let label = arg
                .get_value_names()
                .and_then(|names| names.first())
                .map(|name| name.as_str().to_owned())
                .unwrap_or_else(|| id.to_ascii_uppercase());
            return Some(format!(
                "Pass <{label}> as a positional argument, not {raw_flag}."
            ));
        }
    }
    None
}

fn suggestions(kind: &str, candidates: &[String]) -> Vec<String> {
    candidates
        .iter()
        .map(|candidate| format!("Did you mean {kind} {candidate:?}?"))
        .collect()
}

fn fail(command: &str, code: ExitCode, message: String, hints: Vec<String>) -> ExitCode {
    let response = Envelope::<()>::failure(command, code, message, hints);
    match emit_stdout(&response) {
        Ok(()) => code,
        Err(error) => output_failure(&error),
    }
}

fn write_envelope<T: serde::Serialize>(response: Envelope<T>) -> ExitCode {
    match emit_stdout(&response) {
        Ok(()) => ExitCode::Complete,
        Err(error) => output_failure(&error),
    }
}

fn write_raw_stdout(bytes: &[u8]) -> ExitCode {
    let written = OUTPUT_CAPTURE.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some(captured) = guard.as_mut() {
            captured.stdout.extend_from_slice(bytes);
            Some(Ok(()))
        } else {
            None
        }
    });
    let result = written.unwrap_or_else(|| {
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    });
    match result {
        Ok(()) => ExitCode::Complete,
        Err(error) => output_failure(&error),
    }
}

fn emit_stdout(response: &impl serde::Serialize) -> io::Result<()> {
    let captured = OUTPUT_CAPTURE.with(|slot| {
        let mut guard = slot.borrow_mut();
        guard.as_mut().map(|captured| {
            serde_json::to_writer(&mut captured.stdout, response)?;
            captured.stdout.push(b'\n');
            Ok(())
        })
    });
    match captured {
        Some(res) => res,
        None => emit(io::stdout().lock(), response),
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
    let captured = OUTPUT_CAPTURE.with(|slot| {
        let mut guard = slot.borrow_mut();
        guard.as_mut().map(|captured| {
            let _ = serde_json::to_writer(&mut captured.stderr, &response);
            captured.stderr.push(b'\n');
        })
    });
    if captured.is_none() {
        let _ = emit(io::stderr().lock(), &response);
    }
    ExitCode::Internal
}
