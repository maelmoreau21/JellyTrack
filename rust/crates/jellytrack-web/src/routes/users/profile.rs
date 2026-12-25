//! User profile aggregations, 30-day activity, cumulative completion, history
//! filtering/pagination/enrichment, reconnection tagging, and media subtitle resolution.
//!
//! Mirrors Go's `internal/api/users_profile.go` and `enrichHistory` from
//! `internal/api/history_recovery.go`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::BuildHasher;

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, TimeZone as _, Timelike as _, Utc};
use chrono_tz::Tz;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, format_utc, list_text, parse_time};
use jellytrack_stats::filter::configured_timezone;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, Row};

use crate::library_access::SqlFilterClause;
use crate::responses::{bounded_int, parse_string_list};
use crate::state::AppState;

/// Single playback history session row used by profile card & chart aggregators.
#[derive(Debug, Clone, Default)]
pub struct ProfileSession {
    /// Playback history ID.
    pub id: String,
    /// Media row ID.
    pub media_id: String,
    /// External Jellyfin media ID.
    pub jellyfin_media_id: String,
    /// Media title.
    pub title: String,
    /// Media type (`Movie`, `Episode`, `Audio`, etc.).
    pub kind: String,
    /// Event source (`playback` or `download`).
    pub source: String,
    /// Play method (`DirectPlay`, `DirectStream`, `Transcode`, `Download`).
    pub method: String,
    /// Session start timestamp string.
    pub started: String,
    /// Optional session end timestamp string.
    pub ended: Option<String>,
    /// Optional client application name.
    pub client: Option<String>,
    /// Optional device name.
    pub device: Option<String>,
    /// Optional JSON-encoded genre array string.
    pub genres: Option<String>,
    /// Duration watched in seconds.
    pub duration: i64,
    /// Media runtime in milliseconds.
    pub runtime: i64,
    /// Optional bitrate (bps or kbps).
    pub bitrate: Option<i64>,
    /// Owning user ID.
    pub user_id: String,
    /// Owning server ID.
    pub server_id: String,
}

/// Name/count pair used in profile genre and client breakdowns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProfileCount {
    /// Label name.
    pub name: String,
    /// Occurrence count.
    pub count: usize,
}

struct ProfileHistoryItemRow {
    id: String,
    media_id: String,
    started_at: String,
    ended_at: Option<String>,
    duration_watched: i64,
    play_method: String,
    event_source: String,
    client_name: Option<String>,
    device_name: Option<String>,
    ip_address: Option<String>,
    country: Option<String>,
    city: Option<String>,
    audio_language: Option<String>,
    audio_codec: Option<String>,
    subtitle_language: Option<String>,
    subtitle_codec: Option<String>,
    bitrate: Option<i64>,
    pause_count: i64,
    audio_changes: i64,
    subtitle_changes: i64,
    seek_count: i64,
    rewatch_count: i64,
    speed_change_count: i64,
    max_playback_rate: Option<f64>,
    title: String,
    kind: String,
    jellyfin_media_id: Option<String>,
    resolution: Option<String>,
    parent_id: Option<String>,
    artist: Option<String>,
    library_name: Option<String>,
    media_duration_ms: i64,
    user_id: String,
    server_id: String,
    video_codec: Option<String>,
    is_active: bool,
}

macro_rules! impl_profile_from_row {
    ($row_ty:ty) => {
        impl<'r> FromRow<'r, $row_ty> for ProfileSession {
            fn from_row(row: &'r $row_ty) -> Result<Self, sqlx::Error> {
                Ok(Self {
                    id: row.try_get(0)?,
                    media_id: row.try_get(1)?,
                    duration: row.try_get(2)?,
                    started: row.try_get(3)?,
                    ended: row.try_get(4)?,
                    source: row.try_get(5)?,
                    method: row.try_get(6)?,
                    client: row.try_get(7)?,
                    device: row.try_get(8)?,
                    bitrate: row.try_get(9)?,
                    jellyfin_media_id: row.try_get(10)?,
                    title: row.try_get(11)?,
                    kind: row.try_get(12)?,
                    runtime: row.try_get(13)?,
                    genres: row.try_get(14)?,
                    user_id: row.try_get(15)?,
                    server_id: row.try_get(16)?,
                })
            }
        }

        impl<'r> FromRow<'r, $row_ty> for ProfileHistoryItemRow {
            fn from_row(row: &'r $row_ty) -> Result<Self, sqlx::Error> {
                Ok(Self {
                    id: row.try_get("id")?,
                    media_id: row.try_get("media_id")?,
                    started_at: row.try_get("started_at")?,
                    ended_at: row.try_get("ended_at")?,
                    duration_watched: row.try_get("duration_watched")?,
                    play_method: row.try_get("play_method")?,
                    event_source: row.try_get("event_source")?,
                    client_name: row.try_get("client_name")?,
                    device_name: row.try_get("device_name")?,
                    ip_address: row.try_get("ip_address")?,
                    country: row.try_get("country")?,
                    city: row.try_get("city")?,
                    audio_language: row.try_get("audio_language")?,
                    audio_codec: row.try_get("audio_codec")?,
                    subtitle_language: row.try_get("subtitle_language")?,
                    subtitle_codec: row.try_get("subtitle_codec")?,
                    bitrate: row.try_get("bitrate")?,
                    pause_count: row.try_get("pause_count")?,
                    audio_changes: row.try_get("audio_changes")?,
                    subtitle_changes: row.try_get("subtitle_changes")?,
                    seek_count: row.try_get("seek_count")?,
                    rewatch_count: row.try_get("rewatch_count")?,
                    speed_change_count: row.try_get("speed_change_count")?,
                    max_playback_rate: row.try_get("max_playback_rate")?,
                    title: row.try_get("title")?,
                    kind: row.try_get("kind")?,
                    jellyfin_media_id: row.try_get("jellyfin_media_id")?,
                    resolution: row.try_get("resolution")?,
                    parent_id: row.try_get("parent_id")?,
                    artist: row.try_get("artist")?,
                    library_name: row.try_get("library_name")?,
                    media_duration_ms: row.try_get("media_duration_ms")?,
                    user_id: row.try_get("user_id")?,
                    server_id: row.try_get("server_id")?,
                    video_codec: row.try_get("video_codec")?,
                    is_active: row.try_get("is_active")?,
                })
            }
        }
    };
}

