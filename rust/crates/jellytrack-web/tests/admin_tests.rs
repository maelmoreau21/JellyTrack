//! Integration tests for `jellytrack-web::routes::admin` covering auth/admin
//! guards, health, security, session policy, users admin, cleanup, stale movie
//! deletion, maintenance, predictions, metadata audit, poster rotator, logs,
//! backups, library repair, and unassigned cleanup.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use axum::http::{Method, Request, StatusCode};
use axum::routing::{delete as axum_delete, post as axum_post};
use chrono::{Duration as ChronoDuration, Utc};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::{TestDatabase, format_utc};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

const TEST_SESSION_SECRET: &str = "0123456789abcdef0123456789abcdef-admin-test-secret";

struct TestHarness {
    test_db: TestDatabase,
    auth: Arc<AuthManager>,
    app: Router,
    admin_cookie: String,
    admin_csrf: String,
    user_cookie: String,
}

#[allow(clippy::unwrap_used)]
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

#[allow(clippy::unwrap_used)]
async fn setup_harness() -> TestHarness {
    let test_db = TestDatabase::sqlite_temp().await.unwrap();

    let auth = Arc::new(AuthManager::with_env(
        test_db.db().clone(),
        Arc::new(|key| match key {
            "JELLYTRACK_SECRET" => Some(TEST_SESSION_SECRET.to_owned()),
            _ => None,
        }),
    ));
    let (admin_cookie, admin_csrf) =
        mint_session(&auth, "admin", "super_admin", "local-admin").await;
    let (user_cookie, _) = mint_session(&auth, "viewer", "user", "jellyfin").await;

    let plugin = Arc::new(PluginHandler::new(test_db.db().clone()).unwrap());
    let state = AppState::with_components(
        test_db.db().clone(),
        Config::default(),
        Arc::clone(&auth),
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );
    let app = build_router(state);

    TestHarness {
        test_db,
        auth,
        app,
        admin_cookie,
        admin_csrf,
        user_cookie,
    }
}

