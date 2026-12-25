//! Monthly newsletter summary (`GET /api/newsletter`) and Wrapped aggregation
//! helpers (`recovered_wrapped`, `wrapped_accounts`).
//!
//! Mirrors Go's `internal/api/analytics_recovery.go`.

use std::collections::HashMap;
use std::hash::BuildHasher;

use axum::extract::State;
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use chrono::{Datelike, Duration, NaiveDate, SecondsFormat, TimeZone, Timelike, Utc};
use jellytrack_auth::{AdminPrincipal, Principal};
use jellytrack_db::{Database, format_utc, list_text, parse_time};
use jellytrack_stats::filter::configured_timezone;
use jellytrack_stats::zapping_clause;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::library_access::{SqlFilterClause, library_access_clause_fresh};
use crate::responses::{excluded_libraries_clause, json_error, json_response, parse_string_list};
use crate::state::AppState;

/// Ranked entity returned in Wrapped top-5 lists.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WrappedRank {
    /// Display title.
    pub title: String,
    /// Alias display name.
    pub name: String,
    /// Optional Jellyfin item ID.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jellyfin_id: String,
    /// Optional owning server ID.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub server_id: String,
    /// Optional artist name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    /// Total watched seconds.
    pub seconds: i64,
    /// Total watched hours.
    pub hours: f64,
    /// Total play count.
    pub plays: i64,
    /// Alias play count.
    pub count: i64,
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

/// `GET /api/newsletter` (admin-protected).
pub async fn newsletter_handler(State(state): State<AppState>, _admin: AdminPrincipal) -> Response {
    let now = Utc::now();
    let from_dt = now - Duration::days(30);
    let from_str = format_utc(from_dt);
    let zapping = zapping_clause("p");

    let totals_sql = state.db.bind(&format!(
        r#"SELECT CAST(COALESCE(SUM(p."durationWatched"),0) AS BIGINT), COUNT(*) FROM "PlaybackHistory" p WHERE p."startedAt">=? AND {zapping}"#
    ));
    let totals: Result<(i64, i64), sqlx::Error> = match &state.db {
        Database::Sqlite(pool) => {
            sqlx::query_as(&totals_sql)
                .bind(&from_str)
                .fetch_one(pool)
                .await
        }
        Database::Postgres(pool) => {
            sqlx::query_as(&totals_sql)
                .bind(from_dt)
                .fetch_one(pool)
                .await
        }
    };
    let Ok((duration, plays)) = totals else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger la newsletter.",
        );
    };

    let Ok(media) = query_newsletter_media(&state.db, from_dt, &from_str, &zapping).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les médias de la newsletter.",
        );
    };

    let Ok(users) = query_newsletter_users(&state.db, from_dt, &from_str, &zapping).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les spectateurs de la newsletter.",
        );
    };

    #[allow(clippy::cast_precision_loss)]
    let total_hours = duration as f64 / 3600.0;
    let date_range = format!(
        "{} - {}",
        from_dt.format("%d %b %Y"),
        now.format("%d %b %Y")
    );

    json_response(
        StatusCode::OK,
        &json!({
            "totalPlays": plays,
            "totalDuration": duration,
            "totalHours": total_hours,
            "topMedia": media,
            "topUsers": users,
            "startDate": from_str,
            "endDate": now.to_rfc3339_opts(SecondsFormat::Secs, true),
            "dateRange": date_range,
        }),
    )
}

async fn query_newsletter_media(
    db: &Database,
    from_dt: chrono::DateTime<Utc>,
    from_str: &str,
    zapping: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    let sql = db.bind(&format!(
        r#"SELECT m."id", m."serverId", m."title", m."type", m."jellyfinMediaId", CAST(COALESCE(SUM(p."durationWatched"),0) AS DOUBLE PRECISION)/3600.0 AS "hours", COUNT(*) AS "plays" FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE p."startedAt">=? AND {zapping} GROUP BY m."id",m."serverId",m."title",m."type",m."jellyfinMediaId" ORDER BY SUM(p."durationWatched") DESC, m."id" LIMIT 5"#
    ));

    let rows: Vec<(String, String, String, String, String, f64, i64)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql).bind(from_str).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(&sql).bind(from_dt).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, server_id, title, media_type, jid, hours, plays)| {
            json!({
                "id": id,
                "serverId": server_id,
                "title": title,
                "type": media_type,
                "jellyfinMediaId": jid,
                "hours": hours,
                "plays": plays,
            })
        })
        .collect())
}

