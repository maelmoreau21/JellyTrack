//! Annual Wrapped aggregation, visibility window checks, and multi-account rankings.
//!
//! Mirrors Go's `wrappedYear`, `recoveredWrapped`, `wrappedAccounts`
//! (`internal/api/analytics_recovery.go`), `personalWrappedAvailable`
//! (`internal/api/personal_accounts.go`), and `historicalWrappedVisible`
//! (`internal/api/navigation.go`).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::BuildHasher;

use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use chrono::{
    DateTime, Datelike as _, NaiveDate, SecondsFormat, TimeZone as _, Timelike as _, Utc,
};
use jellytrack_auth::Principal;
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, list_text, parse_time};
use jellytrack_stats::filter::configured_timezone;
use jellytrack_stats::history::zapping_clause;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{FromRow, Row};

use crate::library_access::library_access_clause_fresh;
use crate::responses::{excluded_libraries_clause, json_error, json_response, parse_string_list};
use crate::state::AppState;

/// Ranked item returned inside Wrapped top lists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedRank {
    /// Display title.
    pub title: String,
    /// Display name alias (mirrors `title`).
    pub name: String,
    /// Jellyfin media ID when applicable.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jellyfin_id: String,
    /// Owning server ID for media entities (preventing cross-server collisions).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub server_id: String,
    /// Optional artist name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    /// Total watch duration in seconds.
    pub seconds: i64,
    /// Total watch duration in hours.
    pub hours: f64,
    /// Total play count.
    pub plays: i64,
    /// Count alias (mirrors `plays`).
    pub count: i64,
}

struct WrappedRow {
    server_id: String,
    duration_watched: i64,
    started_at: String,
    client_name: Option<String>,
    device_name: Option<String>,
    media_id: String,
    jellyfin_media_id: String,
    title: String,
    kind: String,
    genres: Option<String>,
    artist: Option<String>,
    parent_id: Option<String>,
    parent_title: Option<String>,
    parent_kind: Option<String>,
    grand_id: Option<String>,
    grand_title: Option<String>,
    grand_kind: Option<String>,
}

macro_rules! impl_wrapped_from_row {
    ($row_ty:ty) => {
        impl<'r> FromRow<'r, $row_ty> for WrappedRow {
            fn from_row(row: &'r $row_ty) -> Result<Self, sqlx::Error> {
                Ok(Self {
                    server_id: row.try_get("server_id")?,
                    duration_watched: row.try_get("duration_watched")?,
                    started_at: row.try_get("started_at")?,
                    client_name: row.try_get("client_name")?,
                    device_name: row.try_get("device_name")?,
                    media_id: row.try_get("media_id")?,
                    jellyfin_media_id: row.try_get("jellyfin_media_id")?,
                    title: row.try_get("title")?,
                    kind: row.try_get("kind")?,
                    genres: row.try_get("genres")?,
                    artist: row.try_get("artist")?,
                    parent_id: row.try_get("parent_id")?,
                    parent_title: row.try_get("parent_title")?,
                    parent_kind: row.try_get("parent_kind")?,
                    grand_id: row.try_get("grand_id")?,
                    grand_title: row.try_get("grand_title")?,
                    grand_kind: row.try_get("grand_kind")?,
                })
            }
        }
    };
}

impl_wrapped_from_row!(sqlx::sqlite::SqliteRow);
impl_wrapped_from_row!(sqlx::postgres::PgRow);

type WrappedSettingsRow = (bool, bool, i64, i64, i64, i64);

/// Parses and validates `?year=YYYY` (`2000..=2100`, defaulting to current UTC year).
pub fn wrapped_year<S: BuildHasher>(
    query: &HashMap<String, String, S>,
) -> Result<i32, &'static str> {
    let Some(raw) = query.get("year").filter(|s| !s.is_empty()) else {
        return Ok(Utc::now().year());
    };
    let parsed: i32 = raw.parse().map_err(|_| "invalid year")?;
    if !(2000..=2100).contains(&parsed) {
        return Err("year out of range");
    }
    Ok(parsed)
}

