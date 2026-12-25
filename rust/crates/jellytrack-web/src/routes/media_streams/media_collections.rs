//! Collections, popular rankings, artist detail, and media analysis handlers.
//!
//! Mirrors Go's `recoveredMediaCollections`, `recoveredMediaPopular`,
//! `recoveredMediaArtist`, `recoveredMediaAnalysis`, and `recoveredMediaInsights`.

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use chrono::{DateTime, Duration, Utc};
use jellytrack_auth::Principal;
use jellytrack_db::format_utc;
use serde_json::{Map, Value, json};

use crate::responses::{bounded_int, json_error, json_response, query_map};
use crate::routes::media_streams::media_base::{RECOVERED_ITEM_SELECT, recovered_media_base};
use crate::routes::media_streams::sql_rows::{
    SqlArg, float_to_value, historical_library_key, media_number, media_quality, media_string,
    media_string_list, query_json_rows,
};
use crate::state::AppState;

/// `GET /api/media/collections`
#[allow(clippy::too_many_lines)]
pub async fn media_collections(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, args) = match recovered_media_base(&state, Some(&principal), &headers, &query).await
    {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let sql = format!(
        r#"{base}SELECT m."serverId",m."server",m."libraryName" AS "name",m."collectionType",m."type",COUNT(*) AS "count",COALESCE(SUM(m."durationMs"),0) AS "durationMs",COALESCE(SUM(m."size"),0) AS "sizeBytes" FROM catalog m WHERE m."libraryName" IS NOT NULL AND m."libraryName"<>'' AND COALESCE(m."collectionType",'')<>'boxsets' GROUP BY m."serverId",m."server",m."libraryName",m."collectionType",m."type" ORDER BY m."libraryName",m."serverId",m."type""#
    );
    let Ok(rows) = query_json_rows(&state.db, &sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les collections.",
        );
    };

    let mut groups: Vec<Map<String, Value>> = Vec::new();
    let mut group_idx: HashMap<String, usize> = HashMap::new();
    let mut total_items = 0.0_f64;
    let mut total_bytes = 0.0_f64;
    let mut total_ms = 0.0_f64;

    for row in rows {
        let row_name = media_string(row.get("name")).to_owned();
        let key = historical_library_key(&row_name);
        let idx = if let Some(&existing) = group_idx.get(&key) {
            existing
        } else {
            let mut g = Map::new();
            g.insert("key".to_owned(), Value::String(key.clone()));
            g.insert("name".to_owned(), Value::String(row_name.clone()));
            g.insert(
                "serverId".to_owned(),
                row.get("serverId").cloned().unwrap_or(Value::Null),
            );
            g.insert(
                "server".to_owned(),
                row.get("server").cloned().unwrap_or(Value::Null),
            );
            g.insert(
                "collectionType".to_owned(),
                row.get("collectionType").cloned().unwrap_or(Value::Null),
            );
            g.insert("scopes".to_owned(), Value::Array(Vec::new()));
            g.insert("types".to_owned(), Value::Array(Vec::new()));
            g.insert("ignoredCounts".to_owned(), Value::Array(Vec::new()));
            g.insert("totalItems".to_owned(), float_to_value(0.0));
            g.insert("sizeBytes".to_owned(), float_to_value(0.0));
            g.insert("durationMs".to_owned(), float_to_value(0.0));
            let pos = groups.len();
            groups.push(g);
            group_idx.insert(key, pos);
            pos
        };

        let g = &mut groups[idx];
        let row_srv = media_string(row.get("serverId")).to_owned();
        if let Some(scopes) = g.get_mut("scopes").and_then(Value::as_array_mut) {
            let exists = scopes.iter().any(|sc| {
                media_string(sc.get("serverId")) == row_srv
                    && media_string(sc.get("name")) == row_name
            });
            if !exists {
                scopes.push(json!({
                    "serverId": row.get("serverId").cloned().unwrap_or(Value::Null),
                    "server": row.get("server").cloned().unwrap_or(Value::Null),
                    "name": row_name,
                }));
            }
        }

        if is_ghost_label(media_string(g.get("name"))) && !is_ghost_label(&row_name) {
            g.insert("name".to_owned(), Value::String(row_name));
        }

        let kind = media_string(row.get("type")).to_owned();
        let count = media_number(row.get("count"));
        let size_bytes = media_number(row.get("sizeBytes"));
        let dur_ms = media_number(row.get("durationMs"));
        let is_child = matches!(kind.as_str(), "Episode" | "Season" | "Audio" | "Track");

        if let Some(types) = g.get_mut("types").and_then(Value::as_array_mut) {
            if let Some(existing_type) = types
                .iter_mut()
                .find(|entry| media_string(entry.get("type")) == kind)
            {
                let next = media_number(existing_type.get("count")) + count;
                if let Some(obj) = existing_type.as_object_mut() {
                    obj.insert("count".to_owned(), float_to_value(next));
                }
            } else {
                types.push(
                    json!({ "type": kind, "count": row.get("count").cloned().unwrap_or(json!(0)) }),
                );
            }
        }

        let next_size = media_number(g.get("sizeBytes")) + size_bytes;
        g.insert("sizeBytes".to_owned(), float_to_value(next_size));
        total_bytes += size_bytes;

        if is_child {
            if let Some(ignored) = g.get_mut("ignoredCounts").and_then(Value::as_array_mut) {
                ignored.push(Value::Object(row));
            }
        } else {
            let next_items = media_number(g.get("totalItems")) + count;
            g.insert("totalItems".to_owned(), float_to_value(next_items));
            total_items += count;
        }

        if !matches!(kind.as_str(), "Series" | "Season" | "MusicAlbum") {
            let next_dur = media_number(g.get("durationMs")) + dur_ms;
            g.insert("durationMs".to_owned(), float_to_value(next_dur));
            total_ms += dur_ms;
        }
    }

    if query.get("part").map(String::as_str) != Some("overview")
        && let Err(err_resp) =
            attach_collection_rankings(&state.db, &base, &args, &group_idx, &mut groups).await
    {
        return err_resp;
    }

    for g in &mut groups {
        let mut tracks = 0.0_f64;
        let mut albums = 0.0_f64;
        let mut album_idx: Option<usize> = None;
        if let Some(types) = g.get("types").and_then(Value::as_array) {
            for (i, row) in types.iter().enumerate() {
                match media_string(row.get("type")) {
                    "Audio" | "Track" => tracks += media_number(row.get("count")),
                    "MusicAlbum" => {
                        albums += media_number(row.get("count"));
                        album_idx = Some(i);
                    }
                    _ => {}
                }
            }
        }
        g.insert("albumCount".to_owned(), float_to_value(albums));
        g.insert("trackCount".to_owned(), float_to_value(tracks));
        if tracks > 0.0 {
            let adjusted = media_number(g.get("totalItems")) - albums + tracks;
            g.insert("totalItems".to_owned(), float_to_value(adjusted));
            total_items += tracks - albums;
            if let Some(types) = g.get_mut("types").and_then(Value::as_array_mut) {
                if let Some(pos) = album_idx {
                    if let Some(obj) = types[pos].as_object_mut() {
                        obj.insert("count".to_owned(), float_to_value(tracks));
                    }
                } else {
                    types.push(json!({ "type": "MusicAlbum", "count": tracks }));
                }
            }
        }
        g.insert(
            "totalHours".to_owned(),
            float_to_value(media_number(g.get("durationMs")) / 3_600_000.0),
        );
    }

    let visible: Vec<Value> = groups
        .into_iter()
        .filter(|g| {
            let key = media_string(g.get("key"));
            let ghost = matches!(
                key,
                "movies" | "tvshows" | "music" | "books" | "collections"
            );
            !(ghost && media_number(g.get("totalItems")) == 0.0 && !g.contains_key("topItem"))
        })
        .map(Value::Object)
        .collect();

    json_response(
        StatusCode::OK,
        &json!({
            "collections": visible,
            "totals": {
                "items": total_items,
                "sizeBytes": total_bytes,
                "durationMs": total_ms,
            },
        }),
    )
}

