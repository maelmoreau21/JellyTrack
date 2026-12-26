//! Pure profile session aggregation (`stats`, `activity30d`, `charts`),
//! tie-breaking counters, and cumulative completion bucketing.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::BuildHasher;

use chrono::{DateTime, Datelike as _, Duration, NaiveDate, Timelike as _, Utc};
use chrono_tz::Tz;
use jellytrack_db::api_time;
use serde_json::{Value, json};

use crate::responses::parse_string_list;

use super::{ProfileCount, ProfileSession, parse_time_ms, round_i64, to_f64, usize_to_f64};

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

#[derive(Default)]
struct OrderedCounter {
    counts: HashMap<String, usize>,
    order: Vec<String>,
}

impl OrderedCounter {
    fn add(&mut self, key: &str) {
        let entry = self.counts.entry(key.to_owned()).or_insert(0);
        if *entry == 0 {
            self.order.push(key.to_owned());
        }
        *entry += 1;
    }

    fn top(&self, fallback: &str) -> String {
        top_profile_count(&self.counts, fallback, Some(&self.order))
    }

    fn ordered(&self) -> Vec<ProfileCount> {
        ordered_profile_counts(&self.counts, Some(&self.order))
    }
}

struct ProfileAccumulator {
    clients: OrderedCounter,
    devices: OrderedCounter,
    genres: OrderedCounter,
    formats: OrderedCounter,
    all_clients: OrderedCounter,
    all_genres: OrderedCounter,
    day_order: Vec<usize>,
    hour_order: Vec<usize>,
    most_order: Vec<String>,
    days: [usize; 7],
    hours: [usize; 24],
    card_days: [usize; 7],
    card_hours: [usize; 24],
    unique_dates: BTreeSet<NaiveDate>,
    unique_movies: HashSet<String>,
    unique_episodes: HashSet<String>,
    unique_audio: HashSet<String>,
    all_media: HashMap<String, TotalMedia>,
    card_media: HashMap<String, TotalMedia>,
    most_media: HashMap<String, TotalMedia>,
    activity_seconds: HashMap<NaiveDate, i64>,
    seconds: i64,
    count: usize,
    direct: usize,
    bitrate_count: usize,
    all_count: usize,
    bitrate_sum: f64,
    last_active: String,
    window_start: NaiveDate,
    window_end_excl: NaiveDate,
}

impl ProfileAccumulator {
    fn new(today_local: NaiveDate) -> Self {
        Self {
            clients: OrderedCounter::default(),
            devices: OrderedCounter::default(),
            genres: OrderedCounter::default(),
            formats: OrderedCounter::default(),
            all_clients: OrderedCounter::default(),
            all_genres: OrderedCounter::default(),
            day_order: Vec::new(),
            hour_order: Vec::new(),
            most_order: Vec::new(),
            days: [0; 7],
            hours: [0; 24],
            card_days: [0; 7],
            card_hours: [0; 24],
            unique_dates: BTreeSet::new(),
            unique_movies: HashSet::new(),
            unique_episodes: HashSet::new(),
            unique_audio: HashSet::new(),
            all_media: HashMap::new(),
            card_media: HashMap::new(),
            most_media: HashMap::new(),
            activity_seconds: HashMap::new(),
            seconds: 0,
            count: 0,
            direct: 0,
            bitrate_count: 0,
            all_count: 0,
            bitrate_sum: 0.0,
            last_active: String::new(),
            window_start: today_local - Duration::days(29),
            window_end_excl: today_local + Duration::days(1),
        }
    }

    fn ingest(&mut self, s: &ProfileSession, tz: Tz) {
        self.all_count += 1;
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
            self.days[wd] += 1;
            self.hours[hr] += 1;
            let d = dt.date_naive();
            if d >= self.window_start && d < self.window_end_excl {
                *self.activity_seconds.entry(d).or_insert(0) += s.duration;
            }
        }

        if s.method == "DirectPlay" {
            self.direct += 1;
        }
        let client_name = s
            .client
            .as_deref()
            .filter(|c| !c.is_empty())
            .unwrap_or("Unknown Client");
        self.all_clients.add(client_name);

