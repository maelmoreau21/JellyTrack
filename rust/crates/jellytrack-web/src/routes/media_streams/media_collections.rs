//! Library collection summaries (`GET /api/media/collections`).
//!
//! Mirrors Go's `recoveredMediaCollections`.

use std::collections::HashMap;

use axum::Extension;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use jellytrack_auth::Principal;
use serde_json::{Map, Value, json};

use crate::responses::{json_error, json_response, query_map, server_error};
use crate::routes::media_streams::media_base::{RECOVERED_ITEM_SELECT, recovered_media_base};
use crate::routes::media_streams::sql_rows::{
    SqlArg, float_to_value, historical_library_key, media_number, media_string, query_json_rows,
};
use crate::state::AppState;

type JsonMap = Map<String, Value>;

/// `GET /api/media/collections`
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
        return server_error("Impossible de charger les collections.");
    };

    let mut groups: Vec<JsonMap> = Vec::new();
    let mut group_idx: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let key = historical_library_key(media_string(row.get("name")));
        let idx = *group_idx.entry(key).or_insert_with_key(|key| {
            groups.push(new_group(key, &row));
            groups.len() - 1
        });
        add_type_row(&mut groups[idx], row);
    }

    if query.get("part").map(String::as_str) != Some("overview")
        && let Err(err_resp) =
            attach_collection_rankings(&state.db, &base, &args, &group_idx, &mut groups).await
    {
        return err_resp;
    }
    for group in &mut groups {
        finish_group(group);
    }

    // `0.0 +` because an empty float sum is `-0.0`.
    let total = |field: &str| {
        0.0 + groups
            .iter()
            .map(|g| media_number(g.get(field)))
            .sum::<f64>()
    };
    let totals = json!({
        "items": total("totalItems"),
        "sizeBytes": total("sizeBytes"),
        "durationMs": total("durationMs"),
    });
    groups.retain(|group| !is_empty_default_library(group));

    json_response(
        StatusCode::OK,
        &json!({ "collections": groups, "totals": totals }),
    )
}

fn field(row: &JsonMap, name: &str) -> Value {
    row.get(name).cloned().unwrap_or(Value::Null)
}

fn add_number(map: &mut JsonMap, name: &str, amount: f64) {
    let next = media_number(map.get(name)) + amount;
    map.insert(name.to_owned(), float_to_value(next));
}

fn new_group(key: &str, row: &JsonMap) -> JsonMap {
    Map::from_iter([
        ("key".to_owned(), json!(key)),
        ("name".to_owned(), field(row, "name")),
        ("serverId".to_owned(), field(row, "serverId")),
        ("server".to_owned(), field(row, "server")),
        ("collectionType".to_owned(), field(row, "collectionType")),
        ("scopes".to_owned(), json!([])),
        ("types".to_owned(), json!([])),
        ("ignoredCounts".to_owned(), json!([])),
        ("totalItems".to_owned(), json!(0.0)),
        ("sizeBytes".to_owned(), json!(0.0)),
        ("durationMs".to_owned(), json!(0.0)),
    ])
}

/// Adds the counts of one media type of one server library to its group.
fn add_type_row(group: &mut JsonMap, row: JsonMap) {
    let name = media_string(row.get("name"));
    let server_id = media_string(row.get("serverId"));
    let kind = media_string(row.get("type")).to_owned();
    let count = media_number(row.get("count"));

    if let Some(scopes) = group.get_mut("scopes").and_then(Value::as_array_mut)
        && !scopes.iter().any(|scope| {
            media_string(scope.get("serverId")) == server_id
                && media_string(scope.get("name")) == name
        })
    {
        scopes.push(json!({
            "serverId": field(&row, "serverId"),
            "server": field(&row, "server"),
            "name": name,
        }));
    }
    if is_ghost_label(media_string(group.get("name"))) && !is_ghost_label(name) {
        group.insert("name".to_owned(), json!(name));
    }
    if let Some(types) = group.get_mut("types").and_then(Value::as_array_mut) {
        let existing = types
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .find(|entry| media_string(entry.get("type")) == kind);
        if let Some(entry) = existing {
            add_number(entry, "count", count);
        } else {
            types.push(json!({ "type": kind, "count": field(&row, "count") }));
        }
    }

    add_number(group, "sizeBytes", media_number(row.get("sizeBytes")));
    if !matches!(kind.as_str(), "Series" | "Season" | "MusicAlbum") {
        add_number(group, "durationMs", media_number(row.get("durationMs")));
    }
    if matches!(kind.as_str(), "Episode" | "Season" | "Audio" | "Track") {
        if let Some(ignored) = group.get_mut("ignoredCounts").and_then(Value::as_array_mut) {
            ignored.push(Value::Object(row));
        }
    } else {
        add_number(group, "totalItems", count);
    }
}

