//! Time-range, media-type, server, and library exclusion filters shared by
//! dashboard and analytics queries.

use chrono::{
    DateTime, Days, Duration, DurationRound as _, LocalResult, NaiveDate, NaiveDateTime,
    Offset as _, TimeZone, Utc,
};
use chrono_tz::Tz;
use jellytrack_core::config::{DatabaseDriver, location_name};
use jellytrack_db::format_utc;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use sqlx::sqlite::SqliteArguments;
use sqlx::{Postgres, Sqlite};

use crate::error::{StatsError, StatsResult};

/// Years of daylight saving changes [`local_hour_expr`] knows on SQLite.
const LOCAL_HOUR_YEARS: i64 = 15;

/// Scope and time bounds for dashboard and analytics aggregations.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardFilter {
    /// Preset or custom range: `"24h"`, `"1d"`, `"7d"`, `"30d"`, `"90d"`, `"365d"`, `"1y"`, `"all"`, `"custom"`.
    #[serde(default)]
    pub time_range: String,
    /// Fallback integer number of days when `time_range` is empty.
    #[serde(default)]
    pub days: i32,
    /// Custom start date (`"YYYY-MM-DD"`).
    #[serde(default)]
    pub from: String,
    /// Custom end date (`"YYYY-MM-DD"`), inclusive of the full calendar day.
    #[serde(default)]
    pub to: String,
    /// Media category filter (`"Movie"`, `"Series"`, `"Audio"`, `"Book"`).
    #[serde(default)]
    pub media_type: String,
    /// Restrict results to specific internal server IDs.
    #[serde(default)]
    pub server_ids: Vec<String>,
    /// Additional library names to exclude.
    #[serde(default)]
    pub excluded_libraries: Vec<String>,
    /// Media types/families to exclude.
    #[serde(default)]
    pub excluded_types: Vec<String>,
}

/// Driver-neutral typed SQL parameter produced by filter clause builders.
///
/// Binds timestamps as RFC 3339 Nano strings on SQLite and native `TIMESTAMPTZ`
/// on PostgreSQL so both drivers compare timestamps accurately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SqlParam {
    /// UTF-8 text parameter.
    Text(String),
    /// UTC timestamp parameter.
    Timestamp(DateTime<Utc>),
    /// 64-bit integer parameter.
    Int(i64),
}

/// Resolved time window produced by [`time_bounds`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeBounds {
    /// Inclusive lower bound in the configured display timezone.
    pub start: Option<DateTime<Tz>>,
    /// Exclusive upper bound in the configured display timezone.
    pub end: Option<DateTime<Tz>>,
    /// Period duration in days (`0` for `"all"`).
    pub days: i32,
}

/// Combined SQL WHERE clauses and bound parameters for analytics queries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsConditions {
    /// SQL boolean expressions referencing aliases `p` (`PlaybackHistory`) and `m` (`Media`).
    pub clauses: Vec<String>,
    /// Positional parameters matching `?` placeholders in [`Self::clauses`].
    pub params: Vec<SqlParam>,
    /// Resolved inclusive start timestamp, if bounded.
    pub start: Option<DateTime<Tz>>,
    /// Resolved period length in days.
    pub days: i32,
}

/// Returns the configured display/calendar timezone (`TZ`), falling back to `UTC`.
pub fn configured_timezone() -> Tz {
    location_name().parse::<Tz>().unwrap_or(Tz::UTC)
}

/// Start of the last `days` calendar days, today included; one day is the last 24 hours.
pub fn period_start(days: i32, now: DateTime<Tz>) -> Option<DateTime<Tz>> {
    let tz = now.timezone();
    let earlier = u64::try_from(days).ok()?;
    if earlier > 1 {
        let first = now.date_naive().checked_sub_days(Days::new(earlier - 1))?;
        return local_midnight(tz, first).ok();
    }
    let yesterday = now.date_naive().checked_sub_days(Days::new(1))?;
    Some(resolve_local_datetime(
        tz,
        yesterday.and_time(now.time()),
        now - chrono::Duration::hours(24),
    ))
}

