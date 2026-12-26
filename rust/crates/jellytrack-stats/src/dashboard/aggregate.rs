//! In-memory playback aggregation, concurrency sweep, and chart builders for
//! the dashboard dataset.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Days, Timelike};
use chrono_tz::Tz;

use super::categorize_client;
use super::types::DashboardTrendPoint;
use crate::parity::bump;

pub(super) struct PlaybackRawRow {
    pub(super) started_at: DateTime<Tz>,
    pub(super) duration_watched: i64,
    pub(super) play_method: String,
    pub(super) client_name: String,
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) jellyfin_user_id: String,
    pub(super) media_type: String,
    pub(super) parent_id: String,
}

#[derive(Default)]
pub(super) struct UserAgg {
    pub(super) username: String,
    pub(super) jellyfin_user_id: String,
    pub(super) sec: i64,
}

pub(super) struct AggregatedPlayback {
    pub(super) total_plays: i64,
    pub(super) total_duration_sec: i64,
    pub(super) direct_play_count: i64,
    pub(super) current_active_users: i32,
    pub(super) movie_views: i64,
    pub(super) series_views: i64,
    pub(super) music_views: i64,
    pub(super) books_views: i64,
    pub(super) movie_sec: i64,
    pub(super) series_sec: i64,
    pub(super) music_sec: i64,
    pub(super) books_sec: i64,
    pub(super) trend_map: HashMap<String, DashboardTrendPoint>,
    pub(super) trend_keys: Vec<String>,
    pub(super) hourly_map: [i64; 24],
    pub(super) day_of_week_map: [i64; 7],
    pub(super) platform_map: HashMap<String, i64>,
    pub(super) client_cat_map: HashMap<&'static str, i64>,
    pub(super) monthly_watch_map: HashMap<(i32, u32), f64>,
    pub(super) user_duration_map: HashMap<String, UserAgg>,
    pub(super) events: Vec<i64>,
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
        trend_map.reserve(24);
        trend_keys.reserve(24);
        for h in 0..24 {
            let k = format!("{h:02}:00");
            trend_map.insert(k.clone(), empty_trend_point(k.clone()));
            trend_keys.push(k);
        }
    } else if days_count > 0 && days_count <= 90 {
        let cap = usize::try_from(days_count).unwrap_or(0);
        trend_map.reserve(cap);
        trend_keys.reserve(cap);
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

fn record_media_family<'a>(
    counters: &mut FamilyCounters,
    tp: &mut DashboardTrendPoint,
    series_tracker: &mut HashMap<String, HashSet<&'a str>>,
    b_key: &str,
    item: &'a PlaybackRawRow,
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
            "unknown"
        } else {
            item.parent_id.as_str()
        };
        let inserted = if let Some(set) = series_tracker.get_mut(b_key) {
            set.insert(series_key)
        } else {
            let mut set = HashSet::new();
            let ok = set.insert(series_key);
            series_tracker.insert(b_key.to_owned(), set);
            ok
        };
        if inserted {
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

fn record_user_duration(users: &mut HashMap<String, UserAgg>, item: &PlaybackRawRow) {
    if let Some(entry) = users.get_mut(&item.user_id) {
        entry.username.clone_from(&item.username);
        entry.jellyfin_user_id.clone_from(&item.jellyfin_user_id);
        entry.sec += item.duration_watched;
    } else {
        users.insert(
            item.user_id.clone(),
            UserAgg {
                username: item.username.clone(),
                jellyfin_user_id: item.jellyfin_user_id.clone(),
                sec: item.duration_watched,
            },
        );
    }
}

pub(super) fn aggregate_playback_rows(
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
    let mut monthly_watch_map: HashMap<(i32, u32), f64> = HashMap::new();
    let mut series_tracker: HashMap<String, HashSet<&str>> = HashMap::new();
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
        if let Some(tp) = trend_map.get_mut(&b_key) {
            record_media_family(&mut family, tp, &mut series_tracker, &b_key, item, h_hours);
        } else {
            let mut tp = empty_trend_point(b_key.clone());
            record_media_family(
                &mut family,
                &mut tp,
                &mut series_tracker,
                &b_key,
                item,
                h_hours,
            );
            trend_map.insert(b_key.clone(), tp);
            trend_keys.push(b_key);
        }

        let hr = item.started_at.hour() as usize;
        if hr < 24 {
            hourly_map[hr] += 1;
        }
        let dow = item.started_at.weekday().num_days_from_sunday() as usize;
        if dow < 7 {
            day_of_week_map[dow] += 1;
        }

        bump(&mut platform_map, &item.client_name);
        *client_cat_map
            .entry(categorize_client(&item.client_name))
            .or_insert(0) += 1;

        let m_key = (item.started_at.year(), item.started_at.month0());
        *monthly_watch_map.entry(m_key).or_insert(0.0) += h_hours;

        if !item.user_id.is_empty() {
            record_user_duration(&mut user_duration_map, item);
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

pub(super) fn compute_concurrency_timeline(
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
            if let Some(slot) = server_load_map.get_mut(&k) {
                if current > *slot {
                    *slot = current;
                }
            } else {
                server_load_map.insert(k, current.max(0));
            }
        }
    }

    (peak, server_load_map)
}
