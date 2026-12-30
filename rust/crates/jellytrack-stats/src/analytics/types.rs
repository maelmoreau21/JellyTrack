//! Public DTO types for granular, network, prediction, and deep analytics.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::client_ecosystem::ApplicationPoint;
use crate::dashboard::DashboardNamedValue;
use crate::stats::CreditStatItem;

/// Granular analysis response dataset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularResult {
    /// Daily play/duration breakdown with dynamic per-library columns.
    pub daily_data: Vec<serde_json::Map<String, serde_json::Value>>,
    /// 24-hour play and watch-hour breakdown.
    pub hourly_data: Vec<GranularHourly>,
    /// Distinct resolved library names present in the period.
    pub collections: Vec<String>,
    /// Average completion percentage per library.
    pub drop_off_data: Vec<GranularDropOff>,
    /// Completion segment counts (`skipped`, `abandoned`, `almost`, `finished`).
    pub drop_segments: Vec<DashboardNamedValue>,
    /// Top 5 lowest-completion abandoned/partial media items.
    pub top_abandoned: Vec<GranularAbandoned>,
    /// Top 6 normalized audio languages.
    pub audio_data: Vec<DashboardNamedValue>,
    /// Top 6 normalized subtitle languages (plus `OFF` / `UNKNOWN`).
    pub subtitle_data: Vec<DashboardNamedValue>,
    /// 7x24 weekday/hour activity heatmap.
    pub heatmap_data: Vec<crate::stats::HeatmapCell>,
}

/// Hourly aggregate for granular analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularHourly {
    /// Hour label (`"00:00"` .. `"23:00"`).
    pub time: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 2 decimals).
    pub duration: f64,
}

/// Average completion percentage for one library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularDropOff {
    /// Library display name.
    pub time: String,
    /// Mean completion percentage (`0..=100`).
    pub completion: i32,
}

/// Media item ranked in the top abandoned list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GranularAbandoned {
    /// Truncated title (max 25 chars + ellipsis).
    pub title: String,
    /// Unabbreviated media title.
    pub full_title: String,
    /// Media record ID.
    pub media_id: String,
    /// Mean completion percentage (`0..=100`).
    pub completion: i32,
    /// Number of abandoned/partial distinct keys.
    pub count: i64,
}

/// Network and transcoding analysis dataset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkResult {
    /// High-level play method counters.
    pub stats: NetworkStats,
    /// 24-hour breakdown by play method.
    pub hourly_data: Vec<NetworkHourly>,
    /// Top 8 clients by transcode percentage (min 2 sessions).
    pub client_transcode_data: Vec<ClientTranscodePoint>,
    /// Top 10 media items triggering transcodes.
    pub coupable_table: Vec<CoupableMediaRow>,
}

/// Network summary counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStats {
    /// Total sessions in period.
    pub total_sessions: i64,
    /// DirectPlay session count.
    pub direct_play_sessions: i64,
    /// Rounded percentage of transcoded sessions (`0..=100`).
    pub transcode_percent: i32,
    /// Transcode session count.
    pub transcode_sessions: i64,
    /// DirectStream/remux session count.
    pub direct_stream_sessions: i64,
    /// Total transcoded watch duration in seconds.
    pub total_transcode_duration: i64,
}

/// Hourly play method distribution under both the PascalCase and camelCase names the interface reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkHourly {
    /// Hour label (`"00h"` .. `"23h"`).
    #[serde(rename = "time")]
    pub time: String,
    /// Alias hour label (`"00h"` .. `"23h"`).
    #[serde(rename = "hour")]
    pub hour: String,
    /// DirectPlay count (PascalCase legacy field).
    #[serde(rename = "DirectPlay")]
    pub direct_play: i64,
    /// Transcode count (PascalCase legacy field).
    #[serde(rename = "Transcode")]
    pub transcode: i64,
    /// DirectStream count (PascalCase legacy field).
    #[serde(rename = "DirectStream")]
    pub direct_stream: i64,
    /// DirectPlay count (camelCase field).
    #[serde(rename = "directPlay")]
    pub direct_play_val: i64,
    /// Transcode count (camelCase field).
    #[serde(rename = "transcode")]
    pub transcode_val: i64,
    /// DirectStream count (camelCase field).
    #[serde(rename = "directStream")]
    pub direct_stream_val: i64,
}

/// Per-client transcode ratio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientTranscodePoint {
    /// Client application name.
    pub name: String,
    /// Total sessions for this client.
    pub total: i64,
    /// Transcode sessions for this client.
    pub transcode: i64,
    /// Rounded transcode percentage (`0..=100`).
    pub transcode_percent: i32,
}

/// Media item contributing to transcode load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoupableMediaRow {
    /// Truncated title (max 35 chars + ellipsis).
    pub title: String,
    /// Full media title.
    pub full_title: String,
    /// Normalized video resolution.
    pub resolution: String,
    /// Number of transcode sessions.
    pub count: i64,
    /// Total transcoded duration in rounded minutes.
    pub duration_min: i64,
    /// Most frequent inferred transcode reason.
    pub main_reason: String,
    /// Client most frequently transcoding this item.
    pub top_client: String,
    /// All observed reasons formatted as `"{reason} (×{count})"`.
    pub all_reasons: Vec<String>,
}

/// Predicted peak concurrency slot based on 4-week exponential moving average.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeakPrediction {
    /// Day of week (`0` = Sunday .. `6` = Saturday).
    pub day_of_week: i32,
    /// Hour of day (`0..=23`).
    pub hour: i32,
    /// EMA-predicted sessions rounded to 1 decimal.
    pub predicted_sessions: f64,
    /// Confidence score (`0..=100`).
    pub confidence: i32,
}

/// Deep analytics dataset for the Analytics tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailedDeepInsights {
    /// Top 5 items per category (`"movie"`, `"series"`, `"album"`, `"book"`).
    pub categorized: BTreeMap<String, Vec<CategorizedItem>>,
    /// Top 10 genres by play count.
    pub top_genres: Vec<GenreStatItem>,
    /// Top 8 clients by play count.
    pub top_clients: Vec<ClientStatItem>,
    /// Top 4 play methods (`DirectPlay`, `DirectStream`, `Transcode`).
    pub stream_methods_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 normalized video resolutions.
    pub resolution_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 raw devices.
    pub device_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 client applications (with recorded browser labels for web clients).
    pub application_chart_data: Vec<ApplicationPoint>,
    /// Top 8 audio language/codec combinations.
    pub audio_chart_data: Vec<DashboardNamedValue>,
    /// Top 8 subtitle language/codec combinations.
    pub subtitle_chart_data: Vec<DashboardNamedValue>,
    /// Top 10 directors.
    pub top_directors: Vec<CreditStatItem>,
    /// Top 10 actors.
    pub top_actors: Vec<CreditStatItem>,
    /// Top 10 studios.
    pub top_studios: Vec<CreditStatItem>,
}

/// Top media item within a category.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorizedItem {
    /// Display title.
    pub title: String,
    /// Alias for display title.
    pub name: String,
    /// Category type (`"Movie"`, `"Series"`, `"Music"`, `"Book"`).
    #[serde(rename = "type")]
    pub item_type: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 1 decimal).
    pub duration: f64,
}

/// Genre watch metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenreStatItem {
    /// Genre display name.
    pub name: String,
    /// Play count.
    pub plays: i64,
    /// Total duration in hours (rounded to 1 decimal).
    pub duration: f64,
}

/// Client play count item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientStatItem {
    /// Client application name.
    pub client_name: String,
    /// Play count.
    pub count: i64,
}
