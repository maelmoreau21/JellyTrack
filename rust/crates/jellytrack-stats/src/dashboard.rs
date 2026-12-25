//! Comprehensive dashboard KPIs, trends, concurrency timeline, client families,
//! top users, and yearly contribution heatmaps.
//!
//! Mirrors Go's `internal/stats/dashboard.go`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use chrono::{DateTime, Datelike, Days, NaiveDateTime, Timelike, Utc};
use chrono_tz::Tz;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, parse_time};
use jellytrack_jellyfin::media::excluded_libraries_clause;
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, SqlParam, analytics_conditions, bind_postgres_query, bind_sqlite_query,
    configured_timezone, filter_exclusion_conditions, media_type_condition, time_bounds,
};
use crate::history::zapping_clause;
use crate::parity::{
    date_comparison_clause, get_cumulative_completion_with_zapping, heatmap_bucket_expr,
    round_decimals,
};

/// Key-value pair for dashboard and analytics charts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardNamedValue {
    /// Category or bucket label.
    pub name: String,
    /// Numeric value.
    pub value: f64,
}

/// Activity count in a single hour of day (`"00:00"` .. `"23:00"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardHourlyPoint {
    /// Formatted hour label.
    pub hour: String,
    /// Number of plays.
    pub count: i64,
}

/// Activity count for one day of the week (`"Dim"` .. `"Sam"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardDayPoint {
    /// Short localized day label.
    pub day: String,
    /// Day index (`0` = Sunday .. `6` = Saturday).
    pub day_index: i32,
    /// Number of plays.
    pub count: i64,
}

/// Volume (hours) and play counts per media family over time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTrendPoint {
    /// Bucket label (`"HH:00"`, `"DD/MM"`, or `"MM/YYYY"`).
    pub time: String,
    /// Movie hours watched.
    pub movie_volume: f64,
    /// Series hours watched.
    pub series_volume: f64,
    /// Music hours watched.
    pub music_volume: f64,
    /// Books hours watched.
    pub books_volume: f64,
    /// Total plays across all families.
    pub total_views: i64,
    /// Movie play count.
    pub movie_plays: i64,
    /// Distinct series played in this bucket.
    pub series_plays: i64,
    /// Music play count.
    pub music_plays: i64,
    /// Books play count.
    pub books_plays: i64,
}

/// Concurrent stream peak for a single time bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardServerLoad {
    /// Bucket label matching [`DashboardTrendPoint::time`].
    pub time: String,
    /// Peak concurrent streams observed in this bucket.
    pub peak_streams: i32,
}

/// High-activity user ranked by total watch hours.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTopUser {
    /// Internal user ID.
    pub id: String,
    /// Jellyfin user ID.
    pub jellyfin_user_id: String,
    /// Username.
    pub username: String,
    /// Hours watched (rounded to 1 decimal).
    pub hours: f64,
}

/// Watch hours aggregated by calendar month (`"YYYY_M"`, 0-indexed month).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardMonthlyPoint {
    /// Month key (e.g. `"2026_0"` for January 2026).
    pub month: String,
    /// Hours watched (rounded to 1 decimal).
    pub hours: f64,
}

/// Play count aggregated by client device family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardClientCat {
    /// Ecosystem family (`"TV"`, `"Web"`, `"Mobile"`, `"Desktop"`, `"Autre"`).
    pub category: String,
    /// Play count.
    pub count: i64,
}

/// Backward-compatible daily activity item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardActivityPoint {
    /// Time bucket label.
    pub day: String,
    /// Views recorded in that bucket.
    pub views: i64,
}

/// Single day cell in a GitHub-style contribution heatmap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapDayPoint {
    /// Calendar date (`"YYYY-MM-DD"`).
    pub date: String,
    /// Play count on that day.
    pub count: i64,
    /// Intensity level (`0..=4`).
    pub level: i32,
}

/// Yearly contribution heatmaps grouped by media family plus `"_total"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardYearlyHeatmap {
    /// Per-category day points (`"_total"`, `"Movie"`, `"Series"`, `"Audio"`, `"Book"`, ...).
    pub data_by_type: BTreeMap<String, Vec<HeatmapDayPoint>>,
    /// Distinct years present in descending order.
    pub available_years: Vec<i32>,
    /// Distinct library media families in ascending order.
    pub library_types: Vec<String>,
}

/// Media type breakdown stats for the selected period.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardBreakdown {
    /// Movie play count.
    pub movie_views: i64,
    /// Movie hours watched.
    pub movie_hours: f64,
    /// Series/episode play count.
    pub series_views: i64,
    /// Series/episode hours watched.
    pub series_hours: f64,
    /// Music play count.
    pub music_views: i64,
    /// Music hours watched.
    pub music_hours: f64,
    /// Book play count.
    pub books_views: i64,
    /// Book hours watched.
    pub books_hours: f64,
}

/// Comprehensive dashboard dataset matching Go's `FullDashboardResult`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FullDashboardResult {
    /// Period duration in days.
    pub period_days: i32,
    /// Total play count (backward-compatible alias).
    pub views: i64,
    /// Total watched duration in milliseconds.
    pub duration_ms: i64,
    /// Total active users (backward-compatible alias).
    pub users: i64,
    /// Total available media items matching scope.
    pub media: i64,
    /// Active trend buckets (backward-compatible).
    pub activity: Vec<DashboardActivityPoint>,

    /// Total active users in scope.
    pub total_users: i64,
    /// Total hours watched in current period.
    pub hours_watched: f64,
    /// Percentage growth vs previous period.
    pub hours_growth: f64,
    /// Total hours watched in previous period.
    pub previous_hours_watched: f64,
    /// DirectPlay percentage (`0..=100`, defaults to `100` when zero plays).
    pub direct_play_percent: i32,
    /// Peak concurrent streams in period.
    pub peak_concurrent_streams: i32,
    /// Total plays in current period.
    pub total_plays: i64,
    /// Play count percentage growth vs previous period.
    pub plays_growth: f64,
    /// Total plays in previous period.
    pub previous_plays: i64,
    /// Distinct active users in current period.
    pub current_active_users: i32,
    /// Active user percentage growth vs previous period.
    pub active_users_growth: f64,
    /// Distinct active users in previous period.
    pub previous_active_users: i32,
    /// Plays recorded today (configured timezone).
    pub today_plays: i64,
    /// Hours watched today formatted with 1 decimal (e.g. `"1.0"`).
    pub today_hours: String,
    /// Distinct active users today.
    pub today_active_users: i64,
    /// Breakdown by media family.
    pub breakdown: DashboardBreakdown,
    /// Chronological trend buckets.
    pub trend_data: Vec<DashboardTrendPoint>,
    /// Media family watch-hours pie dataset.
    pub category_pie_data: Vec<DashboardNamedValue>,
    /// 24-hour distribution.
    pub hourly_chart_data: Vec<DashboardHourlyPoint>,
    /// 7-day weekday distribution.
    pub day_of_week_chart_data: Vec<DashboardDayPoint>,
    /// Top 8 client applications by play count.
    pub platform_chart_data: Vec<DashboardNamedValue>,
    /// Optional server activity populated by API handlers.
    pub server_activity: Vec<serde_json::Value>,
    /// Concurrent peak stream count per trend bucket.
    pub server_load_data: Vec<DashboardServerLoad>,
    /// Top 5 users by hours watched.
    pub top_users: Vec<DashboardTopUser>,
    /// Monthly watch totals.
    pub monthly_watch_data: Vec<DashboardMonthlyPoint>,
    /// Completion distribution (`completed`, `partial`, `abandoned`).
    pub completion_data: Vec<DashboardNamedValue>,
    /// Client ecosystem family counts.
    pub client_category_data: Vec<DashboardClientCat>,
    /// Yearly contribution heatmaps.
    pub yearly_heatmap: DashboardYearlyHeatmap,
}

