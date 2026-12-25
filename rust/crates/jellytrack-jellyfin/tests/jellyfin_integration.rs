//! Integration tests for `jellytrack-jellyfin` mirroring Go's `internal/media`
//! and `internal/jellyfin` test suites against loopback Axum servers and SQLite.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use jellytrack_core::DatabaseDriver;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_jellyfin::{
    Client, JellyfinError, SyncTarget, authenticate, library_name_sql, sync_all_servers, sync_one,
};
use tokio::net::TcpListener;
use tokio::sync::Notify;

async fn spawn_mock_server(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), handle)
}

fn sqlite_pool(db: &Database) -> &sqlx::SqlitePool {
    match db {
        Database::Sqlite(pool) => pool,
        Database::Postgres(_) => panic!("expected sqlite test database"),
    }
}

async fn media_available(pool: &sqlx::SqlitePool, id: &str) -> i32 {
    sqlx::query_scalar(r#"SELECT "isAvailable" FROM "Media" WHERE "id"=?"#)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn library_name_traverses_nested_and_uuid_parents_with_server_isolation() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    for query in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","parentId") VALUES('root','a','00112233-4455-6677-8899-aabbccddeeff','Root','Series','Séries',NULL),('folder','a','jf','Folder','Folder',NULL,'00112233445566778899AABBCCDDEEFF'),('season','a','js','Season','Season',NULL,'jf'),('episode','a','je','Episode','Episode','Unknown','js'),('foreign','b','00112233445566778899aabbccddeeff','Foreign','Series','Autre',NULL),('cycle-a','a','jca','Cycle','Folder',NULL,'jcb'),('cycle-b','a','jcb','Cycle','Folder',NULL,'jca')"#,
    ] {
        sqlx::query(query).execute(pool).await.unwrap();
    }

    let sql = format!(
        r#"SELECT {} FROM "Media" m WHERE m."id"=?"#,
        library_name_sql("m", DatabaseDriver::Sqlite)
    );
    for (id, want) in [
        ("episode", "Séries"),
        ("folder", "Séries"),
        ("cycle-a", "Unknown"),
    ] {
        let got: String = sqlx::query_scalar(&sql)
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(got, want, "media id={id}");
    }
}