async fn attach_collection_rankings(
    db: &jellytrack_db::Database,
    base: &str,
    args: &[SqlArg],
    group_idx: &HashMap<String, usize>,
    groups: &mut [Map<String, Value>],
) -> Result<(), Response> {
    let rankings = [
        (
            "topItem",
            r#"SELECT m.*,COALESCE(a."plays",0) AS "plays" FROM catalog m LEFT JOIN (SELECT "mediaId",COUNT(*) AS "plays" FROM valid GROUP BY "mediaId") a ON a."mediaId"=m."id" "#,
            r#"WHERE COALESCE(a."plays",0)>0"#,
            r#""plays" DESC,"title" ASC"#,
        ),
        (
            "lastAdded",
            RECOVERED_ITEM_SELECT,
            r#"WHERE m."type" IN ('Movie','Series','MusicAlbum','Book','AudioBook')"#,
            r#""dateAdded" DESC,"id" DESC"#,
        ),
    ];

    for (key, select_items, where_items, order_expr) in rankings {
        let sql = format!(
            r#"{base}, ranked AS ({select_items}{where_items}) SELECT * FROM (SELECT ranked.*,ROW_NUMBER() OVER (PARTITION BY "serverId","libraryName" ORDER BY {order_expr}) AS rn FROM ranked) picked WHERE rn=1"#
        );
        let items = query_json_rows(db, &sql, args).await.map_err(|_| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Impossible de charger les détails des collections.",
            )
        })?;
        for item in items {
            let lib_key = historical_library_key(media_string(item.get("libraryName")));
            let Some(&idx) = group_idx.get(&lib_key) else {
                continue;
            };
            if key == "topItem" && media_number(item.get("plays")) <= 0.0 {
                continue;
            }
            if key == "lastAdded" && item.get("dateAdded").is_none_or(Value::is_null) {
                continue;
            }
            let replace = match groups[idx].get(key) {
                None => true,
                Some(prev) if key == "topItem" => {
                    let cur_plays = media_number(item.get("plays"));
                    let prev_plays = media_number(prev.get("plays"));
                    cur_plays > prev_plays
                        || ((cur_plays - prev_plays).abs() < f64::EPSILON
                            && media_string(item.get("title")) < media_string(prev.get("title")))
                }
                Some(prev) => {
                    media_string(item.get("dateAdded")) > media_string(prev.get("dateAdded"))
                }
            };
            if replace {
                groups[idx].insert(key.to_owned(), Value::Object(item));
            }
        }
    }
    Ok(())
}

