//! Chart serialization builders for dashboard datasets.

use std::collections::{BTreeMap, HashMap};

use crate::parity::{CompletionEntry, round_decimals};

use super::aggregate::{AggregatedPlayback, TitleRef, TitleTotal, UserAgg};
use super::types::{
    DashboardActivityPoint, DashboardBreakdown, DashboardClientCat, DashboardDayPoint,
    DashboardHourlyPoint, DashboardMonthlyPoint, DashboardNamedValue, DashboardServerLoad,
    DashboardTopMedia, DashboardTopUser, DashboardTrendPoint,
};

pub(super) fn count_completion_buckets(completions: &[CompletionEntry]) -> (i64, i64, i64) {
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

pub(super) fn finalize_trend_datasets(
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

pub(super) fn build_hourly_chart(hourly_map: &[i64; 24]) -> Vec<DashboardHourlyPoint> {
    (0..24)
        .map(|i| DashboardHourlyPoint {
            hour: format!("{i:02}:00"),
            count: hourly_map[i],
        })
        .collect()
}

pub(super) fn build_day_of_week_chart(day_of_week_map: &[i64; 7]) -> Vec<DashboardDayPoint> {
    const DAY_NAMES: [&str; 7] = ["Dim", "Lun", "Mar", "Mer", "Jeu", "Ven", "Sam"];
    (0..7)
        .map(|i| DashboardDayPoint {
            day: DAY_NAMES[i].to_owned(),
            day_index: i32::try_from(i).unwrap_or(0),
            count: day_of_week_map[i],
        })
        .collect()
}

pub(super) fn build_platform_chart(
    platform_map: &HashMap<String, i64>,
) -> Vec<DashboardNamedValue> {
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

pub(super) fn build_client_category_chart(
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

pub(super) fn build_monthly_watch_chart(
    seconds_by_month: &BTreeMap<(i32, u32), i64>,
) -> Vec<DashboardMonthlyPoint> {
    #[allow(clippy::cast_precision_loss)]
    seconds_by_month
        .iter()
        .map(|(&(year, month0), &seconds)| DashboardMonthlyPoint {
            month: format!("{year}_{month0}"),
            hours: round_decimals(seconds as f64 / 3600.0, 1),
        })
        .collect()
}

pub(super) fn build_breakdown_and_pie(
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

pub(super) fn build_completion_chart(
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

pub(super) fn build_top_users(
    user_duration_map: &HashMap<String, UserAgg>,
) -> Vec<DashboardTopUser> {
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

/// An episode counts for its series and a track for its album.
fn shown_title(total: &TitleTotal) -> &TitleRef {
    [&total.grandparent, &total.parent]
        .into_iter()
        .find(|above| matches!(above.media_type.as_str(), "Series" | "MusicAlbum"))
        .unwrap_or(&total.media)
}

/// Titles with the most viewing time. The same title on two servers counts once,
/// and links to the copy watched the most.
pub(super) fn build_top_media(mut totals: Vec<TitleTotal>) -> Vec<DashboardTopMedia> {
    totals.sort_by(|a, b| {
        b.seconds
            .cmp(&a.seconds)
            .then_with(|| a.media.id.cmp(&b.media.id))
    });
    let mut positions: HashMap<(&str, &str), usize> = HashMap::new();
    let mut sums: Vec<(&TitleTotal, i64, i64)> = Vec::new();
    for total in &totals {
        let shown = shown_title(total);
        let position = *positions
            .entry((&shown.media_type, &shown.title))
            .or_insert_with(|| {
                sums.push((total, 0, 0));
                sums.len() - 1
            });
        sums[position].1 += total.seconds;
        sums[position].2 += total.plays;
    }
    sums.sort_by_key(|&(_, seconds, _)| std::cmp::Reverse(seconds));
    sums.into_iter()
        .filter(|&(_, seconds, _)| seconds > 0)
        .take(5)
        .map(|(total, seconds, plays)| {
            let shown = shown_title(total);
            #[allow(clippy::cast_precision_loss)]
            DashboardTopMedia {
                id: shown.id.clone(),
                server_id: total.server_id.clone(),
                jellyfin_media_id: shown.jellyfin_media_id.clone(),
                title: shown.title.clone(),
                media_type: shown.media_type.clone(),
                hours: round_decimals(seconds as f64 / 3600.0, 1),
                plays,
            }
        })
        .collect()
}