        if let Some(b_raw) = s.bitrate
            && b_raw > 0
        {
            let mut b = to_f64(b_raw);
            if b >= 10_000.0 {
                b /= 1000.0;
            }
            self.bitrate_sum += b.round();
            self.bitrate_count += 1;
        }

        let media_entry = self
            .all_media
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
                self.all_genres.add(g);
            }
        }
        media_entry.seconds += s.duration;

        let ref_ts = s.ended.as_deref().unwrap_or(&s.started);
        if parse_time_ms(ref_ts) > parse_time_ms(&self.last_active) {
            ref_ts.clone_into(&mut self.last_active);
        }

        if s.source != "download" && s.duration < 60 {
            return;
        }
        self.ingest_meaningful(s, local_dt, &parsed_genres, completion_key);
    }

    fn ingest_meaningful(
        &mut self,
        s: &ProfileSession,
        local_dt: Option<DateTime<Tz>>,
        parsed_genres: &[String],
        completion_key: String,
    ) {
        self.seconds += s.duration;
        self.count += 1;
        if let Some(c) = s.client.as_deref().filter(|c| !c.is_empty()) {
            self.clients.add(c);
        }
        if let Some(d) = s.device.as_deref().filter(|d| !d.is_empty()) {
            self.devices.add(d);
        }
        for g in parsed_genres {
            self.genres.add(g);
        }
        if !s.kind.is_empty() {
            self.formats.add(&s.kind);
        }

        if let Some(dt) = local_dt {
            let wd = usize::try_from(dt.weekday().num_days_from_sunday()).unwrap_or(0);
            let hr = usize::try_from(dt.hour()).unwrap_or(0);
            if self.card_days[wd] == 0 {
                self.day_order.push(wd);
            }
            if self.card_hours[hr] == 0 {
                self.hour_order.push(hr);
            }
            self.card_days[wd] += 1;
            self.card_hours[hr] += 1;
            self.unique_dates.insert(dt.date_naive());
        }

        if !s.jellyfin_media_id.is_empty() {
            match s.kind.as_str() {
                "Movie" => {
                    self.unique_movies.insert(s.jellyfin_media_id.clone());
                }
                "Episode" => {
                    self.unique_episodes.insert(s.jellyfin_media_id.clone());
                }
                "Audio" => {
                    self.unique_audio.insert(s.jellyfin_media_id.clone());
                }
                _ => {}
            }
            let entry = self
                .most_media
                .entry(s.jellyfin_media_id.clone())
                .or_insert_with(|| {
                    self.most_order.push(s.jellyfin_media_id.clone());
                    TotalMedia {
                        title: s.title.clone(),
                        jid: s.jellyfin_media_id.clone(),
                        ..TotalMedia::default()
                    }
                });
            entry.seconds += s.duration;
            entry.count += 1;
        }

        let cm = self
            .card_media
            .entry(completion_key)
            .or_insert_with(|| TotalMedia {
                runtime: s.runtime,
                kind: s.kind.clone(),
                ..TotalMedia::default()
            });
        cm.seconds += s.duration;
    }

    fn build_stats(&self) -> Value {
        let mut avg_completion = 0.0;
        for m in self.card_media.values() {
            let (pct, _) = profile_completion(m.seconds, m.runtime, &m.kind);
            avg_completion += pct;
        }
        if !self.card_media.is_empty() {
            avg_completion = (avg_completion / usize_to_f64(self.card_media.len())).round();
        }

        let mut peak_day: Option<usize> = None;
        for &d in &self.day_order {
            if self.card_days[d] > 0
                && peak_day.is_none_or(|pd| self.card_days[d] > self.card_days[pd])
            {
                peak_day = Some(d);
            }
        }
        let mut peak_hour: usize = self.hour_order.first().copied().unwrap_or(0);
        for &hr in &self.hour_order {
            if self.card_hours[hr] > self.card_hours[peak_hour] {
                peak_hour = hr;
            }
        }

        let best_streak = compute_best_streak(&self.unique_dates);
        let most_watched = self.build_most_watched();
        let top_genres: Vec<String> = self
            .genres
            .ordered()
            .into_iter()
            .take(3)
            .map(|g| g.name)
            .collect();
        let effective_active = if self.count > 0 && !self.last_active.is_empty() {
            Value::String(api_time(self.last_active.clone()))
        } else {
            Value::Null
        };
        let avg_minutes = if self.count > 0 {
            round_i64(to_f64(self.seconds) / usize_to_f64(self.count) / 60.0)
        } else {
            0
        };

        json!({
            "totalHours": (to_f64(self.seconds) / 360.0).round() / 10.0,
            "sessionsCount": self.count,
            "avgSessionMinutes": avg_minutes,
            "topGenres": top_genres,
            "averageCompletion": avg_completion,
            "peakDay": peak_day,
            "peakHour": peak_hour,
            "bestStreak": best_streak,
            "uniqueMovies": self.unique_movies.len(),
            "uniqueEpisodes": self.unique_episodes.len(),
            "uniqueAudio": self.unique_audio.len(),
            "favoriteFormat": self.formats.top("N/A"),
            "mostWatched": most_watched,
            "favoriteClient": self.clients.top("N/A"),
            "favoriteDevice": self.devices.top("N/A"),
            "lastActive": effective_active,
        })
    }

    fn build_most_watched(&self) -> Value {
        let mut most_watched = Value::Null;
        let mut most_seconds: i64 = 0;
        for key in &self.most_order {
            if let Some(m) = self.most_media.get(key)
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
        most_watched
    }

    fn build_activity(&self, today_local: NaiveDate) -> Vec<Value> {
        let mut activity = Vec::with_capacity(30);
        for i in (0..=29).rev() {
            let d = today_local - Duration::days(i);
            let secs = self.activity_seconds.get(&d).copied().unwrap_or(0);
            activity.push(json!({
                "date": format!("{}/{}", d.day(), d.month()),
                "hours": (to_f64(secs) / 360.0).round() / 10.0,
            }));
        }
        activity
    }

    fn build_charts(&self) -> Value {
        let mut completion_counts: HashMap<&str, usize> = HashMap::new();
        for m in self.all_media.values() {
            let (_, bucket) = profile_completion(m.seconds, m.runtime, &m.kind);
            if bucket != "skipped" {
                *completion_counts.entry(bucket).or_insert(0) += 1;
            }
        }

        let day_data: Vec<Value> = self
            .days
            .iter()
            .enumerate()
            .map(|(d, &c)| json!({"day": d, "count": c}))
            .collect();
        let hour_data: Vec<Value> = self
            .hours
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
            self.all_genres.ordered().into_iter().take(10).collect();
        let ratio = if self.all_count > 0 {
            round_i64(usize_to_f64(self.direct) * 100.0 / usize_to_f64(self.all_count))
        } else {
            100
        };
        let avg_bitrate = if self.bitrate_count > 0 {
            json!((self.bitrate_sum / usize_to_f64(self.bitrate_count)).round())
        } else {
            Value::Null
        };

        json!({
            "hasHistory": self.all_count > 0,
            "dayOfWeek": day_data,
            "hours": hour_data,
            "completion": completion,
            "genres": chart_genres,
            "favoriteClient": self.all_clients.top("Aucun"),
            "directPlayRatio": ratio,
            "averageBitrateKbps": avg_bitrate,
        })
    }
}

fn compute_best_streak(unique_dates: &BTreeSet<NaiveDate>) -> usize {
    let mut streak: usize = 0;
    let mut best_streak: usize = 0;
    let mut prev_date: Option<NaiveDate> = None;
    for &d in unique_dates {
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
    best_streak
}

/// Computes `(stats, activity30d, charts)` from a slice of [`ProfileSession`]s.
///
/// Mirrors Go's `aggregateProfileSessions` / `aggregateProfileStream` exactly.
pub fn aggregate_profile_sessions(
    sessions: &[ProfileSession],
    now: DateTime<Utc>,
    tz: Tz,
) -> (Value, Vec<Value>, Value) {
    let today_local = now.with_timezone(&tz).date_naive();
    let mut acc = ProfileAccumulator::new(today_local);
    for s in sessions {
        acc.ingest(s, tz);
    }
    (
        acc.build_stats(),
        acc.build_activity(today_local),
        acc.build_charts(),
    )
}
