//! In-memory aggregation and JSON payload construction for annual Wrapped.

use std::collections::HashMap;

use chrono::{Datelike, Timelike};
use jellytrack_db::parse_time;
use serde_json::{Value, json};

use crate::responses::parse_string_list;

use super::{WrappedRank, WrappedTarget};

pub(super) struct WrappedRow {
    pub(super) server_id: String,
    pub(super) duration: i64,
    pub(super) started: String,
    pub(super) client: Option<String>,
    pub(super) device: Option<String>,
    pub(super) id: String,
    pub(super) media_jid: String,
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) genres: Option<String>,
    pub(super) artist: Option<String>,
    pub(super) parent_id: Option<String>,
    pub(super) parent_title: Option<String>,
    pub(super) parent_kind: Option<String>,
    pub(super) grand_id: Option<String>,
    pub(super) grand_title: Option<String>,
    pub(super) grand_kind: Option<String>,
}

#[derive(Default)]
struct WrappedAccumulator {
    media: HashMap<String, WrappedRank>,
    movies: HashMap<String, WrappedRank>,
    series: HashMap<String, WrappedRank>,
    music: HashMap<String, WrappedRank>,
    books: HashMap<String, WrappedRank>,
    artists: HashMap<String, WrappedRank>,
    albums: HashMap<String, WrappedRank>,
    genres: HashMap<String, WrappedRank>,
    clients: HashMap<String, WrappedRank>,
    devices: HashMap<String, WrappedRank>,
    total_seconds: i64,
    total_plays: i64,
    days: [i64; 7],
    hours: [i64; 24],
    months: [i64; 12],
    month_seconds: [i64; 12],
    category_seconds: [i64; 4], // movies, series, music, books
}

struct WrappedItemInput<'a> {
    media_group: bool,
    server_id: &'a str,
    raw_key: &'a str,
    title: &'a str,
    jellyfin_id: &'a str,
    artist: &'a str,
    seconds: i64,
}

fn add_wrapped_item(map: &mut HashMap<String, WrappedRank>, input: &WrappedItemInput<'_>) {
    if input.raw_key.is_empty() {
        return;
    }
    if !input.media_group
        && let Some(entry) = map.get_mut(input.raw_key)
    {
        entry.seconds += input.seconds;
        entry.plays += 1;
        entry.count += 1;
        return;
    }

    let key = if input.media_group {
        format!("{}:{}", input.server_id, input.raw_key)
    } else {
        input.raw_key.to_owned()
    };
    let entry = map.entry(key).or_insert_with(|| WrappedRank {
        title: input.title.to_owned(),
        name: input.title.to_owned(),
        jellyfin_id: input.jellyfin_id.to_owned(),
        server_id: if input.media_group {
            input.server_id.to_owned()
        } else {
            String::new()
        },
        artist: input.artist.to_owned(),
        seconds: 0,
        hours: 0.0,
        plays: 0,
        count: 0,
    });
    entry.seconds += input.seconds;
    entry.plays += 1;
    entry.count += 1;
}

fn rank_wrapped(items: HashMap<String, WrappedRank>) -> Vec<WrappedRank> {
    let mut out: Vec<WrappedRank> = items
        .into_values()
        .map(|mut value| {
            #[allow(clippy::cast_precision_loss)]
            {
                value.hours = value.seconds as f64 / 3600.0;
            }
            value
        })
        .collect();
    out.sort_by(|a, b| {
        b.seconds
            .cmp(&a.seconds)
            .then_with(|| a.title.cmp(&b.title))
    });
    out.truncate(5);
    out
}

