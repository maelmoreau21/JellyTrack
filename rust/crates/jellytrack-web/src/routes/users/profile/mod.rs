//! User profile aggregations, 30-day activity, cumulative completion, history
//! filtering/pagination/enrichment, reconnection tagging, and media subtitle resolution.
//!
//! Mirrors Go's `internal/api/users_profile.go` and `enrichHistory` from
//! `internal/api/history_recovery.go`.

mod aggregate;
mod history;

use std::collections::HashMap;
use std::hash::BuildHasher;

use chrono::Utc;
use jellytrack_db::{Database, list_text, parse_time};
use jellytrack_stats::filter::configured_timezone;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, Row};

use crate::library_access::SqlFilterClause;
use crate::state::AppState;

pub use aggregate::{
    aggregate_profile_sessions, ordered_profile_counts, profile_completion, top_profile_count,
};
pub use history::profile_history;

/// Single playback history session row used by profile card & chart aggregators.
#[derive(Debug, Clone, Default)]
pub struct ProfileSession {
    /// Playback history ID.
    pub id: String,
    /// Media row ID.
    pub media_id: String,
    /// External Jellyfin media ID.
    pub jellyfin_media_id: String,
    /// Media title.
    pub title: String,
    /// Media type (`Movie`, `Episode`, `Audio`, etc.).
    pub kind: String,
    /// Event source (`playback` or `download`).
    pub source: String,
    /// Play method (`DirectPlay`, `DirectStream`, `Transcode`, `Download`).
    pub method: String,
    /// Session start timestamp string.
    pub started: String,
    /// Optional session end timestamp string.
    pub ended: Option<String>,
    /// Optional client application name.
    pub client: Option<String>,
    /// Optional device name.
    pub device: Option<String>,
    /// Optional JSON-encoded genre array string.
    pub genres: Option<String>,
    /// Duration watched in seconds.
    pub duration: i64,
    /// Media runtime in milliseconds.
    pub runtime: i64,
    /// Optional bitrate (bps or kbps).
    pub bitrate: Option<i64>,
    /// Owning user ID.
    pub user_id: String,
    /// Owning server ID.
    pub server_id: String,
}

/// Name/count pair used in profile genre and client breakdowns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileCount {
    /// Label name.
    pub name: String,
    /// Occurrence count.
    pub count: usize,
}

macro_rules! impl_session_from_row {
    ($row_ty:ty) => {
        impl<'r> FromRow<'r, $row_ty> for ProfileSession {
            fn from_row(row: &'r $row_ty) -> Result<Self, sqlx::Error> {
                Ok(Self {
                    id: row.try_get(0)?,
                    media_id: row.try_get(1)?,
                    duration: row.try_get(2)?,
                    started: row.try_get(3)?,
                    ended: row.try_get(4)?,
                    source: row.try_get(5)?,
                    method: row.try_get(6)?,
                    client: row.try_get(7)?,
                    device: row.try_get(8)?,
                    bitrate: row.try_get(9)?,
                    jellyfin_media_id: row.try_get(10)?,
                    title: row.try_get(11)?,
                    kind: row.try_get(12)?,
                    runtime: row.try_get(13)?,
                    genres: row.try_get(14)?,
                    user_id: row.try_get(15)?,
                    server_id: row.try_get(16)?,
                })
            }
        }
    };
}

impl_session_from_row!(sqlx::sqlite::SqliteRow);
impl_session_from_row!(sqlx::postgres::PgRow);

/// Builds the scoped SQL `WHERE` predicate and bind args for `(user_id, server_id)`
/// combined with the request's library access clause.
pub fn profile_library_scope(
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
) -> (String, Vec<String>) {
    let clause = format!(r#"p."userId"=? AND p."serverId"=? AND ({})"#, access.clause);
    let mut args = Vec::with_capacity(2 + access.args.len());
    args.push(user_id.to_owned());
    args.push(server_id.to_owned());
    args.extend(access.args.iter().cloned());
    (clause, args)
}

/// Loads all profile sections (`stats`, `activity30d`, `charts`, `history`, `totalPlays`,
/// `totalDurationMs`) for an authorized `(user_id, server_id)`.
pub async fn user_profile_data<S: BuildHasher>(
    state: &AppState,
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
    query: &HashMap<String, String, S>,
    server_scope: &[String],
) -> Result<Map<String, Value>, sqlx::Error> {
    let (sessions, hist) = tokio::try_join!(
        fetch_profile_sessions(state, user_id, server_id, access),
        profile_history(state, user_id, server_id, access, query),
    )?;

    let total_plays = sessions.len();
    let total_duration: i64 = sessions.iter().map(|s| s.duration).sum();

    let tz = configured_timezone();
    let now = Utc::now();
    let (card_stats, activity, mut charts) = aggregate_profile_sessions(&sessions, now, tz);

    if !server_scope.is_empty() && !server_scope.iter().any(|id| id == server_id) {
        let (_, _, empty_charts) = aggregate_profile_sessions(&[], now, tz);
        charts = empty_charts;
    }

    let mut out = Map::new();
    out.insert("stats".to_owned(), card_stats);
    out.insert("activity30d".to_owned(), Value::Array(activity));
    out.insert("charts".to_owned(), charts);
    out.insert("history".to_owned(), hist);
    out.insert("totalPlays".to_owned(), json!(total_plays));
    out.insert("totalDurationMs".to_owned(), json!(total_duration * 1000));
    Ok(out)
}

async fn fetch_profile_sessions(
    state: &AppState,
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
) -> Result<Vec<ProfileSession>, sqlx::Error> {
    let (scope, args) = profile_library_scope(user_id, server_id, access);
    let genres_expr = list_text(state.driver(), r#"m."genres""#);
    let sql = state.db.bind(format!(
        r#"SELECT p."id", p."mediaId", CAST(p."durationWatched" AS BIGINT), CAST(p."startedAt" AS TEXT), CAST(p."endedAt" AS TEXT), p."eventSource", p."playMethod", p."clientName", p."deviceName", CAST(p."bitrate" AS BIGINT), COALESCE(m."jellyfinMediaId", ''), COALESCE(m."title", ''), COALESCE(m."type", ''), COALESCE(CAST(m."durationMs" AS BIGINT), 0), {genres_expr}, p."userId", p."serverId"
 FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
 WHERE {scope}
 ORDER BY p."startedAt", p."id""#
    ));

    match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await
        }
    }
}

pub(super) fn parse_time_ms(raw: &str) -> i64 {
    if raw.is_empty() {
        return 0;
    }
    parse_time(raw).map_or(0, |dt| dt.timestamp_millis())
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn to_f64(value: i64) -> f64 {
    value as f64
}

#[allow(clippy::cast_precision_loss)]
pub(super) fn usize_to_f64(value: usize) -> f64 {
    value as f64
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn round_i64(value: f64) -> i64 {
    value.round() as i64
}
