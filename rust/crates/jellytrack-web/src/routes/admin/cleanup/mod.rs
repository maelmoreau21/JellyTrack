//! Admin media cleanup overview (`GET /api/admin/cleanup`) and stale movie
//! deletion (`POST /api/admin/cleanup/delete-stale-movies`).
//!
//! Mirrors Go's `adminCleanup`, `recoveredDeleteStaleMovies` (`admin_recovery.go`),
//! and `cleanupCategories` (`navigation_cleanup.go`).

mod stale_movies;

use std::collections::HashMap;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use jellytrack_db::{Database, api_time, parse_time};
use serde::Serialize;
use serde_json::{Value, json};

use crate::responses::{json_response, server_error};
use crate::state::AppState;

pub use stale_movies::delete_stale_movies;

type CleanupMediaRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    String,
    String,
    String,
);
type CleanupHistRow = (String, i64, Option<String>);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupMediaItem {
    id: String,
    server_id: String,
    jellyfin_media_id: String,
    title: String,
    #[serde(rename = "type")]
    media_type: String,
    library_name: String,
    resolution: String,
    created_at: String,
    duration_ms: i64,
    size: i64,
    max_completion: f64,
    last_played: String,
    date_added: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate_group: Option<String>,
    #[serde(skip)]
    parent_id: String,
    #[serde(skip)]
    collection_type: String,
}

impl CleanupMediaItem {
    /// When the item joined the library, falling back to its first import.
    fn added(&self) -> &str {
        if self.date_added.is_empty() {
            &self.created_at
        } else {
            &self.date_added
        }
    }

    fn added_before(&self, cutoff: DateTime<Utc>) -> bool {
        parse_time(self.added()).is_ok_and(|added| added < cutoff)
    }
}

/// `GET /api/admin/cleanup`
pub async fn admin_cleanup(State(state): State<AppState>) -> Response {
    let (media_res, hist_res, eligible_res, rules) = tokio::join!(
        fetch_cleanup_media(&state.db),
        fetch_cleanup_history(&state.db),
        fetch_never_watched_roots(&state.db),
        load_completion_rules(&state.db),
    );
    let (Ok(rows), Ok(history)) = (media_res, hist_res) else {
        return server_error("Impossible de lire les médias.");
    };
    let Ok(never_watched) = eligible_res else {
        return server_error("Impossible de lire les lectures.");
    };

    let items = load_items(rows, history);
    let now = Utc::now();
    let mut ghosts: Vec<&CleanupMediaItem> = never_watched
        .iter()
        .filter_map(|id| items.get(id))
        .filter(|item| item.added_before(now - ChronoDuration::days(30)))
        .collect();
    ghosts.sort_by(|a, b| a.added().cmp(b.added()));
    let stale_movies: Vec<&CleanupMediaItem> = ghosts
        .iter()
        .copied()
        .filter(|item| {
            item.media_type == "Movie" && item.added_before(now - ChronoDuration::days(730))
        })
        .take(10)
        .collect();
    let total_size = |list: &[&CleanupMediaItem]| list.iter().map(|item| item.size).sum::<i64>();

    json_response(
        StatusCode::OK,
        &json!({
            "ghostMedia": ghosts,
            "abandonedMedia": find_abandoned(&items, &rules),
            "duplicateMedia": find_duplicates(&items),
            "totalRecoverableSizeBytes": total_size(&ghosts),
            "staleMoviesRecommendation": {
                "media": stale_movies,
                "count": stale_movies.len(),
                "totalSizeBytes": total_size(&stale_movies),
            },
        }),
    )
}

/// Indexes the catalogue by internal ID with each item's best completion and last play.
fn load_items(
    rows: Vec<CleanupMediaRow>,
    history: Vec<CleanupHistRow>,
) -> HashMap<String, CleanupMediaItem> {
    let mut items: HashMap<String, CleanupMediaItem> = rows
        .into_iter()
        .map(
            |(
                id,
                server_id,
                jellyfin_media_id,
                title,
                media_type,
                library_name,
                resolution,
                created_at,
                duration_ms,
                size,
                parent_id,
                collection_type,
                date_added,
            )| {
                let item = CleanupMediaItem {
                    id: id.clone(),
                    server_id,
                    jellyfin_media_id,
                    title,
                    media_type,
                    library_name,
                    resolution,
                    created_at: api_time(created_at),
                    duration_ms,
                    size,
                    max_completion: 0.0,
                    last_played: String::new(),
                    date_added: api_time(date_added),
                    duplicate_group: None,
                    parent_id,
                    collection_type,
                };
                (id, item)
            },
        )
        .collect();

    for (media_id, watched, last) in history {
        let Some(item) = items.get_mut(&media_id) else {
            continue;
        };
        if item.duration_ms > 0 && matches!(item.media_type.as_str(), "Movie" | "Episode" | "Audio")
        {
            #[allow(clippy::cast_precision_loss)]
            let completion = (watched as f64) * 100_000.0 / (item.duration_ms as f64);
            item.max_completion = item.max_completion.max(completion.min(100.0));
        }
        if let Some(last) = last.map(api_time)
            && last > item.last_played
        {
            item.last_played = last;
        }
    }
    items
}

