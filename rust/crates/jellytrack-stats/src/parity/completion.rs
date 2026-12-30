//! Cumulative completion calculations and SQL filter clause builders.

use std::collections::HashMap;

use chrono::Utc;
use jellytrack_db::media::{excluded_libraries_clause, library_name_sql};
use jellytrack_db::{Database, on_pool};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::history::zapping_clause;

use super::library_key_cow;

const KNOWN_LIBRARY_KEYS: [&str; 9] = [
    "movies",
    "tvshows",
    "music",
    "books",
    "filmsuhd",
    "seriesuhd",
    "homevideos",
    "photos",
    "livetv",
];

/// Represents one measured `(user, server, media)` completion across all time.
///
/// The selected period chooses which keys are evaluated; progress sums earlier
/// resumed sessions for the same user, server, and media, up to the furthest point they
/// reached: the first half watched twice is still half a title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionEntry {
    /// User record ID (empty string when anonymous).
    pub user_id: String,
    /// Server record ID.
    pub server_id: String,
    /// Media record ID.
    pub media_id: String,
    /// Jellyfin media identifier.
    pub jellyfin_id: String,
    /// Media display title.
    pub title: String,
    /// Media type (e.g. `"Movie"`, `"Episode"`).
    #[serde(rename = "type")]
    pub media_type: String,
    /// Resolved human-readable library name.
    pub library: String,
    /// Resulting bucket (`"completed"`, `"partial"`, `"abandoned"`, `"skipped"`).
    pub bucket: String,
    /// Watched duration in seconds, never beyond the furthest point reached.
    pub watched_seconds: i64,
    /// Media runtime in milliseconds.
    pub runtime_ms: i64,
    /// Clamped completion percentage (`0.0..=100.0`).
    pub percent: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompletionRule {
    completion_enabled: Option<bool>,
    completed_threshold: Option<f64>,
    partial_threshold: Option<f64>,
    abandoned_threshold: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompletionSettings {
    #[serde(default)]
    default: CompletionRule,
    #[serde(default)]
    libraries: HashMap<String, CompletionRule>,
}

/// Rules that are missing or cannot be read leave the default thresholds.
fn completion_settings(rules_json: &str) -> CompletionSettings {
    serde_json::from_str(rules_json).unwrap_or_default()
}

fn completion_thresholds(key: &str, config: &CompletionSettings) -> (f64, f64, f64, bool) {
    let (mut completed, mut partial, mut abandoned, mut enabled) = if key == "music" {
        (60.0_f64, 30.0_f64, 12.0_f64, true)
    } else {
        (80.0_f64, 20.0_f64, 10.0_f64, true)
    };

    let rule = if let Some(configured) = config.libraries.get(key) {
        Some(configured)
    } else if KNOWN_LIBRARY_KEYS.contains(&key) {
        None
    } else {
        Some(&config.default)
    };

    if let Some(rule) = rule {
        if rule.completion_enabled == Some(false) {
            enabled = false;
        }
        let clamp = |v: f64| v.round().clamp(0.0, 100.0);
        if let Some(c) = rule.completed_threshold {
            completed = clamp(c);
        }
        completed = completed.max(1.0);
        if let Some(p) = rule.partial_threshold {
            partial = clamp(p);
        }
        partial = partial.min(completed - 1.0).max(1.0);
        if let Some(a) = rule.abandoned_threshold {
            abandoned = clamp(a);
        }
        abandoned = abandoned.min(partial - 1.0).max(0.0);
    }

    (completed, partial, abandoned, enabled)
}

fn completion_bucket(percent: f64, key: &str, config: &CompletionSettings) -> &'static str {
    let (completed, partial, abandoned, enabled) = completion_thresholds(key, config);
    if !enabled {
        return "skipped";
    }
    if percent >= completed {
        "completed"
    } else if percent >= partial {
        "partial"
    } else if percent >= abandoned {
        "abandoned"
    } else {
        "skipped"
    }
}

