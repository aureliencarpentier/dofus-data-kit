//! An asynchronous DofusDB client and offline tools for lossless JSON exports.
//!
//! The client returns typed metadata and raw JSON records. Use [export::fetch] to
//! stage and publish a validated dataset or [Client::pages] to consume pages directly.
pub mod client;
pub mod collections;
pub mod export;
mod json;

pub use client::{ApiOptions, Client, Event, GameVersion};
pub use collections::{COLLECTIONS, Collection, Filters, Selection};

/// Transport failures as classified by the HTTP client.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportKind {
    Timeout,
    Connection,
    Tls,
    Read,
    Request,
}

impl TransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Connection => "connection",
            Self::Tls => "tls",
            Self::Read => "response_read",
            Self::Request => "request",
        }
    }
}

impl std::fmt::Display for TransportKind {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Timeout => "timed out",
            Self::Connection => "could not connect",
            Self::Tls => "TLS handshake failed",
            Self::Read => "could not read response body",
            Self::Request => "request failed",
        })
    }
}

/// Context for a request without URL credentials or query values.
#[derive(Clone, Debug)]
pub struct RequestContext {
    pub endpoint: String,
    pub collection: Option<String>,
    pub offset: Option<usize>,
    pub attempts: u32,
}

impl std::fmt::Display for RequestContext {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "{}", self.endpoint)?;
        if let (Some(collection), Some(offset)) = (&self.collection, self.offset) {
            write!(out, " (collection {collection}, offset {offset})")?;
        }
        write!(out, " after {} attempt(s)", self.attempts)
    }
}

/// Errors from the client and the dataset operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{operation} {path}: {source}")]
    Io {
        operation: &'static str,
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("request to {context} {kind}{hint}: {source}")]
    Network {
        context: RequestContext,
        kind: TransportKind,
        hint: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("HTTP {status} from {context}{hint}")]
    Http {
        context: RequestContext,
        status: reqwest::StatusCode,
        hint: &'static str,
    },
    #[error("invalid JSON from {context} (line {}, column {})", source.line(), source.column())]
    ResponseJson {
        context: RequestContext,
        #[source]
        source: serde_json::Error,
    },
    #[error("incompatible response from {context}: {reason}")]
    Contract {
        context: RequestContext,
        reason: &'static str,
        #[source]
        source: Option<serde_json::Error>,
    },
    #[error("incompatible pagination from {context}: {source}")]
    Pagination {
        context: RequestContext,
        #[source]
        source: Box<Error>,
    },
    #[error("{0}. Use --replace to confirm dataset replacement.")]
    Replacement(String),
    #[error("{operation}: {source}")]
    Version {
        operation: &'static str,
        #[source]
        source: Box<Error>,
    },
    #[error("{0}")]
    VersionChanged(String),
    #[error("invalid JSON in {location}: {source}")]
    Json {
        location: String,
        #[source]
        source: serde_json::Error,
    },
}

impl Error {
    /// Stable category for diagnostics consumed by other applications.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "invalid_data",
            Self::Io { .. } => "io",
            Self::Network { kind, .. } => kind.as_str(),
            Self::Http { .. } => "http",
            Self::Json { .. } | Self::ResponseJson { .. } => "invalid_json",
            Self::Contract { .. } | Self::Pagination { .. } => "api_contract",
            Self::Replacement(_) => "replacement_required",
            Self::Version { source, .. } => source.kind(),
            Self::VersionChanged(_) => "version_changed",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

pub(crate) fn json_error(location: impl Into<String>, source: serde_json::Error) -> Error {
    Error::Json {
        location: location.into(),
        source,
    }
}

pub(crate) trait At<T> {
    fn at(self, operation: &'static str, path: &std::path::Path) -> Result<T>;
}

impl<T> At<T> for std::io::Result<T> {
    fn at(self, operation: &'static str, path: &std::path::Path) -> Result<T> {
        self.map_err(|source| Error::Io {
            operation,
            path: path.into(),
            source,
        })
    }
}