/// Resolves a [`DashboardFilter`] into timezone-aware bounds relative to `now`.
///
/// Days are calendar days in `now`'s timezone, today included, and custom end dates
/// include the entire selected day (`to + 1 day` exclusive).
pub fn time_bounds(filter: &DashboardFilter, now: DateTime<Tz>) -> StatsResult<TimeBounds> {
    let tz = now.timezone();
    let range_name = filter.time_range.trim().to_ascii_lowercase();
    let mut days = if filter.days <= 0 { 30 } else { filter.days };

    match range_name.as_str() {
        "all" => {
            return Ok(TimeBounds {
                start: None,
                end: None,
                days: 0,
            });
        }
        "custom" => {
            let from_date = NaiveDate::parse_from_str(&filter.from, "%Y-%m-%d")
                .map_err(|_| StatsError::InvalidStartDate)?;
            let to_date = NaiveDate::parse_from_str(&filter.to, "%Y-%m-%d")
                .map_err(|_| StatsError::InvalidEndDate)?;
            if to_date < from_date {
                return Err(StatsError::InvalidEndDate);
            }
            let from_dt = local_midnight(tz, from_date)?;
            let next_day = to_date.succ_opt().ok_or(StatsError::InvalidEndDate)?;
            let to_dt = local_midnight(tz, next_day)?;
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let span_days =
                ((to_dt.timestamp() - from_dt.timestamp()) as f64 / 86_400.0).round() as i32;
            return Ok(TimeBounds {
                start: Some(from_dt),
                end: Some(to_dt),
                days: span_days,
            });
        }
        "24h" | "1d" => days = 1,
        "1y" => days = 365,
        "" => {}
        other => {
            let trimmed = other.strip_suffix('d').unwrap_or(other);
            let parsed = trimmed
                .parse::<i32>()
                .map_err(|_| StatsError::InvalidTimeRange(filter.time_range.clone()))?;
            if !(1..=36_500).contains(&parsed) {
                return Err(StatsError::InvalidTimeRange(filter.time_range.clone()));
            }
            days = parsed;
        }
    }

    let from = period_start(days, now)
        .ok_or_else(|| StatsError::InvalidTimeRange(filter.time_range.clone()))?;

    Ok(TimeBounds {
        start: Some(from),
        end: None,
        days,
    })
}