/// Categorizes client application strings into ecosystem families.
pub fn categorize_client(client_name: &str) -> &'static str {
    let lower = client_name.to_ascii_lowercase();
    if lower.contains("feishin") {
        return "Desktop";
    }
    if lower.contains("finamp") {
        return "Mobile";
    }
    if lower.contains("tv")
        || lower.contains("androidtv")
        || lower.contains("firestick")
        || lower.contains("roku")
        || lower.contains("chromecast")
        || lower.contains("apple tv")
        || lower.contains("kodi")
        || lower.contains("swiftfin")
        || lower.contains("infuse")
    {
        return "TV";
    }
    if lower.contains("web")
        || lower.contains("jellyfin web")
        || lower.contains("browser")
        || lower.contains("chrome")
        || lower.contains("firefox")
        || lower.contains("safari")
        || lower.contains("edge")
    {
        return "Web";
    }
    if lower.contains("mobile")
        || lower.contains("android")
        || lower.contains("ios")
        || lower.contains("iphone")
        || lower.contains("ipad")
        || lower.contains("findroid")
    {
        return "Mobile";
    }
    if lower.contains("desktop")
        || lower.contains("jellyfin media player")
        || lower.contains("mpv")
        || lower.contains("vlc")
        || lower.contains("windows")
        || lower.contains("macos")
        || lower.contains("linux")
    {
        return "Desktop";
    }
    "Autre"
}

/// Normalizes raw video resolution labels into standard display buckets.
pub fn normalize_resolution(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Unknown".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "directplay" | "transcode" | "remux" | "unknown"
    ) {
        return "Unknown".to_owned();
    }
    if lower.contains("4k")
        || lower.contains("2160")
        || lower.contains("3840")
        || lower.contains("uhd")
    {
        return "4K".to_owned();
    }
    if lower.contains("1080p") || lower.contains("1080") || lower.contains("fhd") {
        return "1080p".to_owned();
    }
    if lower.contains("1440p") || lower.contains("2560x1440") || lower.contains("2k") {
        return "1440p".to_owned();
    }
    if lower.contains("720p") || lower.contains("720") || lower.contains("hd") {
        return "720p".to_owned();
    }
    if lower.contains("480p") || lower.contains("480") || lower.contains("sd") {
        return "SD".to_owned();
    }
    trimmed.to_owned()
}

struct PlaybackRawRow {
    started_at: DateTime<Tz>,
    duration_watched: i64,
    play_method: String,
    client_name: String,
    user_id: String,
    username: String,
    jellyfin_user_id: String,
    media_type: String,
    parent_id: String,
}

#[derive(Default)]
struct UserAgg {
    username: String,
    jellyfin_user_id: String,
    sec: i64,
}

struct AggregatedPlayback {
    total_plays: i64,
    total_duration_sec: i64,
    direct_play_count: i64,
    current_active_users: i32,
    movie_views: i64,
    series_views: i64,
    music_views: i64,
    books_views: i64,
    movie_sec: i64,
    series_sec: i64,
    music_sec: i64,
    books_sec: i64,
    trend_map: HashMap<String, DashboardTrendPoint>,
    trend_keys: Vec<String>,
    hourly_map: [i64; 24],
    day_of_week_map: [i64; 7],
    platform_map: HashMap<String, i64>,
    client_cat_map: HashMap<&'static str, i64>,
    monthly_watch_map: HashMap<String, f64>,
    user_duration_map: HashMap<String, UserAgg>,
    events: Vec<i64>,
}

struct GrowthMetrics {
    previous_hours_watched: f64,
    plays_growth: f64,
    hours_growth: f64,
    active_users_growth: f64,
}

fn compute_growth_metrics(
    total_plays: i64,
    hours_watched: f64,
    current_active_users: i32,
    previous_plays: i64,
    previous_duration_sec: i64,
    previous_active_users: i64,
) -> GrowthMetrics {
    #[allow(clippy::cast_precision_loss)]
    let previous_hours_watched = round_decimals(previous_duration_sec as f64 / 3600.0, 1);
    #[allow(clippy::cast_precision_loss)]
    let plays_growth = if previous_plays > 0 {
        round_decimals(
            ((total_plays - previous_plays) as f64 / previous_plays as f64) * 100.0,
            1,
        )
    } else {
        0.0
    };
    let hours_growth = if previous_hours_watched > 0.0 {
        round_decimals(
            ((hours_watched - previous_hours_watched) / previous_hours_watched) * 100.0,
            1,
        )
    } else {
        0.0
    };
    #[allow(clippy::cast_precision_loss)]
    let active_users_growth = if previous_active_users > 0 {
        round_decimals(
            ((i64::from(current_active_users) - previous_active_users) as f64
                / previous_active_users as f64)
                * 100.0,
            1,
        )
    } else {
        0.0
    };
    GrowthMetrics {
        previous_hours_watched,
        plays_growth,
        hours_growth,
        active_users_growth,
    }
}

