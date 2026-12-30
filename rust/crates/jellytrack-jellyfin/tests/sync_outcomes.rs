//! What a synchronization stores and reports, on SQLite and on PostgreSQL when
//! `JELLYTRACK_TEST_POSTGRES_URL` is set.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::Query;
use axum::routing::get;
use chrono::{DateTime, Utc};
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_jellyfin::{SyncTarget, sync_all_servers, sync_one};
use tokio::net::TcpListener;

async fn spawn_mock_server(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

/// A server with one active and one never-seen user and one library per `libraries` entry.
fn jellyfin(libraries: &'static str, items: fn(&str) -> &'static str) -> Router {
    Router::new()
        .route(
            "/System/Info",
            get(|| async { r#"{"Id":"js","ServerName":"S"}"# }),
        )
        .route(
            "/Users",
            get(|| async {
                r#"[{"Id":"u1","Name":"Alice","LastActivityDate":"2026-03-01T10:00:00Z"},{"Id":"u2","Name":"Bob"}]"#
            }),
        )
        .route("/Library/VirtualFolders", get(move || async move { libraries }))
        .route(
            "/Items",
            get(move |Query(params): Query<HashMap<String, String>>| async move {
                items(params.get("ParentId").map_or("", String::as_str))
            }),
        )
}

const FILMS: &str = r#"[{"ItemId":"films","Name":"Films","CollectionType":"movies"}]"#;

fn dune(_: &str) -> &'static str {
    r#"{"Items":[{"Id":"m1","Name":"Dune","Type":"Movie","DateCreated":"2026-02-01T08:00:00Z","Genres":["SF"]},{"Id":"m2","Name":"Alien","Type":"Movie"}]}"#
}

async fn sync_state(pool: &sqlx::SqlitePool) -> serde_json::Value {
    let raw: String = sqlx::query_scalar(r#"SELECT "sync" FROM "SystemHealthState""#)
        .fetch_one(pool)
        .await
        .unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[tokio::test]
async fn postgres_sync_stores_dates_and_its_own_state() {
    let Some(test_db) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    let Database::Postgres(pool) = test_db.db() else {
        panic!("expected postgres");
    };
    let url = spawn_mock_server(jellyfin(FILMS, dune)).await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','js','S',$1,'key')"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('gone','s','gone','Gone','Movie')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    for _ in 0..2 {
        let result = sync_all_servers(test_db.db(), false).await.unwrap();
        assert_eq!((result.users, result.media), (2, 2));
    }

    let active: Vec<Option<DateTime<Utc>>> =
        sqlx::query_scalar(r#"SELECT "lastActive" FROM "User" ORDER BY "username""#)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        active,
        [Some("2026-03-01T10:00:00Z".parse().unwrap()), None]
    );
    let added: Vec<(String, Option<DateTime<Utc>>, i32)> =
        sqlx::query_as(r#"SELECT "title","dateAdded","isAvailable" FROM "Media" ORDER BY "title""#)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(
        added,
        [
            ("Alien".to_owned(), None, 1),
            (
                "Dune".to_owned(),
                Some("2026-02-01T08:00:00Z".parse().unwrap()),
                1
            ),
            ("Gone".to_owned(), None, 0),
        ]
    );
    let status: String = sqlx::query_scalar(r#"SELECT "sync"->>'status' FROM "SystemHealthState""#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status, "ok");
}

#[tokio::test]
async fn postgres_sync_merges_a_replaced_film_with_its_history() {
    let Some(test_db) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    let Database::Postgres(pool) = test_db.db() else {
        panic!("expected postgres");
    };
    let url = spawn_mock_server(jellyfin(FILMS, |_| {
        r#"{"Items":[{"Id":"new","Name":"John Wick","Type":"Movie","ProviderIds":{"Tmdb":"245891"}}]}"#
    }))
    .await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','js','S',$1,'key')"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();
    for sql in [
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","providerIds") VALUES('old','s','old','John Wick','Movie','{"Tmdb":"245891"}'),('duplicate','s','new','John Wick','Movie','{"Tmdb":"245891"}')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod") VALUES('p-old','s','old','DirectPlay'),('p-new','s','duplicate','DirectPlay')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    sync_all_servers(test_db.db(), false).await.unwrap();

    let media: Vec<(String, String)> =
        sqlx::query_as(r#"SELECT "id","jellyfinMediaId" FROM "Media""#)
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(media, [("old".to_owned(), "new".to_owned())]);
    let kept: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId"='old'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(kept, 2);
}

#[tokio::test]
async fn failed_sync_reports_what_it_already_stored() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();
    // The same item in two libraries stops the synchronization after two media.
    let url = spawn_mock_server(jellyfin(
        r#"[{"ItemId":"a","Name":"A"},{"ItemId":"b","Name":"B"}]"#,
        |library| match library {
            "a" => dune(library),
            _ => r#"{"Items":[{"Id":"m1","Name":"Dune","Type":"Movie"}]}"#,
        },
    ))
    .await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','js','S',?,'key')"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();

    assert!(sync_all_servers(test_db.db(), false).await.is_err());

    let state = sync_state(pool).await;
    assert_eq!(state["status"], "error");
    assert_eq!(state["lastUsers"], 2);
    assert_eq!(state["lastMedia"], 2);
    assert_eq!(state["servers"][0]["users"], 2);
    assert_eq!(state["servers"][0]["media"], 2);
    assert!(state["servers"][0].get("lastSuccessAt").is_none());
}

#[tokio::test]
async fn servers_of_another_provider_are_never_contacted() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let emby_url = spawn_mock_server(Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        async { "{}" }
    }))
    .await;
    let url = spawn_mock_server(jellyfin(FILMS, dune)).await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","provider") VALUES('s','js','S',?,'key','jellyfin'),('e','je','E',?,'key','emby')"#,
    )
    .bind(&url)
    .bind(&emby_url)
    .execute(pool)
    .await
    .unwrap();

    sync_all_servers(test_db.db(), false).await.unwrap();
    let target = SyncTarget {
        server_id: "e".to_owned(),
        jellyfin_id: "je".to_owned(),
        name: "E".to_owned(),
        base_url: emby_url,
        api_key: "top-secret".to_owned(),
    };
    assert!(sync_one(test_db.db(), &target, false).await.is_err());

    assert_eq!(hits.load(Ordering::SeqCst), 0);
    assert!(!format!("{target:?}").contains("top-secret"));
}