impl_profile_from_row!(sqlx::sqlite::SqliteRow);
impl_profile_from_row!(sqlx::postgres::PgRow);

type FilterFacetRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

type TelemetryEnrichRow = (String, String, i64, String, Option<String>);

/// Builds the scoped SQL `WHERE` predicate and bind args for `(user_id, server_id)`
/// combined with the request's library access clause.
pub fn profile_library_scope(
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
) -> (String, Vec<String>) {
    let clause = format!(r#"p."userId"=? AND p."serverId"=? AND ({})"#, access.clause);
    let mut args = Vec::with_capacity(2 + access.args.len());
    args.push(user_id.to_owned());
    args.push(server_id.to_owned());
    args.extend(access.args.iter().cloned());
    (clause, args)
}

/// Loads all profile sections (`stats`, `activity30d`, `charts`, `history`, `totalPlays`,
/// `totalDurationMs`) for an authorized `(user_id, server_id)`.
pub async fn user_profile_data<S: BuildHasher>(
    state: &AppState,
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
    query: &HashMap<String, String, S>,
    server_scope: &[String],
) -> Result<Map<String, Value>, sqlx::Error> {
    let (scope, args) = profile_library_scope(user_id, server_id, access);
    let genres_expr = list_text(state.driver(), r#"m."genres""#);
    let sql = state.db.bind(&format!(
        r#"SELECT p."id", p."mediaId", CAST(p."durationWatched" AS BIGINT), CAST(p."startedAt" AS TEXT), CAST(p."endedAt" AS TEXT), p."eventSource", p."playMethod", p."clientName", p."deviceName", CAST(p."bitrate" AS BIGINT), COALESCE(m."jellyfinMediaId", ''), COALESCE(m."title", ''), COALESCE(m."type", ''), COALESCE(CAST(m."durationMs" AS BIGINT), 0), {genres_expr}, p."userId", p."serverId"
 FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
 WHERE {scope}
 ORDER BY p."startedAt", p."id""#
    ));

    let sessions: Vec<ProfileSession> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&sql);
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
            for arg in &args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    let total_plays = sessions.len();
    let total_duration: i64 = sessions.iter().map(|s| s.duration).sum();

    let tz = configured_timezone();
    let now = Utc::now();
    let (card_stats, activity, mut charts) = aggregate_profile_sessions(&sessions, now, tz);

    if !server_scope.is_empty() && !server_scope.iter().any(|id| id == server_id) {
        let (_, _, empty_charts) = aggregate_profile_sessions(&[], now, tz);
        charts = empty_charts;
    }

    let hist = profile_history(state, user_id, server_id, access, query).await?;

    let mut out = Map::new();
    out.insert("stats".to_owned(), card_stats);
    out.insert("activity30d".to_owned(), Value::Array(activity));
    out.insert("charts".to_owned(), charts);
    out.insert("history".to_owned(), hist);
    out.insert("totalPlays".to_owned(), json!(total_plays));
    out.insert("totalDurationMs".to_owned(), json!(total_duration * 1000));
    Ok(out)
}

/// Orders counted labels descending by count, breaking ties by first-seen insertion order
/// (when provided) or case-insensitive alphabetical order.
pub fn ordered_profile_counts<S: BuildHasher>(
    counts: &HashMap<String, usize, S>,
    insertion: Option<&[String]>,
) -> Vec<ProfileCount> {
    let mut out: Vec<ProfileCount> = counts
        .iter()
        .map(|(name, &count)| ProfileCount {
            name: name.clone(),
            count,
        })
        .collect();

    let positions: HashMap<&str, usize> = insertion.map_or_default(|order| {
        order
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect()
    });

    out.sort_by(|a, b| {
        b.count.cmp(&a.count).then_with(|| {
            if insertion.is_some() {
                let pa = positions
                    .get(a.name.as_str())
                    .copied()
                    .unwrap_or(usize::MAX);
                let pb = positions
                    .get(b.name.as_str())
                    .copied()
                    .unwrap_or(usize::MAX);
                pa.cmp(&pb)
            } else {
                a.name.to_lowercase().cmp(&b.name.to_lowercase())
            }
        })
    });
    out
}

/// Returns the top-counted label or `fallback` when empty.
pub fn top_profile_count<S: BuildHasher>(
    counts: &HashMap<String, usize, S>,
    fallback: &str,
    insertion: Option<&[String]>,
) -> String {
    ordered_profile_counts(counts, insertion)
        .into_iter()
        .next()
        .map_or_else(|| fallback.to_owned(), |item| item.name)
}

/// Evaluates cumulative completion percentage and bucket (`completed`, `partial`,
/// `abandoned`, `skipped`) matching Go's `profileCompletion`.
pub fn profile_completion(watched: i64, runtime: i64, kind: &str) -> (f64, &'static str) {
    if watched <= 0 || runtime <= 0 {
        return (0.0, "skipped");
    }
    let pct = (to_f64(watched) * 100_000.0 / to_f64(runtime)).min(100.0);
    let (complete, partial, abandoned) = match kind {
        "Audio" | "Track" | "MusicAlbum" => (60.0, 30.0, 12.0),
        _ => (80.0, 20.0, 10.0),
    };
    if pct >= complete {
        (pct, "completed")
    } else if pct >= partial {
        (pct, "partial")
    } else if pct >= abandoned {
        (pct, "abandoned")
    } else {
        (pct, "skipped")
    }
}

#[derive(Default)]
struct TotalMedia {
    seconds: i64,
    runtime: i64,
    title: String,
    jid: String,
    kind: String,
    count: usize,
    genres: Vec<String>,
    genre_source: String,
}

/// Computes `(stats, activity30d, charts)` from a slice of [`ProfileSession`]s.
///
/// Mirrors Go's `aggregateProfileSessions` / `aggregateProfileStream` exactly.
#[allow(clippy::too_many_lines)]
pub fn aggregate_profile_sessions(
    sessions: &[ProfileSession],
    now: DateTime<Utc>,
    tz: Tz,
) -> (Value, Vec<Value>, Value) {
    let mut clients: HashMap<String, usize> = HashMap::new();
    let mut devices: HashMap<String, usize> = HashMap::new();
    let mut genres: HashMap<String, usize> = HashMap::new();
    let mut formats: HashMap<String, usize> = HashMap::new();
    let mut all_clients: HashMap<String, usize> = HashMap::new();
    let mut all_genres: HashMap<String, usize> = HashMap::new();

    let mut client_order: Vec<String> = Vec::new();
    let mut device_order: Vec<String> = Vec::new();
    let mut genre_order: Vec<String> = Vec::new();
    let mut format_order: Vec<String> = Vec::new();
    let mut all_client_order: Vec<String> = Vec::new();
    let mut all_genre_order: Vec<String> = Vec::new();

    let mut day_order: Vec<usize> = Vec::new();
    let mut hour_order: Vec<usize> = Vec::new();
    let mut most_order: Vec<String> = Vec::new();

    let add_count = |counts: &mut HashMap<String, usize>, order: &mut Vec<String>, key: &str| {
        let entry = counts.entry(key.to_owned()).or_insert(0);
        if *entry == 0 {
            order.push(key.to_owned());
        }
        *entry += 1;
    };

    let mut days = [0_usize; 7];
    let mut hours = [0_usize; 24];
    let mut card_days = [0_usize; 7];
    let mut card_hours = [0_usize; 24];

    let mut unique_dates: BTreeSet<NaiveDate> = BTreeSet::new();
    let mut unique_movies: HashSet<String> = HashSet::new();
    let mut unique_episodes: HashSet<String> = HashSet::new();
    let mut unique_audio: HashSet<String> = HashSet::new();

    let mut all_media: HashMap<String, TotalMedia> = HashMap::new();
    let mut card_media: HashMap<String, TotalMedia> = HashMap::new();
    let mut most_media: HashMap<String, TotalMedia> = HashMap::new();

    let mut seconds: i64 = 0;
    let mut count: usize = 0;
    let mut direct: usize = 0;
    let mut bitrate_count: usize = 0;
    let mut all_count: usize = 0;
    let mut bitrate_sum: f64 = 0.0;
    let mut last_active = String::new();

    let today_local = now.with_timezone(&tz).date_naive();
    let window_start = today_local - Duration::days(29);
    let window_end_excl = today_local + Duration::days(1);
    let mut activity_seconds: HashMap<NaiveDate, i64> = HashMap::new();

    for s in sessions {
        all_count += 1;
        let completion_key = format!("{}::{}::{}", s.user_id, s.server_id, s.media_id);
        let started_ms = parse_time_ms(&s.started);
        let local_dt = if started_ms > 0 {
            DateTime::<Utc>::from_timestamp_millis(started_ms).map(|dt| dt.with_timezone(&tz))
        } else {
            None
        };

        if let Some(dt) = local_dt {
            let wd = usize::try_from(dt.weekday().num_days_from_sunday()).unwrap_or(0);
            let hr = usize::try_from(dt.hour()).unwrap_or(0);
            days[wd] += 1;
            hours[hr] += 1;
        }

        if s.method == "DirectPlay" {
            direct += 1;
        }

        let client_name = s
            .client
            .as_deref()
            .filter(|c| !c.is_empty())
            .unwrap_or("Unknown Client");
        add_count(&mut all_clients, &mut all_client_order, client_name);

        if let Some(b_raw) = s.bitrate
            && b_raw > 0
        {
            let mut b = to_f64(b_raw);
            if b >= 10_000.0 {
                b /= 1000.0;
            }
            bitrate_sum += b.round();
            bitrate_count += 1;
        }

        let media_entry = all_media
            .entry(completion_key.clone())
            .or_insert_with(|| TotalMedia {
                runtime: s.runtime,
                kind: s.kind.clone(),
                ..TotalMedia::default()
            });
        let raw_genres = s.genres.as_deref().unwrap_or_default();
        if media_entry.genre_source != raw_genres {
            media_entry.genres = parse_string_list(raw_genres);
            raw_genres.clone_into(&mut media_entry.genre_source);
        }
        let parsed_genres = media_entry.genres.clone();
        for g in &parsed_genres {
            if !g.is_empty() {
                add_count(&mut all_genres, &mut all_genre_order, g);
            }
        }
        media_entry.seconds += s.duration;

        if let Some(dt) = local_dt {
            let d = dt.date_naive();
            if d >= window_start && d < window_end_excl {
                *activity_seconds.entry(d).or_insert(0) += s.duration;
            }
        }

        let ref_ts = s.ended.as_deref().unwrap_or(&s.started);
        if parse_time_ms(ref_ts) > parse_time_ms(&last_active) {
            ref_ts.clone_into(&mut last_active);
        }

        if s.source != "download" && s.duration < 60 {
            continue;
        }

        seconds += s.duration;
        count += 1;
        if let Some(c) = s.client.as_deref().filter(|c| !c.is_empty()) {
            add_count(&mut clients, &mut client_order, c);
        }
        if let Some(d) = s.device.as_deref().filter(|d| !d.is_empty()) {
            add_count(&mut devices, &mut device_order, d);
        }
        for g in &parsed_genres {
            add_count(&mut genres, &mut genre_order, g);
        }
        if !s.kind.is_empty() {
            add_count(&mut formats, &mut format_order, &s.kind);
        }

        if let Some(dt) = local_dt {
            let wd = usize::try_from(dt.weekday().num_days_from_sunday()).unwrap_or(0);
            let hr = usize::try_from(dt.hour()).unwrap_or(0);
            if card_days[wd] == 0 {
                day_order.push(wd);
            }
            if card_hours[hr] == 0 {
                hour_order.push(hr);
            }
            card_days[wd] += 1;
            card_hours[hr] += 1;
            unique_dates.insert(dt.date_naive());
        }

        if !s.jellyfin_media_id.is_empty() {
            match s.kind.as_str() {
                "Movie" => {
                    unique_movies.insert(s.jellyfin_media_id.clone());
                }
                "Episode" => {
                    unique_episodes.insert(s.jellyfin_media_id.clone());
                }
                "Audio" => {
                    unique_audio.insert(s.jellyfin_media_id.clone());
                }
                _ => {}
            }
            let entry = most_media
                .entry(s.jellyfin_media_id.clone())
                .or_insert_with(|| {
                    most_order.push(s.jellyfin_media_id.clone());
                    TotalMedia {
                        title: s.title.clone(),
                        jid: s.jellyfin_media_id.clone(),
                        ..TotalMedia::default()
                    }
                });
            entry.seconds += s.duration;
            entry.count += 1;
        }

        let cm = card_media
            .entry(completion_key)
            .or_insert_with(|| TotalMedia {
                runtime: s.runtime,
                kind: s.kind.clone(),
                ..TotalMedia::default()
            });
        cm.seconds += s.duration;
    }

    let mut completion_counts: HashMap<&str, usize> = HashMap::new();
    for m in all_media.values() {
        let (_, bucket) = profile_completion(m.seconds, m.runtime, &m.kind);
        if bucket != "skipped" {
            *completion_counts.entry(bucket).or_insert(0) += 1;
        }
    }

    let mut avg_completion = 0.0;
    for m in card_media.values() {
        let (pct, _) = profile_completion(m.seconds, m.runtime, &m.kind);
        avg_completion += pct;
    }
    if !card_media.is_empty() {
        avg_completion = (avg_completion / usize_to_f64(card_media.len())).round();
    }

    let mut peak_day: Option<usize> = None;
    for &d in &day_order {
        if card_days[d] > 0 && peak_day.is_none_or(|pd| card_days[d] > card_days[pd]) {
            peak_day = Some(d);
        }
    }
    let mut peak_hour: usize = hour_order.first().copied().unwrap_or(0);
    for &hr in &hour_order {
        if card_hours[hr] > card_hours[peak_hour] {
            peak_hour = hr;
        }
    }

    let mut streak: usize = 0;
    let mut best_streak: usize = 0;
    let mut prev_date: Option<NaiveDate> = None;
    for d in unique_dates {
        if prev_date.is_some_and(|p| d.signed_duration_since(p) == Duration::days(1)) {
            streak += 1;
        } else {
            streak = 1;
        }
        if streak > best_streak {
            best_streak = streak;
        }
        prev_date = Some(d);
    }

    let mut most_watched = Value::Null;
    let mut most_seconds: i64 = 0;
    for key in &most_order {
        if let Some(m) = most_media.get(key)
            && (most_watched.is_null() || m.seconds > most_seconds)
        {
            most_seconds = m.seconds;
            most_watched = json!({
                "title": m.title,
                "jellyfinMediaId": m.jid,
                "sessionsCount": m.count,
                "minutes": round_i64(to_f64(m.seconds) / 60.0),
            });
        }
    }

    let top_genres: Vec<String> = ordered_profile_counts(&genres, Some(&genre_order))
        .into_iter()
        .take(3)
        .map(|g| g.name)
        .collect();

    let effective_active = if count > 0 && !last_active.is_empty() {
        Value::String(last_active)
    } else {
        Value::Null
    };

    let avg_minutes = if count > 0 {
        round_i64(to_f64(seconds) / usize_to_f64(count) / 60.0)
    } else {
        0
    };

    let stats = json!({
        "totalHours": (to_f64(seconds) / 360.0).round() / 10.0,
        "sessionsCount": count,
        "avgSessionMinutes": avg_minutes,
        "topGenres": top_genres,
        "averageCompletion": avg_completion,
        "peakDay": peak_day,
        "peakHour": peak_hour,
        "bestStreak": best_streak,
        "uniqueMovies": unique_movies.len(),
        "uniqueEpisodes": unique_episodes.len(),
        "uniqueAudio": unique_audio.len(),
        "favoriteFormat": top_profile_count(&formats, "N/A", Some(&format_order)),
        "mostWatched": most_watched,
        "favoriteClient": top_profile_count(&clients, "N/A", Some(&client_order)),
        "favoriteDevice": top_profile_count(&devices, "N/A", Some(&device_order)),
        "lastActive": effective_active,
    });

    let mut activity = Vec::with_capacity(30);
    for i in (0..=29).rev() {
        let d = today_local - Duration::days(i);
        let secs = activity_seconds.get(&d).copied().unwrap_or(0);
        activity.push(json!({
            "date": format!("{}/{}", d.day(), d.month()),
            "hours": (to_f64(secs) / 360.0).round() / 10.0,
        }));
    }

    let day_data: Vec<Value> = days
        .iter()
        .enumerate()
        .map(|(d, &c)| json!({"day": d, "count": c}))
        .collect();
    let hour_data: Vec<Value> = hours
        .iter()
        .enumerate()
        .map(|(h, &c)| json!({"hour": h, "count": c}))
        .collect();
    let mut completion = Vec::new();
    for name in ["completed", "partial", "abandoned"] {
        if let Some(&c) = completion_counts.get(name)
            && c > 0
        {
            completion.push(json!({"name": name, "value": c}));
        }
    }

    let chart_genres: Vec<ProfileCount> =
        ordered_profile_counts(&all_genres, Some(&all_genre_order))
            .into_iter()
            .take(10)
            .collect();

    let ratio = if all_count > 0 {
        round_i64(usize_to_f64(direct) * 100.0 / usize_to_f64(all_count))
    } else {
        100
    };
    let avg_bitrate = if bitrate_count > 0 {
        json!((bitrate_sum / usize_to_f64(bitrate_count)).round())
    } else {
        Value::Null
    };

    let charts = json!({
        "hasHistory": all_count > 0,
        "dayOfWeek": day_data,
        "hours": hour_data,
        "completion": completion,
        "genres": chart_genres,
        "favoriteClient": top_profile_count(&all_clients, "Aucun", Some(&all_client_order)),
        "directPlayRatio": ratio,
        "averageBitrateKbps": avg_bitrate,
    });

    (stats, activity, charts)
}

enum SqlVal {
    Text(String),
    Timestamp(DateTime<Utc>),
}

/// Paginated, filterable, telemetry-enriched profile playback history.
#[allow(clippy::too_many_lines)]
pub async fn profile_history<S: BuildHasher>(
    state: &AppState,
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
    query: &HashMap<String, String, S>,
) -> Result<Value, sqlx::Error> {
    let (scope, scope_args) = profile_library_scope(user_id, server_id, access);
    let mut clauses = vec![scope.clone()];
    let mut args: Vec<SqlVal> = scope_args.iter().cloned().map(SqlVal::Text).collect();

    if query.get("hideZapped").map(String::as_str) != Some("false") {
        clauses.push(
            r#"(p."eventSource"='download' OR p."durationWatched">=60 OR p."endedAt" IS NULL)"#
                .to_owned(),
        );
    }

    if let Some(text) = query
        .get("query")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        clauses.push(
            r#"(LOWER(m."title") LIKE LOWER(?) OR LOWER(p."ipAddress") LIKE LOWER(?) OR LOWER(p."clientName") LIKE LOWER(?))"#.to_owned(),
        );
        let pattern = format!("%{text}%");
        for _ in 0..3 {
            args.push(SqlVal::Text(pattern.clone()));
        }
    }

    if let Some(kinds) = query.get("type").filter(|s| !s.is_empty()) {
        let mut marks = Vec::new();
        for kind in kinds.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            marks.push("?");
            args.push(SqlVal::Text(kind.to_owned()));
        }
        if !marks.is_empty() {
            clauses.push(format!(r#"m."type" IN ({})"#, marks.join(",")));
        }
    }

    for (key, column, alias) in [
        ("client", "clientName", "p"),
        ("resolution", "resolution", "m"),
        ("playMethod", "playMethod", "p"),
    ] {
        if let Some(value) = query.get(key).filter(|s| !s.is_empty()) {
            let values: Vec<&str> = value
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .collect();
            let mut predicates = Vec::new();
            for selected in &values {
                let exact = key == "playMethod" || (key == "client" && values.len() > 1);
                if exact {
                    predicates.push(format!(r#"LOWER({alias}."{column}") = LOWER(?)"#));
                    args.push(SqlVal::Text((*selected).to_owned()));
                } else {
                    predicates.push(format!(r#"LOWER({alias}."{column}") LIKE LOWER(?)"#));
                    args.push(SqlVal::Text(format!("%{selected}%")));
                }
            }
            if !predicates.is_empty() {
                clauses.push(format!("({})", predicates.join(" OR ")));
            }
        }
    }

    for (key, col_a, col_b) in [
        ("audio", "audioCodec", "audioLanguage"),
        ("subtitle", "subtitleCodec", "subtitleLanguage"),
    ] {
        if let Some(val) = query.get(key).filter(|s| !s.is_empty()) {
            let mut predicates = Vec::new();
            for selected in val.split(',').map(str::trim).filter(|v| !v.is_empty()) {
                predicates.push(format!(
                    r#"(LOWER(p."{col_a}") LIKE LOWER(?) OR LOWER(p."{col_b}") LIKE LOWER(?))"#
                ));
                let pat = format!("%{selected}%");
                args.push(SqlVal::Text(pat.clone()));
                args.push(SqlVal::Text(pat));
            }
            if !predicates.is_empty() {
                clauses.push(format!("({})", predicates.join(" OR ")));
            }
        }
    }

    let tz = configured_timezone();
    for (key, op, next_day) in [("dateFrom", ">=", false), ("dateTo", "<", true)] {
        if let Some(raw) = query.get(key).filter(|s| !s.is_empty())
            && let Ok(mut d) = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        {
            if next_day {
                d += Duration::days(1);
            }
            let local_midnight = d.and_hms_opt(0, 0, 0).unwrap_or_default();
            let utc_dt = tz
                .from_local_datetime(&local_midnight)
                .earliest()
                .map_or_else(|| local_midnight.and_utc(), |dt| dt.with_timezone(&Utc));
            if state.driver() == DatabaseDriver::Postgres {
                clauses.push(format!(r#"p."startedAt" {op} ?"#));
                args.push(SqlVal::Timestamp(utc_dt));
            } else {
                clauses.push(format!(r#"datetime(p."startedAt") {op} datetime(?)"#));
                args.push(SqlVal::Text(format_utc(utc_dt)));
            }
        }
    }

    let base = format!(
        r#" FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {}"#,
        clauses.join(" AND ")
    );

    let count_sql = state.db.bind(&format!("SELECT COUNT(*){base}"));
    let total: i64 = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for arg in &args {
                q = match arg {
                    SqlVal::Text(s) => q.bind(s),
                    SqlVal::Timestamp(dt) => q.bind(format_utc(*dt)),
                };
            }
            q.fetch_one(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(&count_sql);
            for arg in &args {
                q = match arg {
                    SqlVal::Text(s) => q.bind(s),
                    SqlVal::Timestamp(dt) => q.bind(*dt),
                };
            }
            q.fetch_one(pool).await?
        }
    };

    let mut limit: i64 = 50;
    let mut total_pages = (total + limit - 1) / limit;
    if total_pages < 1 {
        total_pages = 1;
    }
    let page_raw = query
        .get("page")
        .filter(|s| !s.is_empty())
        .or_else(|| query.get("historyPage"))
        .map(String::as_str);
    let mut pg = bounded_int(page_raw, 1, 1, 100_000_000);
    if pg > total_pages {
        pg = total_pages;
    }
    let mut offset = (pg - 1) * limit;
    if query.get("export").map(String::as_str) == Some("true") {
        limit = total;
        offset = 0;
        pg = 1;
        total_pages = 1;
    }

    let order = match query.get("sort").map(String::as_str) {
        Some("date_asc") => r#"p."startedAt" ASC, p."id" ASC"#,
        Some("duration_desc") => r#"p."durationWatched" DESC, p."id" DESC"#,
        Some("duration_asc") => r#"p."durationWatched" ASC, p."id" ASC"#,
        _ => r#"p."startedAt" DESC, p."id" DESC"#,
    };

    let items_sql = state.db.bind(&format!(
        r#"SELECT p."id" AS id, p."mediaId" AS media_id, CAST(p."startedAt" AS TEXT) AS started_at, CAST(p."endedAt" AS TEXT) AS ended_at, CAST(p."durationWatched" AS BIGINT) AS duration_watched, p."playMethod" AS play_method, p."eventSource" AS event_source, p."clientName" AS client_name, p."deviceName" AS device_name, p."ipAddress" AS ip_address, p."country" AS country, p."city" AS city, p."audioLanguage" AS audio_language, p."audioCodec" AS audio_codec, p."subtitleLanguage" AS subtitle_language, p."subtitleCodec" AS subtitle_codec, CAST(p."bitrate" AS BIGINT) AS bitrate, CAST(p."pauseCount" AS BIGINT) AS pause_count, CAST(p."audioChanges" AS BIGINT) AS audio_changes, CAST(p."subtitleChanges" AS BIGINT) AS subtitle_changes, CAST(p."seekCount" AS BIGINT) AS seek_count, CAST(p."rewatchCount" AS BIGINT) AS rewatch_count, CAST(p."speedChangeCount" AS BIGINT) AS speed_change_count, p."maxPlaybackRate" AS max_playback_rate, COALESCE(m."title", '') AS title, COALESCE(m."type", '') AS kind, m."jellyfinMediaId" AS jellyfin_media_id, m."resolution" AS resolution, m."parentId" AS parent_id, m."artist" AS artist, m."libraryName" AS library_name, COALESCE(CAST(m."durationMs" AS BIGINT), 0) AS media_duration_ms, p."userId" AS user_id, p."serverId" AS server_id,
 (SELECT a."videoCodec" FROM "ActiveStream" a WHERE a."userId"=p."userId" AND a."serverId"=p."serverId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL)) ORDER BY a."startedAt" DESC LIMIT 1) AS video_codec,
 EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."userId"=p."userId" AND a."serverId"=p."serverId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL))) AS is_active
 {base} ORDER BY {order} LIMIT ? OFFSET ?"#
    ));

    let rows: Vec<ProfileHistoryItemRow> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&items_sql);
            for arg in &args {
                q = match arg {
                    SqlVal::Text(s) => q.bind(s),
                    SqlVal::Timestamp(dt) => q.bind(format_utc(*dt)),
                };
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&items_sql);
            for arg in &args {
                q = match arg {
                    SqlVal::Text(s) => q.bind(s),
                    SqlVal::Timestamp(dt) => q.bind(*dt),
                };
            }
            q.bind(limit).bind(offset).fetch_all(pool).await?
        }
    };

    let mut items: Vec<Map<String, Value>> = rows
        .into_iter()
        .map(|row| {
            let kbps = row.bitrate.filter(|&b| b > 0).map_or(Value::Null, |b_raw| {
                let mut b = to_f64(b_raw);
                if b >= 10_000.0 {
                    b /= 1000.0;
                }
                json!(b.round())
            });

            let mut obj = Map::new();
            obj.insert("id".to_owned(), Value::String(row.id));
            obj.insert("mediaId".to_owned(), Value::String(row.media_id));
            obj.insert("userId".to_owned(), Value::String(row.user_id));
            obj.insert("serverId".to_owned(), Value::String(row.server_id));
            obj.insert("startedAt".to_owned(), Value::String(row.started_at));
            obj.insert(
                "endedAt".to_owned(),
                row.ended_at.map_or(Value::Null, Value::String),
            );
            obj.insert("durationWatched".to_owned(), json!(row.duration_watched));
            obj.insert("durationMs".to_owned(), json!(row.duration_watched * 1000));
            obj.insert("mediaDurationMs".to_owned(), json!(row.media_duration_ms));
            obj.insert("playMethod".to_owned(), Value::String(row.play_method));
            obj.insert("eventSource".to_owned(), Value::String(row.event_source));
            obj.insert("title".to_owned(), Value::String(row.title));
            obj.insert("type".to_owned(), Value::String(row.kind));
            obj.insert(
                "jellyfinMediaId".to_owned(),
                row.jellyfin_media_id.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "clientName".to_owned(),
                row.client_name.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "deviceName".to_owned(),
                row.device_name.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "ipAddress".to_owned(),
                row.ip_address.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "country".to_owned(),
                row.country.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "city".to_owned(),
                row.city.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "audioLanguage".to_owned(),
                row.audio_language.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "audioCodec".to_owned(),
                row.audio_codec.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "subtitleLanguage".to_owned(),
                row.subtitle_language.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "subtitleCodec".to_owned(),
                row.subtitle_codec.map_or(Value::Null, Value::String),
            );
            obj.insert("bitrate".to_owned(), kbps);
            obj.insert(
                "resolution".to_owned(),
                row.resolution.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "parentId".to_owned(),
                row.parent_id.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "artist".to_owned(),
                row.artist.map_or(Value::Null, Value::String),
            );
            obj.insert(
                "library".to_owned(),
                row.library_name.map_or(Value::Null, Value::String),
            );
            obj.insert("pauseCount".to_owned(), json!(row.pause_count));
            obj.insert("audioChanges".to_owned(), json!(row.audio_changes));
            obj.insert("subtitleChanges".to_owned(), json!(row.subtitle_changes));
            obj.insert("seekCount".to_owned(), json!(row.seek_count));
            obj.insert("rewatchCount".to_owned(), json!(row.rewatch_count));
            obj.insert("speedChangeCount".to_owned(), json!(row.speed_change_count));
            obj.insert(
                "maxPlaybackRate".to_owned(),
                json!(row.max_playback_rate.unwrap_or(0.0)),
            );
            obj.insert(
                "videoCodec".to_owned(),
                row.video_codec.map_or(Value::Null, Value::String),
            );
            obj.insert("isActuallyActive".to_owned(), Value::Bool(row.is_active));
            obj.insert("isReconnection".to_owned(), Value::Bool(false));
            obj
        })
        .collect();

    mark_profile_reconnections(&mut items);
    enrich_history(&state.db, access, &mut items).await?;

    // Distinct filter options across the account's entire authorized history
    let filter_sql = state.db.bind(&format!(
        r#"SELECT DISTINCT p."clientName", p."audioLanguage", p."audioCodec", p."subtitleLanguage", p."subtitleCodec", m."resolution", m."type", p."playMethod" FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {scope}"#
    ));
    let filter_rows: Vec<FilterFacetRow> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&filter_sql);
            for arg in &scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&filter_sql);
            for arg in &scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    let mut clients_set = BTreeSet::new();
    let mut audio_set = BTreeSet::new();
    let mut subtitles_set = BTreeSet::new();
    let mut resolutions_set = BTreeSet::new();
    let mut types_set = BTreeSet::new();
    let mut methods_set = BTreeSet::new();

    for (c, al, ac, sl, sc, res, kind, pm) in filter_rows {
        if let Some(v) = c.filter(|s| !s.is_empty()) {
            clients_set.insert(v);
        }
        if let Some(v) = al.filter(|s| !s.is_empty()) {
            audio_set.insert(v);
        }
        if let Some(v) = ac.filter(|s| !s.is_empty()) {
            audio_set.insert(v);
        }
        if let Some(v) = sl.filter(|s| !s.is_empty()) {
            subtitles_set.insert(v);
        }
        if let Some(v) = sc.filter(|s| !s.is_empty()) {
            subtitles_set.insert(v);
        }
        if let Some(v) = res.filter(|s| !s.is_empty()) {
            resolutions_set.insert(v);
        }
        if let Some(v) = kind.filter(|s| !s.is_empty()) {
            types_set.insert(v);
        }
        if let Some(v) = pm.filter(|s| !s.is_empty()) {
            methods_set.insert(v);
        }
    }

    let filters = json!({
        "clients": clients_set.into_iter().collect::<Vec<_>>(),
        "audio": audio_set.into_iter().collect::<Vec<_>>(),
        "subtitles": subtitles_set.into_iter().collect::<Vec<_>>(),
        "resolutions": resolutions_set.into_iter().collect::<Vec<_>>(),
        "types": types_set.into_iter().collect::<Vec<_>>(),
        "playMethods": methods_set.into_iter().collect::<Vec<_>>(),
    });

    Ok(json!({
        "items": items.into_iter().map(Value::Object).collect::<Vec<_>>(),
        "total": total,
        "limit": limit,
        "offset": offset,
        "page": pg,
        "totalPages": total_pages,
        "filters": filters,
    }))
}

/// Marks sessions on the visible page as `isReconnection = true` when another session
/// for the same `(userId, serverId, mediaId)` ended within ±30 seconds of `startedAt`.
pub fn mark_profile_reconnections(items: &mut [Map<String, Value>]) {
    let mut ends: HashMap<String, Vec<(String, i64)>> = HashMap::new();

    for item in items.iter_mut() {
        item.insert("isReconnection".to_owned(), Value::Bool(false));
        if let Some(ended) = item.get("endedAt").and_then(Value::as_str) {
            let at = parse_time_ms(ended);
            if at > 0 {
                let k = reconnection_key(item);
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                ends.entry(k).or_default().push((id, at));
            }
        }
    }

    for list in ends.values_mut() {
        list.sort_by_key(|&(_, at)| at);
    }

    for item in items.iter_mut() {
        let started = item
            .get("startedAt")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let at = parse_time_ms(started);
        if at <= 0 {
            continue;
        }
        let k = reconnection_key(item);
        let self_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        if let Some(candidates) = ends.get(&k) {
            let start_idx = candidates.partition_point(|&(_, end_at)| end_at < at - 30_000);
            for (cand_id, end_at) in &candidates[start_idx..] {
                if *end_at > at + 30_000 {
                    break;
                }
                if cand_id != self_id {
                    item.insert("isReconnection".to_owned(), Value::Bool(true));
                    break;
                }
            }
        }
    }
}

fn reconnection_key(item: &Map<String, Value>) -> String {
    let uid = item
        .get("userId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let sid = item
        .get("serverId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mid = item
        .get("mediaId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!("{uid}::{sid}::{mid}")
}

/// Attaches up to 200 latest `TelemetryEvent` rows per playback item, plus
/// `audioBitrateKbps`, `versionName`, and `mediaSubtitle`.
#[allow(clippy::too_many_lines)]
async fn enrich_history(
    db: &Database,
    access: &SqlFilterClause,
    items: &mut [Map<String, Value>],
) -> Result<(), sqlx::Error> {
    if items.is_empty() {
        return Ok(());
    }

    for chunk in items.chunks_mut(500) {
        let mut by_id: HashMap<String, usize> = HashMap::with_capacity(chunk.len());
        let mut subqueries = Vec::with_capacity(chunk.len());
        let mut bind_ids = Vec::with_capacity(chunk.len());

        for (idx, item) in chunk.iter_mut().enumerate() {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            subqueries.push(
                r#"SELECT * FROM (SELECT t."playbackId", t."eventType", CAST(t."positionMs" AS BIGINT), CAST(t."createdAt" AS TEXT) AS "createdAt", t."metadata" FROM "TelemetryEvent" t JOIN "PlaybackHistory" p ON p."id"=t."playbackId" AND p."serverId"=t."serverId" WHERE t."playbackId"=? ORDER BY t."createdAt" DESC, t."id" DESC LIMIT 200) event_page"#,
            );
            bind_ids.push(id.clone());
            by_id.insert(id, idx);
            item.insert("telemetryEvents".to_owned(), Value::Array(Vec::new()));
            item.insert("audioBitrateKbps".to_owned(), Value::Null);
        }

        let raw_sql = format!(
            r#"{} ORDER BY "createdAt" DESC"#,
            subqueries.join(" UNION ALL ")
        );
        let sql = db.bind(&raw_sql);
        let rows: Vec<TelemetryEnrichRow> = match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as(&sql);
                for id in &bind_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as(&sql);
                for id in &bind_ids {
                    q = q.bind(id);
                }
                q.fetch_all(pool).await?
            }
        };

        for (playback_id, kind, pos, created, raw_meta) in rows {
            let Some(&idx) = by_id.get(&playback_id) else {
                continue;
            };
            let meta = raw_meta
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or(Value::Null);

            let item = &mut chunk[idx];
            if let Some(Value::Array(events)) = item.get_mut("telemetryEvents") {
                events.push(json!({
                    "eventType": kind,
                    "positionMs": pos,
                    "createdAt": created,
                    "metadata": meta,
                }));
            }

            if let Value::Object(ref metadata) = meta {
                if item.get("audioBitrateKbps").is_none_or(Value::is_null)
                    && let Some(rate) = recorded_history_audio_bitrate(metadata)
                {
                    item.insert("audioBitrateKbps".to_owned(), json!(rate));
                }
                if item.get("versionName").is_none_or(Value::is_null) {
                    for key in ["versionName", "edition", "mediaSourceName"] {
                        if let Some(name) = metadata
                            .get(key)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            item.insert("versionName".to_owned(), Value::String(name.to_owned()));
                            break;
                        }
                    }
                }
            }
        }

        for item in chunk.iter_mut() {
            let srv = item
                .get("serverId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let kind = item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let parent = item
                .get("parentId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let artist = item
                .get("artist")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let subtitle = profile_media_subtitle(db, &srv, &kind, &parent, &artist, access).await;
            item.insert("mediaSubtitle".to_owned(), Value::String(subtitle));

            if item.get("audioBitrateKbps").is_none_or(Value::is_null)
                && let Some(rate) = item.get("bitrate").and_then(Value::as_f64)
                && rate > 0.0
                && matches!(
                    kind.as_str(),
                    "Audio" | "Track" | "MusicTrack" | "MusicAlbum" | "AudioBook"
                )
            {
                item.insert("audioBitrateKbps".to_owned(), json!(rate));
            }
        }
    }

    Ok(())
}

fn recorded_history_audio_bitrate(metadata: &Map<String, Value>) -> Option<f64> {
    let positive = |v: Option<&Value>| -> Option<f64> {
        v.and_then(Value::as_f64)
            .filter(|&r| r > 0.0 && r.is_finite())
    };
    if let Some(rate) = positive(metadata.get("audioBitrateKbps")) {
        return Some(rate);
    }
    if let Some(mut rate) = positive(metadata.get("audioBitrate")) {
        if rate >= 10_000.0 {
            rate /= 1000.0;
        }
        return Some(rate);
    }
    if let Some(stream) = metadata.get("audioStream").and_then(Value::as_object) {
        for key in ["BitRate", "bitRate", "bitrate"] {
            if let Some(rate) = positive(stream.get(key)) {
                return Some(rate / 1000.0);
            }
        }
    }
    None
}

/// Resolves the human-readable parent subtitle for a media item (`Series — Season`,
/// `Artist — Album`, or parent title) scoped to the request's library access clause.
pub async fn profile_media_subtitle(
    db: &Database,
    server_id: &str,
    kind: &str,
    parent_id: &str,
    artist: &str,
    access: &SqlFilterClause,
) -> String {
    let mut parent_title = String::new();
    let mut parent_parent = String::new();
    let mut parent_artist = String::new();

    if !parent_id.is_empty() {
        let sql = db.bind(&format!(
            r#"SELECT m."title", m."parentId", m."artist" FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
            access.clause
        ));
        let row: Option<(Option<String>, Option<String>, Option<String>)> = match db {
            Database::Sqlite(pool) => {
                let mut q = sqlx::query_as(&sql).bind(server_id).bind(parent_id);
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_optional(pool).await.ok().flatten()
            }
            Database::Postgres(pool) => {
                let mut q = sqlx::query_as(&sql).bind(server_id).bind(parent_id);
                for arg in &access.args {
                    q = q.bind(arg);
                }
                q.fetch_optional(pool).await.ok().flatten()
            }
        };
        if let Some((pt, pp, pa)) = row {
            parent_title = pt.unwrap_or_default();
            parent_parent = pp.unwrap_or_default();
            parent_artist = pa.unwrap_or_default();
        }
    }

    if kind == "Episode" {
        let mut grandparent = String::new();
        if !parent_parent.is_empty() {
            let sql = db.bind(&format!(
                r#"SELECT m."title" FROM "Media" m WHERE m."serverId"=? AND m."jellyfinMediaId"=? AND ({}) LIMIT 1"#,
                access.clause
            ));
            let row: Option<Option<String>> = match db {
                Database::Sqlite(pool) => {
                    let mut q = sqlx::query_as::<_, (Option<String>,)>(&sql)
                        .bind(server_id)
                        .bind(&parent_parent);
                    for arg in &access.args {
                        q = q.bind(arg);
                    }
                    q.fetch_optional(pool).await.ok().flatten().map(|(v,)| v)
                }
                Database::Postgres(pool) => {
                    let mut q = sqlx::query_as::<_, (Option<String>,)>(&sql)
                        .bind(server_id)
                        .bind(&parent_parent);
                    for arg in &access.args {
                        q = q.bind(arg);
                    }
                    q.fetch_optional(pool).await.ok().flatten().map(|(v,)| v)
                }
            };
            if let Some(Some(gp)) = row {
                grandparent = gp;
            }
        }
        if !grandparent.is_empty() && !parent_title.is_empty() {
            return format!("{grandparent} — {parent_title}");
        }
        if !grandparent.is_empty() {
            return grandparent;
        }
        return parent_title;
    }

    if kind == "Audio" || kind == "Track" {
        let effective_artist = if artist.is_empty() {
            parent_artist.as_str()
        } else {
            artist
        };
        let mut parts = Vec::new();
        if !effective_artist.is_empty() {
            parts.push(effective_artist);
        }
        if !parent_title.is_empty() {
            parts.push(parent_title.as_str());
        }
        return parts.join(" — ");
    }

    parent_title
}

fn parse_time_ms(raw: &str) -> i64 {
    if raw.is_empty() {
        return 0;
    }
    parse_time(raw).map_or(0, |dt| dt.timestamp_millis())
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(value: i64) -> f64 {
    value as f64
}

#[allow(clippy::cast_precision_loss)]
fn usize_to_f64(value: usize) -> f64 {
    value as f64
}

#[allow(clippy::cast_possible_truncation)]
fn round_i64(value: f64) -> i64 {
    value.round() as i64
}
