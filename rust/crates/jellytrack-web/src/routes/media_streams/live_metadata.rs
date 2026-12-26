//! Optional live Jellyfin presentation metadata enrichment for media detail views.
//!
//! Fetches bounded (3-second timeout, 2 MiB max) live metadata from the item's
//! configured server without ever leaking server file paths or API keys.

use std::time::Duration;

use jellytrack_db::{Database, bind_query};
use jellytrack_jellyfin::http::{read_bounded_body, upstream_client};
use serde_json::{Map, Value, json};

use crate::multiserver::server_endpoint;
use crate::routes::media_streams::sql_rows::{media_number, media_string};

const LIVE_METADATA_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_LIVE_METADATA_BYTES: usize = 2 << 20;

/// Enriches `item` in-place with live Jellyfin overview, people, versions, and markers.
pub async fn recovered_live_metadata(db: &Database, item: &mut Map<String, Value>) {
    let server_id = media_string(item.get("serverId"));
    let jf_id = media_string(item.get("jellyfinMediaId"));
    if server_id.is_empty() || jf_id.is_empty() {
        return;
    }

    let sql = bind_query(
        r#"SELECT "url",COALESCE("jellyfinApiKey",'') FROM "Server" WHERE "id"=?"#,
        db.driver(),
    );
    let server_row: Option<(String, String)> = match db {
        Database::Sqlite(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
        Database::Postgres(pool) => sqlx::query_as(sqlx::AssertSqlSafe(&*sql))
            .bind(server_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten(),
    };
    let Some((server_url, api_key)) = server_row else {
        return;
    };
    if api_key.is_empty() {
        return;
    }
    let Some(mut endpoint) = server_endpoint(&server_url, &["Items", jf_id]) else {
        return;
    };
    endpoint.set_query(Some("Fields=Overview,ProductionYear,IndexNumber,ParentIndexNumber,People,ImageTags,MediaSources,IntroStartPositionMs,IntroStartPositionTicks,IntroEndPositionMs,IntroEndPositionTicks,CreditsPositionMs,CreditsPositionTicks"));

    let Ok(client) = upstream_client(&endpoint) else {
        return;
    };
    let Ok(resp) = client
        .get(endpoint)
        .timeout(LIVE_METADATA_TIMEOUT)
        .header("X-MediaBrowser-Token", &api_key)
        .send()
        .await
    else {
        return;
    };
    if resp.status() != reqwest::StatusCode::OK {
        return;
    }
    let Ok(bytes) = read_bounded_body(resp, MAX_LIVE_METADATA_BYTES).await else {
        return;
    };
    let Ok(raw) = serde_json::from_slice::<Map<String, Value>>(&bytes) else {
        return;
    };

    apply_live_metadata_fields(item, &raw);
}

fn apply_live_metadata_fields(item: &mut Map<String, Value>, raw: &Map<String, Value>) {
    item.insert(
        "overview".to_owned(),
        Value::String(media_string(raw.get("Overview")).to_owned()),
    );
    if let Some(year) = raw.get("ProductionYear") {
        item.insert("year".to_owned(), year.clone());
    }
    if let Some(tags) = raw.get("ImageTags").and_then(Value::as_object) {
        item.insert(
            "hasLogo".to_owned(),
            Value::Bool(!media_string(tags.get("Logo")).is_empty()),
        );
    }
    if let Some(backdrops) = raw.get("BackdropImageTags").and_then(Value::as_array) {
        item.insert("hasBackdrop".to_owned(), Value::Bool(!backdrops.is_empty()));
    }
    if media_string(item.get("type")) == "Episode" {
        let ep = raw.get("IndexNumber").and_then(Value::as_i64).unwrap_or(0);
        let season = raw
            .get("ParentIndexNumber")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if ep > 0 {
            let code = if season > 0 {
                format!("S{season:02}E{ep:02}")
            } else {
                format!("E{ep:02}")
            };
            item.insert("episodeCode".to_owned(), Value::String(code));
        }
    }

    item.insert("people".to_owned(), people_json(raw));
    item.insert("versions".to_owned(), versions_json(raw));
    item.insert("markers".to_owned(), markers_json(raw));
    item.insert(
        "metadataAvailable".to_owned(),
        json!({
            "peoplePortraits": true,
            "peopleRoles": true,
            "versions": true,
            "backdrop": true,
            "logo": true,
        }),
    );
    item.insert(
        "metadataSource".to_owned(),
        Value::String("jellyfin".to_owned()),
    );
}

fn objects<'a>(
    raw: &'a Map<String, Value>,
    key: &str,
) -> impl Iterator<Item = &'a Map<String, Value>> {
    raw.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

fn people_json(raw: &Map<String, Value>) -> Value {
    objects(raw, "People")
        .filter(|person| !media_string(person.get("Name")).is_empty())
        .take(24)
        .map(|person| {
            json!({
                "id": media_string(person.get("Id")),
                "name": media_string(person.get("Name")),
                "role": media_string(person.get("Role")),
                "type": media_string(person.get("Type")),
                "hasImage": !media_string(person.get("PrimaryImageTag")).is_empty(),
            })
        })
        .collect()
}

/// Lists the media versions without their server file paths.
fn versions_json(raw: &Map<String, Value>) -> Value {
    objects(raw, "MediaSources")
        .take(50)
        .map(|source| {
            let mut version = Map::new();
            for (key, field) in [("id", "Id"), ("name", "Name"), ("container", "Container")] {
                version.insert(key.to_owned(), json!(media_string(source.get(field))));
            }
            version.insert(
                "size".to_owned(),
                source.get("Size").cloned().unwrap_or(Value::Null),
            );
            for (key, kind) in [("audio", "Audio"), ("video", "Video")] {
                if let Some(stream) = objects(source, "MediaStreams")
                    .find(|stream| media_string(stream.get("Type")) == kind)
                {
                    version.insert(key.to_owned(), json!(media_string(stream.get("Codec"))));
                }
            }
            Value::Object(version)
        })
        .collect()
}

fn markers_json(raw: &Map<String, Value>) -> Value {
    [
        ("markerIntroStart", "IntroStartPosition"),
        ("markerIntroEnd", "IntroEndPosition"),
        ("markerCreditsStart", "CreditsPosition"),
    ]
    .into_iter()
    .filter_map(|(key, field)| {
        let mut position = media_number(raw.get(&format!("{field}Ms")));
        if position <= 0.0 {
            position = media_number(raw.get(&format!("{field}Ticks"))) / 10_000.0;
        }
        (position > 0.0).then(|| json!({ "key": key, "positionMs": position }))
    })
    .collect()
}
