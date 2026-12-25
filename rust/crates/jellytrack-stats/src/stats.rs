//! Shared statistics DTOs, 30-day predictions, metadata audit, and list parsing.
//!
//! Mirrors Go's `internal/stats/stats.go`.

use chrono::{Duration, Utc};
use jellytrack_db::{Database, format_utc, list_text};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::parity::round_decimals;

/// Backward-compatible summary dashboard DTO.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardResult {
    /// Period duration in days.
    pub period_days: i32,
    /// Total play count.
    pub views: i64,
    /// Total watched duration in milliseconds.
    pub duration_ms: i64,
    /// Total active users.
    pub users: i64,
    /// Total available media items.
    pub media: i64,
    /// Daily activity series.
    pub activity: Vec<serde_json::Value>,
}

/// Top directors, actors, and studios from the media catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepStatsResult {
    /// Top directors with play/item counts.
    pub directors: Vec<CreditStatItem>,
    /// Top actors with play/item counts.
    pub actors: Vec<CreditStatItem>,
    /// Top studios with play/item counts.
    pub studios: Vec<CreditStatItem>,
}

/// Name + count entry for directors, actors, and studios.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditStatItem {
    /// Person or studio name.
    pub name: String,
    /// Occurrence count.
    pub count: i64,
}

/// Activity during a specific day of the week and hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapCell {
    /// Day of week (`0` = Sunday .. `6` = Saturday).
    pub day_of_week: i32,
    /// Alias for frontend compatibility.
    pub day: i32,
    /// Hour of day (`0..=23`).
    pub hour: i32,
    /// Number of views.
    pub views: i64,
    /// Alias for frontend compatibility.
    pub value: i64,
    /// Total watch duration in seconds.
    pub duration: i64,
}

/// 30-day extrapolated watch volume estimates returned by [`get_predictions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PredictionsResult {
    /// Average daily views rounded to 1 decimal.
    pub daily_estimated_views: f64,
    /// Extrapolated weekly views rounded to 1 decimal.
    pub weekly_estimated_views: f64,
    /// Extrapolated monthly views rounded to integer.
    pub monthly_estimated_views: f64,
    /// Average daily watch duration in seconds rounded to integer.
    pub daily_estimated_duration_s: f64,
}

/// Catalog metadata completeness audit returned by [`get_metadata_audit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataAuditResult {
    /// Total available media items.
    pub total_media: i64,
    /// Available video items missing a usable resolution label.
    pub missing_resolution: i64,
    /// Available items missing a positive runtime.
    pub missing_duration: i64,
    /// Available items with an empty genres list.
    pub missing_genres: i64,
}

/// Estimates future watch volume based on the trailing 30-day historical trend.
pub async fn get_predictions(db: &Database) -> StatsResult<PredictionsResult> {
    let since = Utc::now() - Duration::days(30);
    let sql = db.bind(
        r#"SELECT COUNT(*), CAST(COALESCE(SUM("durationWatched"), 0) AS BIGINT) FROM "PlaybackHistory" WHERE "startedAt" >= ?"#,
    );

    let (count_30d, dur_30d): (i64, i64) = match db {
        Database::Sqlite(pool) => {
            let row = sqlx::query(&sql)
                .bind(format_utc(since))
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query 30-day predictions", e))?;
            (row.try_get(0).unwrap_or(0), row.try_get(1).unwrap_or(0))
        }
        Database::Postgres(pool) => {
            let row = sqlx::query(&sql)
                .bind(since)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query 30-day predictions", e))?;
            (row.try_get(0).unwrap_or(0), row.try_get(1).unwrap_or(0))
        }
    };

    #[allow(clippy::cast_precision_loss)]
    let daily_avg_views = count_30d as f64 / 30.0;
    #[allow(clippy::cast_precision_loss)]
    let daily_avg_dur = dur_30d as f64 / 30.0;

    Ok(PredictionsResult {
        daily_estimated_views: round_decimals(daily_avg_views, 1),
        weekly_estimated_views: round_decimals(daily_avg_views * 7.0, 1),
        monthly_estimated_views: round_decimals(daily_avg_views * 30.0, 0),
        daily_estimated_duration_s: round_decimals(daily_avg_dur, 0),
    })
}