fn accumulate_wrapped_row(
    acc: &mut WrappedAccumulator,
    row: &WrappedRow,
    tz: chrono_tz::Tz,
    want_category: &str,
) {
    let category = match row.kind.as_str() {
        "Movie" => "movies",
        "Episode" | "Series" | "Season" => "series",
        "Audio" | "Track" | "MusicAlbum" => "music",
        "Book" | "AudioBook" => "books",
        _ => "",
    };
    if !want_category.is_empty() && category != want_category {
        return;
    }

    acc.total_seconds += row.duration;
    acc.total_plays += 1;
    match category {
        "movies" => acc.category_seconds[0] += row.duration,
        "series" => acc.category_seconds[1] += row.duration,
        "music" => acc.category_seconds[2] += row.duration,
        "books" => acc.category_seconds[3] += row.duration,
        _ => {}
    }

    let artist = row.artist.as_deref().unwrap_or("");
    add_wrapped_item(
        &mut acc.media,
        &WrappedItemInput {
            media_group: true,
            server_id: &row.server_id,
            raw_key: &row.id,
            title: &row.title,
            jellyfin_id: &row.media_jid,
            artist,
            seconds: row.duration,
        },
    );

    let (entity_id, entity_title) = if category == "series" {
        if row.grand_kind.as_deref() == Some("Series") {
            (
                row.grand_id.as_deref().unwrap_or(&row.id),
                row.grand_title.as_deref().unwrap_or(&row.title),
            )
        } else if row.parent_kind.as_deref() == Some("Series") {
            (
                row.parent_id.as_deref().unwrap_or(&row.id),
                row.parent_title.as_deref().unwrap_or(&row.title),
            )
        } else {
            (row.id.as_str(), row.title.as_str())
        }
    } else {
        (row.id.as_str(), row.title.as_str())
    };

    let cat_map = match category {
        "movies" => Some(&mut acc.movies),
        "series" => Some(&mut acc.series),
        "music" => Some(&mut acc.music),
        "books" => Some(&mut acc.books),
        _ => None,
    };
    if let Some(map) = cat_map {
        add_wrapped_item(
            map,
            &WrappedItemInput {
                media_group: true,
                server_id: &row.server_id,
                raw_key: entity_id,
                title: entity_title,
                jellyfin_id: &row.media_jid,
                artist,
                seconds: row.duration,
            },
        );
    }

    accumulate_wrapped_music_and_metadata(acc, row, tz, category, artist);
}

fn accumulate_wrapped_music_and_metadata(
    acc: &mut WrappedAccumulator,
    row: &WrappedRow,
    tz: chrono_tz::Tz,
    category: &str,
    artist: &str,
) {
    if category == "music" {
        add_wrapped_item(
            &mut acc.artists,
            &WrappedItemInput {
                media_group: true,
                server_id: &row.server_id,
                raw_key: artist,
                title: artist,
                jellyfin_id: "",
                artist,
                seconds: row.duration,
            },
        );
        if row.parent_kind.as_deref() == Some("MusicAlbum") {
            add_wrapped_item(
                &mut acc.albums,
                &WrappedItemInput {
                    media_group: true,
                    server_id: &row.server_id,
                    raw_key: row.parent_id.as_deref().unwrap_or(""),
                    title: row.parent_title.as_deref().unwrap_or(""),
                    jellyfin_id: "",
                    artist,
                    seconds: row.duration,
                },
            );
        } else if row.kind == "MusicAlbum" {
            add_wrapped_item(
                &mut acc.albums,
                &WrappedItemInput {
                    media_group: true,
                    server_id: &row.server_id,
                    raw_key: &row.id,
                    title: &row.title,
                    jellyfin_id: &row.media_jid,
                    artist,
                    seconds: row.duration,
                },
            );
        }
    }

    if let Some(genres_raw) = row.genres.as_deref() {
        for genre in parse_string_list(genres_raw) {
            add_wrapped_item(
                &mut acc.genres,
                &WrappedItemInput {
                    media_group: false,
                    server_id: &row.server_id,
                    raw_key: &genre,
                    title: &genre,
                    jellyfin_id: "",
                    artist: "",
                    seconds: row.duration,
                },
            );
        }
    }

    let client = row.client.as_deref().unwrap_or("");
    let device = row.device.as_deref().unwrap_or("");
    if !client.is_empty() {
        add_wrapped_item(
            &mut acc.clients,
            &WrappedItemInput {
                media_group: false,
                server_id: &row.server_id,
                raw_key: client,
                title: client,
                jellyfin_id: "",
                artist: "",
                seconds: row.duration,
            },
        );
    }
    let dev_label = if device.is_empty() { client } else { device };
    if !dev_label.is_empty() {
        add_wrapped_item(
            &mut acc.devices,
            &WrappedItemInput {
                media_group: false,
                server_id: &row.server_id,
                raw_key: dev_label,
                title: dev_label,
                jellyfin_id: "",
                artist: "",
                seconds: row.duration,
            },
        );
    }

    record_wrapped_activity(acc, row, tz);
}

