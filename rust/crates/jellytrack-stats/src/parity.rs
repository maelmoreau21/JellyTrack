//! SQLite/PostgreSQL parity helpers, cumulative completion calculations, and
//! telemetry normalization.
//!
//! Mirrors Go's `internal/stats/parity.go`.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, parse_time};
use jellytrack_jellyfin::media::{excluded_libraries_clause, library_name_sql};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone,
};
use crate::history::zapping_clause;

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
/// resumed sessions for the same user, server, and media.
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
    /// Cumulative watched duration in seconds.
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

/// Normalizes a media type or library key to its canonical completion rule key.
pub fn library_key(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "movie" | "movies" | "film" | "films" => "movies".to_owned(),
        "series" | "season" | "episode" | "tv" | "tvshows" | "shows" => "tvshows".to_owned(),
        "audio" | "track" | "musicalbum" | "music" | "albums" => "music".to_owned(),
        "book" | "audiobook" | "books" => "books".to_owned(),
        _ => normalized,
    }
}

fn completion_thresholds(key: &str, config: &CompletionSettings) -> (f64, f64, f64, bool) {
    let (mut completed, mut partial, mut abandoned, mut enabled) = if key == "music" {
        (60.0_f64, 30.0_f64, 12.0_f64, true)
    } else {
        (80.0_f64, 20.0_f64, 10.0_f64, true)
    };

    let mut rule = if KNOWN_LIBRARY_KEYS.contains(&key) {
        CompletionRule::default()
    } else {
        config.default.clone()
    };

    if let Some(configured) = config.libraries.get(key) {
        rule = configured.clone();
    }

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

    let config: CompletionSettings = if rules_json.is_empty() {
        CompletionSettings::default()
    } else {
        serde_json::from_str(rules_json)?
    };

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

    let measured =
        format!(r#"SUM(cp."durationWatched") * 100000.0 / NULLIF({media}."durationMs",0)"#);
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
 {lib_sql},COALESCE(NULLIF(m."collectionType",''),m."type"),m."durationMs",CAST(COALESCE(SUM(p."durationWatched"),0) AS BIGINT)
 FROM scoped JOIN "PlaybackHistory" p ON COALESCE(p."userId",'')=scoped."userId" AND p."serverId"=scoped."serverId" AND p."mediaId"=scoped."mediaId"
 JOIN "Media" m ON m."id"=scoped."mediaId"
 WHERE m."durationMs">0{ref_clause}
 GROUP BY scoped."userId",scoped."serverId",m."id",m."serverId",m."parentId",m."jellyfinMediaId",m."title",m."type",m."collectionType",m."libraryName",m."durationMs""#,
        lib_sql = library_name_sql("m", driver),
    );
    let sql = db.bind(&raw_sql);
    let config = CompletionSettings::default();

    let raw_rows = fetch_completion_rows(db, &sql, &cond.params).await?;
    let mut result = Vec::with_capacity(raw_rows.len());

    for row in raw_rows {
        #[allow(clippy::cast_precision_loss)]
        let percent =
            ((row.watched_seconds as f64) * 100_000.0 / (row.runtime_ms as f64)).clamp(0.0, 100.0);
        let mut bucket =
            completion_bucket(percent, &library_key(&row.completion_kind), &config).to_owned();
        let rule_key = library_key(&row.library);
        if let Some(configured) = config.libraries.get(&rule_key) {
            let mut single_cfg = CompletionSettings::default();
            single_cfg
                .libraries
                .insert(rule_key.clone(), configured.clone());
            completion_bucket(percent, &rule_key, &single_cfg).clone_into(&mut bucket);
        }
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
    params: &[crate::filter::SqlParam],
) -> StatsResult<Vec<RawCompletionRow>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sql), params)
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
            let rows = bind_postgres_query(sqlx::query(sql), params)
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

/// Normalizes a primary language tag to a 2-letter uppercase ISO-like code
/// (e.g. `"fre"` -> `"FR"`, `"en-US"` -> `"EN"`), returning `""` for unknown or
/// invalid tokens.
pub fn normalize_language_tag(value: &str) -> String {
    let stripped = strip_parenthesized(value);
    let replaced = stripped.replace(['\\', ',', ';'], "/");
    let first_part = replaced.split('/').next().unwrap_or("");
    let normalized = first_part.trim().to_ascii_lowercase().replace('_', "-");
    if invalid_telemetry_token(&normalized) {
        return String::new();
    }
    if let Some(two_letter) = match_two_letter_language(&normalized) {
        return two_letter;
    }
    let Some(first_token) = normalized.split_whitespace().next() else {
        return String::new();
    };
    if invalid_telemetry_token(first_token) {
        return String::new();
    }
    if let Some(code) = quick_language_code(first_token) {
        return code.to_owned();
    }
    let letters: String = first_token
        .chars()
        .filter(char::is_ascii_lowercase)
        .collect();
    if letters.len() >= 2 {
        return letters[..2].to_ascii_uppercase();
    }
    String::new()
}

/// Returns `true` for placeholder or disabled telemetry tokens.
pub fn invalid_telemetry_token(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "none"
            | "off"
            | "disabled"
            | "unknown"
            | "unk"
            | "und"
            | "undefined"
            | "null"
            | "n/a"
            | "na"
            | "-"
    )
}

/// Reports whether `kind` is a visual media type that carries resolution and
/// subtitle telemetry (excludes audio/music/books/unknown).
pub fn visual_telemetry(kind: &str) -> bool {
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "movie" | "episode" | "series" | "season" | "video" | "musicvideo" | "trailer"
    )
}

