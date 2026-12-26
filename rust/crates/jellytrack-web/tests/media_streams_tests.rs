//! Integration tests for `routes/media_streams` covering media catalog, detail,
//! collections, popular, artist, analysis, search, streams, telemetry, commands,
//! remote sessions, and Jellyfin image proxy endpoints.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::routing::{get, post};
use chrono::{Duration, Utc};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::{Database, TestDatabase, format_utc};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::routes::analytics_history::catalogue_deep_stats;
use jellytrack_web::routes::media_streams::router as media_streams_router;
use jellytrack_web::state::AppState;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

const TEST_SECRET: &str = "super-secret-key-for-media-streams-integration-tests-123456";

async fn spawn_mock_jellyfin(app: Router) -> (String, tokio::task::JoinHandle<()>) {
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

async fn setup_app() -> (
    TestDatabase,
    AppState,
    Router,
    (String, String),
    (String, String),
) {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let env = Arc::new(|key: &str| match key {
        "JELLYTRACK_SECRET" => Some(TEST_SECRET.to_owned()),
        "ALLOW_MISSING_ORIGIN_FOR_MUTATIONS" => Some("true".to_owned()),
        _ => None,
    });
    let auth = Arc::new(AuthManager::with_env(test_db.db().clone(), env));
    let plugin = Arc::new(PluginHandler::new(test_db.db().clone()).unwrap());
    let state = AppState::with_components(
        test_db.db().clone(),
        Config::default(),
        Arc::clone(&auth),
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );
    let app = media_streams_router(state.clone()).with_state(state.clone());

    let admin = mint_session(&auth, "admin", "super_admin", "local-admin").await;
    let user = mint_session(&auth, "alice", "user", "jellyfin").await;
    (test_db, state, app, admin, user)
}

async fn mint_session(
    auth: &AuthManager,
    username: &str,
    role: &str,
    source: &str,
) -> (String, String) {
    let principal = Principal {
        username: username.to_owned(),
        role: role.to_owned(),
        auth_method: source.to_owned(),
        ..Principal::default()
    };
    let (set_cookie, csrf, _id) = auth
        .create_session_identity(principal, false, None, "127.0.0.1:1234", false)
        .await
        .unwrap();
    let cookie_pair = set_cookie.split(';').next().unwrap().to_owned();
    (cookie_pair, csrf)
}

async fn send_req(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    csrf_token_val: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(COOKIE, c);
    }
    if let Some(token) = csrf_token_val {
        builder = builder.header("x-csrf-token", token);
    }
    let req = if let Some(json_body) = body {
        builder
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(json_body.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 16 << 20)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn get_json(app: &Router, uri: &str, cookie: &str) -> (StatusCode, Value) {
    let (status, _, bytes) = send_req(app, Method::GET, uri, Some(cookie), None, None).await;
    let val = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, val)
}

#[tokio::test]
async fn enforces_auth_and_admin_protection() {
    let (_db, _state, app, _admin, (user_cookie, user_csrf)) = setup_app().await;

    let (status, _, _) = send_req(&app, Method::GET, "/api/media", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    for admin_uri in [
        "/api/media/analysis",
        "/api/streams",
        "/api/streams/telemetry?playbackId=p1",
    ] {
        let (status, _, _) =
            send_req(&app, Method::GET, admin_uri, Some(&user_cookie), None, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "expected 403 on {admin_uri}");
    }

    for post_uri in ["/api/jellyfin/kill-stream", "/api/jellyfin/send-message"] {
        let (status, _, _) = send_req(
            &app,
            Method::POST,
            post_uri,
            Some(&user_cookie),
            Some(&user_csrf),
            Some(json!({"sessionId": "s1", "text": "hi"})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "expected 403 on {post_uri}");
    }
}

#[tokio::test]
async fn media_list_detail_collections_popular_artist_analysis_and_search() {
    let (test_db, state, app, (admin, _admin_csrf), _user) = setup_app().await;
    let pool = sqlite_pool(&test_db);

    let mock_jf = Router::new().route(
        "/Items/jf-movie",
        get(|| async {
            r#"{"Overview":"A dream heist","ProductionYear":2010,"ImageTags":{"Logo":"lg1"},"BackdropImageTags":["bd1"],"People":[{"Id":"p1","Name":"Nolan","Role":"Director","Type":"Director","PrimaryImageTag":"img1"}],"MediaSources":[{"Id":"src1","Name":"4K","Container":"mkv","Size":10000,"MediaStreams":[{"Type":"Video","Codec":"hevc"},{"Type":"Audio","Codec":"dts"}]}],"IntroStartPositionMs":5000}"#
        }),
    );
    let (jf_url, jf_handle) = spawn_mock_jellyfin(mock_jf).await;

    let now = Utc::now();
    let t1 = format_utc(now - Duration::minutes(90));
    let t2 = format_utc(now - Duration::minutes(65));
    let t3 = format_utc(now - Duration::minutes(40));

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s1','js1','Primary',?,'key1',TRUE),('s2','js2','Backup','http://127.0.0.1:9999','key2',TRUE)"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();

    for sql in [
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","genres","directors","actors","studios","resolution","durationMs","size","dateAdded","providerIds") VALUES
            ('m-movie','s1','jf-movie','Inception','Movie','Films','["Sci-Fi","Drama"]','["Christopher Nolan"]','["Leonardo DiCaprio"]','["Warner"]','1080p',8880000,5000000,'2026-01-01T00:00:00Z','{"Tmdb":"27205"}'),
            ('m-movie-copy','s2','jf-movie-s2','Inception','Movie','Films','["Sci-Fi"]','["Christopher Nolan"]','[]','["Warner"]','4K',8880000,9000000,'2026-01-02T00:00:00Z','{"Tmdb":"27205"}'),
            ('m-series','s1','jf-series','Dark','Series','Séries','["Sci-Fi"]','["Baran bo Odar"]','["Louis Hofmann"]','["Netflix"]','',NULL,NULL,'2026-01-03T00:00:00Z','{}'),
            ('m-ep','s1','jf-ep','Secrets','Episode','Séries','["Sci-Fi"]','[]','[]','[]','1080p',3000000,1500000,'2026-01-03T01:00:00Z','{}'),
            ('m-album','s1','jf-album','Discovery','MusicAlbum','Musiques','["Electronic"]','[]','[]','[]','',NULL,NULL,'2026-01-04T00:00:00Z','{}'),
            ('m-track','s1','jf-track','One More Time','Audio','Musiques','["Electronic"]','[]','[]','[]','',320000,8000000,'2026-01-04T01:00:00Z','{}')"#,
        r#"UPDATE "Media" SET "parentId"='m-series' WHERE "id"='m-ep'"#,
        r#"UPDATE "Media" SET "parentId"='m-album',"artist"='Daft Punk' WHERE "id"='m-track'"#,
        r#"UPDATE "Media" SET "artist"='Daft Punk' WHERE "id"='m-album'"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    for (pid, mid, started, dur) in [
        ("p1", "m-movie", t1.as_str(), 7200_i64),
        ("p2", "m-ep", t1.as_str(), 1200_i64),
        ("p3", "m-ep", t2.as_str(), 1200_i64),
        ("p4", "m-ep", t3.as_str(), 1200_i64),
        ("p5", "m-track", t3.as_str(), 300_i64),
    ] {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","eventSource","durationWatched","startedAt","audioLanguage","audioCodec","pauseCount","seekCount","speedChangeCount","maxPlaybackRate") VALUES(?,'s1','u1',?,'DirectPlay','playback',?,?,'fra','dts',1,1,1,1.5)"#,
        )
        .bind(pid)
        .bind(mid)
        .bind(dur)
        .bind(started)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata") VALUES('e1','s1','p1','seek',60000,'{"fromMs":60000,"toMs":120000}'),('e2','s1','p1','speed_change',120000,'{"toRate":1.5}')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    // 1. Server options
    let (st, opts) = get_json(&app, "/api/media/server-options?servers=s1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(opts["servers"].as_array().unwrap().len(), 2);
    assert_eq!(opts["selectedServers"], json!(["s1"]));

    // 2. Media list with filters
    let (st, list) = get_json(
        &app,
        "/api/media?parents=true&servers=s1&genre=Drama&resolution=1080p&q=Warner",
        &admin,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], "m-movie");
    assert_eq!(list["showLibraryMediaBadges"], true);

    let (st, malformed_scopes) = get_json(&app, "/api/media?libraryScopes=not-json", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(malformed_scopes["total"], 0);

    // 3. Media detail + live metadata + availableServers cross-server provider match
    let (st, detail) = get_json(&app, "/api/media/m-movie?servers=s1&metadata=true", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["totalPlays"], 1);
    assert_eq!(detail["overview"], "A dream heist");
    assert_eq!(detail["year"], 2010);
    assert_eq!(detail["metadataSource"], "jellyfin");
    assert_eq!(detail["availableServers"].as_array().unwrap().len(), 2);
    assert_eq!(detail["behavior"]["ranges"].as_array().unwrap().len(), 1);
    assert_eq!(detail["behavior"]["speeds"].as_array().unwrap().len(), 1);
    assert_eq!(detail["telemetryTotal"], 2);

    let (st, header_meta) = get_json(&app, "/api/media-metadata/m-movie?part=header", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(header_meta["id"], "m-movie");

    let (st, missing) = get_json(&app, "/api/media/does-not-exist", &admin).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert!(missing.get("error").is_some());

    // 4. Collections (NFD normalization of "Séries" -> "tvshows", music tracks counted)
    let (st, collections) = get_json(&app, "/api/media/collections?servers=s1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    let cols = collections["collections"].as_array().unwrap();
    assert_eq!(cols.len(), 3);
    assert!(
        cols.iter()
            .any(|c| c["key"] == "tvshows" && c["name"] == "Séries")
    );
    assert!(
        cols.iter()
            .any(|c| c["key"] == "music" && c["trackCount"] == 1.0)
    );

    // 5. Popular
    let (st, popular) = get_json(&app, "/api/media/popular?servers=s1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(popular["movies"][0]["id"], "m-movie");
    assert_eq!(popular["series"][0]["id"], "m-series");
    assert_ne!(popular["directors"].as_array().unwrap().len(), 0);

    // 6. Artist
    let (st, artist) = get_json(&app, "/api/media/artist/Daft%20Punk?servers=s1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(artist["albums"].as_array().unwrap().len(), 1);
    assert_eq!(artist["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(artist["stats"]["tracks"], 1);

    // 7. Analysis (admin) including binge detection (3 consecutive episodes within 45 min)
    let (st, analysis) = get_json(&app, "/api/media/analysis?servers=s1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(analysis["totalMedia"], 3);
    assert_eq!(analysis["binge"]["totalBingeSessionsMonth"], 1);
    assert_eq!(
        analysis["binge"]["allBingedSeries"][0]["seriesId"],
        "m-series"
    );

    // 8. Search
    let (st, empty_search) = get_json(&app, "/api/search?q=a", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(empty_search["media"].as_array().unwrap().len(), 0);

    let (st, search_res) = get_json(&app, "/api/search?q=Incep", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_ne!(search_res["media"].as_array().unwrap().len(), 0);

    // 9. catalogue_deep_stats counts titles, not playbacks
    let resp = catalogue_deep_stats(
        &state,
        &HeaderMap::new(),
        &HashMap::from([("servers".to_owned(), "s1".to_owned())]),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let deep: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(deep["topDirectors"][0]["count"], 1);

    jf_handle.abort();
}

#[tokio::test]
async fn streams_telemetry_commands_and_remote_sessions() {
    let (test_db, _state, app, (admin, admin_csrf), _user) = setup_app().await;
    let pool = sqlite_pool(&test_db);

    let stopped = Arc::new(AtomicBool::new(false));
    let messaged = Arc::new(AtomicBool::new(false));
    let stopped_clone = Arc::clone(&stopped);
    let messaged_clone = Arc::clone(&messaged);

    let mock_jf = Router::new()
        .route(
            "/Sessions/sess-jf-1/Playing/Stop",
            post(move || {
                let flag = Arc::clone(&stopped_clone);
                async move {
                    flag.store(true, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .route(
            "/Sessions/sess-jf-1/Message",
            post(move || {
                let flag = Arc::clone(&messaged_clone);
                async move {
                    flag.store(true, Ordering::SeqCst);
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .route(
            "/Sessions",
            get(|| async {
                r#"[{"Id":"sess-jf-1","UserId":"ju1","UserName":"Alice","Client":"Web","DeviceName":"Firefox"}]"#
            }),
        );
    let (jf_url, jf_handle) = spawn_mock_jellyfin(mock_jf).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s1','js1','Main',?,'api-key',TRUE)"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();
    for sql in [
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES('m1','s1','jmid-100','Dune','Movie',9000000)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","eventSource","durationWatched","startedAt") VALUES('pb1','s1','u1','m1','Transcode','playback',600,'2026-01-01T10:00:00Z')"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('te1','s1','pb1','pause',300000)"#,
        r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","bitrate","positionTicks","startedAt","lastPingAt") VALUES('as1','s1','sess-jf-1','u1','m1','pb1','Transcode','Web','Chrome',8000000,45000000000,'2026-01-01T10:00:00Z','2026-01-01T10:05:00Z')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    // 1. Live streams
    let (st, streams) = get_json(&app, "/api/streams", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(streams["count"], 1);
    assert_eq!(streams["bandwidthKnown"], true);
    assert_eq!(streams["totalBandwidthMbps"], 8.0);
    assert_eq!(streams["streams"][0]["isPaused"], true);
    assert_eq!(streams["streams"][0]["progressPercent"], 50);

    // 2. Streams telemetry (by mediaId, by playbackId, and missing params -> 400)
    let (st, telem) = get_json(
        &app,
        "/api/streams/telemetry?mediaId=jmid-100&serverId=s1",
        &admin,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        telem["sessions"][0]["telemetryEvents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let (st, pb_telem) = get_json(&app, "/api/streams/telemetry?playbackId=pb1", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pb_telem["events"].as_array().unwrap().len(), 1);

    let (st, _) = get_json(&app, "/api/streams/telemetry", &admin).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. Remote Jellyfin sessions
    let (st, remote) = get_json(&app, "/api/jellyfin/sessions", &admin).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(remote["items"].as_array().unwrap().len(), 1);
    assert_eq!(remote["items"][0]["Id"], "sess-jf-1");

    // 4. Send message & kill stream
    let (st, _, _) = send_req(
        &app,
        Method::POST,
        "/api/jellyfin/send-message",
        Some(&admin),
        Some(&admin_csrf),
        Some(json!({"sessionId": "sess-jf-1", "text": "Maintenance soon"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(messaged.load(Ordering::SeqCst));

    let (st, _, _) = send_req(
        &app,
        Method::POST,
        "/api/jellyfin/kill-stream",
        Some(&admin),
        Some(&admin_csrf),
        Some(json!({"sessionId": "sess-jf-1", "serverId": "s1"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(stopped.load(Ordering::SeqCst));

    let remaining: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "ActiveStream""#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);

    let audits: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action" IN ('stream.message_sent','stream.stopped')"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(audits, 2);

    jf_handle.abort();
}

#[tokio::test]
async fn jellyfin_image_and_user_image_proxy_safety_and_fallbacks() {
    let (test_db, _state, app, (admin, _admin_csrf), (user, _user_csrf)) = setup_app().await;
    let pool = sqlite_pool(&test_db);

    let png_bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    let png_clone = png_bytes.clone();
    let mock_jf = Router::new()
        .route(
            "/Items/item-ok/Images/Primary",
            get(move || {
                let body = png_clone.clone();
                async move { ([(CONTENT_TYPE, "image/png")], body) }
            }),
        )
        .route(
            "/Items/item-html/Images/Primary",
            get(|| async { ([(CONTENT_TYPE, "text/html")], "<html>nope</html>") }),
        )
        .route(
            "/Users/u1/Images/Primary",
            get(|| async { ([(CONTENT_TYPE, "image/png")], vec![0x89, 0x50, 0x4E, 0x47]) }),
        );
    let (jf_url, jf_handle) = spawn_mock_jellyfin(mock_jf).await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s1','js1','Main',?,'api-key',TRUE)"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();

    // Valid PNG proxied with strict security headers.
    let (st, headers, body) = send_req(
        &app,
        Method::GET,
        "/api/jellyfin/image?serverId=s1&mediaId=item-ok",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(headers.get("cache-control").unwrap(), "private, no-store");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(body, png_bytes);

    // Non-image HTML response rejected -> falls back to SVG poster (or 404 with fallback=none).
    let (st, headers, body) = send_req(
        &app,
        Method::GET,
        "/api/jellyfin/image?serverId=s1&mediaId=item-html",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "image/svg+xml");
    assert!(String::from_utf8_lossy(&body).contains("<svg"));

    let (st, _, _) = send_req(
        &app,
        Method::GET,
        "/api/jellyfin/image?serverId=s1&mediaId=missing&fallback=none",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Admin can proxy user avatar; non-admin without matching identity gets 404.
    let (st, headers, _) = send_req(
        &app,
        Method::GET,
        "/api/jellyfin/user-image?serverId=s1&userId=u1",
        Some(&admin),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "image/png");

    let (st, _, _) = send_req(
        &app,
        Method::GET,
        "/api/jellyfin/user-image?serverId=s1&userId=u1",
        Some(&user),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    jf_handle.abort();
}
