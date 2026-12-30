//! Playback statistics, analytics aggregations, history helpers, and cleanup
//! routines for JellyTrack.
//!
//! Every query runs on both SQLite and PostgreSQL.

pub mod analytics;
pub mod cleanup;
pub mod client_ecosystem;
pub mod dashboard;
pub mod error;
pub mod filter;
pub mod history;
pub mod parity;
pub mod stats;

pub use analytics::{
    CategorizedItem, ClientStatItem, ClientTranscodePoint, CoupableMediaRow, DetailedDeepInsights,
    GenreStatItem, GranularAbandoned, GranularDropOff, GranularHourly, GranularResult,
    NetworkHourly, NetworkResult, NetworkStats, PeakPrediction, credits_sql,
    get_detailed_deep_insights, get_granular_analysis, get_network_analysis, get_peak_predictions,
};
pub use cleanup::{
    HistoryConsolidation, OrphanedSessionsCleanup, cleanup_orphaned_sessions,
    consolidate_playback_history, purge_expired, telemetry_retention,
};
pub use client_ecosystem::{ApplicationPoint, application_point, is_recorded_browser};
pub use dashboard::{
    DashboardActivityPoint, DashboardBreakdown, DashboardClientCat, DashboardDayPoint,
    DashboardHourlyPoint, DashboardMonthlyPoint, DashboardNamedValue, DashboardServerLoad,
    DashboardTopMedia, DashboardTopUser, DashboardTrendPoint, DashboardYearlyHeatmap,
    FullDashboardResult, HeatmapDayPoint, categorize_client, get_full_dashboard,
    normalize_resolution,
};
pub use error::{StatsError, StatsResult};
pub use filter::{
    AnalyticsConditions, DashboardFilter, SqlParam, TimeBounds, analytics_conditions,
    bind_postgres_query, bind_sqlite_query, configured_timezone, filter_exclusion_conditions,
    local_hour_expr, local_midnight, media_type_condition, period_start, playback_conditions,
    time_bounds,
};
pub use history::zapping_clause;
pub use parity::{
    CompletionEntry, completion_filter_clause, date_comparison_clause, get_cumulative_completion,
    heatmap_bucket_expr, invalid_telemetry_token, load_completion_rules, normalize_language_tag,
    round_decimals, visual_telemetry,
};
pub use stats::{
    CreditStatItem, HeatmapCell, MetadataAuditResult, PredictionsResult, get_metadata_audit,
    get_predictions, parse_list,
};