#[tokio::test]
async fn authenticate_by_name_and_client_endpoints() {
    let app = Router::new()
        .route(
            "/Users/AuthenticateByName",
            post(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                assert!(
                    auth.starts_with(r#"MediaBrowser Client="JellyTrack""#),
                    "unexpected authorization header: {auth}"
                );
                r#"{"User":{"Id":"u1","Name":"Mael","Policy":{"IsAdministrator":true}},"AccessToken":"ignored","ServerId":"srv"}"#
            }),
        )
        .route("/Users", get(|| async { StatusCode::NOT_FOUND }))
        .route(
            "/Users/Query",
            get(|| async { r#"{"Items":[{"Id":"u2","Name":"Bob"}]}"# }),
        )
        .route(
            "/Users/u1",
            get(|| async { r#"{"Id":"u1","Name":"Mael","Policy":{"IsAdministrator":true}}"# }),
        )
        .route(
            "/Items/m1/Images/Primary",
            get(|| async { ([("content-type", "image/png")], vec![0x89, 0x50, 0x4E, 0x47]) }),
        );

    let (base_url, handle) = spawn_mock_server(app).await;
    let user = authenticate(&base_url, "Mael", "secret").await.unwrap();
    assert_eq!(user.id, "u1");
    assert_eq!(user.name, "Mael");
    assert!(user.policy.is_administrator);

    let client = Client::new(&base_url, "api-key").unwrap();
    let users = client.users().await.unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].name, "Bob");

    let auth_user = client.authentication_user("u1").await.unwrap();
    assert!(auth_user.policy.is_administrator);

    let (img_bytes, content_type) = client
        .fetch_image("/Items/m1/Images/Primary")
        .await
        .unwrap();
    assert_eq!(img_bytes, vec![0x89, 0x50, 0x4E, 0x47]);
    assert_eq!(content_type.as_deref(), Some("image/png"));

    handle.abort();
}

#[tokio::test]
async fn authenticate_returns_invalid_credentials_on_401() {
    let app = Router::new().route(
        "/Users/AuthenticateByName",
        post(|| async { StatusCode::UNAUTHORIZED }),
    );
    let (base_url, handle) = spawn_mock_server(app).await;
    let err = authenticate(&base_url, "Mael", "wrong").await.unwrap_err();
    assert!(matches!(err, JellyfinError::InvalidCredentials));
    handle.abort();
}

#[tokio::test]
async fn multi_server_slow_target_does_not_block_healthy_sync() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let blocked = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let synced = Arc::new(Notify::new());

    let blocked_clone = Arc::clone(&blocked);
    let release_clone = Arc::clone(&release);
    let slow_app = Router::new().fallback(move || {
        let blocked = Arc::clone(&blocked_clone);
        let release = Arc::clone(&release_clone);
        async move {
            blocked.notify_one();
            release.notified().await;
            StatusCode::SERVICE_UNAVAILABLE
        }
    });

    let synced_clone = Arc::clone(&synced);
    let healthy_app = Router::new()
        .route(
            "/System/Info",
            get(|| async { r#"{"Id":"good","ServerName":"Healthy"}"# }),
        )
        .route("/Users", get(|| async { "[]" }))
        .route("/Library/VirtualFolders", get(|| async { "[]" }))
        .route(
            "/Items",
            get(move || {
                let synced = Arc::clone(&synced_clone);
                async move {
                    synced.notify_one();
                    r#"{"Items":[]}"#
                }
            }),
        );

    let (slow_url, slow_handle) = spawn_mock_server(slow_app).await;
    let (healthy_url, healthy_handle) = spawn_mock_server(healthy_app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('slow','slow','Slow',?,'key'),('good','good','Healthy',?,'key')"#,
    )
    .bind(&slow_url)
    .bind(&healthy_url)
    .execute(pool)
    .await
    .unwrap();

    let db_clone = test_db.db().clone();
    let sync_task = tokio::spawn(async move { sync_all_servers(&db_clone, false).await });

    blocked.notified().await;
    tokio::time::timeout(Duration::from_secs(3), synced.notified())
        .await
        .expect("healthy server waited for slow target");
    release.notify_one();

    let err = sync_task.await.unwrap();
    assert!(err.is_err(), "partial failure must be surfaced");

    let health_sync: String =
        sqlx::query_scalar(r#"SELECT "sync" FROM "SystemHealthState" WHERE "id"='global'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    let health_json: serde_json::Value = serde_json::from_str(&health_sync).unwrap();
    assert_eq!(health_json["status"], "partial");

    slow_handle.abort();
    healthy_handle.abort();
}

#[tokio::test]
async fn multi_server_refuses_changed_remote_identity_with_existing_data() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let app = Router::new().route(
        "/System/Info",
        get(|| async { r#"{"Id":"other-server","ServerName":"Different"}"# }),
    );
    let (url, handle) = spawn_mock_server(app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','original','Original',?)"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','a','m','Original','Movie')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let target = SyncTarget {
        server_id: "a".to_owned(),
        jellyfin_id: "original".to_owned(),
        name: "Original".to_owned(),
        base_url: url,
        api_key: "key".to_owned(),
    };
    assert!(sync_one(&test_db, &target, false).await.is_err());

    let identity: String =
        sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"='a'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(identity, "original");
    handle.abort();
}

#[tokio::test]
async fn sync_resolves_configured_server_without_changing_internal_id() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let app = Router::new()
        .route(
            "/System/Info",
            get(|| async { r#"{"Id":"canonical-id","ServerName":"Actual server"}"# }),
        )
        .route(
            "/Users",
            get(|| async { r#"[{"Id":"user","Name":"Alice"}]"# }),
        )
        .route("/Library/VirtualFolders", get(|| async { "[]" }))
        .route("/Items", get(|| async { r#"{"Items":[]}"# }));
    let (url, handle) = spawn_mock_server(app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('configured-id','provisional-id','Configured',?)"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();

    for (idx, jf_id) in ["provisional-id", "canonical-id"].into_iter().enumerate() {
        let target = SyncTarget {
            server_id: "configured-id".to_owned(),
            jellyfin_id: jf_id.to_owned(),
            name: "Configured".to_owned(),
            base_url: url.clone(),
            api_key: "secret".to_owned(),
        };
        let res = sync_one(&test_db, &target, false).await.unwrap();
        assert_eq!(res.users, 1);
        if idx == 0 {
            sqlx::query(
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('existing-media','configured-id','media','Existing','Movie')"#,
            )
            .execute(pool)
            .await
            .unwrap();
        }
    }

    let (id, jf): (String, String) =
        sqlx::query_as(r#"SELECT "id","jellyfinServerId" FROM "Server""#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(id, "configured-id");
    assert_eq!(jf, "canonical-id");

    let count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "Media" WHERE "serverId"='configured-id' AND "id"='existing-media'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    handle.abort();
}

#[tokio::test]
async fn sync_same_server_uuid_formatting_preserves_existing_data() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let compact = "edd627c376f2402bb03cd2e31e574198";
    let dashed = "edd627c3-76f2-402b-b03c-d2e31e574198";
    let app = Router::new()
        .route(
            "/System/Info",
            get(move || async move { format!(r#"{{"Id":"{compact}","ServerName":"Same"}}"#) }),
        )
        .route("/Users", get(|| async { "[]" }))
        .route("/Library/VirtualFolders", get(|| async { "[]" }))
        .route(
            "/Items",
            get(|| async { r#"{"Items":[],"TotalRecordCount":0}"# }),
        );
    let (url, handle) = spawn_mock_server(app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s',?,'S',?)"#,
    )
    .bind(dashed)
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','M','Movie')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let target = SyncTarget {
        server_id: "s".to_owned(),
        jellyfin_id: dashed.to_owned(),
        name: "S".to_owned(),
        base_url: url,
        api_key: "key".to_owned(),
    };
    sync_one(&test_db, &target, false).await.unwrap();

    let identity: String =
        sqlx::query_scalar(r#"SELECT "jellyfinServerId" FROM "Server" WHERE "id"='s'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(identity, dashed);
    handle.abort();
}

#[tokio::test]
async fn full_sync_replacement_and_removal_preserve_history() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let payload = Arc::new(tokio::sync::Mutex::new(
        r#"{"Items":[{"Id":"new","Name":"John Wick","Type":"Movie","ProviderIds":{"Tmdb":"245891"}}]}"#
            .to_owned(),
    ));
    let fail = Arc::new(AtomicBool::new(false));

    let payload_clone = Arc::clone(&payload);
    let fail_clone = Arc::clone(&fail);
    let app = Router::new()
        .route("/System/Info", get(|| async { r#"{"Id":"js"}"# }))
        .route("/Users", get(|| async { "[]" }))
        .route(
            "/Library/VirtualFolders",
            get(|| async { r#"[{"ItemId":"films","Name":"Films","CollectionType":"movies"}]"# }),
        )
        .route(
            "/Items",
            get(move || {
                let payload = Arc::clone(&payload_clone);
                let fail = Arc::clone(&fail_clone);
                async move {
                    if fail.load(Ordering::SeqCst) {
                        return (StatusCode::INTERNAL_SERVER_ERROR, "unavailable".to_owned());
                    }
                    (StatusCode::OK, payload.lock().await.clone())
                }
            }),
        );
    let (url, handle) = spawn_mock_server(app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S',?)"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();
    for query in [
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","providerIds") VALUES('old','s','old','John Wick','Movie','{"Tmdb":"245891"}'),('duplicate','s','new','John Wick','Movie','{"Tmdb":"245891"}'),('gone','s','gone','Gone','Movie','{}')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod") VALUES('p-old','s','old','DirectPlay'),('p-new','s','duplicate','DirectPlay'),('p-gone','s','gone','DirectPlay')"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('event','s','p-new','seek',10)"#,
    ] {
        sqlx::query(query).execute(pool).await.unwrap();
    }

    let target = SyncTarget {
        server_id: "s".to_owned(),
        jellyfin_id: "js".to_owned(),
        name: "S".to_owned(),
        base_url: url,
        api_key: "key".to_owned(),
    };

    // Recent sync must not archive unseen items.
    sync_one(&test_db, &target, true).await.unwrap();
    assert_eq!(media_available(pool, "gone").await, 1);

    // Failed full sync must not archive items.
    fail.store(true, Ordering::SeqCst);
    assert!(sync_one(&test_db, &target, false).await.is_err());
    assert_eq!(media_available(pool, "gone").await, 1);

    // Authoritative full sync merges duplicate, preserves history, archives gone item.
    fail.store(false, Ordering::SeqCst);
    sync_one(&test_db, &target, false).await.unwrap();

    let (remote_id, library): (String, String) =
        sqlx::query_as(r#"SELECT "jellyfinMediaId","libraryName" FROM "Media" WHERE "id"='old'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(remote_id, "new");
    assert_eq!(library, "Films");

    let histories: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "mediaId"='old'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    let events: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "TelemetryEvent""#)
        .fetch_one(pool)
        .await
        .unwrap();
    let duplicates: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "Media" WHERE "id"='duplicate'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((histories, events, duplicates), (2, 1, 0));
    assert_eq!(media_available(pool, "gone").await, 0);

    // Returning item in a subsequent recent sync restores isAvailable = 1.
    *payload.lock().await = r#"{"Items":[{"Id":"gone","Name":"Gone","Type":"Movie"}]}"#.to_owned();
    sync_one(&test_db, &target, true).await.unwrap();
    assert_eq!(media_available(pool, "gone").await, 1);

    handle.abort();
}

#[tokio::test]
async fn sync_recognizes_legacy_host_alias_without_changing_history_or_plugin_scope() {
    const INTERNAL_ID: &str = "edd627c3-76f2-402b-b03c-d2e31e574198";
    const SYSTEM_ID: &str = "1866d4f56378459384d54b130423a9e8";

    for alias in ["srv:jellyfin_8096", "master"] {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let pool = sqlite_pool(&test_db);

        let app = Router::new()
            .route(
                "/System/Info",
                get(|| async { format!(r#"{{"Id":"{SYSTEM_ID}","ServerName":"Jellyfin"}}"#) }),
            )
            .route("/Users", get(|| async { r#"[{"Id":"user","Name":"User"}]"# }))
            .route(
                "/Library/VirtualFolders",
                get(|| async { r#"[{"ItemId":"films","Name":"Films","CollectionType":"movies"}]"# }),
            )
            .route(
                "/Items",
                get(|| async {
                    r#"{"Items":[{"Id":"movie","Name":"Film","Type":"Movie","ParentId":"films"}],"TotalRecordCount":1}"#
                }),
            );
        let (url, handle) = spawn_mock_server(app).await;

        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES(?,?,'Jellyfin',?,'key')"#,
        )
        .bind(INTERNAL_ID)
        .bind(alias)
        .bind(&url)
        .execute(pool)
        .await
        .unwrap();
        for query in [
            format!(
                r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','{INTERNAL_ID}','user','User')"#
            ),
            format!(
                r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('m','{INTERNAL_ID}','movie','Film','Movie','Films')"#
            ),
            format!(
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod") VALUES('p','{INTERNAL_ID}','u','m',120,'DirectPlay')"#
            ),
        ] {
            sqlx::query(&query).execute(pool).await.unwrap();
        }

        let target = SyncTarget {
            server_id: INTERNAL_ID.to_owned(),
            jellyfin_id: alias.to_owned(),
            name: "Jellyfin".to_owned(),
            base_url: url,
            api_key: "key".to_owned(),
        };
        for recent in [true, false] {
            let res = sync_one(&test_db, &target, recent).await.unwrap();
            assert_eq!((res.users, res.media), (1, 1));
        }

        let (id, stored): (String, String) =
            sqlx::query_as(r#"SELECT "id","jellyfinServerId" FROM "Server""#)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(id, INTERNAL_ID);
        assert_eq!(stored, alias);

        for table in ["Server", "User", "Media", "PlaybackHistory"] {
            let count: i64 = sqlx::query_scalar(&format!(r#"SELECT COUNT(*) FROM "{table}""#))
                .fetch_one(pool)
                .await
                .unwrap();
            assert_eq!(count, 1, "duplicate rows in {table} for alias {alias}");
        }
        handle.abort();
    }
}

#[tokio::test]
async fn legacy_sync_rejects_changed_url_or_conflicting_server() {
    for conflict in [false, true] {
        let test_db = TestDatabase::sqlite_memory().await.unwrap();
        let pool = sqlite_pool(&test_db);

        let app = Router::new().route(
            "/System/Info",
            get(|| async { r#"{"Id":"1866d4f56378459384d54b130423a9e8"}"# }),
        );
        let (url, handle) = spawn_mock_server(app).await;

        let configured = if conflict {
            url.clone()
        } else {
            format!("{url}/different")
        };

        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','srv:jellyfin_8096','S',?)"#,
        )
        .bind(&configured)
        .execute(pool)
        .await
        .unwrap();
        if conflict {
            sqlx::query(
                r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('other','1866d4f5-6378-4593-84d5-4b130423a9e8','Other',?)"#,
            )
            .bind(&url)
            .execute(pool)
            .await
            .unwrap();
        }
        sqlx::query(
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','movie','Film','Movie')"#,
        )
        .execute(pool)
        .await
        .unwrap();

        let target = SyncTarget {
            server_id: "s".to_owned(),
            jellyfin_id: "srv:jellyfin_8096".to_owned(),
            name: "S".to_owned(),
            base_url: url,
            api_key: "key".to_owned(),
        };
        assert!(sync_one(&test_db, &target, false).await.is_err());

        let (id, stored_url): (String, String) =
            sqlx::query_as(r#"SELECT "jellyfinServerId","url" FROM "Server" WHERE "id"='s'"#)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(id, "srv:jellyfin_8096");
        assert_eq!(stored_url, configured);
        handle.abort();
    }
}

#[tokio::test]
async fn sync_assigns_actual_library_to_nested_media_without_loaded_parents() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = sqlite_pool(&test_db);

    let app = Router::new()
        .route("/System/Info", get(|| async { r#"{"Id":"js"}"# }))
        .route("/Users", get(|| async { "[]" }))
        .route(
            "/Library/VirtualFolders",
            get(|| async {
                r#"[{"ItemId":"tv","Name":"Mes séries","CollectionType":"tvshows"},{"ItemId":"music","Name":"Mes musiques","CollectionType":"music"}]"#
            }),
        )
        .route(
            "/Items",
            get(|Query(params): Query<HashMap<String, String>>| async move {
                match params.get("ParentId").map(String::as_str) {
                    Some("tv") => {
                        r#"{"Items":[{"Id":"episode","Name":"Episode","Type":"Episode","ParentId":"missing-season"}]}"#
                    }
                    Some("music") => {
                        r#"{"Items":[{"Id":"track","Name":"Track","Type":"Audio","ParentId":"missing-album"}]}"#
                    }
                    other => panic!("unexpected unscoped catalogue query: {other:?}"),
                }
            }),
        );
    let (url, handle) = spawn_mock_server(app).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S',?)"#,
    )
    .bind(&url)
    .execute(pool)
    .await
    .unwrap();

    let target = SyncTarget {
        server_id: "s".to_owned(),
        jellyfin_id: "js".to_owned(),
        name: "S".to_owned(),
        base_url: url,
        api_key: "key".to_owned(),
    };
    for recent in [true, false] {
        let res = sync_one(&test_db, &target, recent).await.unwrap();
        assert_eq!(res.media, 2);
    }

    for (id, want) in [("episode", "Mes séries"), ("track", "Mes musiques")] {
        let got: String = sqlx::query_scalar(
            r#"SELECT "libraryName" FROM "Media" WHERE "serverId"='s' AND "jellyfinMediaId"=?"#,
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(got, want);
    }
    handle.abort();
}