type RemoteIndex<'a> = HashMap<(&'a str, &'a str), &'a CleanupMediaItem>;

fn parent_of<'a>(
    index: &RemoteIndex<'a>,
    item: &'a CleanupMediaItem,
) -> Option<&'a CleanupMediaItem> {
    index
        .get(&(item.server_id.as_str(), item.parent_id.as_str()))
        .copied()
}

/// Lists started but unfinished items, titled with their series, season or album.
fn find_abandoned(
    items: &HashMap<String, CleanupMediaItem>,
    rules: &Value,
) -> Vec<CleanupMediaItem> {
    let by_remote_id: RemoteIndex<'_> = items
        .values()
        .map(|item| {
            (
                (item.server_id.as_str(), item.jellyfin_media_id.as_str()),
                item,
            )
        })
        .collect();

    let mut abandoned: Vec<CleanupMediaItem> = items
        .values()
        .filter(|item| item.max_completion > 0.0 && is_cleanup_abandoned(item, rules))
        .map(|item| {
            let mut entry = item.clone();
            if let Some(parent) = parent_of(&by_remote_id, item) {
                entry.title = format!("{} — {}", parent.title, entry.title);
                if item.media_type == "Episode"
                    && let Some(series) = parent_of(&by_remote_id, parent)
                {
                    entry.title = format!("{} — {}", series.title, entry.title);
                }
            }
            entry
        })
        .collect();
    abandoned.sort_by(|a, b| {
        a.max_completion
            .total_cmp(&b.max_completion)
            .then_with(|| a.id.cmp(&b.id))
    });
    abandoned
}

/// Lists movies and series whose titles only differ by case or separators.
fn find_duplicates(items: &HashMap<String, CleanupMediaItem>) -> Vec<CleanupMediaItem> {
    let mut groups: HashMap<(&str, String), Vec<&CleanupMediaItem>> = HashMap::new();
    for item in items.values() {
        if matches!(item.media_type.as_str(), "Movie" | "Series") {
            groups
                .entry((&item.media_type, normalize_title_separators(&item.title)))
                .or_default()
                .push(item);
        }
    }

    let mut duplicates: Vec<CleanupMediaItem> = groups
        .into_values()
        .filter(|group| group.len() > 1)
        .flatten()
        .map(|item| CleanupMediaItem {
            duplicate_group: Some(
                format!("{}:{}", item.media_type, item.title.trim()).to_lowercase(),
            ),
            ..item.clone()
        })
        .collect();
    duplicates.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.id.cmp(&b.id)));
    duplicates
}

async fn fetch_cleanup_media(db: &Database) -> Result<Vec<CleanupMediaRow>, sqlx::Error> {
    let media_sql = r#"SELECT "id","serverId","jellyfinMediaId","title","type",
                              COALESCE("libraryName",''), COALESCE("resolution",''),
                              CAST("createdAt" AS TEXT),
                              CAST(COALESCE("durationMs",0) AS BIGINT),
                              CAST(COALESCE("size",0) AS BIGINT),
                              COALESCE("parentId",''), COALESCE("collectionType",''),
                              COALESCE(CAST("dateAdded" AS TEXT),'')
                       FROM "Media""#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(media_sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(media_sql).fetch_all(pool).await,
    }
}