fn is_ghost_label(name: &str) -> bool {
    matches!(
        name,
        "Movies"
            | "TV Shows"
            | "Music"
            | "Books"
            | "movies"
            | "tvshows"
            | "music"
            | "books"
            | "Collections"
    )
}

/// `GET /api/media/popular`
pub async fn media_popular(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (base, args) = match recovered_media_base(&state, Some(&principal), &headers, &query).await
    {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let ranking = r#", ranked AS (SELECT m."id",ROW_NUMBER() OVER (PARTITION BY CASE WHEN m."type" IN ('Audio','Track') THEN 'Audio' ELSE m."type" END ORDER BY a."plays" DESC,a."watchTimeMs" DESC,m."title") AS "position" FROM catalog m JOIN agg a ON a."root"=m."id" WHERE m."type" IN ('Movie','Series','MusicAlbum','Audio','Track') AND a."plays">0) "#;
    let winners_sql = format!(
        r#"{base}{ranking}{RECOVERED_ITEM_SELECT}WHERE m."id" IN (SELECT "id" FROM ranked WHERE "position"<=5) ORDER BY a."plays" DESC,a."watchTimeMs" DESC,m."title""#
    );
    let Ok(winners) = query_json_rows(&state.db, &winners_sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les classements.",
        );
    };

    let mut movies = Vec::new();
    let mut series = Vec::new();
    let mut music_albums = Vec::new();
    let mut music = Vec::new();
    for item in winners {
        match media_string(item.get("type")) {
            "Movie" => movies.push(Value::Object(item)),
            "Series" => series.push(Value::Object(item)),
            "MusicAlbum" => music_albums.push(Value::Object(item)),
            "Audio" | "Track" => music.push(Value::Object(item)),
            _ => {}
        }
    }

    let played_sql = format!(
        r#"{base}SELECT source."directors",source."actors",source."studios",SUM(p."plays") AS "plays",SUM(p."watchTimeMs") AS "watchTimeMs" FROM per_media p JOIN catalog m ON m."id"=p."mediaId" JOIN catalog source ON source."id"=CASE WHEN m."type"='Movie' THEN m."id" ELSE (SELECT series."id" FROM family f JOIN catalog series ON series."id"=f."root" WHERE f."member"=m."id" AND series."type"='Series' LIMIT 1) END WHERE m."type" IN ('Movie','Episode') GROUP BY source."id",source."directors",source."actors",source."studios""#
    );
    let Ok(played) = query_json_rows(&state.db, &played_sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les classements.",
        );
    };

    let directors = rank_popular_credits(&played, "directors");
    let actors = rank_popular_credits(&played, "actors");
    let studios = rank_popular_credits(&played, "studios");

    json_response(
        StatusCode::OK,
        &json!({
            "movies": movies,
            "series": series,
            "musicAlbums": music_albums,
            "music": music,
            "directors": directors,
            "actors": actors,
            "studios": studios,
        }),
    )
}