async fn query_newsletter_users(
    db: &Database,
    from_dt: chrono::DateTime<Utc>,
    from_str: &str,
    zapping: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    let sql = db.bind(&format!(
        r#"SELECT u."id", u."serverId", u."username", u."jellyfinUserId", CAST(COALESCE(SUM(p."durationWatched"),0) AS DOUBLE PRECISION)/3600.0 AS "hours", COUNT(*) AS "plays" FROM "PlaybackHistory" p JOIN "User" u ON u."id"=p."userId" AND u."serverId"=p."serverId" WHERE p."startedAt">=? AND {zapping} GROUP BY u."id",u."serverId",u."username",u."jellyfinUserId" ORDER BY SUM(p."durationWatched") DESC, u."id" LIMIT 5"#
    ));

    let rows: Vec<(String, String, String, String, f64, i64)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(&sql).bind(from_str).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_as(&sql).bind(from_dt).fetch_all(pool).await?,
    };

    Ok(rows
        .into_iter()
        .map(|(id, server_id, username, jid, hours, plays)| {
            json!({
                "id": id,
                "serverId": server_id,
                "username": username,
                "jellyfinUserId": jid,
                "hours": hours,
                "plays": plays,
            })
        })
        .collect())
}

/// Account identity fields passed into [`wrapped_accounts`].
#[derive(Debug, Clone, Copy)]
pub struct WrappedTarget<'a> {
    /// Internal user ID.
    pub uid: &'a str,
    /// Display username.
    pub username: &'a str,
    /// Jellyfin user ID.
    pub jellyfin_user_id: &'a str,
    /// Owning server ID.
    pub server_id: &'a str,
}

/// Computes single-account Wrapped statistics with fresh library access checks.
///
/// Mirrors Go's `Handler.recoveredWrapped`.
pub async fn recovered_wrapped<S: BuildHasher>(
    state: &AppState,
    principal: Option<&Principal>,
    query: &HashMap<String, String, S>,
    target: WrappedTarget<'_>,
) -> Response {
    let mut scope = r#"p."userId"=? AND p."serverId"=?"#.to_owned();
    let mut args = vec![target.uid.to_owned(), target.server_id.to_owned()];

    if let Some(p) = principal
        && !p.is_admin()
    {
        let access = library_access_clause_fresh(state, Some(p), "m").await;
        if access.clause == "1=0" {
            let mut resp = json_error(
                StatusCode::FORBIDDEN,
                "Droits Jellyfin invérifiables ou révoqués.",
            );
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
            return resp;
        }
        scope.push_str(" AND (");
        scope.push_str(&access.clause);
        scope.push(')');
        args.extend(access.args);
    }

    let mut resp = wrapped_accounts(
        state,
        query,
        target,
        &SqlFilterClause {
            clause: scope,
            args,
        },
        None,
    )
    .await;
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    resp
}

/// Computes Wrapped statistics over one or more linked accounts scoped by `scope`.
///
/// Mirrors Go's `Handler.wrappedAccounts`.
pub async fn wrapped_accounts<S: BuildHasher>(
    state: &AppState,
    query: &HashMap<String, String, S>,
    target: WrappedTarget<'_>,
    scope: &SqlFilterClause,
    accounts: Option<Value>,
) -> Response {
    let Ok(year) = parse_wrapped_year(query) else {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    };
    let filter_type = query.get("type").cloned().unwrap_or_default();
    if !matches!(
        filter_type.as_str(),
        "" | "general" | "Movies" | "TV" | "Music" | "Books"
    ) {
        return json_error(StatusCode::BAD_REQUEST, "Catégorie invalide.");
    }

    let tz = configured_timezone();
    let Some((start_utc, end_utc)) = year_utc_bounds(tz, year) else {
        return json_error(StatusCode::BAD_REQUEST, "Année invalide.");
    };

    let Ok(rows) = fetch_wrapped_rows(&state.db, scope, start_utc, end_utc).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger le Wrapped.",
        );
    };

    let Ok(available_years) = fetch_wrapped_years(&state.db, scope).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les années.",
        );
    };

    let payload = build_wrapped_payload(
        &rows,
        tz,
        &filter_type,
        year,
        &available_years,
        target,
        accounts.as_ref(),
    );
    json_response(StatusCode::OK, &payload)
}

