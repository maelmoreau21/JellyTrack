//! Popular rankings (`GET /api/media/popular`) and artist detail (`GET /api/media/artist/{name}`).
//!
//! Mirrors Go's `recoveredMediaPopular` and `recoveredMediaArtist`.

use std::cmp::Ordering;
use std::collections::HashMap;

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use serde_json::{Map, Value, json};

use crate::responses::{bounded_int, json_error, json_response, query_map};
use crate::routes::media_streams::media_base::{RECOVERED_ITEM_SELECT, recovered_media_base};
use crate::routes::media_streams::sql_rows::{
    SqlArg, media_number, media_string, media_string_list, query_json_rows,
};
use crate::state::AppState;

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
    let played_sql = format!(
        r#"{base}SELECT source."directors",source."actors",source."studios",SUM(p."plays") AS "plays",SUM(p."watchTimeMs") AS "watchTimeMs" FROM per_media p JOIN catalog m ON m."id"=p."mediaId" JOIN catalog source ON source."id"=CASE WHEN m."type"='Movie' THEN m."id" ELSE (SELECT series."id" FROM family f JOIN catalog series ON series."id"=f."root" WHERE f."member"=m."id" AND series."type"='Series' LIMIT 1) END WHERE m."type" IN ('Movie','Episode') GROUP BY source."id",source."directors",source."actors",source."studios""#
    );

    let Ok((winners, played)) = tokio::try_join!(
        query_json_rows(&state.db, &winners_sql, &args),
        query_json_rows(&state.db, &played_sql, &args),
    ) else {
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
    let mut album_args = Vec::with_capacity(args.len() + 2);
    album_args.extend(args);
    album_args.push(SqlArg::Text(name.clone()));
    album_args.push(SqlArg::Text(name.clone()));

    let album_sql = format!(
        r#"{base}{RECOVERED_ITEM_SELECT}WHERE m."type"='MusicAlbum' AND ({artist_where} OR EXISTS(SELECT 1 FROM family f JOIN catalog t ON t."id"=f."member" WHERE f."root"=m."id" AND LOWER(TRIM(COALESCE(t."artist",'')))=LOWER(TRIM(?)))) ORDER BY COALESCE(a."plays",0) DESC,m."title""#
    );
    let track_where = format!(
        r#"m."type" IN ('Audio','Track') AND ({artist_where} OR EXISTS(SELECT 1 FROM family f JOIN catalog album ON album."id"=f."root" WHERE f."member"=m."id" AND album."type"='MusicAlbum' AND LOWER(TRIM(COALESCE(album."artist",'')))=LOWER(TRIM(?))))"#
    );
    let summary_sql = format!(
        r#"{base}SELECT COUNT(*) AS "tracks",COALESCE(SUM(a."plays"),0) AS "plays",COALESCE(SUM(a."watchTimeMs"),0) AS "watchTimeMs" FROM catalog m LEFT JOIN agg a ON a."root"=m."id" WHERE {track_where}"#
    );

    let Ok((albums, summary_rows)) = tokio::try_join!(
        query_json_rows(&state.db, &album_sql, &album_args),
        query_json_rows(&state.db, &summary_sql, &album_args),
    ) else {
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