/// Seconds watched over several playbacks of one title, up to the furthest point reached.
/// The duration stands alone when a playback did not record how far it went.
fn watched_seconds_sql(alias: &str) -> String {
    let watched = format!(r#"SUM({alias}."durationWatched")"#);
    let reached = format!(r#"{alias}."maxPositionMs""#);
    format!(
        "(CASE WHEN COUNT({reached})=COUNT(*) AND MAX({reached})<{watched}*1000 THEN MAX({reached})/1000 ELSE {watched} END)"
    )
}

/// Reads the `completionRules` chosen in the settings; empty when there are none.
pub async fn load_completion_rules(db: &Database) -> StatsResult<String> {
    let sql =
        r#"SELECT CAST("resolutionThresholds" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let raw: Option<Option<String>> =
        on_pool!(db, pool => sqlx::query_scalar(sql).fetch_optional(pool).await)
            .map_err(|err| StatsError::sql("read completion rules", err))?;
    let settings: serde_json::Value = raw
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    Ok(settings
        .get("completionRules")
        .filter(|rules| rules.is_object())
        .map_or_else(String::new, ToString::to_string))
}

fn is_valid_sql_alias(alias: &str) -> bool {
    let mut chars = alias.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Builds a SQL predicate matching the same all-time `(user, server, media)`
/// completion progress as the analytics charts.
///
/// `rules_json` may be empty for default thresholds or the JSON `completionRules`
/// object from settings. The selected period is applied to the outer query.
pub fn completion_filter_clause(
    history_alias: &str,
    media_alias: &str,
    bucket: &str,
    rules_json: &str,
    zapping: bool,
) -> StatsResult<String> {
    if !is_valid_sql_alias(history_alias) {
        return Err(StatsError::InvalidSqlAlias(history_alias.to_owned()));
    }
    if !is_valid_sql_alias(media_alias) {
        return Err(StatsError::InvalidSqlAlias(media_alias.to_owned()));
    }

    let canonical_bucket = match bucket {
        "finished" | "completed" => "completed",
        "almost" | "partial" => "partial",
        "abandoned" => "abandoned",
        "skipped" => "skipped",
        other => return Err(StatsError::InvalidCompletionBucket(other.to_owned())),
    };

    let config = completion_settings(rules_json);

    let hist = history_alias;
    let media = media_alias;
    let key = format!(
        r#"LOWER(REPLACE(REPLACE(REPLACE(COALESCE(NULLIF({media}."collectionType",''),{media}."type"),' ',''),'_',''),'-',''))"#
    );
    let kind = format!(
        "(CASE {key} WHEN 'audio' THEN 'music' WHEN 'track' THEN 'music' WHEN 'musicalbum' THEN 'music' WHEN 'episode' THEN 'tvshows' WHEN 'season' THEN 'tvshows' WHEN 'series' THEN 'tvshows' WHEN 'movie' THEN 'movies' WHEN 'audiobook' THEN 'books' WHEN 'book' THEN 'books' ELSE {key} END)"
    );

    let threshold_sql = |which: usize| -> String {
        let value_for = |lib_key: &str| -> String {
            let (completed, partial, abandoned, enabled) = completion_thresholds(lib_key, &config);
            if !enabled {
                return "101".to_owned();
            }
            let val = match which {
                0 => completed,
                1 => partial,
                _ => abandoned,
            };
            format!("{val:.0}")
        };
        let mut parts = Vec::with_capacity(KNOWN_LIBRARY_KEYS.len() + 1);
        parts.push(format!("CASE {kind}"));
        for lib_key in KNOWN_LIBRARY_KEYS {
            parts.push(format!("WHEN '{lib_key}' THEN {}", value_for(lib_key)));
        }
        format!("{} ELSE {} END", parts.join(" "), value_for("other"))
    };

    let mut ref_where = format!(
        r#"COALESCE(cp."userId",'')=COALESCE({hist}."userId",'') AND cp."serverId"={hist}."serverId" AND cp."mediaId"={hist}."mediaId""#
    );
    if zapping {
        ref_where.push_str(" AND ");
        ref_where.push_str(&zapping_clause("cp"));
    }

    let measured = format!(
        r#"{watched} * 100000.0 / NULLIF({media}."durationMs",0)"#,
        watched = watched_seconds_sql("cp")
    );
    let percent =
        format!("(CASE WHEN {measured}>100 THEN 100 WHEN {measured}<0 THEN 0 ELSE {measured} END)");
    let (completed_sql, partial_sql, abandoned_sql) =
        (threshold_sql(0), threshold_sql(1), threshold_sql(2));
    let bucket_sql = format!(
        "(CASE WHEN {percent}>=({completed_sql}) THEN 'completed' WHEN {percent}>=({partial_sql}) THEN 'partial' WHEN {percent}>=({abandoned_sql}) THEN 'abandoned' ELSE 'skipped' END)"
    );

    Ok(format!(
        r#"({media}."durationMs">0 AND EXISTS(SELECT 1 FROM "PlaybackHistory" cp WHERE {ref_where} GROUP BY cp."userId",cp."serverId",cp."mediaId" HAVING {bucket_sql}='{canonical_bucket}'))"#
    ))
}

/// Computes cumulative completion per `(user, server, media)` for items played
/// during `filter`'s period without applying the zapping threshold.
///
/// Omits media with unknown runtimes (`durationMs <= 0` or `NULL`).
pub async fn get_cumulative_completion(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<Vec<CompletionEntry>> {
    get_cumulative_completion_with_zapping(db, filter, false).await
}

/// Internal variant supporting optional zapping exclusion (used by dashboard).
pub(crate) async fn get_cumulative_completion_with_zapping(
    db: &Database,
    filter: &DashboardFilter,
    zapping: bool,
) -> StatsResult<Vec<CompletionEntry>> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let mut cond = analytics_conditions(filter, now)?;

    let excluded = excluded_libraries_clause(driver, "m");
    if !excluded.is_empty() {
        cond.clauses.push(excluded);
    }
    if zapping {
        cond.clauses.push(zapping_clause("p"));
    }
    let ref_clause = if zapping {
        format!(" AND {}", zapping_clause("p"))
    } else {
        String::new()
    };

    let where_sql = if cond.clauses.is_empty() {
        "1=1".to_owned()
    } else {
        cond.clauses.join(" AND ")
    };

    let raw_sql = format!(
        r#"WITH scoped AS (
 SELECT DISTINCT COALESCE(p."userId",'') AS "userId",p."serverId",p."mediaId"
 FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId"
 WHERE {where_sql})
 SELECT scoped."userId",scoped."serverId",m."id",m."jellyfinMediaId",m."title",m."type",
 {lib_sql},COALESCE(NULLIF(m."collectionType",''),m."type"),m."durationMs",CAST(COALESCE({watched},0) AS BIGINT)
 FROM scoped JOIN "PlaybackHistory" p ON COALESCE(p."userId",'')=scoped."userId" AND p."serverId"=scoped."serverId" AND p."mediaId"=scoped."mediaId"
 JOIN "Media" m ON m."id"=scoped."mediaId"
 WHERE m."durationMs">0{ref_clause}
 GROUP BY scoped."userId",scoped."serverId",m."id",m."serverId",m."parentId",m."jellyfinMediaId",m."title",m."type",m."collectionType",m."libraryName",m."durationMs""#,
        lib_sql = library_name_sql("m", driver),
        watched = watched_seconds_sql("p"),
    );
    let sql = db.bind(&raw_sql);
    let config = completion_settings(&load_completion_rules(db).await?);

    let raw_rows = fetch_completion_rows(db, &sql, &cond.params).await?;
    let mut result = Vec::with_capacity(raw_rows.len());

    for row in raw_rows {
        #[allow(clippy::cast_precision_loss)]
        let percent =
            ((row.watched_seconds as f64) * 100_000.0 / (row.runtime_ms as f64)).clamp(0.0, 100.0);
        let key = library_key_cow(&row.completion_kind);
        let bucket = completion_bucket(percent, &key, &config).to_owned();
        result.push(CompletionEntry {
            user_id: row.user_id,
            server_id: row.server_id,
            media_id: row.media_id,
            jellyfin_id: row.jellyfin_id,
            title: row.title,
            media_type: row.media_type,
            library: row.library,
            bucket,
            watched_seconds: row.watched_seconds,
            runtime_ms: row.runtime_ms,
            percent,
        });
    }

    Ok(result)
}

struct RawCompletionRow {
    user_id: String,
    server_id: String,
    media_id: String,
    jellyfin_id: String,
    title: String,
    media_type: String,
    library: String,
    completion_kind: String,
    runtime_ms: i64,
    watched_seconds: i64,
}

async fn fetch_completion_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<RawCompletionRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query cumulative completion", e))?;
            rows.into_iter()
                .map(|r| {
                    Ok(RawCompletionRow {
                        user_id: r
                            .try_get(0)
                            .map_err(|e| StatsError::sql("scan completion userId", e))?,
                        server_id: r
                            .try_get(1)
                            .map_err(|e| StatsError::sql("scan completion serverId", e))?,
                        media_id: r
                            .try_get(2)
                            .map_err(|e| StatsError::sql("scan completion mediaId", e))?,
                        jellyfin_id: r
                            .try_get(3)
                            .map_err(|e| StatsError::sql("scan completion jellyfinId", e))?,
                        title: r
                            .try_get(4)
                            .map_err(|e| StatsError::sql("scan completion title", e))?,
                        media_type: r
                            .try_get(5)
                            .map_err(|e| StatsError::sql("scan completion type", e))?,
                        library: r
                            .try_get(6)
                            .map_err(|e| StatsError::sql("scan completion library", e))?,
                        completion_kind: r
                            .try_get(7)
                            .map_err(|e| StatsError::sql("scan completion kind", e))?,
                        runtime_ms: r
                            .try_get(8)
                            .map_err(|e| StatsError::sql("scan completion runtimeMs", e))?,
                        watched_seconds: r
                            .try_get(9)
                            .map_err(|e| StatsError::sql("scan completion watched", e))?,
                    })
                })
                .collect()
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query cumulative completion", e))?;
            rows.into_iter()
                .map(|r| {
                    Ok(RawCompletionRow {
                        user_id: r
                            .try_get(0)
                            .map_err(|e| StatsError::sql("scan completion userId", e))?,
                        server_id: r
                            .try_get(1)
                            .map_err(|e| StatsError::sql("scan completion serverId", e))?,
                        media_id: r
                            .try_get(2)
                            .map_err(|e| StatsError::sql("scan completion mediaId", e))?,
                        jellyfin_id: r
                            .try_get(3)
                            .map_err(|e| StatsError::sql("scan completion jellyfinId", e))?,
                        title: r
                            .try_get(4)
                            .map_err(|e| StatsError::sql("scan completion title", e))?,
                        media_type: r
                            .try_get(5)
                            .map_err(|e| StatsError::sql("scan completion type", e))?,
                        library: r
                            .try_get(6)
                            .map_err(|e| StatsError::sql("scan completion library", e))?,
                        completion_kind: r
                            .try_get(7)
                            .map_err(|e| StatsError::sql("scan completion kind", e))?,
                        runtime_ms: r
                            .try_get(8)
                            .map_err(|e| StatsError::sql("scan completion runtimeMs", e))?,
                        watched_seconds: r
                            .try_get(9)
                            .map_err(|e| StatsError::sql("scan completion watched", e))?,
                    })
                })
                .collect()
        }
    }
}
