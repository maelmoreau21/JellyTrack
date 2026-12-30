//! Comprehensive dashboard KPIs, trends, concurrency timeline, client families,
//! top users, and yearly contribution heatmaps.

mod aggregate;
mod charts;
mod heatmap;
mod queries;
mod types;

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use jellytrack_db::Database;
use jellytrack_db::media::excluded_libraries_clause;

use crate::error::{StatsError, StatsResult};
use crate::filter::{
    DashboardFilter, TimeBounds, configured_timezone, filter_exclusion_conditions, time_bounds,
};
use crate::parity::{get_cumulative_completion_with_zapping, round_decimals};

pub use types::{
    DashboardActivityPoint, DashboardBreakdown, DashboardClientCat, DashboardDayPoint,
    DashboardHourlyPoint, DashboardMonthlyPoint, DashboardNamedValue, DashboardServerLoad,
    DashboardTopMedia, DashboardTopUser, DashboardTrendPoint, DashboardYearlyHeatmap,
    FullDashboardResult, HeatmapDayPoint,
};

use aggregate::{
    AggregatedPlayback, TitleTotal, aggregate_playback_rows, compute_concurrency_timeline,
};
use charts::{
    build_breakdown_and_pie, build_client_category_chart, build_completion_chart,
    build_day_of_week_chart, build_hourly_chart, build_monthly_watch_chart, build_platform_chart,
    build_top_media, build_top_users, count_completion_buckets, finalize_trend_datasets,
};
use heatmap::query_yearly_heatmap;
use queries::{
    fetch_period_plays, query_dashboard_totals, query_previous_period, query_today_stats,
};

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

/// Truncated percentage of direct plays; an empty period counts as 100 %.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn direct_play_share(direct_play_count: i64, total_plays: i64) -> i32 {
    if total_plays > 0 {
        ((direct_play_count as f64 / total_plays as f64) * 100.0) as i32
    } else {
        100
    }
}

/// The period of the same length that ends where the selected one starts.
fn previous_period(bounds: &TimeBounds, now: DateTime<Tz>) -> Option<(DateTime<Tz>, DateTime<Tz>)> {
    let start = bounds.start?;
    let span = bounds.end.unwrap_or(now).signed_duration_since(start);
    Some((start - span, start))
}

/// Aggregates all KPIs, charts, concurrency peaks, and yearly heatmaps for the
/// JellyTrack dashboard.
///
/// The queries run in two sequential lanes: the pool is small and shared with
/// logins and plugin events, so one request runs at most two queries at once.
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
    let previous_bounds = previous_period(&bounds, now);
    let days_count = bounds.start.map_or(365, |_| bounds.days);

    let excluded_lib_clause = excluded_libraries_clause(driver, "m");
    let (extra_clauses, extra_params) = filter_exclusion_conditions(&effective_filter);

    let period_lane = async {
        let totals = query_dashboard_totals(
            db,
            &effective_filter,
            &excluded_lib_clause,
            &extra_clauses,
            &extra_params,
        )
        .await?;
        let plays = fetch_period_plays(
            db,
            &effective_filter,
            &bounds,
            &excluded_lib_clause,
            &extra_clauses,
            &extra_params,
            tz,
        )
        .await?;
        let previous = query_previous_period(
            db,
            &effective_filter,
            previous_bounds,
            &excluded_lib_clause,
            &extra_clauses,
            &extra_params,
        )
        .await?;
        Ok::<_, StatsError>((totals, plays, previous))
    };
    let summary_lane = async {
        let today = query_today_stats(db, &effective_filter, now, &excluded_lib_clause).await?;
        let completions =
            get_cumulative_completion_with_zapping(db, &effective_filter, true).await?;
        let whole_history =
            query_yearly_heatmap(db, &effective_filter, now, &excluded_lib_clause).await?;
        Ok((today, completions, whole_history))
    };

    let (
        (
            (total_users, total_media),
            (history_rows, title_totals),
            (previous_plays, previous_duration_sec, previous_active_users),
        ),
        (
            (today_plays, today_duration_sec, today_active_users),
            completions,
            (yearly_heatmap, seconds_by_month),
        ),
    ) = tokio::try_join!(period_lane, summary_lane)?;

    let mut agg = aggregate_playback_rows(&history_rows, &time_range, days_count, bounds.start);

    #[allow(clippy::cast_precision_loss)]
    let hours_watched = round_decimals(agg.total_duration_sec as f64 / 3600.0, 1);

    let growth = compute_growth_metrics(
        agg.total_plays,
        hours_watched,
        agg.current_active_users,
        previous_plays,
        previous_duration_sec,
        previous_active_users,
    );

    let (peak_concurrent_streams, server_load_map) =
        compute_concurrency_timeline(&mut agg.events, tz, &time_range, days_count);

    Ok(assemble_dashboard_result(DashboardAssembly {
        days_count,
        total_users,
        total_media,
        hours_watched,
        peak_concurrent_streams,
        previous_plays,
        previous_active_users,
        today_plays,
        today_duration_sec,
        today_active_users,
        growth,
        agg,
        title_totals,
        server_load_map,
        completions,
        yearly_heatmap,
        seconds_by_month,
    }))
}

struct DashboardAssembly {
    days_count: i32,
    total_users: i64,
    total_media: i64,
    hours_watched: f64,
    peak_concurrent_streams: i32,
    previous_plays: i64,
    previous_active_users: i64,
    today_plays: i64,
    today_duration_sec: i64,
    today_active_users: i64,
    growth: GrowthMetrics,
    agg: AggregatedPlayback,
    title_totals: Vec<TitleTotal>,
    server_load_map: HashMap<String, i32>,
    completions: Vec<crate::parity::CompletionEntry>,
    yearly_heatmap: DashboardYearlyHeatmap,
    seconds_by_month: BTreeMap<(i32, u32), i64>,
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
        direct_play_percent: direct_play_share(ctx.agg.direct_play_count, ctx.agg.total_plays),
        peak_concurrent_streams: ctx.peak_concurrent_streams,
        total_plays: ctx.agg.total_plays,
        plays_growth: ctx.growth.plays_growth,
        previous_plays: ctx.previous_plays,
        current_active_users: ctx.agg.current_active_users,
        active_users_growth: ctx.growth.active_users_growth,
        previous_active_users: i32::try_from(ctx.previous_active_users).unwrap_or(i32::MAX),
        today_plays: ctx.today_plays,
        #[allow(clippy::cast_precision_loss)]
        today_hours: format!("{:.1}", ctx.today_duration_sec as f64 / 3600.0),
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
        top_media: build_top_media(ctx.title_totals),
        monthly_watch_data: build_monthly_watch_chart(&ctx.seconds_by_month),
        completion_data: build_completion_chart(completed_count, partial_count, abandoned_count),
        client_category_data: build_client_category_chart(&ctx.agg.client_cat_map),
        yearly_heatmap: ctx.yearly_heatmap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clients_fall_into_their_family() {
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
    fn resolutions_get_standard_labels() {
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
