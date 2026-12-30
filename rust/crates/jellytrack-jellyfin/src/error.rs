//! Error types for `jellytrack-jellyfin`.

use std::error::Error as StdError;
use std::fmt::Write as _;

use jellytrack_core::pqtls;
use thiserror::Error;

/// Result alias for `jellytrack-jellyfin` operations.
pub type JellyfinResult<T> = Result<T, JellyfinError>;

/// Errors produced by Jellyfin HTTP calls, authentication, or catalog synchronization.
#[derive(Debug, Error)]
pub enum JellyfinError {
    /// Missing or invalid Jellyfin client configuration (URL, API key, credentials).
    #[error("{0}")]
    InvalidConfig(String),
    /// Jellyfin rejected the provided username/password (HTTP 401/403).
    #[error("invalid Jellyfin credentials")]
    InvalidCredentials,
    /// Jellyfin returned a non-2xx HTTP status code.
    #[error("Jellyfin returned HTTP {status} for {path}")]
    HttpStatus {
        /// HTTP status code returned by Jellyfin.
        status: u16,
        /// Request path.
        path: String,
    },
    /// Jellyfin response body exceeded the configured safety limit.
    #[error("Jellyfin response exceeds {max_bytes} bytes")]
    ResponseTooLarge {
        /// Maximum permitted payload size in bytes.
        max_bytes: usize,
    },
    /// Failed to parse JSON returned by Jellyfin.
    #[error("invalid Jellyfin JSON for {path}: {source}")]
    InvalidJson {
        /// Request path.
        path: String,
        /// Underlying JSON decoding error.
        #[source]
        source: serde_json::Error,
    },
    /// Transport-level HTTP error.
    #[error("Jellyfin request failed: {}", request_failure(.0, pqtls::strict()))]
    Request(#[from] reqwest::Error),
    /// SSRF or upstream TLS policy violation.
    #[error(transparent)]
    Security(#[from] jellytrack_core::SecurityError),
    /// Database layer error.
    #[error(transparent)]
    Database(#[from] jellytrack_db::DbError),
    /// Direct SQLx error.
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    /// Synchronization or identity safety error.
    #[error("{0}")]
    Sync(String),
    /// Pagination guard triggered (incomplete page or enumeration cap reached).
    #[error("{0}")]
    Pagination(String),
}

/// Describes a failed request with its causes: alone, the outer error never says
/// whether the name, the connection, the certificate or the TLS policy is at fault.
fn request_failure(error: &dyn StdError, pq_strict: bool) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        let _ = write!(text, ": {inner}");
        cause = inner.source();
    }
    if pq_strict
        && ["HandshakeFailure", "ProtocolVersion"]
            .iter()
            .any(|alert| text.contains(alert))
    {
        text.push_str(
            " (the server must support TLS 1.3 with a post-quantum key exchange; set PQ_STRICT=false to allow a classical one temporarily)",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn request_errors_name_their_cause() {
        let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = unused.local_addr().unwrap();
        drop(unused);
        let error = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{address}/System/Info"))
            .send()
            .await
            .unwrap_err();
        let outer = error.to_string();
        let text = JellyfinError::from(error).to_string();
        assert!(text.contains("connect"), "{text}");
        assert!(
            text.len() > outer.len() + "Jellyfin request failed: ".len(),
            "{text}"
        );
    }

    #[test]
    fn refused_handshakes_mention_the_strict_policy() {
        let alert = std::io::Error::other("received fatal alert: HandshakeFailure");
        assert!(request_failure(&alert, true).contains("PQ_STRICT=false"));
        assert!(!request_failure(&alert, false).contains("PQ_STRICT"));
        let other = std::io::Error::other("connection refused");
        assert_eq!(request_failure(&other, true), "connection refused");
    }
}