/// Evaluates whether the configured Wrapped calendar window includes `now`.
///
/// Mirrors Go's `historicalWrappedVisible`.
pub fn historical_wrapped_visible(
    now: DateTime<Utc>,
    mut sm: i32,
    mut sd: i32,
    mut em: i32,
    mut ed: i32,
) -> bool {
    if sm == 0 {
        sm = 12;
    }
    if sd == 0 {
        sd = 1;
    }
    if em == 0 {
        em = 1;
    }
    if ed == 0 {
        ed = 31;
    }
    let year = now.year();
    let end_year = if em < sm { year + 1 } else { year };
    let Some(start_date) = NaiveDate::from_ymd_opt(
        year,
        u32::try_from(sm).unwrap_or(12),
        u32::try_from(sd).unwrap_or(1),
    ) else {
        return false;
    };
    let Some(end_date) = NaiveDate::from_ymd_opt(
        end_year,
        u32::try_from(em).unwrap_or(1),
        u32::try_from(ed).unwrap_or(31),
    ) else {
        return false;
    };
    let Some(start) = start_date.and_hms_opt(0, 0, 0).map(|dt| dt.and_utc()) else {
        return false;
    };
    let Some(end) = end_date.and_hms_opt(0, 0, 0).map(|dt| dt.and_utc()) else {
        return false;
    };
    now >= start && now <= end
}

