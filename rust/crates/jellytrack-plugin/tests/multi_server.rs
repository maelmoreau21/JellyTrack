//! Two servers whose users, media, sessions and event identifiers are all identical,
//! synchronized and fed by the plugin, on SQLite and on PostgreSQL when
//! `JELLYTRACK_TEST_POSTGRES_URL` is set.

#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::routing::get;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_jellyfin::sync_all_servers;
use jellytrack_plugin::{PluginHandler, PluginHandlerConfig, PluginRequest, scoped_key};
use serde_json::{Value, json};
use tokio::net::TcpListener;

const USER: &str = "00112233445566778899aabbccddeeff";
const MEDIA: &str = "aabbccddeeff00112233445566778899";
const KEY_HASH: &str = "test-scoped-key-hash";
const SERVERS: [&str; 2] = ["one", "two"];

async fn jellyfin(id: &'static str) -> String {
    let app = Router::new()
        .route(
            "/System/Info",
            get(move || async move { format!(r#"{{"Id":"{id}","ServerName":"Same name"}}"#) }),
        )
        .route(
            "/Users",
            get(|| async { format!(r#"[{{"Id":"{USER}","Name":"Alice"}}]"#) }),
        )
        .route("/Library/VirtualFolders", get(|| async { "[]" }))
        .route(
            "/Items",
            get(|| async {
                format!(r#"{{"Items":[{{"Id":"{MEDIA}","Name":"Same film","Type":"Movie"}}]}}"#)
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

async fn execute(db: &Database, sql: &str) {
    match db {
        Database::Sqlite(pool) => {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(pool)
                .await
                .unwrap();
        }
        Database::Postgres(pool) => {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
                .execute(pool)
                .await
                .unwrap();
        }
    }
}

async fn text(db: &Database, sql: &str) -> String {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap(),
        Database::Postgres(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .unwrap(),
    }
}

fn event(name: &str, server: Option<&str>) -> Value {
    let mut payload = json!({
        "event": name,
        "eventSchemaVersion": 3,
        "user": { "id": USER, "name": "Alice" },
        "media": { "id": MEDIA, "title": "Same film", "type": "Movie", "durationMs": 600_000 },
        "session": { "sessionId": "session", "clientName": "Web", "deviceName": "Browser" },
        "sourceEventId": "same-event"
    });
    if let Some(server) = server {
        payload["serverId"] = json!(server);
    }
    payload
}

async fn send(handler: &PluginHandler, scope: &str, payload: &Value) -> u16 {
    handler
        .handle_request(PluginRequest {
            x_api_key: Some(scoped_key(KEY_HASH, scope).unwrap()),
            body: serde_json::to_vec(payload).unwrap(),
            ..PluginRequest::default()
        })
        .await
        .status
}

async fn assert_servers_stay_apart(db: &Database) {
    for id in SERVERS {
        let url = jellyfin(id).await;
        execute(
            db,
            &format!(
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('{id}','{id}','Same name','{url}','key')"#
            ),
        )
        .await;
    }
    for _ in 0..2 {
        let synced = sync_all_servers(db, false).await.unwrap();
        assert_eq!((synced.users, synced.media), (2, 2));
    }
    // Rows of earlier versions may hold uppercase compact identifiers.
    execute(
        db,
        &format!(
            r#"UPDATE "User" SET "jellyfinUserId"=UPPER(REPLACE("jellyfinUserId",'-','')) WHERE "serverId"='one';
               UPDATE "Media" SET "jellyfinMediaId"=UPPER(REPLACE("jellyfinMediaId",'-','')) WHERE "serverId"='one';
               INSERT INTO "GlobalSettings"("id","pluginApiKey") VALUES('global','{KEY_HASH}');"#
        ),
    )
    .await;

    let handler = PluginHandler::with_config(db.clone(), PluginHandlerConfig::default()).unwrap();
    for id in SERVERS {
        let start = event("PlaybackStart", Some(id));
        assert_eq!(send(&handler, id, &start).await, 200);
        assert_eq!(send(&handler, id, &start).await, 200);
        let foreign = event("PlaybackStart", Some("wrong"));
        assert_eq!(send(&handler, id, &foreign).await, 403);
    }
    sync_all_servers(db, false).await.unwrap();

    for table in ["Server", "User", "Media", "ActiveStream", "PlaybackHistory"] {
        let count = text(
            db,
            &format!(r#"SELECT CAST(COUNT(*) AS TEXT) FROM "{table}""#),
        )
        .await;
        assert_eq!(count, "2", "{table}");
    }
    let mixed = text(
        db,
        r#"SELECT CAST(COUNT(*) AS TEXT) FROM "PlaybackHistory" p JOIN "User" u ON u."id"=p."userId" JOIN "Media" m ON m."id"=p."mediaId" WHERE p."serverId"<>u."serverId" OR p."serverId"<>m."serverId""#,
    )
    .await;
    assert_eq!(mixed, "0");

    // An event that names no server is never guessed.
    assert_eq!(send(&handler, "one", &event("Heartbeat", None)).await, 400);

    // Stopping one of the two identical sessions leaves the other playing.
    let stop = event("PlaybackStop", Some("one"));
    assert_eq!(send(&handler, "one", &stop).await, 200);
    assert_eq!(
        text(db, r#"SELECT "serverId" FROM "ActiveStream""#).await,
        "two"
    );

    // An unreachable server is reported without hiding the other one's result.
    execute(
        db,
        r#"UPDATE "Server" SET "url"='http://127.0.0.1:1' WHERE "id"='one'"#,
    )
    .await;
    assert!(sync_all_servers(db, false).await.is_err());
    let contact = text(
        db,
        r#"SELECT "status"||' '||CASE WHEN "lastConnectedAt" IS NULL THEN 'never' ELSE 'known' END FROM "ServerConnectionState" WHERE "serverId"='one'"#,
    )
    .await;
    assert_eq!(contact, "offline known");
}

#[tokio::test]
async fn identical_identifiers_on_two_servers_never_mix() {
    let sqlite = TestDatabase::sqlite_memory().await.unwrap();
    assert_servers_stay_apart(&sqlite).await;
    if let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    {
        assert_servers_stay_apart(&postgres).await;
    }
}