async fn fetch_cleanup_history(db: &Database) -> Result<Vec<CleanupHistRow>, sqlx::Error> {
    let hist_sql = r#"SELECT "mediaId",
                             CAST(COALESCE(SUM(CASE WHEN "durationWatched">0 THEN "durationWatched" ELSE 0 END),0) AS BIGINT),
                             CAST(MAX(CASE WHEN "durationWatched">0 THEN "startedAt" END) AS TEXT)
                      FROM "PlaybackHistory"
                      GROUP BY "mediaId", COALESCE("userId",'anonymous')"#;
    match db {
        Database::Sqlite(pool) => sqlx::query_as(hist_sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(hist_sql).fetch_all(pool).await,
    }
}

async fn fetch_never_watched_roots(db: &Database) -> Result<Vec<String>, sqlx::Error> {
    let eligible_sql = r#"WITH played AS (
                              SELECT DISTINCT m."id", m."serverId", m."parentId"
                              FROM "PlaybackHistory" p
                              JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
                          ), parents AS (
                              SELECT m."id", m."serverId", m."parentId"
                              FROM played c
                              JOIN "Media" m ON m."serverId"=c."serverId" AND m."jellyfinMediaId"=c."parentId"
                              UNION
                              SELECT m."id", m."serverId", m."parentId"
                              FROM played c
                              JOIN "Media" m ON m."serverId"=c."serverId" AND m."id"=c."parentId"
                          ), watched AS (
                              SELECT "id" FROM played
                              UNION
                              SELECT "id" FROM parents
                              UNION
                              SELECT m."id" FROM parents c JOIN "Media" m ON m."serverId"=c."serverId" AND m."jellyfinMediaId"=c."parentId"
                              UNION
                              SELECT m."id" FROM parents c JOIN "Media" m ON m."serverId"=c."serverId" AND m."id"=c."parentId"
                          )
                          SELECT m."id"
                          FROM "Media" m
                          WHERE m."type" IN ('Movie','Series','MusicAlbum')
                            AND NOT EXISTS (SELECT 1 FROM watched p WHERE p."id"=m."id")"#;
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(eligible_sql).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(eligible_sql).fetch_all(pool).await,
    }
}

async fn load_completion_rules(db: &Database) -> Value {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_optional(pool).await.ok(),
    };
    raw.flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("completionRules").cloned())
        .unwrap_or(Value::Null)
}

fn normalize_title_separators(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut prev_space = false;
    for ch in title.trim().to_lowercase().chars() {
        let is_sep = ch.is_whitespace() || matches!(ch, '-' | '_' | '.' | ':');
        if is_sep {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn is_cleanup_abandoned(item: &CleanupMediaItem, rules: &Value) -> bool {
    let key = if item.collection_type.is_empty() {
        match item.media_type.as_str() {
            "Movie" => "movies".to_owned(),
            "Episode" => "tvshows".to_owned(),
            "Audio" => "music".to_owned(),
            _ => String::new(),
        }
    } else {
        item.collection_type.to_ascii_lowercase()
    };

    let rule = rules
        .get("libraries")
        .and_then(|libs| libs.get(&key))
        .or_else(|| rules.get(&key));

    if let Some(enabled) = rule
        .and_then(|r| r.get("completionEnabled"))
        .and_then(Value::as_bool)
        && !enabled
    {
        return false;
    }

    let clamp = |v: f64| v.round().clamp(0.0, 100.0);
    let mut completed = if key == "music" { 60.0 } else { 80.0 };
    if let Some(c) = rule
        .and_then(|r| r.get("completedThreshold"))
        .and_then(Value::as_f64)
    {
        completed = clamp(c);
    }
    completed = completed.max(1.0);

    let mut partial = if key == "music" { 30.0 } else { 20.0 };
    if let Some(p) = rule
        .and_then(|r| r.get("partialThreshold"))
        .and_then(Value::as_f64)
    {
        partial = clamp(p);
    }
    partial = partial.min(completed - 1.0).max(1.0);

    let mut abandoned = if key == "music" { 12.0 } else { 10.0 };
    if let Some(a) = rule
        .and_then(|r| r.get("abandonedThreshold"))
        .and_then(Value::as_f64)
    {
        abandoned = clamp(a);
    }
    abandoned = abandoned.min(partial - 1.0).max(0.0);

    item.max_completion < completed
        && item.max_completion < partial
        && item.max_completion >= abandoned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movie(id: &str, title: &str) -> CleanupMediaRow {
        let text = str::to_owned;
        (
            text(id),
            text("s1"),
            text(id),
            text(title),
            text("Movie"),
            text("Films"),
            String::new(),
            text("2026-01-01 00:00:00"),
            100_000,
            10,
            String::new(),
            String::new(),
            String::new(),
        )
    }

    #[test]
    fn duplicates_ignore_accented_case_and_report_completion() {
        let rows = vec![
            movie("a", "L'ÉTÉ"),
            movie("b", "L'Été"),
            movie("c", "Autre"),
        ];
        let history = vec![(
            "b".to_owned(),
            50,
            Some("2026-02-01 10:00:00+00".to_owned()),
        )];

        let duplicates = find_duplicates(&load_items(rows, history));

        let ids: Vec<&str> = duplicates.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert!((duplicates[1].max_completion - 50.0).abs() < f64::EPSILON);
        assert_eq!(duplicates[1].last_played, "2026-02-01T10:00:00Z");
        assert!(
            duplicates
                .iter()
                .all(|item| item.duplicate_group.as_deref() == Some("movie:l'été"))
        );
    }
}