/// Enforces `GlobalSettings` Wrapped visibility and calendar window for non-admin users.
pub async fn personal_wrapped_available<S: BuildHasher>(
    state: &AppState,
    query: &HashMap<String, String, S>,
    principal: &Principal,
) -> Result<(), Response> {
    if principal.is_admin() {
        return Ok(());
    }
    let Ok(year) = wrapped_year(query) else {
        return Err(json_error(StatusCode::BAD_REQUEST, "Année invalide."));
    };

    let sql = r#"SELECT "wrappedVisible", "wrappedPeriodEnabled", CAST("wrappedStartMonth" AS BIGINT), CAST("wrappedStartDay" AS BIGINT), CAST("wrappedEndMonth" AS BIGINT), CAST("wrappedEndDay" AS BIGINT) FROM "GlobalSettings" WHERE "id"='global'"#;
    let row: Option<WrappedSettingsRow> = match &state.db {
        Database::Sqlite(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sql)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((visible, period, sm, sd, em, ed)) = row else {
        return Err(json_error(
            StatusCode::NOT_FOUND,
            "Le Wrapped n’est pas disponible actuellement.",
        ));
    };

    let now = Utc::now();
    let in_window = historical_wrapped_visible(
        now,
        i32::try_from(sm).unwrap_or(12),
        i32::try_from(sd).unwrap_or(1),
        i32::try_from(em).unwrap_or(1),
        i32::try_from(ed).unwrap_or(31),
    );
    if !visible || (period && year == now.year() && !in_window) {
        return Err(json_error(
            StatusCode::NOT_FOUND,
            "Le Wrapped n’est pas disponible actuellement.",
        ));
    }
    Ok(())
}

/// Single-account Wrapped entry point checking fresh Jellyfin library permissions for non-admins.
pub async fn recovered_wrapped<S: BuildHasher>(
    state: &AppState,
    principal: &Principal,
    query: &HashMap<String, String, S>,
    uid: &str,
    username: &str,
    jid: &str,
    server_id: &str,
) -> Response {
    let mut scope = r#"p."userId"=? AND p."serverId"=?"#.to_owned();
    let mut args = vec![uid.to_owned(), server_id.to_owned()];

    if !principal.is_admin() {
        let access = library_access_clause_fresh(state, Some(principal), "m").await;
        if access.clause == "1=0" {
            return private_no_store(json_error(
                StatusCode::FORBIDDEN,
                "Droits Jellyfin invérifiables ou révoqués.",
            ));
        }
        let _ = write!(scope, " AND ({})", access.clause);
        args.extend(access.args);
    }

    private_no_store(
        wrapped_accounts(
            state, query, uid, username, jid, server_id, &scope, &args, None,
        )
        .await,
    )
}

/// Aggregates Wrapped statistics for one or more authorized accounts matching `scope`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub async fn wrapped_accounts<S: BuildHasher>(
    state: &AppState,
    query: &HashMap<String, String, S>,
    uid: &str,
    username: &str,
    jid: &str,
    server_id: &str,
    scope: &str,
    scope_args: &[String],
    accounts: Option<Vec<Value>>,
) -> Response {
    let Ok(year) = wrapped_year(query) else {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    };

    let filter = query.get("type").map_or("", String::as_str);
    if !matches!(filter, "" | "general" | "Movies" | "TV" | "Music" | "Books") {
        return json_error(StatusCode::BAD_REQUEST, "Catégorie invalide.");
    }

    let tz = configured_timezone();
    let start_naive = NaiveDate::from_ymd_opt(year, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .unwrap_or_default();
    let end_naive = NaiveDate::from_ymd_opt(year + 1, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .unwrap_or_default();
    let start_utc = tz
        .from_local_datetime(&start_naive)
        .earliest()
        .map_or_else(|| start_naive.and_utc(), |dt| dt.with_timezone(&Utc));
    let end_utc = tz
        .from_local_datetime(&end_naive)
        .earliest()
        .map_or_else(|| end_naive.and_utc(), |dt| dt.with_timezone(&Utc));

    let genres_expr = list_text(state.driver(), r#"m."genres""#);
    let zap = zapping_clause("p");
    let excl = excluded_libraries_clause(state.driver(), "m");

    let sql = state.db.bind(&format!(
        r#"SELECT p."serverId" AS server_id, CAST(p."durationWatched" AS BIGINT) AS duration_watched, CAST(p."startedAt" AS TEXT) AS started_at, p."clientName" AS client_name, p."deviceName" AS device_name, m."id" AS media_id, m."jellyfinMediaId" AS jellyfin_media_id, m."title" AS title, m."type" AS kind, {genres_expr} AS genres, m."artist" AS artist, parent."id" AS parent_id, parent."title" AS parent_title, parent."type" AS parent_kind, grand."id" AS grand_id, grand."title" AS grand_title, grand."type" AS grand_kind
 FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
 LEFT JOIN "Media" parent ON parent."id"=COALESCE((SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."id"=m."parentId"),(SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."jellyfinMediaId"=m."parentId"))
 LEFT JOIN "Media" grand ON grand."id"=COALESCE((SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."id"=parent."parentId"),(SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."jellyfinMediaId"=parent."parentId"))
 WHERE ({scope}) AND p."startedAt">=? AND p."startedAt"<? AND {zap} AND {excl}"#
    ));

    let start_str = start_utc.to_rfc3339_opts(SecondsFormat::Secs, true);
    let end_str = end_utc.to_rfc3339_opts(SecondsFormat::Secs, true);

    let rows_res: Result<Vec<WrappedRow>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(&sql);
            for arg in scope_args {
                q = q.bind(arg);
            }
            q.bind(&start_str).bind(&end_str).fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(&sql);
            for arg in scope_args {
                q = q.bind(arg);
            }
            if state.driver() == DatabaseDriver::Postgres {
                q.bind(start_utc).bind(end_utc).fetch_all(pool).await
            } else {
                q.bind(&start_str).bind(&end_str).fetch_all(pool).await
            }
        }
    };

    let Ok(rows) = rows_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le Wrapped.",
        );
    };

    let mut tops: HashMap<&'static str, HashMap<String, WrappedRank>> = HashMap::new();
    for group in [
        "media", "movies", "series", "music", "books", "artists", "albums", "genres", "clients",
        "devices",
    ] {
        tops.insert(group, HashMap::new());
    }

    let mut total_seconds: i64 = 0;
    let mut total_plays: i64 = 0;
    let mut days = [0_i64; 7];
    let mut hours = [0_i64; 24];
    let mut months = [0_i64; 12];
    let mut month_seconds = [0_i64; 12];
    let mut category_seconds: HashMap<&'static str, i64> =
        HashMap::from([("movies", 0), ("series", 0), ("music", 0), ("books", 0)]);

    let want_category = match filter {
        "Movies" => Some("movies"),
        "TV" => Some("series"),
        "Music" => Some("music"),
        "Books" => Some("books"),
        _ => None,
    };

    for row in rows {
        let category = match row.kind.as_str() {
            "Movie" => Some("movies"),
            "Episode" | "Series" | "Season" => Some("series"),
            "Audio" | "Track" | "MusicAlbum" => Some("music"),
            "Book" | "AudioBook" => Some("books"),
            _ => None,
        };
        if want_category.is_some() && category != want_category {
            continue;
        }

        let dur = row.duration_watched;
        let row_srv = &row.server_id;
        let artist_str = row.artist.as_deref().unwrap_or_default();

        total_seconds += dur;
        total_plays += 1;
        if let Some(cat) = category {
            *category_seconds.entry(cat).or_insert(0) += dur;
        }

        add_rank(
            &mut tops,
            "media",
            row_srv,
            &row.media_id,
            &row.title,
            &row.jellyfin_media_id,
            artist_str,
            dur,
        );

        let (entity_id, entity_title) = if category == Some("series") {
            if row.grand_kind.as_deref() == Some("Series") {
                (
                    row.grand_id.as_deref().unwrap_or_default(),
                    row.grand_title.as_deref().unwrap_or_default(),
                )
            } else if row.parent_kind.as_deref() == Some("Series") {
                (
                    row.parent_id.as_deref().unwrap_or_default(),
                    row.parent_title.as_deref().unwrap_or_default(),
                )
            } else {
                (row.media_id.as_str(), row.title.as_str())
            }
        } else {
            (row.media_id.as_str(), row.title.as_str())
        };

        if let Some(cat) = category {
            add_rank(
                &mut tops,
                cat,
                row_srv,
                entity_id,
                entity_title,
                &row.jellyfin_media_id,
                artist_str,
                dur,
            );
        }

        if category == Some("music") {
            add_rank(
                &mut tops, "artists", row_srv, artist_str, artist_str, "", artist_str, dur,
            );
            if row.parent_kind.as_deref() == Some("MusicAlbum") {
                add_rank(
                    &mut tops,
                    "albums",
                    row_srv,
                    row.parent_id.as_deref().unwrap_or_default(),
                    row.parent_title.as_deref().unwrap_or_default(),
                    "",
                    artist_str,
                    dur,
                );
            } else if row.kind == "MusicAlbum" {
                add_rank(
                    &mut tops,
                    "albums",
                    row_srv,
                    &row.media_id,
                    &row.title,
                    &row.jellyfin_media_id,
                    artist_str,
                    dur,
                );
            }
        }

        for genre in parse_string_list(row.genres.as_deref().unwrap_or_default()) {
            add_rank(&mut tops, "genres", row_srv, &genre, &genre, "", "", dur);
        }

        if let Some(client) = row.client_name.as_deref().filter(|c| !c.is_empty()) {
            add_rank(&mut tops, "clients", row_srv, client, client, "", "", dur);
        }
        if let Some(device) = row.device_name.as_deref().filter(|d| !d.is_empty()) {
            add_rank(&mut tops, "devices", row_srv, device, device, "", "", dur);
        } else if let Some(client) = row.client_name.as_deref().filter(|c| !c.is_empty()) {
            add_rank(&mut tops, "devices", row_srv, client, client, "", "", dur);
        }

        if let Ok(parsed) = parse_time(&row.started_at) {
            let local = parsed.with_timezone(&tz);
            let wd = usize::try_from(local.weekday().num_days_from_sunday()).unwrap_or(0);
            let hr = usize::try_from(local.hour()).unwrap_or(0);
            let mo = usize::try_from(local.month0()).unwrap_or(0);
            days[wd] += 1;
            hours[hr] += 1;
            months[mo] += 1;
            month_seconds[mo] += dur;
        }
    }

    let years_sql = state.db.bind(&format!(
        r#"SELECT DISTINCT substr(CAST(p."startedAt" AS TEXT), 1, 4) FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE ({scope}) ORDER BY 1 DESC"#
    ));
    let year_rows_res: Result<Vec<String>, sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(&years_sql);
            for arg in scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(&years_sql);
            for arg in scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await
        }
    };
    let Ok(year_rows) = year_rows_res else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les années.",
        );
    };

    let current_year = Utc::now().year();
    let mut oldest_year = current_year;
    for raw in year_rows {
        if let Ok(y) = raw.parse::<i32>()
            && y < oldest_year
        {
            oldest_year = y;
        }
    }
    let available_years: Vec<i32> = (oldest_year..=current_year).rev().collect();

    let month_names = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let monthly_hours: Vec<Value> = month_names
        .iter()
        .enumerate()
        .map(|(i, name)| json!({"name": name, "hours": to_f64(month_seconds[i]) / 3600.0}))
        .collect();

    let mut categories = Map::new();
    for name in ["movies", "series", "music", "books"] {
        let secs = category_seconds.get(name).copied().unwrap_or(0);
        let top_media = rank_wrapped(tops.get(name));
        categories.insert(
            name.to_owned(),
            json!({
                "totalSeconds": secs,
                "totalHours": to_f64(secs) / 3600.0,
                "topMedia": top_media,
            }),
        );
    }

    let clients = rank_wrapped(tops.get("clients"));
    let top_device = clients
        .first()
        .map_or_else(|| "N/A".to_owned(), |c| c.title.clone());
    let devices = rank_wrapped(tops.get("devices"));
    let top_physical_device = devices
        .first()
        .map_or_else(|| "N/A".to_owned(), |d| d.title.clone());

    let peak_day = peak_index(&days);
    let peak_hour = peak_index(&hours);
    let peak_month = peak_index(&months);
    let music_top = rank_wrapped(tops.get("music"));

    let multi_server = accounts.is_some();
    let accounts_val = accounts.map_or(Value::Null, Value::Array);

    json_response(
        StatusCode::OK,
        &json!({
            "accounts": accounts_val,
            "multiServer": multi_server,
            "userId": uid,
            "username": username,
            "jellyfinUserId": jid,
            "serverId": server_id,
            "year": year,
            "filterType": filter,
            "availableYears": available_years,
            "totalSeconds": total_seconds,
            "totalHours": to_f64(total_seconds) / 3600.0,
            "totalPlays": total_plays,
            "topMedia": rank_wrapped(tops.get("media")),
            "topMovies": rank_wrapped(tops.get("movies")),
            "topSeries": rank_wrapped(tops.get("series")),
            "topMusic": music_top,
            "topTracks": music_top,
            "topBooks": rank_wrapped(tops.get("books")),
            "topArtists": rank_wrapped(tops.get("artists")),
            "topAlbums": rank_wrapped(tops.get("albums")),
            "topGenres": rank_wrapped(tops.get("genres")),
            "topClients": clients,
            "topDevice": top_device,
            "topPhysicalDevice": top_physical_device,
            "categories": Value::Object(categories),
            "dayCounts": days,
            "hourCounts": hours,
            "monthCounts": months,
            "monthlyHours": monthly_hours,
            "peakDay": peak_day,
            "peakHour": peak_hour,
            "peakMonth": peak_month,
            "peakHourSessions": hours[peak_hour],
        }),
    )
}