/// Aggregates all KPIs, charts, concurrency peaks, and yearly heatmaps for the
/// JellyTrack dashboard.
pub async fn get_full_dashboard(
    db: &Database,
    filter: &DashboardFilter,
) -> StatsResult<FullDashboardResult> {
    let driver = db.driver();
    let tz = configured_timezone();
    let now = Utc::now().with_timezone(&tz);

    let mut effective_filter = filter.clone();
    let time_range = effective_filter.time_range.trim().to_ascii_lowercase();
    if effective_filter.days <= 0 {
        effective_filter.days = 7;
    }

    let bounds = time_bounds(&effective_filter, now)?;
    let (previous_bounds, days_count) = if let Some(current_start) = bounds.start {
        let period_end = bounds.end.unwrap_or(now);
        let span = period_end.signed_duration_since(current_start);
        (Some((current_start - span, current_start)), bounds.days)
    } else {
        (None, 365)
    };

    let excluded_lib_clause = excluded_libraries_clause(driver, "m");
    let (extra_clauses, extra_params) = filter_exclusion_conditions(&effective_filter);

    let (total_users, total_media) = query_dashboard_totals(
        db,
        &effective_filter,
        &excluded_lib_clause,
        &extra_clauses,
        &extra_params,
    )
    .await?;

    let history_rows = fetch_dashboard_history(
        db,
        &effective_filter,
        bounds.start,
        bounds.end,
        &excluded_lib_clause,
        &extra_clauses,
        &extra_params,
        tz,
    )
    .await?;

    let mut agg = aggregate_playback_rows(&history_rows, &time_range, days_count, bounds.start);

    #[allow(clippy::cast_precision_loss)]
    let hours_watched = round_decimals(agg.total_duration_sec as f64 / 3600.0, 1);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let direct_play_percent = if agg.total_plays > 0 {
        ((agg.direct_play_count as f64 / agg.total_plays as f64) * 100.0) as i32
    } else {
        100
    };

    let (previous_plays, previous_duration_sec, previous_active_users) =
        if let Some((prev_start, prev_end)) = previous_bounds {
            query_previous_period(
                db,
                &effective_filter,
                prev_start,
                prev_end,
                &excluded_lib_clause,
                &extra_clauses,
                &extra_params,
            )
            .await?
        } else {
            (0, 0, 0)
        };
    let growth = compute_growth_metrics(
        agg.total_plays,
        hours_watched,
        agg.current_active_users,
        previous_plays,
        previous_duration_sec,
        previous_active_users,
    );

    let (today_plays, today_duration_sec, today_active_users) =
        query_today_stats(db, &effective_filter, now, &excluded_lib_clause).await?;
    #[allow(clippy::cast_precision_loss)]
    let today_hours = format!("{:.1}", today_duration_sec as f64 / 3600.0);

    let (peak_concurrent_streams, server_load_map) =
        compute_concurrency_timeline(&mut agg.events, tz, &time_range, days_count);
    let completions = get_cumulative_completion_with_zapping(db, &effective_filter, true).await?;
    let yearly_heatmap =
        query_yearly_heatmap(db, &effective_filter, now, &excluded_lib_clause).await?;

    Ok(assemble_dashboard_result(DashboardAssembly {
        days_count,
        total_users,
        total_media,
        hours_watched,
        direct_play_percent,
        peak_concurrent_streams,
        previous_plays,
        previous_active_users,
        today_plays,
        today_hours,
        today_active_users,
        growth,
        agg,
        server_load_map,
        completions,
        yearly_heatmap,
    }))
}

struct DashboardAssembly {
    days_count: i32,
    total_users: i64,
    total_media: i64,
    hours_watched: f64,
    direct_play_percent: i32,
    peak_concurrent_streams: i32,
    previous_plays: i64,
    previous_active_users: i64,
    today_plays: i64,
    today_hours: String,
    today_active_users: i64,
    growth: GrowthMetrics,
    agg: AggregatedPlayback,
    server_load_map: HashMap<String, i32>,
    completions: Vec<crate::parity::CompletionEntry>,
    yearly_heatmap: DashboardYearlyHeatmap,
}

fn assemble_dashboard_result(ctx: DashboardAssembly) -> FullDashboardResult {
    let (completed_count, partial_count, abandoned_count) =
        count_completion_buckets(&ctx.completions);
    let (trend_data, server_load_data, activity) = finalize_trend_datasets(
        &ctx.agg.trend_keys,
        &ctx.agg.trend_map,
        &ctx.server_load_map,
    );
    let (breakdown, category_pie_data) = build_breakdown_and_pie(&ctx.agg);

    FullDashboardResult {
        period_days: ctx.days_count,
        views: ctx.agg.total_plays,
        duration_ms: ctx.agg.total_duration_sec * 1000,
        users: ctx.total_users,
        media: ctx.total_media,
        activity,
        total_users: ctx.total_users,
        hours_watched: ctx.hours_watched,
        hours_growth: ctx.growth.hours_growth,
        previous_hours_watched: ctx.growth.previous_hours_watched,
        direct_play_percent: ctx.direct_play_percent,
        peak_concurrent_streams: ctx.peak_concurrent_streams,
        total_plays: ctx.agg.total_plays,
        plays_growth: ctx.growth.plays_growth,
        previous_plays: ctx.previous_plays,
        current_active_users: ctx.agg.current_active_users,
        active_users_growth: ctx.growth.active_users_growth,
        previous_active_users: i32::try_from(ctx.previous_active_users).unwrap_or(i32::MAX),
        today_plays: ctx.today_plays,
        today_hours: ctx.today_hours,
        today_active_users: ctx.today_active_users,
        breakdown,
        trend_data,
        category_pie_data,
        hourly_chart_data: build_hourly_chart(&ctx.agg.hourly_map),
        day_of_week_chart_data: build_day_of_week_chart(&ctx.agg.day_of_week_map),
        platform_chart_data: build_platform_chart(&ctx.agg.platform_map),
        server_activity: Vec::new(),
        server_load_data,
        top_users: build_top_users(&ctx.agg.user_duration_map),
        monthly_watch_data: build_monthly_watch_chart(&ctx.agg.monthly_watch_map),
        completion_data: build_completion_chart(completed_count, partial_count, abandoned_count),
        client_category_data: build_client_category_chart(&ctx.agg.client_cat_map),
        yearly_heatmap: ctx.yearly_heatmap,
    }
}

