//! Events exactly as the C# plugin 2.1 serializes them.

use super::*;

const EVENTS: &str = include_str!("../fixtures/plugin_2_1_events.json");

async fn send_fixture(handler: &PluginHandler, key: &str) {
    let events: Vec<Value> = serde_json::from_str(EVENTS).unwrap();
    let names: std::collections::BTreeSet<&str> = events
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 7, "{names:?}");
    for event in &events {
        let response = send(handler, key, event).await;
        assert_eq!(response.status, 200, "{event}: {:?}", response.body);
    }
}

#[tokio::test]
async fn real_plugin_events_make_one_resumed_playback() {
    let (db, handler, _, hash) = test_env().await;
    let key = scoped_key(&hash, "contract-jellyfin").unwrap();
    send_fixture(&handler, &key).await;

    let counters: (i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT COUNT(*),SUM("pauseCount"),SUM("seekCount"),SUM("audioChanges"),SUM("subtitleChanges") FROM "PlaybackHistory""#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(counters, (1, 1, 1, 1, 1));
    for (table, count) in [
        ("ActiveStream", 0),
        ("User", 1),
        ("Media", 1),
        ("Server", 1),
    ] {
        let sql = format!(r#"SELECT COUNT(*) FROM "{table}""#);
        assert_eq!(query_i64(&db, &sql).await, count, "{table}");
    }
}

/// Installations older than the plugin's server identifier are stored as `master`.
#[tokio::test]
async fn real_plugin_events_reach_the_server_stored_under_an_old_alias() {
    let (db, handler, _, hash) = test_env().await;
    let url = spawn(Router::new().route(
        "/System/Info/Public",
        get(|| async { r#"{"Id":"contract-jellyfin"}"# }),
    ))
    .await;
    sqlx::query(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('existing','master','Existing',?)"#)
        .bind(&url)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();
    send_fixture(&handler, &scoped_key(&hash, "master").unwrap()).await;

    assert_eq!(query_i64(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 1);
    for table in ["User", "Media", "PlaybackHistory", "TelemetryEvent"] {
        let sql = format!(r#"SELECT COUNT(*)*1000+SUM("serverId"<>'existing') FROM "{table}""#);
        let packed = query_i64(&db, &sql).await;
        assert!(packed >= 1000 && packed % 1000 == 0, "{table}: {packed}");
    }
}