/// Returns a driver-aware timestamp comparison predicate for mixed SQLite/ISO
/// date strings (`datetime(col) <op> datetime(?)` on SQLite, `col <op> ?` on PostgreSQL).
pub fn date_comparison_clause(driver: DatabaseDriver, column: &str, op: &str) -> String {
    match driver {
        DatabaseDriver::Sqlite => format!("datetime({column}) {op} datetime(?)"),
        DatabaseDriver::Postgres => format!("{column} {op} ?"),
    }
}

/// Returns the portable SQL prefix expression for UTC hour/minute bucketing
/// (`substr(CAST(<column> AS TEXT), 1, <precision>)`).
pub fn heatmap_bucket_expr(column: &str, precision: usize) -> String {
    format!("substr(CAST({column} AS TEXT), 1, {precision})")
}

/// Rounds `val` to `decimals` decimal places using round-half-away-from-zero
/// (matching Go's `math.Round`).
pub fn round_decimals(val: f64, decimals: u32) -> f64 {
    let factor = 10_f64.powi(i32::try_from(decimals).unwrap_or(0));
    (val * factor).round() / factor
}

/// Parses a database timestamp text representation into UTC.
pub fn parse_db_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    parse_time(raw).ok()
}

fn strip_parenthesized(input: &str) -> String {
    input
        .split('\n')
        .map(|line| {
            if let (Some(open), Some(close)) = (line.find('('), line.rfind(')'))
                && close > open
            {
                let mut out = String::with_capacity(line.len() - (close - open + 1));
                out.push_str(&line[..open]);
                out.push_str(&line[close + 1..]);
                out
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn match_two_letter_language(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let is_two_lower = |slice: &[u8]| slice.len() == 2 && slice.iter().all(u8::is_ascii_lowercase);
    if bytes.len() == 2 && is_two_lower(bytes) {
        return Some(value.to_ascii_uppercase());
    }
    if bytes.len() == 5
        && bytes[2] == b'-'
        && is_two_lower(&bytes[..2])
        && is_two_lower(&bytes[3..])
    {
        return Some(value[..2].to_ascii_uppercase());
    }
    None
}

fn quick_language_code(token: &str) -> Option<&'static str> {
    match token {
        "fre" | "fra" | "french" => Some("FR"),
        "eng" | "english" => Some("EN"),
        "spa" | "spanish" => Some("ES"),
        "por" | "portuguese" => Some("PT"),
        "deu" | "ger" | "german" => Some("DE"),
        "ita" | "italian" => Some("IT"),
        "nld" | "dutch" => Some("NL"),
        "zho" | "chi" | "chinese" => Some("ZH"),
        "jpn" | "japanese" => Some("JA"),
        "kor" | "korean" => Some("KO"),
        "rus" | "russian" => Some("RU"),
        "pol" | "polish" => Some("PL"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_telemetry_excludes_every_non_video_music_type() {
        for kind in [
            "Audio",
            "Track",
            "MusicTrack",
            "MusicAlbum",
            "Music",
            "Song",
            "AudioBook",
            "Book",
            "Unknown",
            "",
        ] {
            assert!(!visual_telemetry(kind), "non-video counted: {kind:?}");
        }
        for kind in ["Movie", "Episode", "Video", "MusicVideo"] {
            assert!(visual_telemetry(kind), "video excluded: {kind:?}");
        }
    }

    #[test]
    fn language_tag_normalization_matches_go() {
        assert_eq!(normalize_language_tag("fre"), "FR");
        assert_eq!(normalize_language_tag("fra (Forced)"), "FR");
        assert_eq!(normalize_language_tag("en_US"), "EN");
        assert_eq!(normalize_language_tag("pt-BR / eng"), "PT");
        assert_eq!(normalize_language_tag("Japanese"), "JA");
        assert_eq!(normalize_language_tag("und"), "");
        assert_eq!(normalize_language_tag("none"), "");
        assert_eq!(normalize_language_tag(""), "");
    }

    #[test]
    fn completion_filter_clause_validates_aliases_and_buckets() -> StatsResult<()> {
        let clause = completion_filter_clause("p", "m", "finished", "", false)?;
        assert!(clause.contains("='completed'"));
        assert!(clause.contains(r#"m."durationMs">0"#));

        let with_zapping = completion_filter_clause("p", "m", "almost", "", true)?;
        assert!(with_zapping.contains("='partial'"));
        assert!(with_zapping.contains(r#"cp."durationWatched" >= 60"#));

        assert!(matches!(
            completion_filter_clause("p; DROP TABLE", "m", "completed", "", false),
            Err(StatsError::InvalidSqlAlias(_))
        ));
        assert!(matches!(
            completion_filter_clause("p", "m", "invalid", "", false),
            Err(StatsError::InvalidCompletionBucket(_))
        ));
        Ok(())
    }

    #[test]
    fn date_comparison_and_heatmap_expr_parity() {
        assert_eq!(
            date_comparison_clause(DatabaseDriver::Sqlite, r#"p."startedAt""#, ">="),
            r#"datetime(p."startedAt") >= datetime(?)"#
        );
        assert_eq!(
            date_comparison_clause(DatabaseDriver::Postgres, r#"p."startedAt""#, ">="),
            r#"p."startedAt" >= ?"#
        );
        assert_eq!(
            heatmap_bucket_expr(r#"p."startedAt""#, 13),
            r#"substr(CAST(p."startedAt" AS TEXT), 1, 13)"#
        );
    }
}
