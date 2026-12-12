use std::fmt;

/// Errors produced by `sorane-egov-filing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilingError {
    /// Invalid caller input or malformed path/identifier.
    InvalidInput(String),
    /// Package or entry exceeded e-Gov specification limits.
    LimitExceeded(String),
    /// XML parsing or canonicalization failure.
    Xml(String),
    /// ZIP archive construction failure.
    Zip(String),
    /// Cryptographic signing failure.
    Signing(String),
    /// Underlying HTTP transport error.
    Http(String),
    /// OAuth 2.0 / OIDC authentication or PKCE error.
    Auth(String),
    /// Non-success HTTP response from e-Gov API.
    Api { status: u16, body: String },
    /// JSON or response payload parsing failure.
    Parse(String),
}

impl fmt::Display for FilingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            Self::LimitExceeded(msg) => write!(f, "limit exceeded: {msg}"),
            Self::Xml(msg) => write!(f, "XML error: {msg}"),
            Self::Zip(msg) => write!(f, "ZIP error: {msg}"),
            Self::Signing(msg) => write!(f, "signing error: {msg}"),
            Self::Http(msg) => write!(f, "HTTP error: {msg}"),
            Self::Auth(msg) => write!(f, "auth error: {msg}"),
            Self::Api { status, body } => write!(f, "e-Gov API error (HTTP {status}): {body}"),
            Self::Parse(msg) => write!(f, "parse error: {msg}"),
        }
    }
}

impl std::error::Error for FilingError {}
