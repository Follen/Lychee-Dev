use std::io;
use std::path::Path;

use lychee_core::{ExitCode, PathSafetyError, ProductResolveError};
use serde::de::DeserializeOwned;

use crate::suggestions;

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

impl From<ProductResolveError> for CliError {
    fn from(error: ProductResolveError) -> Self {
        Self {
            code: ExitCode::InvalidArgs,
            message: error.to_string(),
            hints: suggestions("product", &error.suggestions),
        }
    }
}

impl From<PathSafetyError> for CliError {
    fn from(error: PathSafetyError) -> Self {
        let code = match error {
            PathSafetyError::InvalidPath(_) | PathSafetyError::Forbidden(_) => {
                ExitCode::InvalidArgs
            }
            PathSafetyError::Resolve { .. } => ExitCode::CapabilityOrEnv,
        };
        Self::new(code, error.to_string())
    }
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file = std::fs::File::open(path).map_err(|e| {
        CliError::new(
            ExitCode::CapabilityOrEnv,
            format!("{}: {e}", path.display()),
        )
    })?;
    serde_json::from_reader(io::BufReader::new(file)).map_err(|error| {
        // A JSON error can contain raw input, including publishing credentials.
        let code = if error.is_io() {
            ExitCode::CapabilityOrEnv
        } else {
            ExitCode::InvalidInputOrProtocol
        };
        CliError::new(
            code,
            format!(
                "could not read {} as JSON (line {}, column {})",
                path.display(),
                error.line(),
                error.column()
            ),
        )
    })
}