fn count_completion_buckets(completions: &[crate::parity::CompletionEntry]) -> (i64, i64, i64) {
    let (mut completed, mut partial, mut abandoned) = (0_i64, 0_i64, 0_i64);
    for entry in completions {
        match entry.bucket.as_str() {
            "completed" => completed += 1,
            "partial" => partial += 1,
            "abandoned" => abandoned += 1,
            _ => {}
        }
    }
    (completed, partial, abandoned)
}

fn bucket_key(dt: DateTime<Tz>, time_range: &str, days_count: i32) -> String {
    if time_range == "24h" || time_range == "1d" {
        return format!("{:02}:00", dt.hour());
    }
    if time_range == "all" || days_count > 90 {
        return format!("{:02}/{}", dt.month(), dt.year());
    }
    format!("{:02}/{:02}", dt.day(), dt.month())
}

async fn query_dashboard_totals(
    db: &Database,
    filter: &DashboardFilter,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> StatsResult<(i64, i64)> {
    let mut user_where = r#"WHERE "isActive"=TRUE"#.to_owned();
    let mut user_params = Vec::new();
    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            user_params.push(SqlParam::Text(sid.clone()));
        }
        let _ = write!(user_where, r#" AND "serverId" IN ({marks})"#);
    }
    let user_sql = db.bind(&format!(r#"SELECT COUNT(*) FROM "User" {user_where}"#));
    let total_users = query_scalar_i64(db, &user_sql, &user_params)
        .await
        .unwrap_or(0);

    let mut media_where = Vec::new();
    if !excluded_lib_clause.is_empty() {
        media_where.push(excluded_lib_clause.to_owned());
    }
    media_where.push(r#"m."isAvailable"=1"#.to_owned());
    media_where.extend(extra_clauses.iter().cloned());
    let mut media_params = extra_params.to_vec();
    if let Some(clause) = media_type_condition(&filter.media_type, "m") {
        media_where.push(clause);
    }
    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            media_params.push(SqlParam::Text(sid.clone()));
        }
        media_where.push(format!(r#"m."serverId" IN ({marks})"#));
    }
    let media_sql = db.bind(&format!(
        r#"SELECT COUNT(*) FROM "Media" m WHERE {}"#,
        media_where.join(" AND ")
    ));
    let total_media = query_scalar_i64(db, &media_sql, &media_params).await?;

    Ok((total_users, total_media))
}

fn build_dashboard_history_query(
    db: &Database,
    filter: &DashboardFilter,
    current_start: Option<DateTime<Tz>>,
    current_end: Option<DateTime<Tz>>,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> (String, Vec<SqlParam>) {
    let mut where_clauses = Vec::new();
    let mut params = Vec::new();

    if !excluded_lib_clause.is_empty() {
        where_clauses.push(excluded_lib_clause.to_owned());
    }
    where_clauses.push(zapping_clause("p"));

    if let Some(start) = current_start {
        where_clauses.push(r#"p."startedAt" >= ?"#.to_owned());
        params.push(SqlParam::Timestamp(start.with_timezone(&Utc)));
    }
    if let Some(end) = current_end {
        where_clauses.push(r#"p."startedAt" < ?"#.to_owned());
        params.push(SqlParam::Timestamp(end.with_timezone(&Utc)));
    }
    where_clauses.extend(extra_clauses.iter().cloned());
    params.extend(extra_params.iter().cloned());

    append_dashboard_media_type_clause(&filter.media_type, &mut where_clauses);

    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            params.push(SqlParam::Text(sid.clone()));
        }
        where_clauses.push(format!(r#"p."serverId" IN ({marks})"#));
    }

    let raw_sql = format!(
        r#"
        SELECT CAST(p."startedAt" AS TEXT), CAST(p."durationWatched" AS BIGINT), COALESCE(p."playMethod", 'DirectPlay'),
               COALESCE(p."clientName", '?'), COALESCE(p."userId", ''),
               COALESCE(u."username", ''), COALESCE(u."jellyfinUserId", ''),
               COALESCE(m."type", 'Unknown'), COALESCE(m."parentId", '')
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        LEFT JOIN "User" u ON u."id" = p."userId" AND u."serverId"=p."serverId"
        WHERE {}
        ORDER BY p."startedAt" ASC
        "#,
        where_clauses.join(" AND ")
    );
    (db.bind(&raw_sql), params)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_dashboard_history(
    db: &Database,
    filter: &DashboardFilter,
    current_start: Option<DateTime<Tz>>,
    current_end: Option<DateTime<Tz>>,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
    tz: Tz,
) -> StatsResult<Vec<PlaybackRawRow>> {
    let (sql, params) = build_dashboard_history_query(
        db,
        filter,
        current_start,
        current_end,
        excluded_lib_clause,
        extra_clauses,
        extra_params,
    );

    let parse_row = |started_str: String,
                     duration_watched: i64,
                     play_method: String,
                     client_name: String,
                     user_id: String,
                     username: String,
                     jellyfin_user_id: String,
                     media_type: String,
                     parent_id: String|
     -> Option<PlaybackRawRow> {
        let started_utc = parse_time(&started_str).ok()?;
        Some(PlaybackRawRow {
            started_at: started_utc.with_timezone(&tz),
            duration_watched,
            play_method,
            client_name,
            user_id,
            username,
            jellyfin_user_id,
            media_type,
            parent_id,
        })
    };

    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(&sql), &params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard playback history", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                        r.try_get(8).ok()?,
                    )
                })
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(&sql), &params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard playback history", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| {
                    parse_row(
                        r.try_get(0).ok()?,
                        r.try_get(1).ok()?,
                        r.try_get(2).ok()?,
                        r.try_get(3).ok()?,
                        r.try_get(4).ok()?,
                        r.try_get(5).ok()?,
                        r.try_get(6).ok()?,
                        r.try_get(7).ok()?,
                        r.try_get(8).ok()?,
                    )
                })
                .collect())
        }
    }
}