/// Returns the SQL predicate for a single media category filter against `alias`.
pub fn media_type_condition(kind: &str, alias: &str) -> Option<String> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "movie" => Some(format!(r#"{alias}."type" = 'Movie'"#)),
        "series" | "episode" | "season" => Some(format!(
            r#"{alias}."type" IN ('Series','Episode','Season')"#
        )),
        "audio" | "music" | "musicalbum" | "track" => Some(format!(
            r#"{alias}."type" IN ('Audio','Track','MusicAlbum')"#
        )),
        "book" | "audiobook" => Some(format!(r#"{alias}."type" IN ('Book','AudioBook')"#)),
        _ => None,
    }
}

/// Builds SQL clauses and parameters for `excluded_types` and `excluded_libraries`.
pub fn filter_exclusion_conditions(filter: &DashboardFilter) -> (Vec<String>, Vec<SqlParam>) {
    let mut clauses = Vec::new();
    let mut params = Vec::new();
    for kind in &filter.excluded_types {
        if let Some(clause) = media_type_condition(kind, "m") {
            clauses.push(format!("NOT ({clause})"));
        }
    }
    for library in &filter.excluded_libraries {
        clauses.push(r#"(m."libraryName" IS NULL OR m."libraryName"<>?)"#.to_owned());
        params.push(SqlParam::Text(library.clone()));
    }
    (clauses, params)
}

/// Builds shared SQL clauses and parameters for analytics queries relative to `now`.
pub fn analytics_conditions(
    filter: &DashboardFilter,
    now: DateTime<Tz>,
) -> StatsResult<AnalyticsConditions> {
    let bounds = time_bounds(filter, now)?;
    let mut clauses = Vec::new();
    let mut params = Vec::new();

    if let Some(start) = bounds.start {
        clauses.push(r#"p."startedAt" >= ?"#.to_owned());
        params.push(SqlParam::Timestamp(start.with_timezone(&Utc)));
    }
    if let Some(end) = bounds.end {
        clauses.push(r#"p."startedAt" < ?"#.to_owned());
        params.push(SqlParam::Timestamp(end.with_timezone(&Utc)));
    }
    if let Some(clause) = media_type_condition(&filter.media_type, "m") {
        clauses.push(clause);
    }
    let (extra_clauses, extra_params) = filter_exclusion_conditions(filter);
    clauses.extend(extra_clauses);
    params.extend(extra_params);

    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for id in &filter.server_ids {
            params.push(SqlParam::Text(id.clone()));
        }
        clauses.push(format!(r#"p."serverId" IN ({marks})"#));
    }

    Ok(AnalyticsConditions {
        clauses,
        params,
        start: bounds.start,
        days: bounds.days,
    })
}

/// Supplies the same period/media/server clauses to chart drilldowns as their
/// aggregate dataset. Aliases must be `p` (`PlaybackHistory`) and `m` (`Media`).
pub fn playback_conditions(filter: &DashboardFilter) -> StatsResult<(Vec<String>, Vec<SqlParam>)> {
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);
    let cond = analytics_conditions(filter, now)?;
    Ok((cond.clauses, cond.params))
}

/// Binds a slice of [`SqlParam`] values onto a SQLite `sqlx::query::Query`.
pub fn bind_sqlite_query<'q>(
    mut query: Query<'q, Sqlite, SqliteArguments>,
    params: &'q [SqlParam],
) -> Query<'q, Sqlite, SqliteArguments> {
    for param in params {
        match param {
            SqlParam::Text(s) => {
                query = query.bind(s.as_str());
            }
            SqlParam::Timestamp(dt) => {
                query = query.bind(format_utc(*dt));
            }
            SqlParam::Int(value) => {
                query = query.bind(*value);
            }
        }
    }
    query
}

/// Binds a slice of [`SqlParam`] values onto a PostgreSQL `sqlx::query::Query`.
pub fn bind_postgres_query<'q>(
    mut query: Query<'q, Postgres, PgArguments>,
    params: &'q [SqlParam],
) -> Query<'q, Postgres, PgArguments> {
    for param in params {
        match param {
            SqlParam::Text(s) => {
                query = query.bind(s.as_str());
            }
            SqlParam::Timestamp(dt) => {
                query = query.bind(*dt);
            }
            SqlParam::Int(value) => {
                query = query.bind(*value);
            }
        }
    }
    query
}

/// SQL giving the hour (0-23) of a UTC timestamp column in the calendar timezone.
///
/// SQLite knows no timezone, so the daylight saving changes of the last
/// [`LOCAL_HOUR_YEARS`] years become the branches of a `CASE`.
pub fn local_hour_expr(driver: DatabaseDriver, column: &str, now: DateTime<Tz>) -> String {
    let tz = now.timezone();
    if driver == DatabaseDriver::Postgres {
        return format!("EXTRACT(HOUR FROM timezone('{}', {column}))", tz.name());
    }
    let hour =
        |offset: i32| format!("CAST(strftime('%H', {column}, '{offset:+} seconds') AS INTEGER)");
    let offset_at = |at: DateTime<Utc>| at.with_timezone(&tz).offset().fix().local_minus_utc();
    let mut at = (now - Duration::days(LOCAL_HOUR_YEARS * 366)).to_utc();
    let mut offset = offset_at(at);
    let first = hour(offset);
    let mut branches = Vec::new();
    while at < now {
        let next = at + Duration::days(1);
        if offset_at(next) != offset {
            let mut change = at;
            while offset_at(change) == offset {
                change += Duration::minutes(30);
            }
            // Changes happen on a round half hour; the scan may start in between.
            let change = change
                .duration_trunc(Duration::minutes(30))
                .unwrap_or(change);
            offset = offset_at(next);
            branches.push(format!(
                "WHEN {column} >= '{}' THEN {}",
                format_utc(change),
                hour(offset)
            ));
        }
        at = next;
    }
    if branches.is_empty() {
        return first;
    }
    branches.reverse();
    format!("(CASE {} ELSE {first} END)", branches.join(" "))
}

/// First instant of a calendar day in `tz`.
pub fn local_midnight(tz: Tz, date: NaiveDate) -> StatsResult<DateTime<Tz>> {
    let naive = date
        .and_hms_opt(0, 0, 0)
        .ok_or(StatsError::InvalidStartDate)?;
    Ok(resolve_local_datetime(
        tz,
        naive,
        naive.and_utc().with_timezone(&tz),
    ))
}

fn resolve_local_datetime(tz: Tz, naive: NaiveDateTime, fallback: DateTime<Tz>) -> DateTime<Tz> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt,
        LocalResult::Ambiguous(earliest, _) => earliest,
        LocalResult::None => {
            // Spring-forward DST gap: advance by 1 hour to land on the first valid local instant.
            let shifted = naive + Duration::hours(1);
            match tz.from_local_datetime(&shifted) {
                LocalResult::Single(dt) => dt,
                LocalResult::Ambiguous(earliest, _) => earliest,
                LocalResult::None => fallback,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_bounds_handles_presets_custom_and_validation() -> StatsResult<()> {
        let now = Tz::UTC
            .with_ymd_and_hms(2026, 6, 15, 14, 30, 0)
            .single()
            .ok_or(StatsError::InvalidStartDate)?;

        let all = time_bounds(
            &DashboardFilter {
                time_range: "all".to_owned(),
                ..Default::default()
            },
            now,
        )?;
        assert!(all.start.is_none());
        assert!(all.end.is_none());
        assert_eq!(all.days, 0);

        let custom = time_bounds(
            &DashboardFilter {
                time_range: "custom".to_owned(),
                from: "2026-01-02".to_owned(),
                to: "2026-01-02".to_owned(),
                ..Default::default()
            },
            now,
        )?;
        assert_eq!(custom.days, 1);
        assert_eq!(
            custom.start.map(|d| d.with_timezone(&Utc)),
            Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).single()
        );
        assert_eq!(
            custom.end.map(|d| d.with_timezone(&Utc)),
            Utc.with_ymd_and_hms(2026, 1, 3, 0, 0, 0).single()
        );

        let one_day = time_bounds(
            &DashboardFilter {
                time_range: "1d".to_owned(),
                ..Default::default()
            },
            now,
        )?;
        assert_eq!(one_day.days, 1);
        assert_eq!(
            one_day.start.map(|d| d.with_timezone(&Utc)),
            Utc.with_ymd_and_hms(2026, 6, 14, 14, 30, 0).single()
        );

        let seven_days = time_bounds(
            &DashboardFilter {
                time_range: "7d".to_owned(),
                ..Default::default()
            },
            now,
        )?;
        assert_eq!(seven_days.days, 7);
        assert_eq!(
            seven_days.start.map(|d| d.with_timezone(&Utc)),
            Utc.with_ymd_and_hms(2026, 6, 9, 0, 0, 0).single()
        );

        assert!(matches!(
            time_bounds(
                &DashboardFilter {
                    time_range: "bogus".to_owned(),
                    ..Default::default()
                },
                now
            ),
            Err(StatsError::InvalidTimeRange(_))
        ));
        assert!(matches!(
            time_bounds(
                &DashboardFilter {
                    time_range: "custom".to_owned(),
                    from: "2026-01-05".to_owned(),
                    to: "2026-01-02".to_owned(),
                    ..Default::default()
                },
                now
            ),
            Err(StatsError::InvalidEndDate)
        ));
        Ok(())
    }

    #[test]
    fn media_type_condition_matches_all_families() {
        assert_eq!(
            media_type_condition("Movie", "m").as_deref(),
            Some(r#"m."type" = 'Movie'"#)
        );
        assert_eq!(
            media_type_condition("Series", "m").as_deref(),
            Some(r#"m."type" IN ('Series','Episode','Season')"#)
        );
        assert_eq!(
            media_type_condition("Music", "m").as_deref(),
            Some(r#"m."type" IN ('Audio','Track','MusicAlbum')"#)
        );
        assert_eq!(
            media_type_condition("AudioBook", "m").as_deref(),
            Some(r#"m."type" IN ('Book','AudioBook')"#)
        );
        assert!(media_type_condition("", "m").is_none());
    }
}
