#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

//! Integration tests for the personal endpoints of `jellytrack_web::routes::users`:
//! - `GET /api/users/me` (linked account and server resolution)
//! - `GET /api/users/{id}/active-stream` (self/admin, pause telemetry, media subtitle)
//! - `GET /api/wrapped/{id}` and `GET /api/me/wrapped` (explicit linked accounts,
//!   visibility window guard, live Jellyfin revocation)
//! - `GET /api/me/server` and `POST /api/me/server/sync` (server-admin enforcement)

#[path = "support/users.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::routing::get;
use jellytrack_auth::Principal;
use serde_json::json;
use tower::ServiceExt as _;

use support::{body_json, make_app, session_cookie, spawn_mock_jellyfin};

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
