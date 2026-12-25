#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

//! Integration tests for `jellytrack_web::routes::users`:
//! - `GET /api/users` (admin pagination, meaningful sessions, inactive accounts)
//! - `GET /api/users/{id}` (self/admin resolution, UUID aliases, ambiguous 409,
//!   profile stats/activity30d/charts/history filtering/export/telemetry enrichment)
//! - `GET /api/users/{id}/active-stream` (self/admin, pause telemetry, media subtitle)
//! - `GET /api/wrapped/{id}` and `GET /api/me/wrapped` (explicit linked accounts,
//!   visibility window guard, live Jellyfin revocation)
//! - `GET /api/me/server` and `POST /api/me/server/sync` (server-admin enforcement)
//! - Pure unit tests for `aggregate_profile_sessions`, `mark_profile_reconnections`,
//!   and tie-breaking parity.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::routing::get;
use chrono::{TimeZone as _, Utc};
use chrono_tz::UTC;
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::routes::users::profile::{
    ProfileSession, aggregate_profile_sessions, mark_profile_reconnections,
};
use jellytrack_web::state::AppState;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

async fn make_app() -> (Router, AppState, TestDatabase) {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = Arc::new(|key: &str| match key {
        "JELLYTRACK_SECRET" => Some("0123456789abcdef0123456789abcdef".to_owned()),
        _ => None,
    });
    let auth = Arc::new(AuthManager::with_env(tdb.db().clone(), env));
    let plugin = Arc::new(PluginHandler::new(tdb.db().clone()).unwrap());
    let state = AppState::with_components(
        tdb.db().clone(),
        Config::default(),
        auth,
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );
    let app = build_router(state.clone());
    (app, state, tdb)
}

async fn session_cookie(state: &AppState, principal: Principal) -> (String, String) {
    let (set_cookie, csrf, _) = state
        .auth
        .create_session_identity(principal, false, None, "", false)
        .await
        .unwrap();
    let cookie_pair = set_cookie
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    (cookie_pair, csrf)
}

