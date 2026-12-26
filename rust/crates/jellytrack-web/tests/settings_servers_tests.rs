#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use axum::http::{Method, Request, StatusCode};
use axum::routing::get;
use chrono::{TimeZone, Utc};
use jellytrack_auth::{AuthManager, SESSION_COOKIE_NAME, csrf_token, sign_session_cookie};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TestDatabase;
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::routes::settings_servers::webhook_discord::monthly_discord_payload;
use jellytrack_web::state::AppState;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

const TEST_SESSION_SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

async fn test_app() -> (TestDatabase, Router, String, String) {
    let db = TestDatabase::sqlite_temp().await.unwrap();

    let auth = Arc::new(AuthManager::with_env(
        db.db().clone(),
        Arc::new(|key| match key {
            "AUTH_SECRET" | "JELLYTRACK_SECRET" => Some(TEST_SESSION_SECRET.to_owned()),
            "ALLOW_MISSING_ORIGIN_FOR_MUTATIONS" => Some("true".to_owned()),
            _ => None,
        }),
    ));
    let plugin = Arc::new(PluginHandler::new(db.db().clone()).unwrap());
    let state = AppState::with_components(
        db.db().clone(),
        Config::default(),
        auth,
        plugin,
        Arc::new(GeoIpResolver::empty()),
    );

    // Create persisted admin and user sessions matching AuthManager's identityVersion>=2 & cookie format.
    let expiry = Utc::now() + chrono::Duration::hours(24);
    let future = expiry.to_rfc3339();
    let admin_identity = r#"{"username":"admin","role":"super_admin","identityVersion":2,"authMethod":"local-admin"}"#;
    let user_identity =
        r#"{"username":"alice","role":"user","identityVersion":2,"authMethod":"jellyfin"}"#;
    sqlx::query(
        r#"INSERT INTO "AuthSession"("id","username","role","expiresAt","identity") VALUES('sess-admin','admin','super_admin',?,?),('sess-user','alice','user',?,?)"#,
    )
    .bind(&future)
    .bind(admin_identity)
    .bind(&future)
    .bind(user_identity)
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let admin_cookie = format!(
        "{SESSION_COOKIE_NAME}={}",
        sign_session_cookie(TEST_SESSION_SECRET, "sess-admin", expiry.timestamp()).unwrap()
    );
    let user_cookie = format!(
        "{SESSION_COOKIE_NAME}={}",
        sign_session_cookie(TEST_SESSION_SECRET, "sess-user", expiry.timestamp()).unwrap()
    );

    (db, build_router(state), admin_cookie, user_cookie)
}

