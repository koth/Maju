//! Reusable scenario parser and stdio-independent mock server engine.
//!
//! The production Codex app-server omits the JSON-RPC `jsonrpc` member. This
//! crate deliberately classifies the envelope before looking at method-specific
//! payloads so fixtures can contain unknown methods and additive fields.

pub mod envelope;
pub mod scenario;
pub mod server;

use std::fmt::{Display, Formatter};

/// Error type used by scenario loading and mock execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockError {
    message: String,
}

impl MockError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Display for MockError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for MockError {}

impl From<std::io::Error> for MockError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<serde_json::Error> for MockError {
    fn from(error: serde_json::Error) -> Self {
        Self::new(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, MockError>;