fn parse_wrapped_year<S: BuildHasher>(query: &HashMap<String, String, S>) -> Result<i32, ()> {
    let Some(raw) = query.get("year").filter(|s| !s.is_empty()) else {
        return Ok(Utc::now().year());
    };
    let parsed = raw.parse::<i32>().map_err(|_| ())?;
    if (2000..=2100).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(())
    }
}

fn year_utc_bounds(
    tz: chrono_tz::Tz,
    year: i32,
) -> Option<(chrono::DateTime<Utc>, chrono::DateTime<Utc>)> {
    let start_naive = NaiveDate::from_ymd_opt(year, 1, 1)?.and_hms_opt(0, 0, 0)?;
    let end_naive = NaiveDate::from_ymd_opt(year + 1, 1, 1)?.and_hms_opt(0, 0, 0)?;
    let start = tz
        .from_local_datetime(&start_naive)
        .earliest()?
        .with_timezone(&Utc);
    let end = tz
        .from_local_datetime(&end_naive)
        .earliest()?
        .with_timezone(&Utc);
    Some((start, end))
}

struct WrappedRow {
    server_id: String,
    duration: i64,
    started: String,
    client: Option<String>,
    device: Option<String>,
    id: String,
    media_jid: String,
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

async fn fetch_wrapped_rows(
    db: &Database,
    scope: &SqlFilterClause,
    start_utc: chrono::DateTime<Utc>,
    end_utc: chrono::DateTime<Utc>,
) -> Result<Vec<WrappedRow>, sqlx::Error> {
    let driver = db.driver();
    let raw_sql = format!(
        r#"SELECT p."serverId", CAST(p."durationWatched" AS BIGINT), CAST(p."startedAt" AS TEXT), p."clientName", p."deviceName", m."id", m."jellyfinMediaId", m."title", m."type", {genres_sql}, m."artist", parent."id", parent."title", parent."type", grand."id", grand."title", grand."type"
 FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId"
 LEFT JOIN "Media" parent ON parent."id"=COALESCE((SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."id"=m."parentId"),(SELECT pm."id" FROM "Media" pm WHERE pm."serverId"=m."serverId" AND pm."jellyfinMediaId"=m."parentId"))
 LEFT JOIN "Media" grand ON grand."id"=COALESCE((SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."id"=parent."parentId"),(SELECT gm."id" FROM "Media" gm WHERE gm."serverId"=parent."serverId" AND gm."jellyfinMediaId"=parent."parentId"))
 WHERE ({scope_clause}) AND p."startedAt">=? AND p."startedAt"<? AND {zapping} AND {excluded}"#,
        genres_sql = list_text(driver, r#"m."genres""#),
        scope_clause = scope.clause,
        zapping = zapping_clause("p"),
        excluded = excluded_libraries_clause(driver, "m"),
    );
    let sql = db.bind(&raw_sql);

    match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query(&sql);
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q = q
                .bind(start_utc.to_rfc3339_opts(SecondsFormat::Secs, true))
                .bind(end_utc.to_rfc3339_opts(SecondsFormat::Secs, true));
            let rows = q.fetch_all(pool).await?;
            rows.iter().map(scan_wrapped_sqlite).collect()
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query(&sql);
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q = q.bind(start_utc).bind(end_utc);
            let rows = q.fetch_all(pool).await?;
            rows.iter().map(scan_wrapped_postgres).collect()
        }
    }
}

fn scan_wrapped_sqlite(r: &sqlx::sqlite::SqliteRow) -> Result<WrappedRow, sqlx::Error> {
    Ok(WrappedRow {
        server_id: r.try_get(0)?,
        duration: r.try_get(1)?,
        started: r.try_get(2)?,
        client: r.try_get(3)?,
        device: r.try_get(4)?,
        id: r.try_get(5)?,
        media_jid: r.try_get(6)?,
        title: r.try_get(7)?,
        kind: r.try_get(8)?,
        genres: r.try_get(9)?,
        artist: r.try_get(10)?,
        parent_id: r.try_get(11)?,
        parent_title: r.try_get(12)?,
        parent_kind: r.try_get(13)?,
        grand_id: r.try_get(14)?,
        grand_title: r.try_get(15)?,
        grand_kind: r.try_get(16)?,
    })
}