async fn send_req(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method.clone()).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(COOKIE, c);
        if method != Method::GET && method != Method::HEAD && method != Method::OPTIONS {
            let sid = if c.contains("sess-admin") {
                "sess-admin"
            } else {
                "sess-user"
            };
            let csrf = csrf_token(TEST_SESSION_SECRET, sid).unwrap();
            builder = builder.header("x-csrf-token", csrf);
        }
    }
    if body.is_some() {
        builder = builder.header(CONTENT_TYPE, "application/json");
    }
    let req = builder
        .body(Body::from(body.unwrap_or("").to_owned()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let parsed = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

async fn spawn_mock_jellyfin(
    id: &'static str,
    name: &'static str,
    version: &'static str,
) -> String {
    let app = Router::new()
        .route(
            "/System/Info",
            get(move || async move {
                format!(r#"{{"Id":"{id}","ServerName":"{name}","Version":"{version}"}}"#)
            }),
        )
        .route(
            "/Users",
            get(|| async { r#"[{"Id":"u1","Name":"Alice"}]"# }),
        )
        .route("/Library/VirtualFolders", get(|| async { "[]" }))
        .route(
            "/Items",
            get(|| async {
                r#"{"Items":[{"Id":"m1","Name":"Film 1","Type":"Movie"}],"TotalRecordCount":1}"#
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn admin_routes_require_admin_auth() {
    let (_db, app, _admin_cookie, user_cookie) = test_app().await;

    for (method, uri) in [
        (Method::GET, "/api/settings"),
        (Method::POST, "/api/settings"),
        (Method::GET, "/api/settings/sso"),
        (Method::PUT, "/api/settings/sso"),
        (Method::GET, "/api/settings/jellyfin-servers"),
        (Method::POST, "/api/settings/jellyfin-servers"),
        (Method::PATCH, "/api/settings/jellyfin-servers"),
        (Method::DELETE, "/api/settings/jellyfin-servers/srv1"),
        (Method::POST, "/api/settings/jellyfin-servers/plugin-key"),
        (Method::GET, "/api/plugin/api-key"),
        (Method::POST, "/api/plugin/api-key"),
        (Method::DELETE, "/api/plugin/api-key"),
        (Method::POST, "/api/sync"),
        (Method::POST, "/api/newsletter/discord-post"),
    ] {
        let (anon_status, _) = send_req(&app, method.clone(), uri, None, Some("{}")).await;
        assert_eq!(anon_status, StatusCode::UNAUTHORIZED, "anon {method} {uri}");

        let (user_status, _) =
            send_req(&app, method.clone(), uri, Some(&user_cookie), Some("{}")).await;
        assert_eq!(user_status, StatusCode::FORBIDDEN, "user {method} {uri}");
    }
}

#[tokio::test]
async fn settings_get_partial_update_validation_and_rollback() {
    let (db, app, admin_cookie, _) = test_app().await;

    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","discordWebhookUrl","ssoSettings","resolutionThresholds")
           VALUES('global','https://discord.com/api/webhooks/1/private','{"clientSecret":"keep"}','{"720p":{"maxW":1408,"maxH":792},"schedulerIntervals":{"backupEveryHours":24}}')"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    // GET returns defaults + parsed thresholds + schedulerIntervals + telemetry
    let (status, initial) = send_req(
        &app,
        Method::GET,
        "/api/settings",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(initial["defaultLocale"], "en");
    assert_eq!(initial["schedulerIntervals"]["backupEveryHours"], 24);
    assert_eq!(
        initial["pluginTelemetrySettings"]["mergeWindowSeconds"],
        1800
    );

    // Partial updates preserve unrelated sections
    for body in [
        r#"{"resolutionThresholds":{"showLibraryMediaBadges":false}}"#,
        r#"{"schedulerIntervals":{"recentSyncEveryHours":12}}"#,
    ] {
        let (st, resp) = send_req(
            &app,
            Method::POST,
            "/api/settings",
            Some(&admin_cookie),
            Some(body),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "body={body} resp={resp}");
    }

    let (raw, secret, webhook): (String, String, String) = sqlx::query_as(
        r#"SELECT "resolutionThresholds","ssoSettings","discordWebhookUrl" FROM "GlobalSettings" WHERE "id"='global'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert!(parsed.get("720p").is_some());
    assert_eq!(parsed["schedulerIntervals"]["backupEveryHours"], 24);
    assert_eq!(parsed["schedulerIntervals"]["recentSyncEveryHours"], 12);
    assert_eq!(secret, r#"{"clientSecret":"keep"}"#);
    assert!(webhook.contains("private"));

    // Invalid inputs return 400 and never mutate DB
    for bad in [
        r#"{"defaultLocale":"invalid","wrappedVisible":false}"#,
        r#"{"schedulerIntervals":{"fullSyncEveryHours":25}}"#,
        r#"{"discordWebhookUrl":"https://example.com/api/webhooks/1/2"}"#,
        r#"{"maxConcurrentTranscodes":-1}"#,
        r#"{"wrappedStartMonth":2,"wrappedStartDay":31}"#,
        r#"{"wrappedVisible":null}"#,
        r#"{"unknown":true}"#,
    ] {
        let (st, _) = send_req(
            &app,
            Method::POST,
            "/api/settings",
            Some(&admin_cookie),
            Some(bad),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "bad={bad}");
    }

    let visible: bool =
        sqlx::query_scalar(r#"SELECT "wrappedVisible" FROM "GlobalSettings" WHERE "id"='global'"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert!(visible);

    // Synthetic SQLite trigger failure rolls back all fields in transaction
    sqlx::query(r#"UPDATE "GlobalSettings" SET "maxConcurrentTranscodes"=3 WHERE "id"='global'"#)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();
    sqlx::query(
        r#"CREATE TRIGGER fail_wrapped BEFORE UPDATE OF "wrappedVisible" ON "GlobalSettings" BEGIN SELECT RAISE(FAIL,'synthetic failure'); END"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let (st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings",
        Some(&admin_cookie),
        Some(r#"{"maxConcurrentTranscodes":8,"wrappedVisible":false}"#),
    )
    .await;
    assert_eq!(st, StatusCode::INTERNAL_SERVER_ERROR);

    let max_transcodes: i32 = sqlx::query_scalar(
        r#"SELECT "maxConcurrentTranscodes" FROM "GlobalSettings" WHERE "id"='global'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(max_transcodes, 3);
}

#[tokio::test]
async fn sso_routes_report_env_source_and_reject_put_with_gone() {
    let (db, app, admin_cookie, _) = test_app().await;
    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","ssoSettings") VALUES('global','{"clientSecret":"private-secret","clientId":"client"}')"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let (st, get_body) = send_req(
        &app,
        Method::GET,
        "/api/settings/sso",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(get_body["configurationSource"], "environment");
    assert_eq!(get_body["callbackPath"], "/api/auth/callback/oidc");
    assert_eq!(get_body["isEnvControlled"]["url"], true);
    assert!(!get_body.to_string().contains("private-secret"));

    let (put_st, put_body) = send_req(
        &app,
        Method::PUT,
        "/api/settings/sso",
        Some(&admin_cookie),
        Some(r#"{"autoRedirect":false}"#),
    )
    .await;
    assert_eq!(put_st, StatusCode::GONE);
    assert!(!put_body.to_string().contains("private-secret"));
}

#[tokio::test]
async fn server_crud_identity_protection_and_list_probes() {
    let (db, app, admin_cookie, _) = test_app().await;
    let url_a = spawn_mock_jellyfin("canonical", "Server A", "12.0.1").await;
    let url_b = spawn_mock_jellyfin("other", "Server B", "10.9.0").await;

    // Create server A
    let create_payload = json!({
        "name": "A",
        "url": url_a,
        "apiKey": "qa-key",
        "allowAuthFallback": false,
        "isActive": true
    })
    .to_string();
    let (st, created) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&create_payload),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "create={created}");
    let id = created["id"].as_str().unwrap().to_owned();

    // Duplicate server creation returns 409
    let (dup_st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&create_payload),
    )
    .await;
    assert_eq!(dup_st, StatusCode::CONFLICT);

    // Cloud metadata URL rejected with 400
    let (meta_st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(r#"{"name":"Meta","url":"http://169.254.169.254/latest","apiKey":"k"}"#),
    )
    .await;
    assert_eq!(meta_st, StatusCode::BAD_REQUEST);

    // GET lists server with live probe & masked secret (never raw qa-key)
    let (list_st, listed) = send_req(
        &app,
        Method::GET,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(list_st, StatusCode::OK);
    assert!(!listed.to_string().contains("qa-key"));
    assert_eq!(listed["servers"][0]["connectionState"], "online");
    assert_eq!(listed["servers"][0]["version"], "12.0.1");
    assert_eq!(listed["servers"][0]["isLegacy"], false);
    assert_eq!(listed["servers"][0]["apiKeyMasked"], "••••••••");

    // PATCH updates name and isActive
    let patch_body = json!({ "id": id, "name": "Renamed", "isActive": false }).to_string();
    let (patch_st, _) = send_req(
        &app,
        Method::PATCH,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&patch_body),
    )
    .await;
    assert_eq!(patch_st, StatusCode::OK);

    // PATCH URL pointing to a DIFFERENT Jellyfin server returns 409
    let wrong_patch = json!({ "id": id, "url": url_b }).to_string();
    let (wrong_st, _) = send_req(
        &app,
        Method::PATCH,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&wrong_patch),
    )
    .await;
    assert_eq!(wrong_st, StatusCode::CONFLICT);

    // POST update with wrong URL also returns 409 and preserves original URL
    let wrong_post = json!({ "id": id, "name": "A", "url": url_b, "apiKey": "qa-key" }).to_string();
    let (wrong_post_st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&wrong_post),
    )
    .await;
    assert_eq!(wrong_post_st, StatusCode::CONFLICT);

    let stored_url: String = sqlx::query_scalar(r#"SELECT "url" FROM "Server" WHERE "id"=?"#)
        .bind(&id)
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
    assert_eq!(stored_url, url_a);

    // DELETE by path removes server cleanly
    let (del_st, del_body) = send_req(
        &app,
        Method::DELETE,
        &format!("/api/settings/jellyfin-servers/{id}"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(del_st, StatusCode::OK);
    assert_eq!(del_body["ok"], true);
}

#[tokio::test]
async fn server_plugin_key_copy_rotate_revoke_and_no_secret_leak() {
    let (db, app, admin_cookie, _) = test_app().await;

    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","pluginApiKey") VALUES('global','root-secret')"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('server','jf-server','QA','http://127.0.0.1:9')"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    // Copying scoped key twice returns identical jts4. token and never rotates/exposes root-secret
    let mut prev_token = String::new();
    for i in 0..2 {
        let (st, body) = send_req(
            &app,
            Method::POST,
            "/api/settings/jellyfin-servers/plugin-key",
            Some(&admin_cookie),
            Some(r#"{"id":"server","regenerate":false}"#),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let token = body["pluginApiKey"].as_str().unwrap().to_owned();
        assert!(token.starts_with("jts4."));
        assert!(!body.to_string().contains("root-secret"));
        if i > 0 {
            assert_eq!(token, prev_token);
        }
        prev_token = token;
    }

    let root_after: String =
        sqlx::query_scalar(r#"SELECT "pluginApiKey" FROM "GlobalSettings" WHERE "id"='global'"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert_eq!(root_after, "root-secret");

    // GET /api/plugin/api-key never leaks root-secret
    let (info_st, info_body) = send_req(
        &app,
        Method::GET,
        "/api/plugin/api-key",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(info_st, StatusCode::OK);
    assert_eq!(info_body["hasApiKey"], true);
    assert!(!info_body.to_string().contains("root-secret"));

    // POST /api/plugin/api-key rotates key and returns raw jt_ key
    let (rot_st, rot_body) = send_req(
        &app,
        Method::POST,
        "/api/plugin/api-key",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(rot_st, StatusCode::OK);
    let raw_key = rot_body["pluginApiKey"].as_str().unwrap().to_owned();
    assert!(raw_key.starts_with("jt_"));

    // DELETE /api/plugin/api-key revokes key
    let (rev_st, rev_body) = send_req(
        &app,
        Method::DELETE,
        "/api/plugin/api-key",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(rev_st, StatusCode::OK);
    assert_eq!(rev_body["success"], true);

    let (_, after_rev) = send_req(
        &app,
        Method::GET,
        "/api/plugin/api-key",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(after_rev["hasApiKey"], false);
}

#[tokio::test]
async fn monthly_discord_payload_matches_go_format_and_excludes_zapping() {
    let (db, app, admin_cookie, _) = test_app().await;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','Server','http://server')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','Movie','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","startedAt","endedAt","eventSource","playMethod") VALUES('p','s','u','m',6000,'2026-10-09T12:00:00Z','2026-10-09T14:00:00Z','playback','DirectPlay'),('zap','s','u','m',20,'2026-10-09T12:00:00Z','2026-10-09T12:01:00Z','playback','DirectPlay'),('download','s','u','m',10,'2026-10-09T12:00:00Z','2026-10-09T12:01:00Z','download','Download')"#,
    ] {
        sqlx::query(q)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();
    }

    let today = Utc.with_ymd_and_hms(2026, 10, 10, 12, 0, 0).unwrap();
    let payload = monthly_discord_payload(db.db(), today).await.unwrap();
    let embed = &payload["embeds"][0];
    let fields = embed["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 4);
    assert_eq!(fields[0]["value"], "**2 heures**");
    assert_eq!(fields[1]["value"], "**2 sessions**");
    assert!(
        fields[3]["value"]
            .as_str()
            .unwrap()
            .contains("Movie** (Movie) — *1.7h*")
    );
    assert!(
        embed["description"]
            .as_str()
            .unwrap()
            .contains("10 sept. 2026 au 10 oct. 2026")
    );

    // Unconfigured webhook returns 400
    let (post_st, _) = send_req(
        &app,
        Method::POST,
        "/api/newsletter/discord-post",
        Some(&admin_cookie),
        Some("{}"),
    )
    .await;
    assert_eq!(post_st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn sync_checks_same_origin_and_webhook_probe_works() {
    let (db, app, admin_cookie, _) = test_app().await;
    let url = spawn_mock_jellyfin("sync-jf", "Sync Server", "12.0.0").await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s1','sync-jf','Sync Server',?,'api-key',1)"#,
    )
    .bind(&url)
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let admin_csrf = csrf_token(TEST_SESSION_SECRET, "sess-admin").unwrap();

    // Cross-origin POST /api/sync is rejected with 403
    let bad_origin_req = Request::builder()
        .method(Method::POST)
        .uri("/api/sync")
        .header(COOKIE, &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header(HOST, "jellytrack.local")
        .header(ORIGIN, "https://evil.example")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let bad_resp = app.clone().oneshot(bad_origin_req).await.unwrap();
    assert_eq!(bad_resp.status(), StatusCode::FORBIDDEN);

    // Same-origin POST /api/sync succeeds
    let ok_req = Request::builder()
        .method(Method::POST)
        .uri("/api/sync")
        .header(COOKIE, &admin_cookie)
        .header("x-csrf-token", &admin_csrf)
        .header(HOST, "jellytrack.local")
        .header(ORIGIN, "http://jellytrack.local")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let ok_resp = app.clone().oneshot(ok_req).await.unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_bytes = to_bytes(ok_resp.into_body(), usize::MAX).await.unwrap();
    let ok_json: Value = serde_json::from_slice(&ok_bytes).unwrap();
    assert_eq!(ok_json["success"], true);
    assert_eq!(ok_json["users"], 1);
    assert_eq!(ok_json["media"], 1);

    // Public webhook GET & OPTIONS delegate to PluginHandler
    let (get_st, get_body) = send_req(&app, Method::GET, "/api/webhook/jellyfin", None, None).await;
    assert_eq!(get_st, StatusCode::OK);
    assert_eq!(get_body["ok"], true);

    let opt_req = Request::builder()
        .method(Method::OPTIONS)
        .uri("/api/webhook/jellyfin")
        .body(Body::empty())
        .unwrap();
    let opt_resp = app.clone().oneshot(opt_req).await.unwrap();
    assert_eq!(opt_resp.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn server_write_routes_validate_optional_provider_kind() {
    let (_db, app, admin_cookie, _) = test_app().await;

    // Unknown provider string yields 400 Bad Request
    let (bad_st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(r#"{"name":"X","url":"https://jf.local","apiKey":"k","provider":"kodi"}"#),
    )
    .await;
    assert_eq!(bad_st, StatusCode::BAD_REQUEST);

    // Planned provider (`plex` / `emby`) yields 501 Not Implemented
    let (plex_st, _) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(r#"{"name":"Plex","url":"https://plex.local","apiKey":"k","provider":"plex"}"#),
    )
    .await;
    assert_eq!(plex_st, StatusCode::NOT_IMPLEMENTED);

    let (emby_patch_st, _) = send_req(
        &app,
        Method::PATCH,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(r#"{"id":"srv-1","provider":"emby"}"#),
    )
    .await;
    assert_eq!(emby_patch_st, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn new_servers_store_and_report_their_provider() {
    let (db, app, admin_cookie, _) = test_app().await;
    let url = spawn_mock_jellyfin("canonical", "Server A", "12.0.1").await;
    let payload =
        json!({ "name": "A", "url": url, "apiKey": "qa-key", "provider": "Jellyfin" }).to_string();

    let (status, created) = send_req(
        &app,
        Method::POST,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        Some(&payload),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["server"]["provider"], "jellyfin");

    let stored: String = sqlx::query_scalar(r#"SELECT "provider" FROM "Server""#)
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
    assert_eq!(stored, "jellyfin");

    // A provider this build cannot open is listed as offline, never probed as Jellyfin.
    sqlx::query(r#"UPDATE "Server" SET "provider"='plex'"#)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();
    let (_, listed) = send_req(
        &app,
        Method::GET,
        "/api/settings/jellyfin-servers",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(listed["servers"][0]["provider"], "plex");
    assert_eq!(listed["servers"][0]["connectionState"], "offline");
}