#[allow(clippy::unwrap_used)]
async fn send_admin_json(
    harness: &TestHarness,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(HOST, "localhost:3000")
        .header(ORIGIN, "http://localhost:3000")
        .header(COOKIE, &harness.admin_cookie)
        .header("x-csrf-token", &harness.admin_csrf);

    let req_body = match body {
        Some(v) => {
            builder = builder.header(CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };

    let resp = harness
        .app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 << 20).await.unwrap();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
async fn admin_routes_enforce_authentication_and_admin_role() {
    let h = setup_harness().await;

    for uri in [
        "/api/admin/health",
        "/api/admin/security/overview",
        "/api/backup/export",
        "/api/logs/system",
        "/api/predictions",
    ] {
        // Unauthenticated -> 401
        let req = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        let resp = h.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "uri={uri}");

        // Standard non-admin user -> 403
        let req_user = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header(COOKIE, &h.user_cookie)
            .body(Body::empty())
            .unwrap();
        let resp_user = h.app.clone().oneshot(req_user).await.unwrap();
        assert_eq!(resp_user.status(), StatusCode::FORBIDDEN, "uri={uri}");
    }

    h.test_db.close().await.unwrap();
}

#[tokio::test]
async fn health_plugin_health_and_server_compare_contracts() {
    let h = setup_harness().await;
    let pool = h.test_db.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","isActive") VALUES('s1','jf-1','Alpha','http://127.0.0.1:8096',1),('s2','jf-2','Beta','http://127.0.0.1:8097',1)"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let (status, health) = send_admin_json(&h, Method::GET, "/api/admin/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["database"], "healthy");
    assert_eq!(health["driver"], "sqlite");
    assert_eq!(health["isValkeyEnabled"], false);
    assert_eq!(health["anomalyTimeline"].as_array().unwrap().len(), 14);
    assert_eq!(health["servers"].as_array().unwrap().len(), 2);

    let (status, phealth) =
        send_admin_json(&h, Method::GET, "/api/admin/plugin/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(phealth["healthy"], false);
    assert!(phealth["telemetrySettings"].is_object());

    // POST /api/admin/plugin/health with test_connection hits the embedded plugin handler.
    let (status, probe) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/plugin/health",
        Some(json!({ "action": "test_connection" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(probe["ok"], true);

    // Multi-server compare with 2 active servers returns ranking and inventory.
    let (status, cmp) = send_admin_json(&h, Method::GET, "/api/admin/server-compare", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cmp["multiServerEnabled"], true);
    assert_eq!(cmp["servers"].as_array().unwrap().len(), 2);
    assert_eq!(cmp["inventory"].as_array().unwrap().len(), 2);

    h.test_db.close().await.unwrap();
}

#[tokio::test]
async fn security_overview_audit_smart_settings_and_session_policy_work() {
    let h = setup_harness().await;
    let pool = h.test_db.as_sqlite().unwrap();

    // Smart settings GET defaults & PATCH validation + merge preservation.
    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds") VALUES('global','{"schedulerIntervals":{"logRetentionDays":14}}')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let (status, smart) =
        send_admin_json(&h, Method::GET, "/api/admin/security/smart-settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(smart["thresholds"]["ipAttemptThreshold"], 50);

    let (bad_status, _) = send_admin_json(
        &h,
        Method::PATCH,
        "/api/admin/security/smart-settings",
        Some(json!({ "thresholds": { "unknownKey": 10 } })),
    )
    .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);

    let (ok_status, updated) = send_admin_json(
        &h,
        Method::PATCH,
        "/api/admin/security/smart-settings",
        Some(json!({ "thresholds": { "ipAttemptThreshold": 75 } })),
    )
    .await;
    assert_eq!(ok_status, StatusCode::OK);
    assert_eq!(updated["thresholds"]["ipAttemptThreshold"], 75);
    assert_eq!(
        updated["thresholds"]["schedulerIntervals"]["logRetentionDays"],
        14
    );

    // Unreadable stored settings are left alone instead of being replaced.
    sqlx::query(r#"UPDATE "GlobalSettings" SET "resolutionThresholds"='{broken'"#)
        .execute(pool)
        .await
        .unwrap();
    let (status, _) = send_admin_json(
        &h,
        Method::PATCH,
        "/api/admin/security/smart-settings",
        Some(json!({ "thresholds": { "ipAttemptThreshold": 60 } })),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let stored: String =
        sqlx::query_scalar(r#"SELECT "resolutionThresholds" FROM "GlobalSettings""#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(stored, "{broken");

    // Session policy update & read.
    let (status, policy) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/auth/session-policy",
        Some(json!({ "rememberThirtyDays": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(policy["rememberSessionsExpireAfterDays"], false);

    // Rollback test matching Go TestSessionRevocationRollsBackWhenPolicyWriteFails:
    sqlx::query(
        r#"CREATE TRIGGER reject_policy_update BEFORE UPDATE ON "GlobalSettings" BEGIN SELECT RAISE(FAIL, 'test write failure'); END"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let (status, _) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/auth/session-policy",
        Some(json!({ "action": "revoke_all" })),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);

    let remaining_sessions: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "AuthSession""#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(remaining_sessions, 2);

    // Security overview & audit log listing.
    let (status, ov) = send_admin_json(&h, Method::GET, "/api/admin/security/overview", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(ov["totalAudit24h"].as_i64().unwrap() >= 1);

    let (status, audit) = send_admin_json(
        &h,
        Method::GET,
        "/api/admin/security/audit?page=1&pageSize=10",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(audit["total"].as_i64().unwrap() >= 1);

    h.test_db.close().await.unwrap();
}

#[tokio::test]
async fn admin_user_duplicates_orphan_sso_merge_and_delete() {
    let h = setup_harness().await;
    let pool = h.test_db.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf-1','Main','http://localhost:8096')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES
           ('u1','s1','jf-u1','Alice'),
           ('u2','s1','jf-u2','Alice'),
           ('u-oidc','s1','oidc-ghost','GhostSSO')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let (status, dups) =
        send_admin_json(&h, Method::GET, "/api/admin/users/duplicates", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dups["count"], 1);

    // POST cleans up orphan OIDC users.
    let (status, cleaned) =
        send_admin_json(&h, Method::POST, "/api/admin/users/duplicates", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleaned["deletedCount"], 1);

    // Merge u2 -> u1.
    let (status, merged) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/users/merge",
        Some(json!({ "sourceUserId": "u2", "targetUserId": "u1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(merged["success"], true);

    // Delete u1 -> 200, deleting missing user -> 404.
    let (status, _) = send_admin_json(&h, Method::DELETE, "/api/admin/users/u1", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_admin_json(&h, Method::DELETE, "/api/admin/users/u1", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    h.test_db.close().await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cleanup_stale_movies_poster_rotator_maintenance_and_predictions() {
    let h = setup_harness().await;
    let pool = h.test_db.as_sqlite().unwrap();

    // Start local mock Jellyfin server for stale movie DELETE and PosterRotator POST.
    let rotate_calls = Arc::new(AtomicUsize::new(0));
    let rotate_calls_clone = Arc::clone(&rotate_calls);
    let delete_calls = Arc::new(AtomicUsize::new(0));
    let delete_calls_clone = Arc::clone(&delete_calls);

    let mock_app = Router::new()
        .route(
            "/PosterRotator/Pools/{id}/RotateNow",
            axum_post(move || {
                let count = rotate_calls_clone.fetch_add(1, Ordering::SeqCst);
                async move {
                    match count {
                        0 => (StatusCode::CREATED, r#"{"message":"rotated"}"#),
                        1 => (StatusCode::NO_CONTENT, ""),
                        _ => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            r#"{"error":"pool empty"}"#,
                        ),
                    }
                }
            }),
        )
        .route(
            "/Items/{id}",
            axum_delete(move || {
                delete_calls_clone.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::NO_CONTENT }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mock_url = format!("http://{addr}");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_app).await;
    });

    let old_date = format_utc(Utc::now() - ChronoDuration::days(800));
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s1','jf-s1','Local',?,'key-1',1)"#,
    )
    .bind(&mock_url)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","size","dateAdded","createdAt") VALUES('m-stale','s1','00112233445566778899aabbccddeeff','Old Movie','Movie',1000000,?,?)"#,
    )
    .bind(&old_date)
    .bind(&old_date)
    .execute(pool)
    .await
    .unwrap();

    // GET /api/admin/cleanup detects ghost & stale recommendation (>730d).
    let (status, cleanup) = send_admin_json(&h, Method::GET, "/api/admin/cleanup", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleanup["ghostMedia"].as_array().unwrap().len(), 1);
    assert_eq!(cleanup["staleMoviesRecommendation"]["count"], 1);

    // Poster rotator: 201 -> 200 poster_rotated, 204 -> 200 poster_rotated, 500 "pool empty" -> 404 pool_missing.
    for (want_status, want_code) in [
        (StatusCode::OK, "poster_rotated"),
        (StatusCode::OK, "poster_rotated"),
        (StatusCode::NOT_FOUND, "pool_missing"),
    ] {
        let (st, resp) = send_admin_json(
            &h,
            Method::POST,
            "/api/media/00112233-4455-6677-8899-AABBCCDDEEFF/poster-rotator/rotate",
            Some(json!({ "serverId": "s1" })),
        )
        .await;
        assert_eq!(st, want_status);
        assert_eq!(resp["code"], want_code);
    }
    assert_eq!(rotate_calls.load(Ordering::SeqCst), 3);

    // Stale movie deletion rejects missing confirmation, then succeeds with DELETE.
    let (st, _) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/cleanup/delete-stale-movies",
        Some(json!({ "mediaIds": ["m-stale"], "confirmation": "NOPE" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, deleted) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/cleanup/delete-stale-movies",
        Some(json!({ "mediaIds": ["m-stale"], "confirmation": "DELETE" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(deleted["deletedCount"], 1);
    assert_eq!(delete_calls.load(Ordering::SeqCst), 1);

    // Predictions, metadata-audit, consolidate-history, integrity-cleanup.
    let (st, pred) = send_admin_json(&h, Method::GET, "/api/predictions", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(pred["trendingMedia"].is_array());
    assert!(pred["peakPredictions"].is_array());

    let (st, audit) = send_admin_json(&h, Method::GET, "/api/metadata-audit", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(audit["issues"].is_object());

    let (st, cons) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/consolidate-history",
        Some(json!({ "mergeWindowMinutes": 60 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cons["success"], true);

    let (st, integ) = send_admin_json(&h, Method::POST, "/api/admin/integrity-cleanup", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(integ["success"], true);

    server_handle.abort();
    h.test_db.close().await.unwrap();
}

#[tokio::test]
async fn backup_export_import_logs_repair_and_unassigned_cleanup_routes() {
    let mut h = setup_harness().await;
    let pool = h.test_db.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf-1','BackupSrv','http://localhost:8096')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","resolution") VALUES('m-unassigned','s1','jf-m1','Mystery','Movie',NULL,NULL)"#,
    )
    .execute(pool)
    .await
    .unwrap();

    // 1. GET /api/backup/export -> ZIP bytes, then POST /api/backup/import restores it.
    let export_req = Request::builder()
        .method(Method::GET)
        .uri("/api/backup/export")
        .header(COOKIE, &h.admin_cookie)
        .body(Body::empty())
        .unwrap();
    let export_resp = h.app.clone().oneshot(export_req).await.unwrap();
    assert_eq!(export_resp.status(), StatusCode::OK);
    assert_eq!(
        export_resp.headers().get(CONTENT_TYPE).unwrap(),
        "application/zip"
    );
    let zip_bytes = to_bytes(export_resp.into_body(), 16 << 20).await.unwrap();
    assert_ne!(zip_bytes.len(), 0);

    let import_req = Request::builder()
        .method(Method::POST)
        .uri("/api/backup/import")
        .header(HOST, "localhost:3000")
        .header(ORIGIN, "http://localhost:3000")
        .header(COOKIE, &h.admin_cookie)
        .header("x-csrf-token", &h.admin_csrf)
        .body(Body::from(zip_bytes))
        .unwrap();
    let import_resp = h.app.clone().oneshot(import_req).await.unwrap();
    assert_eq!(import_resp.status(), StatusCode::OK);
    let import_json: Value =
        serde_json::from_slice(&to_bytes(import_resp.into_body(), 65_536).await.unwrap()).unwrap();
    assert_eq!(import_json["mode"], "zip");

    // Re-mint admin session after full snapshot restore clears AuthSession.
    let (new_cookie, new_csrf) = mint_session(&h.auth, "admin", "super_admin", "local-admin").await;
    h.admin_cookie = new_cookie;
    h.admin_csrf = new_csrf;

    // 2. Auto-backup delete rejects invalid filename.
    let (st, _) = send_admin_json(
        &h,
        Method::POST,
        "/api/backup/auto/delete",
        Some(json!({ "fileName": "../evil.zip" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 3. System logs GET + download traversal rejection (404) + DELETE active rejection (400).
    let (st, logs) = send_admin_json(&h, Method::GET, "/api/logs/system", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(logs["success"], true);

    let (st, _) = send_admin_json(
        &h,
        Method::GET,
        "/api/logs/system/download?file=..%2Fsecret.log",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (st, _) = send_admin_json(
        &h,
        Method::DELETE,
        "/api/logs/system?file=jellytrack.log",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Library repair backup download rejects invalid/traversal names with 404.
    let (st, _) = send_admin_json(
        &h,
        Method::GET,
        "/api/admin/library-repair-backup/not-a-valid-backup.jtb",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // 5. Unassigned cleanup preview returns fingerprint token and rejects stale token with 409.
    let (st, preview) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/cleanup-unassigned-history",
        Some(json!({ "apply": false })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(preview["preview"]["media"], 1);
    assert_ne!(preview["preview"]["token"].as_str().unwrap(), "");

    let (st, _) = send_admin_json(
        &h,
        Method::POST,
        "/api/admin/cleanup-unassigned-history",
        Some(json!({ "apply": true, "token": "wrong-token" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    h.test_db.close().await.unwrap();
}