#[allow(clippy::too_many_arguments)]
fn add_rank(
    tops: &mut HashMap<&'static str, HashMap<String, WrappedRank>>,
    group: &'static str,
    row_server_id: &str,
    raw_key: &str,
    title: &str,
    jellyfin_id: &str,
    artist: &str,
    seconds: i64,
) {
    if raw_key.is_empty() {
        return;
    }
    let media_group = matches!(
        group,
        "media" | "movies" | "series" | "music" | "books" | "albums" | "artists"
    );
    let key = if media_group {
        format!("{row_server_id}:{raw_key}")
    } else {
        raw_key.to_owned()
    };

    let Some(map) = tops.get_mut(group) else {
        return;
    };
    let entry = map.entry(key).or_insert_with(|| WrappedRank {
        title: title.to_owned(),
        name: title.to_owned(),
        jellyfin_id: jellyfin_id.to_owned(),
        server_id: if media_group {
            row_server_id.to_owned()
        } else {
            String::new()
        },
        artist: artist.to_owned(),
        seconds: 0,
        hours: 0.0,
        plays: 0,
        count: 0,
    });
    entry.seconds += seconds;
    entry.plays += 1;
    entry.count += 1;
}

fn rank_wrapped(items: Option<&HashMap<String, WrappedRank>>) -> Vec<WrappedRank> {
    let Some(items) = items else {
        return Vec::new();
    };
    let mut out: Vec<WrappedRank> = items
        .values()
        .cloned()
        .map(|mut value| {
            value.hours = to_f64(value.seconds) / 3600.0;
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

fn peak_index(values: &[i64]) -> usize {
    let mut best = 0;
    for (i, &v) in values.iter().enumerate() {
        if v > values[best] {
            best = i;
        }
    }
    best
}

pub(crate) fn private_no_store(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    resp
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(value: i64) -> f64 {
    value as f64
}
