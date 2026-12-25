//! Structured JSON logging setup and system audit log DTO helpers.
//!
//! Combines Go's `slog.NewJSONHandler` startup configuration (`cmd/jellytrack/main.go`)
//! with the pure DTO/formatting pieces of `internal/logging/logging.go`.
//! Database-backed `GetSystemLogs` / `ClearSystemLogs` queries live in `jellytrack-db`
//! or the web API layer to keep `jellytrack-core` free of database dependencies.

use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::config::LogLevel;
use crate::error::LoggingError;

/// Default number of log items per page when an invalid page size is requested.
pub const DEFAULT_LOG_PAGE_SIZE: i64 = 50;
/// Maximum allowed page size for system log queries.
pub const MAX_LOG_PAGE_SIZE: i64 = 200;

/// Represents an entry in the system/audit log (`internal/logging.LogItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogItem {
    /// Unique log entry identifier.
    pub id: String,
    /// Action name (e.g. `system.start`, `plugin.events.unauthorized`).
    pub action: String,
    /// Optional actor username.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Optional target resource identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Optional source IP address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    /// Optional compact JSON details string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// Creation timestamp formatted as RFC 3339 text.
    pub created_at: String,
}

/// Normalizes `(page, page_size)` pagination parameters identically to Go's `GetSystemLogs`.
///
/// Returns `(normalized_page, normalized_page_size, offset)`.
pub fn normalize_log_pagination(page: i64, page_size: i64) -> (i64, i64, i64) {
    let page = if page < 1 { 1 } else { page };
    let page_size = if (1..=MAX_LOG_PAGE_SIZE).contains(&page_size) {
        page_size
    } else {
        DEFAULT_LOG_PAGE_SIZE
    };
    let offset = (page - 1).saturating_mul(page_size);
    (page, page_size, offset)
}

/// Compacts a JSON string so PostgreSQL and SQLite return identical single-line JSON text.
///
/// Mirrors Go's `json.Compact` behavior in `internal/logging/logging.go`: if `raw`
/// is not valid JSON, it is returned unchanged.
pub fn compact_json_string(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value) => serde_json::to_string(&value).unwrap_or_else(|_| raw.to_owned()),
        Err(_) => raw.to_owned(),
    }
}

/// Builds an [`EnvFilter`] that honors `RUST_LOG` when set, otherwise uses `level`.
pub fn build_env_filter(level: LogLevel) -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level.as_str()))
}

/// Builds a structured JSON tracing subscriber writing to `writer`.
pub fn build_json_subscriber<W>(
    level: LogLevel,
    writer: W,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(build_env_filter(level))
        .with_writer(writer)
        .with_current_span(false)
        .with_span_list(false)
        .finish()
}

/// Installs the global structured JSON `tracing` subscriber writing to stdout.
pub fn init_json_logging(level: LogLevel) -> Result<(), LoggingError> {
    let subscriber = build_json_subscriber(level, std::io::stdout);
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|err| LoggingError::AlreadyInitialized(err.to_string()))
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    struct BufferWriter(Arc<Mutex<Vec<u8>>>);

    impl io::Write for BufferWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut guard = self.0.lock().unwrap();
            guard.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedBuffer {
        type Writer = BufferWriter;

        fn make_writer(&'a self) -> Self::Writer {
            BufferWriter(Arc::clone(&self.0))
        }
    }

    #[test]
    fn log_item_json_matches_go_tags() {
        let minimal = LogItem {
            id: "l1".to_owned(),
            action: "system.start".to_owned(),
            actor: None,
            target: None,
            ip: None,
            details: None,
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let value = serde_json::to_value(&minimal).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "id": "l1",
                "action": "system.start",
                "createdAt": "2026-01-01T00:00:00Z"
            })
        );

        let full = LogItem {
            actor: Some("System".to_owned()),
            target: Some("server-1".to_owned()),
            ip: Some("127.0.0.1".to_owned()),
            details: Some(r#"{"ok":true}"#.to_owned()),
            ..minimal
        };
        let full_value = serde_json::to_value(&full).unwrap();
        assert_eq!(full_value["actor"], "System");
        assert_eq!(full_value["target"], "server-1");
        assert_eq!(full_value["ip"], "127.0.0.1");
        assert_eq!(full_value["details"], r#"{"ok":true}"#);
    }

    #[test]
    fn compact_json_normalizes_pretty_json_and_preserves_plain_text() {
        assert_eq!(
            compact_json_string("{\n  \"a\": 1,\n  \"b\": [ true, false ]\n}"),
            r#"{"a":1,"b":[true,false]}"#
        );
        assert_eq!(compact_json_string("not-json"), "not-json");
    }

    #[test]
    fn pagination_normalization_matches_go() {
        assert_eq!(normalize_log_pagination(0, 0), (1, 50, 0));
        assert_eq!(normalize_log_pagination(-2, 999), (1, 50, 0));
        assert_eq!(normalize_log_pagination(3, 20), (3, 20, 40));
        assert_eq!(normalize_log_pagination(2, 200), (2, 200, 200));
    }

    #[test]
    fn json_subscriber_emits_valid_json_and_respects_level() {
        let buffer = SharedBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_env_filter(EnvFilter::new(LogLevel::Warn.as_str()))
            .with_writer(buffer.clone())
            .with_current_span(false)
            .with_span_list(false)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("ignored info event");
            tracing::warn!(component = "core", "visible warning");
        });

        let raw = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(parsed["level"], "WARN");
        assert_eq!(parsed["fields"]["message"], "visible warning");
        assert_eq!(parsed["fields"]["component"], "core");
    }
}
