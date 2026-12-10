use std::{error, fmt, io};

/// Failure at a data format, storage, or query boundary.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The operation exceeded its overall deadline.
    Timeout(&'static str),
    /// A provider response or cache entry violated its contract.
    Protocol(String),
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
    Missing(String),
    MissingKey(u64),
    Io(io::Error),
    Http(reqwest::Error),
    Json(serde_json::Error),
    Arrow(arrow::error::ArrowError),
    Image(image::ImageError),
    Output(lychee_core::PathSafetyError),
    Sql {
        message: String,
        hints: Vec<String>,
    },
}

/// Result of a data operation.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout(what) => write!(f, "{what} timed out"),
            Self::Protocol(message) => f.write_str(message),
            Self::Invalid(what) => write!(f, "invalid {what}"),
            Self::Unsupported(what) => write!(f, "unsupported {what}"),
            Self::Limit(what) => write!(f, "{what} limit exceeded"),
            Self::Missing(what) => write!(f, "missing {what}"),
            Self::MissingKey(key) => write!(f, "missing TACT key {key:016X}"),
            Self::Io(e) => e.fmt(f),
            Self::Http(e) => e.fmt(f),
            Self::Json(e) => e.fmt(f),
            Self::Arrow(e) => e.fmt(f),
            Self::Image(e) => e.fmt(f),
            Self::Output(e) => e.fmt(f),
            Self::Sql { message, hints } if hints.is_empty() => f.write_str(message),
            Self::Sql { message, hints } => {
                write!(f, "{message}. Closest matches: {}", hints.join(", "))
            }
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Http(e) => Some(e),
            Self::Json(e) => Some(e),
            Self::Arrow(e) => Some(e),
            Self::Image(e) => Some(e),
            Self::Output(e) => Some(e),
            _ => None,
        }
    }
}

macro_rules! from_error {
    ($($variant:ident($ty:path)),+ $(,)?) => {$(
        impl From<$ty> for Error {
            fn from(error: $ty) -> Self {
                Self::$variant(error)
            }
        }
    )+};
}

from_error!(
    Io(io::Error),
    Http(reqwest::Error),
    Json(serde_json::Error),
    Arrow(arrow::error::ArrowError),
    Image(image::ImageError),
    Output(lychee_core::PathSafetyError),
);