async fn spawn_mock_jellyfin(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn users_list_historical_meaningful_sessions_and_inactive_accounts() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','Server','http://jf')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username","isActive","lastActive") VALUES('u','s','jfu','Active',1,'2026-10-01T00:00:00Z'),('empty','s','jfe','Empty',0,'2026-10-08T00:00:00Z')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jfm','Film','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","clientName","startedAt","endedAt") VALUES('p1','s','u','m','Transcode',1200,'Zeta','2026-10-01T10:00:00Z','2026-10-01T11:00:00Z'),('p2','s','u','m','Transcode',1200,'Alpha','2026-10-02T10:00:00Z','2026-10-02T11:00:00Z'),('p3','s','u','m','DirectPlay',1200,'Beta','2026-10-03T10:00:00Z','2026-10-03T11:00:00Z'),('zap','s','u','m','DirectPlay',10,'Zeta','2026-10-09T10:00:00Z','2026-10-09T10:00:10Z'),('ezap','s','empty','m','DirectPlay',10,'Zeta','2026-10-08T10:00:00Z','2026-10-08T10:00:10Z')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (admin_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    // Non-admin receives 403
    let (user_cookie, _) = session_cookie(&state, Principal::new("Active", "user")).await;
    let forbid_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbid_resp.status(), StatusCode::FORBIDDEN);

    // Page 1: Active user with meaningful stats
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users?limit=1")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let data = body_json(resp).await;
    assert_eq!(data["total"], 2);
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let u = &items[0];
    assert_eq!(u["totalHours"], 1.0);
    assert_eq!(u["sessionsCount"], 3);
    assert_eq!(u["transcodeRatio"], 67);
    assert_eq!(u["favoriteClient"], "Alpha");
    assert_eq!(u["lastActive"], "2026-10-09T10:00:10Z");

    // Page 2: inactive/no meaningful history account
    let resp2 = app
        .oneshot(
            Request::builder()
                .uri("/api/users?limit=1&offset=1")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let data2 = body_json(resp2).await;
    let items2 = data2["items"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert_eq!(items2[0]["id"], "empty");
    assert!(items2[0]["lastActive"].is_null());
    assert_eq!(items2[0]["favoriteClient"], "Inconnu");
}

#[tokio::test]
async fn my_account_admin_resolves_server_and_uuid_alias() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','j1','One','http://one'),('s2','j2','Two','http://two')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('other','s1','00112233445566778899aabbccddeeff','Alice'),('own','s2','00112233-4455-6677-8899-aabbccddeeff','Alice')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (alice_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "Alice".to_owned(),
            role: "super_admin".to_owned(),
            jellyfin_user_id: "00112233445566778899AABBCCDDEEFF".to_owned(),
            auth_server_id: "s2".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    for alias in ["me", "@me"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/users/{alias}"))
                    .header(header::COOKIE, &alice_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let data = body_json(resp).await;
        assert_eq!(data["id"], "own");
        assert_eq!(data["serverId"], "s2");
    }

    // Unlinked local admin gets 404 on /api/users/me
    let (local_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            jellyfin_user_id: "local-admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;
    let resp_local = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/me")
                .header(header::COOKIE, &local_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_local.status(), StatusCode::NOT_FOUND);

    // Ambiguous UUID lookup across s1 and s2 -> 409
    let resp_ambig = app
        .oneshot(
            Request::builder()
                .uri("/api/users/00112233-4455-6677-8899-aabbccddeeff")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_ambig.status(), StatusCode::CONFLICT);
}

#[test]
fn profile_separates_cards_and_charts_and_uses_cumulative_completion() {
    let sessions = vec![
        ProfileSession {
            media_id: "movie".to_owned(),
            jellyfin_media_id: "film".to_owned(),
            title: "Film".to_owned(),
            kind: "Movie".to_owned(),
            duration: 2400,
            runtime: 6_000_000,
            method: "DirectPlay".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-08T12:00:00Z".to_owned(),
            ended: Some("2026-10-08T13:00:00Z".to_owned()),
            client: Some("Web".to_owned()),
            device: Some("Browser".to_owned()),
            genres: Some(r#"["Action"]"#.to_owned()),
            bitrate: Some(8_000_000),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "movie".to_owned(),
            jellyfin_media_id: "film".to_owned(),
            title: "Film".to_owned(),
            kind: "Movie".to_owned(),
            duration: 2400,
            runtime: 6_000_000,
            method: "DirectStream".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-09T13:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:00Z".to_owned()),
            client: Some("Web".to_owned()),
            genres: Some(r#"["Action"]"#.to_owned()),
            bitrate: Some(4000),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "audio".to_owned(),
            jellyfin_media_id: "track".to_owned(),
            title: "Song".to_owned(),
            kind: "Audio".to_owned(),
            duration: 60,
            runtime: 100_000,
            method: "DirectPlay".to_owned(),
            source: "playback".to_owned(),
            started: "2026-10-09T13:00:00Z".to_owned(),
            ended: Some("2026-10-09T13:01:00Z".to_owned()),
            client: Some("Phone".to_owned()),
            genres: Some(r#"["Pop"]"#.to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "zap".to_owned(),
            kind: "Movie".to_owned(),
            duration: 10,
            runtime: 100_000,
            source: "playback".to_owned(),
            method: "Transcode".to_owned(),
            started: "2026-10-09T14:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:10Z".to_owned()),
            client: Some("TV".to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "unknown".to_owned(),
            duration: 0,
            source: "download".to_owned(),
            method: "Download".to_owned(),
            started: "2026-10-09T14:00:00Z".to_owned(),
            ended: Some("2026-10-09T14:00:00Z".to_owned()),
            ..ProfileSession::default()
        },
    ];

    let now = Utc.with_ymd_and_hms(2026, 10, 9, 18, 0, 0).unwrap();
    let (stats, activity, charts) = aggregate_profile_sessions(&sessions, now, UTC);

    assert_eq!(stats["sessionsCount"], 4);
    assert_eq!(stats["totalHours"], 1.4);
    assert_eq!(stats["averageCompletion"], 47.0);
    assert_eq!(stats["bestStreak"], 2);
    assert_eq!(stats["uniqueMovies"], 1);
    assert_eq!(stats["uniqueAudio"], 1);

    assert_eq!(activity.len(), 30);
    assert_eq!(activity[29]["hours"], 0.7);
    assert_eq!(charts["directPlayRatio"], 40);
    assert_eq!(charts["averageBitrateKbps"], 6000.0);

    let completion = charts["completion"].as_array().unwrap();
    assert_eq!(completion.len(), 2);
    assert_eq!(completion[0]["name"], "completed");
    assert_eq!(completion[0]["value"], 2);
    assert_eq!(completion[1]["name"], "abandoned");

    let (empty, _, empty_charts) = aggregate_profile_sessions(&[], Utc::now(), UTC);
    assert!(empty["lastActive"].is_null());
    assert!(empty["mostWatched"].is_null());
    assert!(empty_charts["averageBitrateKbps"].is_null());
    assert_eq!(empty_charts["hasHistory"], false);
    assert_eq!(empty_charts["completion"].as_array().unwrap().len(), 0);
}

#[test]
fn profile_reconnections_and_favorite_ties_match_go() {
    let mk = |id: &str, user: &str, server: &str, media: &str, started: &str, ended: Value| {
        let mut m = Map::new();
        m.insert("id".to_owned(), Value::String(id.to_owned()));
        m.insert("userId".to_owned(), Value::String(user.to_owned()));
        m.insert("serverId".to_owned(), Value::String(server.to_owned()));
        m.insert("mediaId".to_owned(), Value::String(media.to_owned()));
        m.insert("startedAt".to_owned(), Value::String(started.to_owned()));
        m.insert("endedAt".to_owned(), ended);
        m
    };

    let mut page = vec![
        mk(
            "previous",
            "u",
            "s",
            "m",
            "2026-10-09T09:00:00Z",
            json!("2026-10-09T10:00:00Z"),
        ),
        mk(
            "long-reconnection",
            "u",
            "s",
            "m",
            "2026-10-09T10:00:30Z",
            json!("2026-10-09T11:00:00Z"),
        ),
        mk(
            "outside-window",
            "u",
            "s",
            "m",
            "2026-10-09T11:00:31Z",
            json!("2026-10-09T12:00:00Z"),
        ),
        mk(
            "other-user",
            "other",
            "s",
            "m",
            "2026-10-09T10:00:01Z",
            json!("2026-10-09T10:00:05Z"),
        ),
        mk(
            "missing-end",
            "open",
            "s",
            "m",
            "2026-10-09T10:00:01Z",
            Value::Null,
        ),
        mk(
            "after-missing-end",
            "open",
            "s",
            "m",
            "2026-10-09T10:00:02Z",
            json!("2026-10-09T11:00:00Z"),
        ),
    ];
    mark_profile_reconnections(&mut page);
    for (idx, row) in page.iter().enumerate() {
        assert_eq!(row["isReconnection"], Value::Bool(idx == 1));
    }

    // Predecessor outside visible page is excluded
    mark_profile_reconnections(&mut page[1..2]);
    assert_eq!(page[1]["isReconnection"], Value::Bool(false));

    // Ties preserve historical first-session insertion order
    let tied = vec![
        ProfileSession {
            media_id: "late".to_owned(),
            kind: "Movie".to_owned(),
            client: Some("Zeta".to_owned()),
            device: Some("TV".to_owned()),
            started: "2026-10-09T13:00:00Z".to_owned(),
            duration: 120,
            source: "playback".to_owned(),
            genres: Some(r#"["Zeta"]"#.to_owned()),
            ..ProfileSession::default()
        },
        ProfileSession {
            media_id: "early".to_owned(),
            kind: "Audio".to_owned(),
            client: Some("Alpha".to_owned()),
            device: Some("Phone".to_owned()),
            started: "2026-10-08T00:00:00Z".to_owned(),
            duration: 120,
            source: "playback".to_owned(),
            genres: Some(r#"["Alpha"]"#.to_owned()),
            ..ProfileSession::default()
        },
    ];
    let (stats, _, charts) = aggregate_profile_sessions(&tied, Utc::now(), UTC);
    assert_eq!(stats["favoriteClient"], "Zeta");
    assert_eq!(stats["favoriteDevice"], "TV");
    assert_eq!(stats["favoriteFormat"], "Movie");
    assert_eq!(stats["peakDay"], 5);
    assert_eq!(stats["peakHour"], 13);
    assert_eq!(charts["favoriteClient"], "Zeta");
}

#[tokio::test]
async fn profile_history_filters_export_telemetry_and_identity_scope() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    let jf_url = spawn_mock_jellyfin(Router::new().route(
        "/Users/{id}",
        get(|| async {
            axum::Json(json!({
                "Id": "jf-u1",
                "Name": "Alice",
                "Policy": {"EnableAllFolders": true, "IsDisabled": false}
            }))
        }),
    ))
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key'),('s2','jf2','Two','http://jf2','key')"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();
    for sql in [
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','jf-u1','Alice'),('u2','s2','jf-u2','Alice'),('empty','s1','jf-empty','Empty')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","resolution","durationMs") VALUES('m1','s1','jfm1','Needle film','Movie','1080p',5400000),('m2','s2','jfm2','Private film','Movie','4K',NULL)"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
    for i in 0..55 {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","clientName","deviceName","audioLanguage","subtitleCodec","ipAddress","bitrate") VALUES(?,'s1','u1','m1','DirectPlay',120,'2026-10-09T10:00:00Z','2026-10-09T10:02:00Z','Web','Browser','fra','srt','192.0.2.1',8000000)"#,
        )
        .bind(format!("p{i:02}"))
        .execute(pool)
        .await
        .unwrap();
    }
    for sql in [
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES('private','s2','u2','m2','DirectPlay',7200,'2026-10-09T10:00:00Z','2026-10-09T12:00:00Z')"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata") VALUES('event','s1','p00','pause',1000,'{"reason":"user"}')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (user_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "Alice".to_owned(),
            role: "user".to_owned(),
            jellyfin_user_id: "jf-u1".to_owned(),
            auth_server_id: "s1".to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    for qs in [
        "?page=2",
        "?query=192.0.2&client=web&audio=fra&subtitle=srt&type=Movie,Audio&resolution=1080&playMethod=directplay&dateFrom=2026-10-09&dateTo=2026-10-09&page=2",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/users/jf-u1{qs}"))
                    .header(header::COOKIE, &user_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let data = body_json(resp).await;
        assert_eq!(data["history"]["total"], 55);
        assert_eq!(data["history"]["page"], 2);
        let items = data["history"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 5);
        for item in items {
            assert_eq!(item["serverId"], "s1");
            assert_eq!(item["userId"], "u1");
            assert_eq!(item["bitrate"], 8000.0);
            assert_eq!(item["mediaDurationMs"], 5_400_000);
        }
    }

    // Export includes all 55 rows + telemetry event on p00
    let exp_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-u1?export=true&sort=date_asc")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), StatusCode::OK);
    let exp_data = body_json(exp_resp).await;
    let exp_items = exp_data["history"]["items"].as_array().unwrap();
    assert_eq!(exp_items.len(), 55);
    assert_eq!(exp_items[0]["telemetryEvents"].as_array().unwrap().len(), 1);

    // Cross-server query returns 0 rows
    let priv_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-u1?query=private")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(body_json(priv_resp).await["history"]["total"], 0);

    // Other profiles -> 403
    for other in ["jf-u2", "u2", "jf-empty"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/users/{other}?export=true"))
                    .header(header::COOKIE, &user_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    // Invalid date -> 400
    let bad_date = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/me?dateFrom=not-a-date")
                .header(header::COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_date.status(), StatusCode::BAD_REQUEST);

    // Admin viewing empty profile succeeds
    let (admin_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
    )
    .await;
    let empty_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/users/jf-empty")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(empty_resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn personal_wrapped_uses_explicit_pairs_and_revocation() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    let disabled = Arc::new(AtomicBool::new(false));
    let dis_flag = Arc::clone(&disabled);
    let jf_url = spawn_mock_jellyfin(Router::new().route(
        "/Users/{id}",
        get(move || {
            let d = dis_flag.load(Ordering::SeqCst);
            async move {
                axum::Json(json!({
                    "Id": "same",
                    "Name": "Alice",
                    "Policy": {"EnableAllFolders": true, "IsDisabled": d}
                }))
            }
        }),
    ))
    .await;

    for sql in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','j1','One','http://fixture','key'),('s2','j2','Two','http://fixture','key')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','same','Alice'),('u2','s2','same','Alice'),('unrelated','s2','other','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m1','s1','same-film','Film','Movie'),('m2','s2','same-film','Film','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","startedAt","endedAt","playMethod") VALUES('p1','s1','u1','m1',3600,'2025-01-02T10:00:00Z','2025-01-02T11:00:00Z','DirectPlay'),('p2','s2','u2','m2',1800,'2025-02-02T10:00:00Z','2025-02-02T10:30:00Z','DirectPlay'),('p3','s2','unrelated','m2',9000,'2025-03-02T10:00:00Z','2025-03-02T13:00:00Z','DirectPlay')"#,
        r#"INSERT INTO "GlobalSettings"("id","wrappedVisible","wrappedPeriodEnabled") VALUES('global',TRUE,FALSE)"#,
        r#"INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES('u1','person','2025-01-01'),('u2','person','2025-01-01')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
    sqlx::query(r#"UPDATE "Server" SET "url"=?"#)
        .bind(&jf_url)
        .execute(pool)
        .await
        .unwrap();

    let (alice_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "Alice".to_owned(),
            role: "user".to_owned(),
            auth_server_id: "s1".to_owned(),
            jellyfin_user_id: "same".to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/me/wrapped?year=2025&serverId=forged&servers=all")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("private, no-store")
    );
    let data = body_json(resp).await;
    assert_eq!(data["totalSeconds"], 5400);
    assert_eq!(data["totalPlays"], 2);
    let movies = data["topMovies"].as_array().unwrap();
    assert_eq!(movies.len(), 2);
    assert_ne!(movies[0]["serverId"], movies[1]["serverId"]);
    assert_eq!(data["accounts"].as_array().unwrap().len(), 2);

    // Unlink u2 -> immediately drops to 3600s
    sqlx::query(r#"DELETE FROM "PersonAccount" WHERE "accountId"='u2'"#)
        .execute(pool)
        .await
        .unwrap();
    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/me/wrapped?year=2025")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(body_json(resp2).await["totalSeconds"], 3600);

    // Visibility guard enforced on /api/wrapped/me
    sqlx::query(r#"UPDATE "GlobalSettings" SET "wrappedVisible"=FALSE"#)
        .execute(pool)
        .await
        .unwrap();
    let hidden_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/wrapped/me?year=2025")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hidden_resp.status(), StatusCode::NOT_FOUND);

    // Re-enable visibility, disable Jellyfin account -> both /api/me/wrapped and /api/wrapped/me return 403
    sqlx::query(r#"UPDATE "GlobalSettings" SET "wrappedVisible"=TRUE"#)
        .execute(pool)
        .await
        .unwrap();
    disabled.store(true, Ordering::SeqCst);

    let revoked_me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/me/wrapped?year=2025")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_me.status(), StatusCode::FORBIDDEN);

    let revoked_legacy = app
        .oneshot(
            Request::builder()
                .uri("/api/wrapped/me?year=2025")
                .header(header::COOKIE, &alice_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_legacy.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn user_active_stream_and_own_server_admin_endpoints() {
    let (app, state, tdb) = make_app().await;
    let pool = tdb.as_sqlite().unwrap();

    let jf_url = spawn_mock_jellyfin(
        Router::new()
            .route(
                "/Users/{id}",
                get(|| async {
                    axum::Json(json!({
                        "Id": "srv-admin-jf",
                        "Name": "Boss",
                        "Policy": {
                            "IsAdministrator": true,
                            "EnableAllFolders": true,
                            "IsDisabled": false
                        }
                    }))
                }),
            )
            .route(
                "/System/Info",
                get(|| async {
                    axum::Json(json!({
                        "Id": "jf-s1",
                        "ServerName": "Primary",
                        "Version": "10.10.0"
                    }))
                }),
            )
            .route("/Users", get(|| async { axum::Json(json!([])) }))
            .route(
                "/Library/VirtualFolders",
                get(|| async { axum::Json(json!([])) }),
            )
            .route(
                "/Items",
                get(|| async { axum::Json(json!({"Items": [], "TotalRecordCount": 0})) }),
            ),
    )
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf-s1','Primary',?,'key')"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();
    for sql in [
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','srv-admin-jf','Boss')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","parentId","durationMs") VALUES('series1','s1','jf-ser','My Show','Series',NULL,NULL),('season1','s1','jf-sea','Season 1','Season','jf-ser',NULL),('ep1','s1','jf-ep','Pilot','Episode','jf-sea',100000)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES('pb1','s1','u1','ep1','DirectPlay',50,'2026-10-09T10:00:00Z')"#,
        r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","positionTicks","startedAt") VALUES('as1','s1','sess-1','u1','ep1','pb1','DirectPlay','Web','Chrome',500000000,'2026-10-09T10:00:00Z')"#,
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","createdAt") VALUES('t1','s1','pb1','pause',50000,'2026-10-09T10:01:00Z')"#,
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }

    let (srv_admin_cookie, srv_admin_csrf) = session_cookie(
        &state,
        Principal {
            username: "Boss".to_owned(),
            role: "server_admin".to_owned(),
            auth_server_id: "s1".to_owned(),
            jellyfin_user_id: "srv-admin-jf".to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        },
    )
    .await;

    // GET /api/users/me/active-stream
    let active_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users/me/active-stream")
                .header(header::COOKIE, &srv_admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(active_resp.status(), StatusCode::OK);
    let active_json = body_json(active_resp).await;
    assert_eq!(active_json["stream"]["sessionId"], "sess-1");
    assert_eq!(active_json["stream"]["isPaused"], true);
    assert_eq!(active_json["stream"]["progressPercent"], 50.0);
    assert_eq!(active_json["stream"]["mediaSubtitle"], "My Show — Season 1");

    // GET /api/me/server
    let own_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/me/server")
                .header(header::COOKIE, &srv_admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(own_resp.status(), StatusCode::OK);
    let own_json = body_json(own_resp).await;
    assert_eq!(own_json["servers"][0]["id"], "s1");
    assert_eq!(own_json["servers"][0]["users"], 1);
    assert_eq!(own_json["servers"][0]["plays"], 1);

    // POST /api/me/server/sync (with CSRF + Origin)
    let sync_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/me/server/sync")
                .header(header::HOST, "localhost")
                .header(header::ORIGIN, "http://localhost")
                .header(
                    "x-csrf-token",
                    HeaderValue::from_str(&srv_admin_csrf).unwrap(),
                )
                .header(header::COOKIE, &srv_admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sync_resp.status(), StatusCode::OK);

    // Regular user denied on /api/me/server -> 403
    let (reg_cookie, _) = session_cookie(
        &state,
        Principal {
            username: "Boss".to_owned(),
            role: "user".to_owned(),
            auth_server_id: "s1".to_owned(),
            jellyfin_user_id: "srv-admin-jf".to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        },
    )
    .await;
    let denied = app
        .oneshot(
            Request::builder()
                .uri("/api/me/server")
                .header(header::COOKIE, &reg_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}
