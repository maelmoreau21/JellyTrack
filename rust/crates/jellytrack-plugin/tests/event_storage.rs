//! What plugin events store, on SQLite and on PostgreSQL when
//! `JELLYTRACK_TEST_POSTGRES_URL` is set.

#![allow(clippy::unwrap_used)]

use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_plugin::{
    PluginHandler, PluginHandlerConfig, PluginRequest, PluginResponse,
    rotate_global_plugin_key_with_pepper,
};
use serde_json::{Value, json};

const PEPPER: &str = "pepper";

async fn handler_for(db: &Database) -> (PluginHandler, String) {
    let key = rotate_global_plugin_key_with_pepper(db, PEPPER)
        .await
        .unwrap();
    let config = PluginHandlerConfig {
        peppers: vec![PEPPER.to_owned()],
        enforce_key_expiry: Some(true),
        ..PluginHandlerConfig::default()
    };
    (PluginHandler::with_config(db.clone(), config).unwrap(), key)
}

fn event(name: &str) -> Value {
    json!({
        "event": name,
        "eventSchemaVersion": 3,
        "server": { "serverId": "jf", "serverName": "S", "serverUrl": "http://jellyfin:8096" },
        "user": { "jellyfinUserId": "aabbccddeeff00112233445566778899", "username": "Alice" },
        "media": {
            "jellyfinMediaId": "00112233445566778899aabbccddeeff",
            "title": "Film",
            "type": "Movie",
            "durationMs": 600_000,
            "size": 1_000_000,
            "genres": ["SF"],
            "dateAdded": "2026-02-01T08:00:00Z"
        },
        "session": { "sessionId": "session", "clientName": "Web", "deviceName": "Browser" },
        "positionTicks": 100_000_000_i64
    })
}

async fn send(handler: &PluginHandler, key: &str, payload: &Value) -> PluginResponse {
    handler
        .handle_request(PluginRequest {
            x_api_key: Some(key.to_owned()),
            body: serde_json::to_vec(payload).unwrap(),
            ..PluginRequest::default()
        })
        .await
}

async fn count(db: &Database, sql: &'static str) -> i64 {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap(),
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await.unwrap(),
    }
}

async fn assert_every_event_is_stored(db: &Database) {
    let (handler, key) = handler_for(db).await;
    let mut pause = event("PlaybackStateChanged");
    pause["changeType"] = json!("pause");
    pause["metadata"] = json!({ "reason": "user" });
    let mut heartbeat = event("Heartbeat");
    heartbeat["users"] = json!([{ "id": "aabbccddeeff00112233445566778899", "name": "Alice" }]);
    let mut library = event("LibraryChanged");
    library["items"] =
        json!([{ "id": "00112233445566778899aabbccddeeff", "name": "Film", "type": "Movie" }]);

    for payload in [
        event("PlaybackStart"),
        event("PlaybackProgress"),
        pause,
        event("PlaybackStop"),
        // Resumes the playback that has just been stopped.
        event("PlaybackStart"),
        event("SessionEnded"),
        event("MediaDownloaded"),
        library,
        heartbeat,
    ] {
        let response = send(&handler, &key, &payload).await;
        assert_eq!(
            response.status, 200,
            "{}: {:?}",
            payload["event"], response.body
        );
    }

    assert_eq!(count(db, r#"SELECT COUNT(*) FROM "User""#).await, 1);
    assert_eq!(count(db, r#"SELECT COUNT(*) FROM "Media""#).await, 1);
    assert_eq!(count(db, r#"SELECT COUNT(*) FROM "ActiveStream""#).await, 0);
    // One streamed playback, one download.
    assert_eq!(
        count(
            db,
            r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "endedAt" IS NOT NULL"#
        )
        .await,
        2
    );
    assert_eq!(
        count(db, r#"SELECT COUNT(*) FROM "SystemHealthEvent""#).await,
        1
    );
}

#[tokio::test]
async fn every_event_type_is_stored_on_both_databases() {
    let sqlite = TestDatabase::sqlite_memory().await.unwrap();
    assert_every_event_is_stored(&sqlite).await;
    if let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    {
        assert_every_event_is_stored(&postgres).await;
    }
}

#[tokio::test]
async fn sqlite_playback_dates_are_comparable_with_rfc3339_bounds() {
    let db = TestDatabase::sqlite_memory().await.unwrap();
    let (handler, key) = handler_for(&db).await;
    let mut pause = event("PlaybackStateChanged");
    pause["changeType"] = json!("pause");
    for payload in [event("PlaybackStart"), pause] {
        assert_eq!(send(&handler, &key, &payload).await.status, 200);
        let (started, stream_started, ping): (String, String, String) = sqlx::query_as(
            r#"SELECT p."startedAt",a."startedAt",a."lastPingAt" FROM "PlaybackHistory" p JOIN "ActiveStream" a ON a."playbackId"=p."id""#,
        )
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        for stored in [started, stream_started, ping] {
            assert_eq!(stored.as_bytes()[10], b'T', "{stored}");
            assert!(stored.ends_with('Z'), "{stored}");
        }
    }
}

#[tokio::test]
async fn events_of_unsupported_providers_are_refused() {
    let db = TestDatabase::sqlite_memory().await.unwrap();
    let (handler, key) = handler_for(&db).await;
    for provider in ["emby", "plex", "unknown"] {
        let mut payload = event("PlaybackStart");
        payload["server"]["provider"] = json!(provider);
        assert_eq!(send(&handler, &key, &payload).await.status, 400);
    }
    assert_eq!(count(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 0);

    let mut jellyfin = event("PlaybackStart");
    jellyfin["server"]["provider"] = json!("jellyfin");
    assert_eq!(send(&handler, &key, &jellyfin).await.status, 200);
}