fn rank_popular_credits(played: &[Map<String, Value>], field: &str) -> Vec<Value> {
    let mut scores: HashMap<String, (f64, f64)> = HashMap::new();
    for row in played {
        let plays = media_number(row.get("plays"));
        let watch_ms = media_number(row.get("watchTimeMs"));
        for raw_name in media_string_list(row.get(field)) {
            let name = raw_name.trim();
            if name.is_empty() {
                continue;
            }
            let entry = scores.entry(name.to_owned()).or_insert((0.0, 0.0));
            entry.0 += plays;
            entry.1 += watch_ms;
        }
    }
    let mut list: Vec<(String, f64, f64)> = scores
        .into_iter()
        .map(|(name, (plays, watch_ms))| (name, plays, watch_ms))
        .collect();
    list.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    list.truncate(5);
    list.into_iter()
        .map(|(name, plays, watch_ms)| {
            json!({
                "name": name,
                "plays": plays,
                "watchTimeMs": watch_ms,
            })
        })
        .collect()
}

/// `GET /api/media/artist/{name}`
pub async fn media_artist(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    Path(name): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let query = query_map(&uri);
    let (mut base, args) =
        match recovered_media_base(&state, Some(&principal), &headers, &query).await {
            Ok(res) => res,
            Err(err_resp) => return err_resp,
        };

    base = base.replacen(
        r#"FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE "#,
        r#"FROM "Media" m LEFT JOIN "Server" s ON s."id"=m."serverId" WHERE m."type" IN ('MusicArtist','MusicAlbum','Audio','Track') AND "#,
        1,
    );

    let artist_where = r#"LOWER(TRIM(COALESCE(m."artist",'')))=LOWER(TRIM(?))"#;
    let mut album_args = args.clone();
    album_args.push(SqlArg::Text(name.clone()));
    album_args.push(SqlArg::Text(name.clone()));

    let album_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."type"='MusicAlbum' AND ({artist_where} OR EXISTS(SELECT 1 FROM family f JOIN catalog t ON t."id"=f."member" WHERE f."root"=m."id" AND LOWER(TRIM(COALESCE(t."artist",'')))=LOWER(TRIM(?)))) ORDER BY COALESCE(a."plays",0) DESC,m."title""#
    );
    let Ok(albums) = query_json_rows(&state.db, &album_sql, &album_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger l'artiste.",
        );
    };

    let track_where = format!(
        r#"m."type" IN ('Audio','Track') AND ({artist_where} OR EXISTS(SELECT 1 FROM family f JOIN catalog album ON album."id"=f."root" WHERE f."member"=m."id" AND album."type"='MusicAlbum' AND LOWER(TRIM(COALESCE(album."artist",'')))=LOWER(TRIM(?))))"#
    );
    let summary_sql = format!(
        r#"{base}SELECT COUNT(*) AS "tracks",COALESCE(SUM(a."plays"),0) AS "plays",COALESCE(SUM(a."watchTimeMs"),0) AS "watchTimeMs" FROM catalog m LEFT JOIN agg a ON a."root"=m."id" WHERE {track_where}"#
    );
    let Ok(summary_rows) = query_json_rows(&state.db, &summary_sql, &album_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger l'artiste.",
        );
    };
    let summary = summary_rows.into_iter().next().unwrap_or_default();

    let limit = bounded_int(query.get("tracksLimit").map(String::as_str), 25, 25, 50);
    let mut pg = bounded_int(query.get("tracksPage").map(String::as_str), 1, 1, 1_000_000);
    let total_tracks = summary.get("tracks").and_then(Value::as_i64).unwrap_or(0);
    let pages = ((total_tracks + limit - 1) / limit).max(1);
    if pg > pages {
        pg = pages;
    }

    let mut track_args = album_args;
    track_args.push(SqlArg::Int(limit));
    track_args.push(SqlArg::Int((pg - 1) * limit));
    let tracks_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE {track_where} ORDER BY COALESCE(a."plays",0) DESC,m."title" LIMIT ? OFFSET ?"#
    );
    let Ok(tracks) = query_json_rows(&state.db, &tracks_sql, &track_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les pistes.",
        );
    };

    json_response(
        StatusCode::OK,
        &json!({
            "name": name,
            "albums": albums,
            "tracks": tracks,
            "stats": summary,
            "tracksPage": pg,
            "tracksPages": pages,
            "tracksLimit": limit,
        }),
    )
}

