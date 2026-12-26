//! Paginated, filterable, telemetry-enriched profile playback history query.

use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;

use chrono::{Duration, NaiveDate, TimeZone as _, Utc};
use jellytrack_core::config::DatabaseDriver;
use jellytrack_db::{Database, api_time};
use jellytrack_stats::filter::configured_timezone;
use jellytrack_stats::{
    SqlParam, bind_postgres_query, bind_sqlite_query, date_comparison_clause, zapping_clause,
};
use serde_json::{Map, Value, json};
use sqlx::{FromRow, Row};

use crate::enrichment::{enrich_history, mark_profile_reconnections};
use crate::library_access::SqlFilterClause;
use crate::responses::bounded_int;
use crate::state::AppState;

use super::{profile_library_scope, to_f64};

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

macro_rules! impl_history_item_from_row {
    ($row_ty:ty) => {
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

impl_history_item_from_row!(sqlx::sqlite::SqliteRow);
impl_history_item_from_row!(sqlx::postgres::PgRow);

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

/// Paginated, filterable, telemetry-enriched profile playback history.
pub async fn profile_history<S: BuildHasher>(
    state: &AppState,
    user_id: &str,
    server_id: &str,
    access: &SqlFilterClause,
    query: &HashMap<String, String, S>,
) -> Result<Value, sqlx::Error> {
    let (scope, scope_args) = profile_library_scope(user_id, server_id, access);
    let (base, args) = build_history_where(&scope, &scope_args, query, state.driver());

    let (total, filters) = tokio::try_join!(
        fetch_history_total(&state.db, &base, &args),
        fetch_history_facets(&state.db, &scope, &scope_args),
    )?;

    let mut limit: i64 = 50;
    let mut total_pages = ((total + limit - 1) / limit).max(1);
    let page_raw = query
        .get("page")
        .filter(|s| !s.is_empty())
        .or_else(|| query.get("historyPage"))
        .map(String::as_str);
    let mut pg = bounded_int(page_raw, 1, 1, 100_000_000).min(total_pages);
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

    let rows = fetch_history_page(&state.db, &base, order, &args, limit, offset).await?;
    let mut items: Vec<Map<String, Value>> = rows.into_iter().map(history_row_to_map).collect();

    mark_profile_reconnections(&mut items);
    enrich_history(&state.db, access, &mut items).await?;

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

/// Appends the client, resolution, play method, audio, and subtitle filters.
fn append_track_filters<S: BuildHasher>(
    query: &HashMap<String, String, S>,
    clauses: &mut Vec<String>,
    args: &mut Vec<SqlParam>,
) {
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
                    args.push(SqlParam::Text((*selected).to_owned()));
                } else {
                    predicates.push(format!(r#"LOWER({alias}."{column}") LIKE LOWER(?)"#));
                    args.push(SqlParam::Text(format!("%{selected}%")));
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
                args.push(SqlParam::Text(pat.clone()));
                args.push(SqlParam::Text(pat));
            }
            if !predicates.is_empty() {
                clauses.push(format!("({})", predicates.join(" OR ")));
            }
        }
    }
}

fn build_history_where<S: BuildHasher>(
    scope: &str,
    scope_args: &[String],
    query: &HashMap<String, String, S>,
    driver: DatabaseDriver,
) -> (String, Vec<SqlParam>) {
    let mut clauses = vec![scope.to_owned()];
    let mut args: Vec<SqlParam> = scope_args.iter().cloned().map(SqlParam::Text).collect();

    if query.get("hideZapped").map(String::as_str) != Some("false") {
        clauses.push(zapping_clause("p"));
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
            args.push(SqlParam::Text(pattern.clone()));
        }
    }

    if let Some(kinds) = query.get("type").filter(|s| !s.is_empty()) {
        let mut marks = Vec::new();
        for kind in kinds.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            marks.push("?");
            args.push(SqlParam::Text(kind.to_owned()));
        }
        if !marks.is_empty() {
            clauses.push(format!(r#"m."type" IN ({})"#, marks.join(",")));
        }
    }

    append_track_filters(query, &mut clauses, &mut args);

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
            clauses.push(date_comparison_clause(driver, r#"p."startedAt""#, op));
            args.push(SqlParam::Timestamp(utc_dt));
        }
    }

    let base = format!(
        r#" FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {}"#,
        clauses.join(" AND ")
    );
    (base, args)
}

async fn fetch_history_total(
    db: &Database,
    base: &str,
    args: &[SqlParam],
) -> Result<i64, sqlx::Error> {
    let sql = db.bind(format!("SELECT COUNT(*){base}"));
    let query = sqlx::AssertSqlSafe(&*sql);
    match db {
        Database::Sqlite(pool) => bind_sqlite_query(sqlx::query(query), args)
            .fetch_one(pool)
            .await?
            .try_get(0),
        Database::Postgres(pool) => bind_postgres_query(sqlx::query(query), args)
            .fetch_one(pool)
            .await?
            .try_get(0),
    }
}

async fn fetch_history_page(
    db: &Database,
    base: &str,
    order: &str,
    args: &[SqlParam],
    limit: i64,
    offset: i64,
) -> Result<Vec<ProfileHistoryItemRow>, sqlx::Error> {
    let sql = db.bind(format!(
        r#"SELECT p."id" AS id, p."mediaId" AS media_id, CAST(p."startedAt" AS TEXT) AS started_at, CAST(p."endedAt" AS TEXT) AS ended_at, CAST(p."durationWatched" AS BIGINT) AS duration_watched, p."playMethod" AS play_method, p."eventSource" AS event_source, p."clientName" AS client_name, p."deviceName" AS device_name, p."ipAddress" AS ip_address, p."country" AS country, p."city" AS city, p."audioLanguage" AS audio_language, p."audioCodec" AS audio_codec, p."subtitleLanguage" AS subtitle_language, p."subtitleCodec" AS subtitle_codec, CAST(p."bitrate" AS BIGINT) AS bitrate, CAST(p."pauseCount" AS BIGINT) AS pause_count, CAST(p."audioChanges" AS BIGINT) AS audio_changes, CAST(p."subtitleChanges" AS BIGINT) AS subtitle_changes, CAST(p."seekCount" AS BIGINT) AS seek_count, CAST(p."rewatchCount" AS BIGINT) AS rewatch_count, CAST(p."speedChangeCount" AS BIGINT) AS speed_change_count, p."maxPlaybackRate" AS max_playback_rate, COALESCE(m."title", '') AS title, COALESCE(m."type", '') AS kind, m."jellyfinMediaId" AS jellyfin_media_id, m."resolution" AS resolution, m."parentId" AS parent_id, m."artist" AS artist, m."libraryName" AS library_name, COALESCE(CAST(m."durationMs" AS BIGINT), 0) AS media_duration_ms, p."userId" AS user_id, p."serverId" AS server_id,
 (SELECT a."videoCodec" FROM "ActiveStream" a WHERE a."userId"=p."userId" AND a."serverId"=p."serverId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL)) ORDER BY a."startedAt" DESC LIMIT 1) AS video_codec,
 EXISTS(SELECT 1 FROM "ActiveStream" a WHERE a."userId"=p."userId" AND a."serverId"=p."serverId" AND a."mediaId"=p."mediaId" AND (a."playbackId"=p."id" OR (a."playbackId" IS NULL AND p."endedAt" IS NULL))) AS is_active
 {base} ORDER BY {order} LIMIT ? OFFSET ?"#
    ));
    let query = sqlx::AssertSqlSafe(&*sql);

    match db {
        Database::Sqlite(pool) => {
            let rows = bind_sqlite_query(sqlx::query(query), args)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await?;
            rows.iter().map(FromRow::from_row).collect()
        }
        Database::Postgres(pool) => {
            let rows = bind_postgres_query(sqlx::query(query), args)
                .bind(limit)
                .bind(offset)
                .fetch_all(pool)
                .await?;
            rows.iter().map(FromRow::from_row).collect()
        }
    }
}

async fn fetch_history_facets(
    db: &Database,
    scope: &str,
    scope_args: &[String],
) -> Result<Value, sqlx::Error> {
    let sql = db.bind(format!(
        r#"SELECT DISTINCT p."clientName", p."audioLanguage", p."audioCodec", p."subtitleLanguage", p."subtitleCodec", m."resolution", m."type", p."playMethod" FROM "PlaybackHistory" p LEFT JOIN "Media" m ON m."id"=p."mediaId" AND m."serverId"=p."serverId" WHERE {scope}"#
    ));
    let filter_rows: Vec<FilterFacetRow> = match db {
        Database::Sqlite(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
        Database::Postgres(pool) => {
            let mut q = sqlx::query_as(sqlx::AssertSqlSafe(&*sql));
            for arg in scope_args {
                q = q.bind(arg);
            }
            q.fetch_all(pool).await?
        }
    };

    let mut clients = BTreeSet::new();
    let mut audio = BTreeSet::new();
    let mut subtitles = BTreeSet::new();
    let mut resolutions = BTreeSet::new();
    let mut types = BTreeSet::new();
    let mut methods = BTreeSet::new();

    for (c, al, ac, sl, sc, res, kind, pm) in filter_rows {
        insert_non_empty(&mut clients, c);
        insert_non_empty(&mut audio, al);
        insert_non_empty(&mut audio, ac);
        insert_non_empty(&mut subtitles, sl);
        insert_non_empty(&mut subtitles, sc);
        insert_non_empty(&mut resolutions, res);
        insert_non_empty(&mut types, kind);
        insert_non_empty(&mut methods, pm);
    }

    Ok(json!({
        "clients": clients.into_iter().collect::<Vec<_>>(),
        "audio": audio.into_iter().collect::<Vec<_>>(),
        "subtitles": subtitles.into_iter().collect::<Vec<_>>(),
        "resolutions": resolutions.into_iter().collect::<Vec<_>>(),
        "types": types.into_iter().collect::<Vec<_>>(),
        "playMethods": methods.into_iter().collect::<Vec<_>>(),
    }))
}

fn insert_non_empty(set: &mut BTreeSet<String>, value: Option<String>) {
    if let Some(v) = value.filter(|s| !s.is_empty()) {
        set.insert(v);
    }
}

fn history_row_to_map(row: ProfileHistoryItemRow) -> Map<String, Value> {
    let kbps = row.bitrate.filter(|&b| b > 0).map_or(Value::Null, |b_raw| {
        let mut b = to_f64(b_raw);
        if b >= 10_000.0 {
            b /= 1000.0;
        }
        json!(b.round())
    });

    let opt_str = |value: Option<String>| value.map_or(Value::Null, Value::String);

    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::String(row.id));
    obj.insert("mediaId".to_owned(), Value::String(row.media_id));
    obj.insert("userId".to_owned(), Value::String(row.user_id));
    obj.insert("serverId".to_owned(), Value::String(row.server_id));
    obj.insert(
        "startedAt".to_owned(),
        Value::String(api_time(row.started_at)),
    );
    obj.insert("endedAt".to_owned(), opt_str(row.ended_at.map(api_time)));
    obj.insert("durationWatched".to_owned(), json!(row.duration_watched));
    obj.insert("durationMs".to_owned(), json!(row.duration_watched * 1000));
    obj.insert("mediaDurationMs".to_owned(), json!(row.media_duration_ms));
    obj.insert("playMethod".to_owned(), Value::String(row.play_method));
    obj.insert("eventSource".to_owned(), Value::String(row.event_source));
    obj.insert("title".to_owned(), Value::String(row.title));
    obj.insert("type".to_owned(), Value::String(row.kind));
    obj.insert("jellyfinMediaId".to_owned(), opt_str(row.jellyfin_media_id));
    obj.insert("clientName".to_owned(), opt_str(row.client_name));
    obj.insert("deviceName".to_owned(), opt_str(row.device_name));
    obj.insert("ipAddress".to_owned(), opt_str(row.ip_address));
    obj.insert("country".to_owned(), opt_str(row.country));
    obj.insert("city".to_owned(), opt_str(row.city));
    obj.insert("audioLanguage".to_owned(), opt_str(row.audio_language));
    obj.insert("audioCodec".to_owned(), opt_str(row.audio_codec));
    obj.insert(
        "subtitleLanguage".to_owned(),
        opt_str(row.subtitle_language),
    );
    obj.insert("subtitleCodec".to_owned(), opt_str(row.subtitle_codec));
    obj.insert("bitrate".to_owned(), kbps);
    obj.insert("resolution".to_owned(), opt_str(row.resolution));
    obj.insert("parentId".to_owned(), opt_str(row.parent_id));
    obj.insert("artist".to_owned(), opt_str(row.artist));
    obj.insert("library".to_owned(), opt_str(row.library_name));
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
    obj.insert("videoCodec".to_owned(), opt_str(row.video_codec));
    obj.insert("isActuallyActive".to_owned(), Value::Bool(row.is_active));
    obj.insert("isReconnection".to_owned(), Value::Bool(false));
    obj
}