/// Computes the figures shown on a collection card; music is counted in tracks.
fn finish_group(group: &mut JsonMap) {
    let mut tracks = 0.0_f64;
    let mut albums = 0.0_f64;
    if let Some(types) = group.get_mut("types").and_then(Value::as_array_mut) {
        for entry in types.iter() {
            let count = media_number(entry.get("count"));
            match media_string(entry.get("type")) {
                "Audio" | "Track" => tracks += count,
                "MusicAlbum" => albums += count,
                _ => {}
            }
        }
        if tracks > 0.0 {
            let as_tracks = json!({ "type": "MusicAlbum", "count": tracks });
            match types
                .iter_mut()
                .find(|entry| media_string(entry.get("type")) == "MusicAlbum")
            {
                Some(entry) => *entry = as_tracks,
                None => types.push(as_tracks),
            }
        }
    }
    if tracks > 0.0 {
        add_number(group, "totalItems", tracks - albums);
    }
    group.insert("albumCount".to_owned(), float_to_value(albums));
    group.insert("trackCount".to_owned(), float_to_value(tracks));
    let hours = media_number(group.get("durationMs")) / 3_600_000.0;
    group.insert("totalHours".to_owned(), float_to_value(hours));
}

/// Hides the libraries created by default that hold nothing.
fn is_empty_default_library(group: &JsonMap) -> bool {
    matches!(
        media_string(group.get("key")),
        "movies" | "tvshows" | "music" | "books" | "collections"
    ) && media_number(group.get("totalItems")) == 0.0
        && !group.contains_key("topItem")
}

async fn attach_collection_rankings(
    db: &jellytrack_db::Database,
    base: &str,
    args: &[SqlArg],
    group_idx: &HashMap<String, usize>,
    groups: &mut [Map<String, Value>],
) -> Result<(), Response> {
    let top_sql = format!(
        r#"{base}, ranked AS (SELECT m.*,COALESCE(a."plays",0) AS "plays" FROM catalog m LEFT JOIN (SELECT "mediaId",COUNT(*) AS "plays" FROM valid GROUP BY "mediaId") a ON a."mediaId"=m."id" WHERE COALESCE(a."plays",0)>0) SELECT * FROM (SELECT ranked.*,ROW_NUMBER() OVER (PARTITION BY "serverId","libraryName" ORDER BY "plays" DESC,"title" ASC) AS rn FROM ranked) picked WHERE rn=1"#
    );
    let last_sql = format!(
        r#"{base}, ranked AS ({RECOVERED_ITEM_SELECT}WHERE m."type" IN ('Movie','Series','MusicAlbum','Book','AudioBook')) SELECT * FROM (SELECT ranked.*,ROW_NUMBER() OVER (PARTITION BY "serverId","libraryName" ORDER BY "dateAdded" DESC,"id" DESC) AS rn FROM ranked) picked WHERE rn=1"#
    );

    let (top_items, last_items) = tokio::try_join!(
        query_json_rows(db, &top_sql, args),
        query_json_rows(db, &last_sql, args),
    )
    .map_err(|_| {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Impossible de charger les détails des collections.",
        )
    })?;

    for (key, items) in [("topItem", top_items), ("lastAdded", last_items)] {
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