/// `GET /api/media/analysis` (admin-only)
pub async fn media_analysis(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if !principal.is_admin() {
        return json_error(StatusCode::FORBIDDEN, "Accès administrateur requis.");
    }
    let query = query_map(&uri);
    let (base, args) = match recovered_media_base(&state, Some(&principal), &headers, &query).await
    {
        Ok(res) => res,
        Err(err_resp) => return err_resp,
    };

    let catalog_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."type" IN ('Movie','Series','MusicAlbum')"#
    );
    let Ok(catalog) = query_json_rows(&state.db, &catalog_sql, &args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les analyses.",
        );
    };

    let mut genres: HashMap<String, i64> = HashMap::new();
    let mut quality: HashMap<String, i64> = HashMap::new();
    let mut libraries: HashMap<String, i64> = HashMap::new();
    let mut total_duration = 0.0_f64;
    let mut duration_count = 0_usize;

    for row in &catalog {
        for g in media_string_list(row.get("genres")) {
            if !g.trim().is_empty() {
                *genres.entry(g).or_insert(0) += 1;
            }
        }
        if media_string(row.get("type")) != "MusicAlbum" {
            let q = media_quality(media_string(row.get("displayResolution")));
            if !q.is_empty() {
                *quality.entry(q.to_owned()).or_insert(0) += 1;
            }
        }
        let lib = media_string(row.get("library"));
        if !lib.is_empty() {
            *libraries.entry(lib.to_owned()).or_insert(0) += 1;
        }
        let d = media_number(row.get("durationMs"));
        if d > 0.0 {
            total_duration += d;
            duration_count += 1;
        }
    }

    let avg_duration = if duration_count > 0 {
        #[allow(clippy::cast_precision_loss)]
        {
            total_duration / (duration_count as f64)
        }
    } else {
        0.0
    };

    let cutoff = format_utc(Utc::now() - Duration::days(30));
    let mut sess_args = args;
    sess_args.push(SqlArg::Text(cutoff));
    let sess_sql = format!(
        r#"{base}SELECT p."id",p."userId",u."username",p."startedAt",p."durationWatched",m."type",m."genres",m."artist",series."id" AS "seriesId",series."title" AS "seriesTitle" FROM valid p JOIN catalog m ON m."id"=p."mediaId" LEFT JOIN "User" u ON u."id"=p."userId" LEFT JOIN family f ON f."member"=m."id" AND f."root" IN (SELECT "id" FROM catalog WHERE "type"='Series') LEFT JOIN catalog series ON series."id"=f."root" WHERE p."startedAt">=? ORDER BY p."userId",p."startedAt",p."id""#
    );
    let Ok(sessions) = query_json_rows(&state.db, &sess_sql, &sess_args).await else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les tendances.",
        );
    };

    let (binge, taste) = recovered_media_insights(&sessions);
    json_response(
        StatusCode::OK,
        &json!({
            "totalMedia": catalog.len(),
            "uniqueGenres": genres.len(),
            "averageDurationMs": avg_duration,
            "genres": sorted_counts(genres),
            "quality": sorted_counts(quality),
            "libraries": sorted_counts(libraries),
            "binge": binge,
            "taste": taste,
        }),
    )
}