/// Counts the play in its local weekday, hour, and month.
fn record_wrapped_activity(acc: &mut WrappedAccumulator, row: &WrappedRow, tz: chrono_tz::Tz) {
    if let Ok(dt) = parse_time(&row.started) {
        let local = dt.with_timezone(&tz);
        let dow = local.weekday().num_days_from_sunday() as usize;
        let hr = local.hour() as usize;
        let mo = local.month0() as usize;
        if dow < 7 {
            acc.days[dow] += 1;
        }
        if hr < 24 {
            acc.hours[hr] += 1;
        }
        if mo < 12 {
            acc.months[mo] += 1;
            acc.month_seconds[mo] += row.duration;
        }
    }
}

fn peak_index(values: &[i64]) -> usize {
    let mut best = 0;
    for (idx, &val) in values.iter().enumerate() {
        if val > values[best] {
            best = idx;
        }
    }
    best
}

pub(super) fn build_wrapped_payload(
    rows: &[WrappedRow],
    tz: chrono_tz::Tz,
    filter_type: &str,
    year: i32,
    available_years: &[i32],
    target: WrappedTarget<'_>,
    accounts: Option<&Value>,
) -> Value {
    const MONTH_NAMES: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];

    let want_category = match filter_type {
        "Movies" => "movies",
        "TV" => "series",
        "Music" => "music",
        "Books" => "books",
        _ => "",
    };

    let mut acc = WrappedAccumulator::default();
    for row in rows {
        accumulate_wrapped_row(&mut acc, row, tz, want_category);
    }

    let top_movies = rank_wrapped(acc.movies);
    let top_series = rank_wrapped(acc.series);
    let top_music = rank_wrapped(acc.music);
    let top_books = rank_wrapped(acc.books);
    let top_clients = rank_wrapped(acc.clients);
    let top_devices = rank_wrapped(acc.devices);

    let top_device = top_clients
        .first()
        .map_or_else(|| "N/A".to_owned(), |c| c.title.clone());
    let top_physical_device = top_devices
        .first()
        .map_or_else(|| "N/A".to_owned(), |d| d.title.clone());

    let monthly_hours: Vec<Value> = MONTH_NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| {
            #[allow(clippy::cast_precision_loss)]
            let hours = acc.month_seconds[i] as f64 / 3600.0;
            json!({ "name": name, "hours": hours })
        })
        .collect();

    let cat_entry = |secs: i64, top: &[WrappedRank]| {
        #[allow(clippy::cast_precision_loss)]
        let hours = secs as f64 / 3600.0;
        json!({ "totalSeconds": secs, "totalHours": hours, "topMedia": top })
    };

    let peak_day = peak_index(&acc.days);
    let peak_hour = peak_index(&acc.hours);
    let peak_month = peak_index(&acc.months);
    #[allow(clippy::cast_precision_loss)]
    let total_hours = acc.total_seconds as f64 / 3600.0;

    json!({
        "accounts": accounts.cloned().unwrap_or(Value::Null),
        "multiServer": accounts.is_some(),
        "userId": target.uid,
        "username": target.username,
        "jellyfinUserId": target.jellyfin_user_id,
        "serverId": target.server_id,
        "year": year,
        "filterType": filter_type,
        "availableYears": available_years,
        "totalSeconds": acc.total_seconds,
        "totalHours": total_hours,
        "totalPlays": acc.total_plays,
        "topMedia": rank_wrapped(acc.media),
        "topMovies": top_movies,
        "topSeries": top_series,
        "topMusic": top_music,
        "topTracks": top_music,
        "topBooks": top_books,
        "topArtists": rank_wrapped(acc.artists),
        "topAlbums": rank_wrapped(acc.albums),
        "topGenres": rank_wrapped(acc.genres),
        "topClients": top_clients,
        "topDevice": top_device,
        "topPhysicalDevice": top_physical_device,
        "categories": {
            "movies": cat_entry(acc.category_seconds[0], &top_movies),
            "series": cat_entry(acc.category_seconds[1], &top_series),
            "music": cat_entry(acc.category_seconds[2], &top_music),
            "books": cat_entry(acc.category_seconds[3], &top_books),
        },
        "dayCounts": acc.days,
        "hourCounts": acc.hours,
        "monthCounts": acc.months,
        "monthlyHours": monthly_hours,
        "peakDay": peak_day,
        "peakHour": peak_hour,
        "peakMonth": peak_month,
        "peakHourSessions": acc.hours[peak_hour],
    })
}
