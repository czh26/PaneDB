use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error, Serialize)]
#[serde(tag = "code", content = "message")]
pub enum PaneError {
    #[error("Connection failed: {0}")]
    ConnectionFailed(String),

    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),

    #[error("Query execution failed: {0}")]
    QueryFailed(String),

    #[error("Query was cancelled")]
    QueryCancelled,

    #[error("Read-only guard blocked write operation: {0}")]
    ReadOnlyViolation(String),

    #[error("Unsupported operation: {0}")]
    UnsupportedOperation(String),

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Storage error: {0}")]
    StorageError(String),

    #[error("TLS configuration error: {0}")]
    TlsError(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

pub type PaneResult<T> = Result<T, PaneError>;