fn sorted_counts(map: HashMap<String, i64>) -> Vec<Value> {
    let mut entries: Vec<(String, i64)> = map.into_iter().collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries
        .into_iter()
        .map(|(name, count)| json!({ "name": name, "count": count }))
        .collect()
}

struct BingeRunStats {
    title: String,
    runs: usize,
    episodes: usize,
    max: usize,
    seconds: f64,
    users: HashMap<String, usize>,
}

/// Computes binge-watching runs and taste/acquisition insights from 30-day sessions.
#[allow(clippy::too_many_lines)]
pub fn recovered_media_insights(sessions: &[Map<String, Value>]) -> (Value, Value) {
    let mut genre_hours: HashMap<String, (f64, f64)> = HashMap::new();
    let mut artists: HashMap<String, (f64, f64)> = HashMap::new();
    let mut total_seconds = 0.0_f64;

    let mut runs: HashMap<String, BingeRunStats> = HashMap::new();
    let mut cur_uid = String::new();
    let mut cur_series = String::new();
    let mut cur_user = String::new();
    let mut count = 0_usize;
    let mut seconds = 0.0_f64;
    let mut last_end: Option<DateTime<Utc>> = None;

    let flush_run = |runs: &mut HashMap<String, BingeRunStats>,
                     cur_series: &str,
                     cur_user: &str,
                     count: usize,
                     seconds: f64| {
        if count >= 3
            && !cur_series.is_empty()
            && let Some(stat) = runs.get_mut(cur_series)
        {
            stat.runs += 1;
            stat.episodes += count;
            stat.seconds += seconds;
            stat.max = stat.max.max(count);
            *stat.users.entry(cur_user.to_owned()).or_insert(0) += count;
        }
    };

    for row in sessions {
        let d = media_number(row.get("durationWatched"));
        total_seconds += d;
        for g in media_string_list(row.get("genres")) {
            let trimmed = g.trim();
            if !trimmed.is_empty() {
                let entry = genre_hours.entry(trimmed.to_owned()).or_insert((0.0, 0.0));
                entry.0 += d;
                entry.1 += 1.0;
            }
        }
        let artist = media_string(row.get("artist")).trim();
        if !artist.is_empty() {
            let entry = artists.entry(artist.to_owned()).or_insert((0.0, 0.0));
            entry.0 += d;
            entry.1 += 1.0;
        }
        if media_string(row.get("type")) != "Episode" {
            continue;
        }
        let Ok(start) = DateTime::parse_from_rfc3339(media_string(row.get("startedAt"))) else {
            continue;
        };
        let start_utc = start.with_timezone(&Utc);
        let puid = media_string(row.get("userId"));
        let sid = media_string(row.get("seriesId"));
        if puid.is_empty() || sid.is_empty() {
            continue;
        }
        let gap_exceeded = last_end.is_some_and(|prev| start_utc - prev > Duration::minutes(45));
        if puid != cur_uid || sid != cur_series || gap_exceeded {
            flush_run(&mut runs, &cur_series, &cur_user, count, seconds);
            puid.clone_into(&mut cur_uid);
            sid.clone_into(&mut cur_series);
            media_string(row.get("username")).clone_into(&mut cur_user);
            count = 0;
            seconds = 0.0;
            runs.entry(cur_series.clone())
                .or_insert_with(|| BingeRunStats {
                    title: media_string(row.get("seriesTitle")).to_owned(),
                    runs: 0,
                    episodes: 0,
                    max: 0,
                    seconds: 0.0,
                    users: HashMap::new(),
                });
        }
        count += 1;
        seconds += d;
        #[allow(clippy::cast_possible_truncation)]
        {
            last_end = Some(start_utc + Duration::seconds(d as i64));
        }
    }
    flush_run(&mut runs, &cur_series, &cur_user, count, seconds);

    let mut binge_entries: Vec<(String, BingeRunStats)> =
        runs.into_iter().filter(|(_, s)| s.runs > 0).collect();
    binge_entries.sort_by_key(|entry| std::cmp::Reverse(entry.1.runs));

    let mut total_runs = 0_usize;
    let binge_list: Vec<Value> = binge_entries
        .into_iter()
        .map(|(sid, s)| {
            total_runs += s.runs;
            let mut top_user = String::new();
            let mut best = 0_usize;
            for (uname, n) in &s.users {
                if *n > best || (*n == best && uname < &top_user) {
                    uname.clone_into(&mut top_user);
                    best = *n;
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let avg_ep = (s.episodes as f64) / (s.runs as f64);
            json!({
                "seriesId": sid,
                "seriesTitle": s.title,
                "totalBingeSessions": s.runs,
                "avgEpisodesPerSession": avg_ep,
                "maxEpisodesInSingleRun": s.max,
                "topBingerUsername": top_user,
                "totalHoursBunged": s.seconds / 3600.0,
            })
        })
        .collect();

    let total_hours = total_seconds / 3600.0;
    let mut top_genres = rank_taste_scores(genre_hours, total_seconds);
    let mut top_artists = rank_taste_scores(artists, total_seconds);

    let mut demand_suggestions = Vec::new();
    let mut suggestions = Vec::new();
    for g in top_genres.iter().take(2) {
        let demand = json!({
            "kind": "genre",
            "name": g["name"],
            "hours": g["hours"],
            "percentage": g["percentage"],
            "plays": g["plays"],
        });
        suggestions.push(acquisition_suggestion(&demand, total_hours));
        demand_suggestions.push(demand);
    }
    if let Some(a) = top_artists.first() {
        let demand = json!({
            "kind": "artist",
            "name": a["name"],
            "hours": a["hours"],
            "plays": a["plays"],
        });
        suggestions.push(acquisition_suggestion(&demand, total_hours));
        demand_suggestions.push(demand);
    }
    top_genres.truncate(8);
    top_artists.truncate(6);

    (
        json!({
            "allBingedSeries": binge_list,
            "totalBingeSessionsMonth": total_runs,
        }),
        json!({
            "topGenres": top_genres,
            "topArtists": top_artists,
            "acquisitionSuggestions": suggestions,
            "demandSuggestions": demand_suggestions,
            "totalAnalyzedHours": total_hours,
        }),
    )
}

fn rank_taste_scores(scores: HashMap<String, (f64, f64)>, total_seconds: f64) -> Vec<Value> {
    let mut entries: Vec<(String, f64, f64)> = scores
        .into_iter()
        .map(|(name, (secs, plays))| (name, secs, plays))
        .collect();
    entries.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    entries
        .into_iter()
        .map(|(name, secs, plays)| {
            let pct = if total_seconds > 0.0 {
                secs / total_seconds * 100.0
            } else {
                0.0
            };
            json!({
                "name": name,
                "seconds": secs,
                "plays": plays,
                "hours": secs / 3600.0,
                "percentage": pct,
            })
        })
        .collect()
}

fn acquisition_suggestion(demand: &Value, total_hours: f64) -> Value {
    let mut map = demand.as_object().cloned().unwrap_or_default();
    let hours = media_number(demand.get("hours"));
    let plays = media_number(demand.get("plays"));
    let name = media_string(demand.get("name"));
    let share = if total_hours > 0.0 {
        (hours / total_hours * 100.0).round().min(100.0)
    } else {
        0.0
    };
    let (category, title) = if media_string(demand.get("kind")) == "artist" {
        ("Artiste", format!("Compléter la collection de {name}"))
    } else {
        ("Genre", format!("Enrichir la collection {name}"))
    };
    map.insert(
        "scoreKind".to_owned(),
        Value::String("watch_share".to_owned()),
    );
    map.insert("category".to_owned(), Value::String(category.to_owned()));
    map.insert("title".to_owned(), Value::String(title));
    map.insert(
        "reason".to_owned(),
        Value::String(format!("{hours:.1}h sur {plays} lectures.")),
    );
    map.insert(
        "badge".to_owned(),
        Value::String("Demande mesurée".to_owned()),
    );
    map.insert("scorePercent".to_owned(), float_to_value(share));
    Value::Object(map)
}