fn append_dashboard_media_type_clause(media_type: &str, clauses: &mut Vec<String>) {
    match media_type.to_ascii_lowercase().as_str() {
        "movie" => clauses.push(r#"m."type" = 'Movie'"#.to_owned()),
        "series" => clauses.push(r#"m."type" IN ('Series', 'Episode', 'Season')"#.to_owned()),
        "audio" | "music" => {
            clauses.push(r#"m."type" IN ('Audio', 'Track', 'MusicAlbum')"#.to_owned());
        }
        "book" => clauses.push(r#"m."type" IN ('Book', 'AudioBook')"#.to_owned()),
        _ => {}
    }
}

fn prepopulate_trend_buckets(
    time_range: &str,
    days_count: i32,
    current_start: Option<DateTime<Tz>>,
) -> (HashMap<String, DashboardTrendPoint>, Vec<String>) {
    let mut trend_map: HashMap<String, DashboardTrendPoint> = HashMap::new();
    let mut trend_keys: Vec<String> = Vec::new();
    let Some(start) = current_start else {
        return (trend_map, trend_keys);
    };

    if time_range == "24h" || time_range == "1d" {
        for h in 0..24 {
            let k = format!("{h:02}:00");
            trend_map.insert(k.clone(), empty_trend_point(k.clone()));
            trend_keys.push(k);
        }
    } else if days_count > 0 && days_count <= 90 {
        for d in 0..u64::try_from(days_count).unwrap_or(0) {
            if let Some(day_time) = start.checked_add_days(Days::new(d)) {
                let k = format!("{:02}/{:02}", day_time.day(), day_time.month());
                if !trend_map.contains_key(&k) {
                    trend_map.insert(k.clone(), empty_trend_point(k.clone()));
                    trend_keys.push(k);
                }
            }
        }
    }
    (trend_map, trend_keys)
}

#[derive(Default)]
struct FamilyCounters {
    movie_views: i64,
    series_views: i64,
    music_views: i64,
    books_views: i64,
    movie_sec: i64,
    series_sec: i64,
    music_sec: i64,
    books_sec: i64,
}

fn record_media_family(
    counters: &mut FamilyCounters,
    tp: &mut DashboardTrendPoint,
    series_tracker: &mut HashMap<String, HashSet<String>>,
    b_key: String,
    item: &PlaybackRawRow,
    h_hours: f64,
) {
    let m_type = item.media_type.to_ascii_lowercase();
    tp.total_views += 1;
    if m_type.contains("movie") {
        counters.movie_views += 1;
        counters.movie_sec += item.duration_watched;
        tp.movie_volume += h_hours;
        tp.movie_plays += 1;
    } else if m_type.contains("series") || m_type.contains("episode") {
        counters.series_views += 1;
        counters.series_sec += item.duration_watched;
        tp.series_volume += h_hours;
        let series_key = if item.parent_id.is_empty() {
            "unknown".to_owned()
        } else {
            item.parent_id.clone()
        };
        if series_tracker.entry(b_key).or_default().insert(series_key) {
            tp.series_plays += 1;
        }
    } else if m_type.contains("audio") || m_type.contains("track") {
        counters.music_views += 1;
        counters.music_sec += item.duration_watched;
        tp.music_volume += h_hours;
        tp.music_plays += 1;
    } else if m_type.contains("book") {
        counters.books_views += 1;
        counters.books_sec += item.duration_watched;
        tp.books_volume += h_hours;
        tp.books_plays += 1;
    }
}

fn aggregate_playback_rows(
    rows: &[PlaybackRawRow],
    time_range: &str,
    days_count: i32,
    current_start: Option<DateTime<Tz>>,
) -> AggregatedPlayback {
    let (mut trend_map, mut trend_keys) =
        prepopulate_trend_buckets(time_range, days_count, current_start);
    let mut hourly_map = [0_i64; 24];
    let mut day_of_week_map = [0_i64; 7];
    let mut platform_map: HashMap<String, i64> = HashMap::new();
    let mut client_cat_map: HashMap<&'static str, i64> = HashMap::new();
    let mut monthly_watch_map: HashMap<String, f64> = HashMap::new();
    let mut series_tracker: HashMap<String, HashSet<String>> = HashMap::new();
    let mut user_duration_map: HashMap<String, UserAgg> = HashMap::new();
    let mut active_users: HashSet<&str> = HashSet::new();
    let mut events = Vec::with_capacity(rows.len() * 2);
    let mut family = FamilyCounters::default();
    let (mut total_plays, mut total_duration_sec, mut direct_play_count) = (0_i64, 0_i64, 0_i64);

    for item in rows {
        total_plays += 1;
        total_duration_sec += item.duration_watched;
        if item.play_method.eq_ignore_ascii_case("DirectPlay") {
            direct_play_count += 1;
        }
        if !item.user_id.is_empty() {
            active_users.insert(item.user_id.as_str());
        }

        let start_unix = item.started_at.timestamp();
        let end_unix = if item.duration_watched > 0 {
            start_unix + item.duration_watched
        } else {
            start_unix + 60
        };
        events.push(start_unix * 2);
        events.push(end_unix * 2 + 1);

        #[allow(clippy::cast_precision_loss)]
        let h_hours = item.duration_watched as f64 / 3600.0;
        let b_key = bucket_key(item.started_at, time_range, days_count);
        if !trend_map.contains_key(&b_key) {
            trend_map.insert(b_key.clone(), empty_trend_point(b_key.clone()));
            trend_keys.push(b_key.clone());
        }
        if let Some(tp) = trend_map.get_mut(&b_key) {
            record_media_family(&mut family, tp, &mut series_tracker, b_key, item, h_hours);
        }

        let hr = item.started_at.hour() as usize;
        if hr < 24 {
            hourly_map[hr] += 1;
        }
        let dow = item.started_at.weekday().num_days_from_sunday() as usize;
        if dow < 7 {
            day_of_week_map[dow] += 1;
        }

        *platform_map.entry(item.client_name.clone()).or_insert(0) += 1;
        *client_cat_map
            .entry(categorize_client(&item.client_name))
            .or_insert(0) += 1;

        let m_key = format!("{}_{}", item.started_at.year(), item.started_at.month0());
        *monthly_watch_map.entry(m_key).or_insert(0.0) += h_hours;

        if !item.user_id.is_empty() {
            let entry = user_duration_map.entry(item.user_id.clone()).or_default();
            entry.username.clone_from(&item.username);
            entry.jellyfin_user_id.clone_from(&item.jellyfin_user_id);
            entry.sec += item.duration_watched;
        }
    }

    AggregatedPlayback {
        total_plays,
        total_duration_sec,
        direct_play_count,
        current_active_users: i32::try_from(active_users.len()).unwrap_or(i32::MAX),
        movie_views: family.movie_views,
        series_views: family.series_views,
        music_views: family.music_views,
        books_views: family.books_views,
        movie_sec: family.movie_sec,
        series_sec: family.series_sec,
        music_sec: family.music_sec,
        books_sec: family.books_sec,
        trend_map,
        trend_keys,
        hourly_map,
        day_of_week_map,
        platform_map,
        client_cat_map,
        monthly_watch_map,
        user_duration_map,
        events,
    }
}

fn empty_trend_point(time: String) -> DashboardTrendPoint {
    DashboardTrendPoint {
        time,
        movie_volume: 0.0,
        series_volume: 0.0,
        music_volume: 0.0,
        books_volume: 0.0,
        total_views: 0,
        movie_plays: 0,
        series_plays: 0,
        music_plays: 0,
        books_plays: 0,
    }
}

async fn query_previous_period(
    db: &Database,
    filter: &DashboardFilter,
    prev_start: DateTime<Tz>,
    prev_end: DateTime<Tz>,
    excluded_lib_clause: &str,
    extra_clauses: &[String],
    extra_params: &[SqlParam],
) -> StatsResult<(i64, i64, i64)> {
    let mut prev_where = Vec::new();
    if !excluded_lib_clause.is_empty() {
        prev_where.push(excluded_lib_clause.to_owned());
    }
    prev_where.push(zapping_clause("p"));
    prev_where.push(r#"p."startedAt" >= ?"#.to_owned());
    prev_where.push(r#"p."startedAt" < ?"#.to_owned());

    let mut prev_params = vec![
        SqlParam::Timestamp(prev_start.with_timezone(&Utc)),
        SqlParam::Timestamp(prev_end.with_timezone(&Utc)),
    ];
    prev_where.extend(extra_clauses.iter().cloned());
    prev_params.extend(extra_params.iter().cloned());
    append_dashboard_media_type_clause(&filter.media_type, &mut prev_where);

    if !filter.server_ids.is_empty() {
        let marks = vec!["?"; filter.server_ids.len()].join(",");
        for sid in &filter.server_ids {
            prev_params.push(SqlParam::Text(sid.clone()));
        }
        prev_where.push(format!(r#"p."serverId" IN ({marks})"#));
    }

    let sql = db.bind(&format!(
        r#"
        SELECT COUNT(*), CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT), COUNT(DISTINCT p."userId")
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        "#,
        prev_where.join(" AND ")
    ));

    Ok(query_triple_i64(db, &sql, &prev_params)
        .await
        .unwrap_or((0, 0, 0)))
}

async fn query_today_stats(
    db: &Database,
    filter: &DashboardFilter,
    now: DateTime<Tz>,
    excluded_lib_clause: &str,
) -> StatsResult<(i64, i64, i64)> {
    let driver = db.driver();
    let mut today_scope = filter.clone();
    "custom".clone_into(&mut today_scope.time_range);
    let today_str = now.format("%Y-%m-%d").to_string();
    today_scope.from.clone_from(&today_str);
    today_scope.to = today_str;

    let mut cond = analytics_conditions(&today_scope, now)?;
    if driver == DatabaseDriver::Sqlite {
        for clause in &mut cond.clauses {
            if clause == r#"p."startedAt" >= ?"# {
                *clause = date_comparison_clause(driver, r#"p."startedAt""#, ">=");
            } else if clause == r#"p."startedAt" < ?"# {
                *clause = date_comparison_clause(driver, r#"p."startedAt""#, "<");
            }
        }
    }
    if !excluded_lib_clause.is_empty() {
        cond.clauses.push(excluded_lib_clause.to_owned());
    }
    cond.clauses.push(zapping_clause("p"));

    let sql = db.bind(&format!(
        r#"
        SELECT COUNT(*), CAST(COALESCE(SUM(p."durationWatched"), 0) AS BIGINT), COUNT(DISTINCT p."userId")
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        "#,
        cond.clauses.join(" AND ")
    ));
    query_triple_i64(db, &sql, &cond.params).await
}

fn compute_concurrency_timeline(
    events: &mut [i64],
    tz: Tz,
    time_range: &str,
    days_count: i32,
) -> (i32, HashMap<String, i32>) {
    events.sort_unstable();
    let mut peak = 0_i32;
    let mut current = 0_i32;
    let mut server_load_map: HashMap<String, i32> = HashMap::new();

    for &evt in events.iter() {
        if evt & 1 == 0 {
            current += 1;
        } else {
            current -= 1;
        }
        if current > peak {
            peak = current;
        }
        if let Some(utc_dt) = DateTime::from_timestamp(evt >> 1, 0) {
            let k = bucket_key(utc_dt.with_timezone(&tz), time_range, days_count);
            let slot = server_load_map.entry(k).or_insert(0);
            if current > *slot {
                *slot = current;
            }
        }
    }

    (peak, server_load_map)
}

fn finalize_trend_datasets(
    trend_keys: &[String],
    trend_map: &HashMap<String, DashboardTrendPoint>,
    server_load_map: &HashMap<String, i32>,
) -> (
    Vec<DashboardTrendPoint>,
    Vec<DashboardServerLoad>,
    Vec<DashboardActivityPoint>,
) {
    let mut trend_data = Vec::with_capacity(trend_keys.len());
    let mut server_load_data = Vec::with_capacity(trend_keys.len());
    let mut activity = Vec::new();

    for k in trend_keys {
        if let Some(raw) = trend_map.get(k) {
            let mut point = raw.clone();
            point.movie_volume = round_decimals(point.movie_volume, 2);
            point.series_volume = round_decimals(point.series_volume, 2);
            point.music_volume = round_decimals(point.music_volume, 2);
            point.books_volume = round_decimals(point.books_volume, 2);
            if point.total_views > 0 {
                activity.push(DashboardActivityPoint {
                    day: point.time.clone(),
                    views: point.total_views,
                });
            }
            trend_data.push(point);
            server_load_data.push(DashboardServerLoad {
                time: k.clone(),
                peak_streams: *server_load_map.get(k).unwrap_or(&0),
            });
        }
    }

    (trend_data, server_load_data, activity)
}

fn build_hourly_chart(hourly_map: &[i64; 24]) -> Vec<DashboardHourlyPoint> {
    (0..24)
        .map(|i| DashboardHourlyPoint {
            hour: format!("{i:02}:00"),
            count: hourly_map[i],
        })
        .collect()
}

fn build_day_of_week_chart(day_of_week_map: &[i64; 7]) -> Vec<DashboardDayPoint> {
    const DAY_NAMES: [&str; 7] = ["Dim", "Lun", "Mar", "Mer", "Jeu", "Ven", "Sam"];
    (0..7)
        .map(|i| DashboardDayPoint {
            day: DAY_NAMES[i].to_owned(),
            day_index: i32::try_from(i).unwrap_or(0),
            count: day_of_week_map[i],
        })
        .collect()
}

fn build_platform_chart(platform_map: &HashMap<String, i64>) -> Vec<DashboardNamedValue> {
    let mut pairs: Vec<(&String, i64)> = platform_map.iter().map(|(k, &v)| (k, v)).collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    pairs.truncate(8);
    pairs
        .into_iter()
        .map(|(k, v)| {
            #[allow(clippy::cast_precision_loss)]
            DashboardNamedValue {
                name: k.clone(),
                value: v as f64,
            }
        })
        .collect()
}

fn build_client_category_chart(
    client_cat_map: &HashMap<&'static str, i64>,
) -> Vec<DashboardClientCat> {
    const ORDER: [&str; 5] = ["TV", "Web", "Mobile", "Desktop", "Autre"];
    ORDER
        .iter()
        .filter_map(|&fam| {
            let count = *client_cat_map.get(fam).unwrap_or(&0);
            (count > 0).then(|| DashboardClientCat {
                category: fam.to_owned(),
                count,
            })
        })
        .collect()
}

fn build_monthly_watch_chart(
    monthly_watch_map: &HashMap<String, f64>,
) -> Vec<DashboardMonthlyPoint> {
    let mut out: Vec<DashboardMonthlyPoint> = monthly_watch_map
        .iter()
        .map(|(month, &hrs)| DashboardMonthlyPoint {
            month: month.clone(),
            hours: round_decimals(hrs, 1),
        })
        .collect();
    out.sort_by(|a, b| a.month.cmp(&b.month));
    out
}

fn build_breakdown_and_pie(
    agg: &AggregatedPlayback,
) -> (DashboardBreakdown, Vec<DashboardNamedValue>) {
    #[allow(clippy::cast_precision_loss)]
    let movie_hours = round_decimals(agg.movie_sec as f64 / 3600.0, 1);
    #[allow(clippy::cast_precision_loss)]
    let series_hours = round_decimals(agg.series_sec as f64 / 3600.0, 1);
    #[allow(clippy::cast_precision_loss)]
    let music_hours = round_decimals(agg.music_sec as f64 / 3600.0, 1);
    #[allow(clippy::cast_precision_loss)]
    let books_hours = round_decimals(agg.books_sec as f64 / 3600.0, 1);

    let mut pie = Vec::new();
    #[allow(clippy::cast_precision_loss)]
    if movie_hours > 0.0 {
        pie.push(DashboardNamedValue {
            name: "movies".to_owned(),
            value: round_decimals(agg.movie_sec as f64 / 3600.0, 2),
        });
    }
    #[allow(clippy::cast_precision_loss)]
    if series_hours > 0.0 {
        pie.push(DashboardNamedValue {
            name: "series".to_owned(),
            value: round_decimals(agg.series_sec as f64 / 3600.0, 2),
        });
    }
    #[allow(clippy::cast_precision_loss)]
    if music_hours > 0.0 {
        pie.push(DashboardNamedValue {
            name: "music".to_owned(),
            value: round_decimals(agg.music_sec as f64 / 3600.0, 2),
        });
    }
    #[allow(clippy::cast_precision_loss)]
    if books_hours > 0.0 {
        pie.push(DashboardNamedValue {
            name: "books".to_owned(),
            value: round_decimals(agg.books_sec as f64 / 3600.0, 2),
        });
    }

    let breakdown = DashboardBreakdown {
        movie_views: agg.movie_views,
        movie_hours,
        series_views: agg.series_views,
        series_hours,
        music_views: agg.music_views,
        music_hours,
        books_views: agg.books_views,
        books_hours,
    };
    (breakdown, pie)
}

fn build_completion_chart(
    completed: i64,
    partial: i64,
    abandoned: i64,
) -> Vec<DashboardNamedValue> {
    let mut out = Vec::new();
    #[allow(clippy::cast_precision_loss)]
    if completed > 0 {
        out.push(DashboardNamedValue {
            name: "completed".to_owned(),
            value: completed as f64,
        });
    }
    #[allow(clippy::cast_precision_loss)]
    if partial > 0 {
        out.push(DashboardNamedValue {
            name: "partial".to_owned(),
            value: partial as f64,
        });
    }
    #[allow(clippy::cast_precision_loss)]
    if abandoned > 0 {
        out.push(DashboardNamedValue {
            name: "abandoned".to_owned(),
            value: abandoned as f64,
        });
    }
    out
}

fn build_top_users(user_duration_map: &HashMap<String, UserAgg>) -> Vec<DashboardTopUser> {
    let mut list: Vec<DashboardTopUser> = user_duration_map
        .iter()
        .map(|(id, u)| {
            #[allow(clippy::cast_precision_loss)]
            DashboardTopUser {
                id: id.clone(),
                jellyfin_user_id: u.jellyfin_user_id.clone(),
                username: u.username.clone(),
                hours: round_decimals(u.sec as f64 / 3600.0, 1),
            }
        })
        .collect();
    list.sort_by(|a, b| b.hours.total_cmp(&a.hours).then_with(|| a.id.cmp(&b.id)));
    list.truncate(5);
    list
}

async fn query_yearly_heatmap(
    db: &Database,
    filter: &DashboardFilter,
    now: DateTime<Tz>,
    excluded_lib_clause: &str,
) -> StatsResult<DashboardYearlyHeatmap> {
    use chrono::Offset;

    let tz = now.timezone();
    let mut heatmap_filter = filter.clone();
    "all".clone_into(&mut heatmap_filter.time_range);
    heatmap_filter.from.clear();
    heatmap_filter.to.clear();

    let mut cond = analytics_conditions(&heatmap_filter, now)?;
    cond.clauses.push(zapping_clause("p"));
    if !excluded_lib_clause.is_empty() {
        cond.clauses.push(excluded_lib_clause.to_owned());
    }

    let offset_secs = now.offset().fix().local_minus_utc();
    let precision = if offset_secs % 3600 != 0 { 16 } else { 13 };
    let bucket_expr = heatmap_bucket_expr(r#"p."startedAt""#, precision);

    let raw_sql = format!(
        r#"
        SELECT {bucket_expr} AS dt,
               CASE WHEN m."type"='Movie' THEN 'Movie'
                    WHEN m."type" IN ('Series','Season','Episode') THEN 'Series'
                    WHEN m."type" IN ('Audio','Track','MusicAlbum') THEN 'Audio'
                    WHEN m."type" IN ('Book','AudioBook') THEN 'Book'
                    ELSE COALESCE(m."type", 'Unknown') END AS lib,
               COUNT(*)
        FROM "PlaybackHistory" p
        LEFT JOIN "Media" m ON m."id" = p."mediaId" AND m."serverId"=p."serverId"
        WHERE {}
        GROUP BY dt, lib
        "#,
        cond.clauses.join(" AND ")
    );
    let sql = db.bind(&raw_sql);

    let mut heatmap_by_type: BTreeMap<String, HashMap<String, i64>> = BTreeMap::new();
    heatmap_by_type.insert("_total".to_owned(), HashMap::new());
    let mut year_set: HashSet<i32> = HashSet::new();
    let mut lib_type_set: HashSet<String> = HashSet::new();

    if let Ok(rows) = fetch_heatmap_rows(db, &sql, &cond.params).await {
        for (dt_raw, lib, cnt) in rows {
            if dt_raw.len() < precision {
                continue;
            }
            let normalized = dt_raw.replacen('T', " ", 1);
            let full_str = if precision == 13 {
                format!("{normalized}:00:00")
            } else {
                format!("{normalized}:00")
            };
            let Ok(naive) = NaiveDateTime::parse_from_str(&full_str, "%Y-%m-%d %H:%M:%S") else {
                continue;
            };
            let local_dt = naive.and_utc().with_timezone(&tz);
            let date_str = local_dt.format("%Y-%m-%d").to_string();
            year_set.insert(local_dt.year());
            lib_type_set.insert(lib.clone());

            *heatmap_by_type
                .entry(lib)
                .or_default()
                .entry(date_str.clone())
                .or_insert(0) += cnt;
            *heatmap_by_type
                .entry("_total".to_owned())
                .or_default()
                .entry(date_str)
                .or_insert(0) += cnt;
        }
    }

    let mut available_years: Vec<i32> = year_set.into_iter().collect();
    if available_years.is_empty() {
        available_years.push(now.year());
    }
    available_years.sort_unstable_by(|a, b| b.cmp(a));

    let mut library_types: Vec<String> = lib_type_set.into_iter().collect();
    library_types.sort();

    let mut data_by_type = BTreeMap::new();
    for (k, date_map) in heatmap_by_type {
        let mut list: Vec<HeatmapDayPoint> = date_map
            .into_iter()
            .map(|(date, count)| {
                let level = match count {
                    c if c > 10 => 4,
                    c if c > 5 => 3,
                    c if c > 2 => 2,
                    c if c > 0 => 1,
                    _ => 0,
                };
                HeatmapDayPoint { date, count, level }
            })
            .collect();
        list.sort_by(|a, b| a.date.cmp(&b.date));
        data_by_type.insert(k, list);
    }

    Ok(DashboardYearlyHeatmap {
        data_by_type,
        available_years,
        library_types,
    })
}

async fn fetch_heatmap_rows(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<Vec<(String, String, i64)>> {
    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query yearly heatmap", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| Some((r.try_get(0).ok()?, r.try_get(1).ok()?, r.try_get(2).ok()?)))
                .collect())
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(sql), params)
                .fetch_all(pool)
                .await
                .map_err(|e| StatsError::sql("query yearly heatmap", e))?;
            Ok(rows
                .into_iter()
                .filter_map(|r| Some((r.try_get(0).ok()?, r.try_get(1).ok()?, r.try_get(2).ok()?)))
                .collect())
        }
    }
}

async fn query_scalar_i64(db: &Database, sql: &str, params: &[SqlParam]) -> StatsResult<i64> {
    match db {
        Database::Sqlite(pool) => {
            let row = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query scalar count", e))?;
            row.try_get(0)
                .map_err(|e| StatsError::sql("scan scalar count", e))
        }
        Database::Postgres(pool) => {
            let row = bind_postgres_query(sqlx::query(sql), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query scalar count", e))?;
            row.try_get(0)
                .map_err(|e| StatsError::sql("scan scalar count", e))
        }
    }
}

async fn query_triple_i64(
    db: &Database,
    sql: &str,
    params: &[SqlParam],
) -> StatsResult<(i64, i64, i64)> {
    match db {
        Database::Sqlite(pool) => {
            let row = bind_sqlite_query(sqlx::query(sql), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard period aggregate", e))?;
            Ok((
                row.try_get(0).unwrap_or(0),
                row.try_get(1).unwrap_or(0),
                row.try_get(2).unwrap_or(0),
            ))
        }
        Database::Postgres(pool) => {
            let row = bind_postgres_query(sqlx::query(sql), params)
                .fetch_one(pool)
                .await
                .map_err(|e| StatsError::sql("query dashboard period aggregate", e))?;
            Ok((
                row.try_get(0).unwrap_or(0),
                row.try_get(1).unwrap_or(0),
                row.try_get(2).unwrap_or(0),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorize_client_matches_go() {
        let cases = [
            ("Jellyfin Web", "Web"),
            ("Firefox", "Web"),
            ("Android TV", "TV"),
            ("Apple TV", "TV"),
            ("Kodi", "TV"),
            ("Findroid", "Mobile"),
            ("iPhone", "Mobile"),
            ("Jellyfin Media Player", "Desktop"),
            ("Feishin", "Desktop"),
            ("Finamp", "Mobile"),
            ("SomethingElse", "Autre"),
        ];
        for (client, expected) in cases {
            assert_eq!(categorize_client(client), expected, "client={client:?}");
        }
    }

    #[test]
    fn normalize_resolution_matches_go() {
        let cases = [
            ("3840x2160", "4K"),
            ("4k", "4K"),
            ("1920x1080", "1080p"),
            ("1080p", "1080p"),
            ("720p", "720p"),
            ("480p", "SD"),
            ("", "Unknown"),
            ("directplay", "Unknown"),
        ];
        for (raw, expected) in cases {
            assert_eq!(normalize_resolution(raw), expected, "raw={raw:?}");
        }
    }
}