/// Identifies available media items missing resolutions, durations, or genres.
pub async fn get_metadata_audit(db: &Database) -> StatsResult<MetadataAuditResult> {
    let driver = db.driver();
    let res_sql = r#"SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND LOWER("type") IN ('movie','episode','video','musicvideo','trailer') AND ("resolution" IS NULL OR TRIM("resolution")='' OR LOWER(TRIM("resolution")) IN ('unknown','undefined','n/a'))"#;
    let dur_sql = r#"SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND ("durationMs" IS NULL OR "durationMs" <= 0)"#;
    let genres_sql = format!(
        r#"SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1 AND {} IN ('[]','{{}}')"#,
        list_text(driver, r#""genres""#)
    );
    let total_sql = r#"SELECT COUNT(*) FROM "Media" WHERE "isAvailable"=1"#;

    let missing_resolution = query_count(db, res_sql).await?;
    let missing_duration = query_count(db, dur_sql).await?;
    let missing_genres = query_count(db, &genres_sql).await?;
    let total_media = query_count(db, total_sql).await?;

    Ok(MetadataAuditResult {
        total_media,
        missing_resolution,
        missing_duration,
        missing_genres,
    })
}

/// Parses a JSON array string (e.g. `["Drama","Sci-Fi"]`) or PostgreSQL text
/// array string (`{Drama,Sci-Fi}`) into a vector of strings.
pub fn parse_list(val: &str) -> Vec<String> {
    if let Ok(list) = serde_json::from_str::<Vec<String>>(val) {
        return list;
    }
    let trimmed = val.trim_matches(|c| c == '{' || c == '}');
    if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split(',').map(str::to_owned).collect()
    }
}

async fn query_count(db: &Database, sql: &str) -> StatsResult<i64> {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(pool)
            .await
            .map_err(|e| StatsError::sql("query metadata audit count", e)),
        Database::Postgres(pool) => sqlx::query_scalar::<_, i64>(sql)
            .fetch_one(pool)
            .await
            .map_err(|e| StatsError::sql("query metadata audit count", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_list_handles_json_and_postgres_array_syntax() {
        assert_eq!(
            parse_list(r#"["Sci-Fi","Action"]"#),
            vec!["Sci-Fi".to_owned(), "Action".to_owned()]
        );
        assert_eq!(
            parse_list("{Drama,Comedy}"),
            vec!["Drama".to_owned(), "Comedy".to_owned()]
        );
        assert_eq!(parse_list("[]"), Vec::<String>::new());
        assert_eq!(parse_list("{}"), Vec::<String>::new());
        assert_eq!(parse_list(""), Vec::<String>::new());
    }

    #[test]
    fn dto_json_field_names_match_go() -> Result<(), serde_json::Error> {
        let pred = PredictionsResult {
            daily_estimated_views: 1.5,
            weekly_estimated_views: 10.5,
            monthly_estimated_views: 45.0,
            daily_estimated_duration_s: 3600.0,
        };
        let pv = serde_json::to_value(&pred)?;
        assert_eq!(pv["dailyEstimatedViews"], 1.5);
        assert_eq!(pv["weeklyEstimatedViews"], 10.5);
        assert_eq!(pv["monthlyEstimatedViews"], 45.0);
        assert_eq!(pv["dailyEstimatedDurationS"], 3600.0);

        let audit = MetadataAuditResult {
            total_media: 4,
            missing_resolution: 1,
            missing_duration: 2,
            missing_genres: 3,
        };
        let av = serde_json::to_value(&audit)?;
        assert_eq!(av["totalMedia"], 4);
        assert_eq!(av["missingResolution"], 1);
        assert_eq!(av["missingDuration"], 2);
        assert_eq!(av["missingGenres"], 3);

        let cell = HeatmapCell {
            day_of_week: 2,
            day: 2,
            hour: 19,
            views: 5,
            value: 5,
            duration: 9000,
        };
        let cv = serde_json::to_value(&cell)?;
        assert_eq!(cv["dayOfWeek"], 2);
        assert_eq!(cv["day"], 2);
        assert_eq!(cv["hour"], 19);
        assert_eq!(cv["views"], 5);
        assert_eq!(cv["value"], 5);
        assert_eq!(cv["duration"], 9000);
        Ok(())
    }
}
