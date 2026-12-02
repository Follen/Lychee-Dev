use std::io;
use std::path::Path;

use lychee_core::{ExitCode, PathSafetyError, ProductCatalog, ProductResolveError, display_path};
use serde::de::DeserializeOwned;

#[derive(Debug)]
pub(crate) struct CliError {
    pub code: ExitCode,
    pub message: String,
    pub hints: Vec<String>,
}

pub(crate) type Result<T> = std::result::Result<T, CliError>;

impl CliError {
    pub fn new(code: ExitCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hints: Vec::new(),
        }
    }

    pub fn args(message: impl Into<String>) -> Self {
        Self::new(ExitCode::InvalidArgs, message)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(ExitCode::InvalidInputOrProtocol, message)
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hints.push(hint.into());
        self
    }
}

/// Format product resolution hints with human-readable aliases and discovery hint.
pub(crate) fn product_hints(suggestions: &[String]) -> Vec<String> {
    let mut hints = Vec::new();
    for id in suggestions {
        let aliases: Vec<&str> = ProductCatalog::ALL
            .products
            .iter()
            .find(|spec| spec.id.as_str() == id)
            .map(|spec| {
                spec.aliases
                    .iter()
                    .copied()
                    .filter(|alias| *alias != spec.id.as_str() && *alias != spec.folder)
                    .take(3)
                    .collect()
            })
            .unwrap_or_default();
        if aliases.is_empty() {
            hints.push(format!("Did you mean product {id:?}?"));
        } else {
            hints.push(format!(
                "Did you mean product {id:?} ({})?",
                aliases.join(", ")
            ));
        }
    }
    hints.push("Run lycheedev products to list all products and aliases.".into());
    hints
}

/// Wrap an I/O error with flag context, clean display path, and an actionable recovery hint.
pub(crate) fn path_io_error(
    flag: &str,
    path: &Path,
    error: io::Error,
    hint: impl Into<String>,
) -> CliError {
    let code = match error.kind() {
        io::ErrorKind::InvalidInput => ExitCode::InvalidArgs,
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
            ExitCode::InvalidInputOrProtocol
        }
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ExitCode::Pending,
        io::ErrorKind::Interrupted => ExitCode::Cancelled,
        _ => ExitCode::CapabilityOrEnv,
    };
    CliError::new(code, format!("{flag} {}: {error}", display_path(path))).with_hint(hint)
}

impl From<io::Error> for CliError {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::InvalidInput => ExitCode::InvalidArgs,
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
                ExitCode::InvalidInputOrProtocol
            }
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ExitCode::Pending,
            io::ErrorKind::Interrupted => ExitCode::Cancelled,
            _ => ExitCode::CapabilityOrEnv,
        };
        Self::new(code, error.to_string())
    }
}

impl From<lychee_core::ChannelResolveError> for CliError {
    fn from(error: lychee_core::ChannelResolveError) -> Self {
        Self {
            code: ExitCode::InvalidArgs,
            message: error.to_string(),
            hints: error
                .suggestions
                .iter()
                .map(|name| format!("Did you mean channel {name:?}?"))
                .collect(),
        }
    }
}

impl From<ProductResolveError> for CliError {
    fn from(error: ProductResolveError) -> Self {
        Self {
            code: ExitCode::InvalidArgs,
            message: error.to_string(),
            hints: product_hints(&error.suggestions),
        }
    }
}

impl From<PathSafetyError> for CliError {
    fn from(error: PathSafetyError) -> Self {
        match error {
            PathSafetyError::Forbidden(_) => Self::new(ExitCode::InvalidArgs, error.to_string())
                .with_hint(
                    "Choose an output path outside any World of Warcraft installation directory.",
                ),
            PathSafetyError::InvalidPath(_) => Self::new(ExitCode::InvalidArgs, error.to_string())
                .with_hint("Pass a valid filesystem path."),
            PathSafetyError::Resolve { .. } => {
                Self::new(ExitCode::CapabilityOrEnv, error.to_string())
                    .with_hint("Verify that the parent path and drive exist and are accessible.")
            }
        }
    }
}

/// Read JSON from `path` with actionable `serde_json` diagnostics.
///
/// When `redact_values` is true (e.g. credential config files), string literal values are
/// stripped from `invalid type: string "..."` messages while preserving unknown-field,
/// unknown-variant, missing-field, and line/column details.
pub(crate) fn read_json_detailed<T: DeserializeOwned>(
    path: &Path,
    flag: &str,
    redact_values: bool,
    hint: Option<&str>,
) -> Result<T> {
    let clean = display_path(path);
    let file = std::fs::File::open(path).map_err(|error| {
        let mut err = CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("{flag} {clean}: {error}"),
        );
        err.hints.push(format!(
            "Check that the file passed to {flag} exists and is readable."
        ));
        if let Some(hint) = hint {
            err.hints.push(hint.to_owned());
        }
        err
    })?;
    serde_json::from_reader(io::BufReader::new(file)).map_err(|error| {
        let code = if error.is_io() {
            ExitCode::CapabilityOrEnv
        } else {
            ExitCode::InvalidInputOrProtocol
        };
        let detail = if redact_values {
            sanitize_json_error(&error)
        } else {
            error.to_string()
        };
        let mut err = CliError::new(code, format!("invalid JSON in {flag} {clean}: {detail}"));
        if let Some(hint) = hint {
            err.hints.push(hint.to_owned());
        }
        err
    })
}

fn sanitize_json_error(error: &serde_json::Error) -> String {
    let raw = error.to_string();
    // Redact raw quoted string values in `invalid type: string "<secret>", expected ...`
    if let Some(start) = raw.find("invalid type: string \"") {
        let prefix = &raw[..start];
        let rest = &raw[start + "invalid type: string \"".len()..];
        if let Some(end) = rest.find("\",") {
            return format!(
                "{prefix}invalid type: string \"<redacted>\"{}",
                &rest[end + 1..]
            );
        }
        return format!(
            "{prefix}invalid type: string \"<redacted>\" at line {} column {}",
            error.line(),
            error.column()
        );
    }
    raw
}
