//! Public DTO types for dashboard KPIs, trends, concurrency timeline, and
//! contribution heatmaps.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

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

/// Film, series, album or book ranked by viewing time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardTopMedia {
    /// Internal media ID.
    pub id: String,
    /// Server holding the media.
    pub server_id: String,
    /// Jellyfin item ID, for the poster.
    pub jellyfin_media_id: String,
    /// Title.
    pub title: String,
    /// Jellyfin type (`Movie`, `Series`, `MusicAlbum`...).
    #[serde(rename = "type")]
    pub media_type: String,
    /// Hours watched (rounded to 1 decimal).
    pub hours: f64,
    /// Plays in the period.
    pub plays: i64,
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

/// Comprehensive dashboard dataset.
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
    /// Top 5 titles by hours watched; episodes count for their series.
    pub top_media: Vec<DashboardTopMedia>,
    /// Monthly watch totals.
    pub monthly_watch_data: Vec<DashboardMonthlyPoint>,
    /// Completion distribution (`completed`, `partial`, `abandoned`).
    pub completion_data: Vec<DashboardNamedValue>,
    /// Client ecosystem family counts.
    pub client_category_data: Vec<DashboardClientCat>,
    /// Yearly contribution heatmaps.
    pub yearly_heatmap: DashboardYearlyHeatmap,
}