fn scan_wrapped_postgres(r: &sqlx::postgres::PgRow) -> Result<WrappedRow, sqlx::Error> {
    Ok(WrappedRow {
        server_id: r.try_get(0)?,
        duration: r.try_get(1)?,
        started: r.try_get(2)?,
        client: r.try_get(3)?,
        device: r.try_get(4)?,
        id: r.try_get(5)?,
        media_jid: r.try_get(6)?,
        title: r.try_get(7)?,
        kind: r.try_get(8)?,
        genres: r.try_get(9)?,
        artist: r.try_get(10)?,
        parent_id: r.try_get(11)?,
        parent_title: r.try_get(12)?,
        parent_kind: r.try_get(13)?,
        grand_id: r.try_get(14)?,
        grand_title: r.try_get(15)?,
        grand_kind: r.try_get(16)?,
    })
}

async fn fetch_wrapped_years(
    db: &Database,
    scope: &SqlFilterClause,
) -> Result<Vec<i32>, sqlx::Error> {
    let raw_sql = format!(
        r#"SELECT DISTINCT substr(CAST(p."startedAt" AS TEXT),1,4) FROM "PlaybackHistory" p JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE ({}) ORDER BY 1 DESC"#,
        scope.clause
    );
    let sql = db.bind(&raw_sql);
    let rows: Vec<String> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_scalar(&sql);
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_scalar(&sql);
            for arg in &scope.args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    let current_year = Utc::now().year();
    let mut oldest = current_year;
    for raw in rows {
        if let Ok(y) = raw.parse::<i32>()
            && y < oldest
        {
            oldest = y;
        }
    }

    let mut available = Vec::new();
    let mut y = current_year;
    while y >= oldest {
        available.push(y);
        y -= 1;
    }
    Ok(available)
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
            let pid = row.parent_id.as_deref().unwrap_or("");
            let ptitle = row.parent_title.as_deref().unwrap_or("");
            add_wrapped_item(
                &mut acc.albums,
                &WrappedItemInput {
                    media_group: true,
                    server_id: &row.server_id,
                    raw_key: pid,
                    title: ptitle,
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

    record_wrapped_timestamp(acc, &row.started, tz, row.duration);
}

fn record_wrapped_timestamp(
    acc: &mut WrappedAccumulator,
    started: &str,
    tz: chrono_tz::Tz,
    duration: i64,
) {
    if let Ok(dt) = parse_time(started) {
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
            acc.month_seconds[mo] += duration;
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

fn build_wrapped_payload(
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

    let monthly_hours: Vec<Value> = MONTH_NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| {
            #[allow(clippy::cast_precision_loss)]
            let hrs = acc.month_seconds[i] as f64 / 3600.0;
            json!({ "name": name, "hours": hrs })
        })
        .collect();

    let top_movies = rank_wrapped(acc.movies);
    let top_series = rank_wrapped(acc.series);
    let top_music = rank_wrapped(acc.music);
    let top_books = rank_wrapped(acc.books);

    #[allow(clippy::cast_precision_loss)]
    let categories = json!({
        "movies": { "totalSeconds": acc.category_seconds[0], "totalHours": acc.category_seconds[0] as f64 / 3600.0, "topMedia": top_movies },
        "series": { "totalSeconds": acc.category_seconds[1], "totalHours": acc.category_seconds[1] as f64 / 3600.0, "topMedia": top_series },
        "music": { "totalSeconds": acc.category_seconds[2], "totalHours": acc.category_seconds[2] as f64 / 3600.0, "topMedia": top_music },
        "books": { "totalSeconds": acc.category_seconds[3], "totalHours": acc.category_seconds[3] as f64 / 3600.0, "topMedia": top_books },
    });

    let clients = rank_wrapped(acc.clients);
    let devices = rank_wrapped(acc.devices);
    let top_device = clients
        .first()
        .map_or_else(|| "N/A".to_owned(), |c| c.title.clone());
    let top_physical_device = devices
        .first()
        .map_or_else(|| "N/A".to_owned(), |d| d.title.clone());
    let peak_day = peak_index(&acc.days);
    let peak_hour = peak_index(&acc.hours);
    let peak_month = peak_index(&acc.months);
    #[allow(clippy::cast_precision_loss)]
    let total_hours = acc.total_seconds as f64 / 3600.0;

    json!({
        "accounts": accounts,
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
        "topClients": clients,
        "topDevice": top_device,
        "topPhysicalDevice": top_physical_device,
        "categories": categories,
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
