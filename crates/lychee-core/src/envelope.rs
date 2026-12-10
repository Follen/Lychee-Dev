use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Process exit codes shared by every CLI command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Complete = 0,
    InvalidArgs = 2,
    CapabilityOrEnv = 3,
    InvalidInputOrProtocol = 4,
    ExternalOrBusinessFailure = 5,
    Pending = 6,
    Cancelled = 7,
    Internal = 8,
}

impl ExitCode {
    pub const ALL: [Self; 8] = [
        Self::Complete,
        Self::InvalidArgs,
        Self::CapabilityOrEnv,
        Self::InvalidInputOrProtocol,
        Self::ExternalOrBusinessFailure,
        Self::Pending,
        Self::Cancelled,
        Self::Internal,
    ];

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// Provenance of evidence returned by a Lychee Dev command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Static,
    BuildData,
    Emulated,
    LiveObserved,
    Publish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ResultSchema {
    #[serde(rename = "lycheedev.result.v2")]
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ErrorDetail {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResponseMeta {
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Envelope<T> {
    pub schema: ResultSchema,
    pub ok: bool,
    pub exit_code: u8,
    pub data: Option<T>,
    pub error: Option<ErrorDetail>,
    pub hints: Vec<String>,
    pub meta: ResponseMeta,
}

impl<T> Envelope<T> {
    pub fn success(command: &str, data: T) -> Self {
        Self {
            schema: ResultSchema::V2,
            ok: true,
            exit_code: ExitCode::Complete.as_u8(),
            data: Some(data),
            error: None,
            hints: Vec::new(),
            meta: ResponseMeta {
                command: command.to_owned(),
            },
        }
    }

    pub fn failure(command: &str, code: ExitCode, message: String, hints: Vec<String>) -> Self {
        Self {
            schema: ResultSchema::V2,
            ok: false,
            exit_code: code.as_u8(),
            data: None,
            error: Some(ErrorDetail { message }),
            hints,
            meta: ResponseMeta {
                command: command.to_owned(),
            },
        }
    }
}
