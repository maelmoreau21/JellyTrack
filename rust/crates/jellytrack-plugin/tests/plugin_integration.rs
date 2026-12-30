#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "plugin_integration/contract.rs"]
mod contract;
#[path = "plugin_integration/envelope.rs"]
mod envelope;
#[path = "plugin_integration/server_identity.rs"]
mod server_identity;
#[path = "plugin_integration/sessions.rs"]
mod sessions;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::response::{IntoResponse, Redirect};
use axum::routing::get;
use jellytrack_db::TestDatabase;
use jellytrack_plugin::catalogue::upsert_media;
use jellytrack_plugin::events::{
    PluginHandler, PluginHandlerConfig, PluginRequest, PluginResponse,
};
use jellytrack_plugin::keys::{hash_plugin_key, scoped_key};
use jellytrack_plugin::legacy_server_identity::verify_legacy_server;
use jellytrack_plugin::notifications::{NotificationTransport, WebhookDelivery};
use jellytrack_plugin::settings::{
    EventSettings, read_event_settings, rotate_global_plugin_key_with_pepper,
};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt as _;

const TEST_KEY: &str = "jt_test_plugin_key";
const TEST_PEPPER: &str = "test-plugin-pepper";

#[derive(Debug, Default)]
struct RecordingTransport {
    embeds: Mutex<Vec<Map<String, Value>>>,
    fail: AtomicBool,
}

impl RecordingTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    async fn embeds(&self) -> Vec<Map<String, Value>> {
        self.embeds.lock().await.clone()
    }
}

impl NotificationTransport for RecordingTransport {
    fn send<'a>(
        &'a self,
        delivery: WebhookDelivery,
    ) -> Pin<Box<dyn Future<Output = Result<u16, String>> + Send + 'a>> {
        Box::pin(async move {
            if self.fail.load(Ordering::SeqCst) {
                return Err("offline".to_owned());
            }
            assert!(delivery.webhook_url.starts_with("https://discord.com/"));
            assert!(delivery.timeout <= std::time::Duration::from_secs(10));
            let parsed: Value = serde_json::from_slice(&delivery.body).unwrap();
            let items = parsed["embeds"].as_array().unwrap();
            let mut guard = self.embeds.lock().await;
            for item in items {
                guard.push(item.as_object().unwrap().clone());
            }
            Ok(204)
        })
    }
}

async fn test_env() -> (
    TestDatabase,
    Arc<PluginHandler>,
    Arc<RecordingTransport>,
    String,
) {
    let db = TestDatabase::sqlite_temp().await.unwrap();
    let hash = hash_plugin_key(TEST_KEY, TEST_PEPPER).unwrap();
    sqlx::query(r#"INSERT INTO "GlobalSettings" ("id","pluginApiKey") VALUES ('global',?)"#)
        .bind(&hash)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();

    let transport = RecordingTransport::new();
    let config = PluginHandlerConfig {
        peppers: vec![TEST_PEPPER.to_owned()],
        max_bytes: 1 << 20,
        enforce_key_expiry: Some(false),
        rate_limit_max: Some(10_000),
        rate_limit_window: Some(std::time::Duration::from_secs(60)),
        geoip: None,
    };
    let handler = Arc::new(PluginHandler::with_custom_transport(
        db.db().clone(),
        config,
        transport.clone(),
    ));
    (db, handler, transport, hash)
}

fn base_event(event: &str) -> Value {
    json!({
        "event": event,
        "eventSchemaVersion": 3,
        "serverId": "jf-test",
        "serverName": "Jellyfin Test",
        "serverUrl": "http://jellyfin:8096",
        "user": { "jellyfinUserId": "jf-user", "username": "Alice" },
        "media": {
            "jellyfinMediaId": "jf-media",
            "title": "Film test",
            "type": "Movie",
            "durationMs": 600_000,
            "libraryName": "Films"
        },
        "session": {
            "sessionId": "session-test",
            "clientName": "Jellyfin Web",
            "deviceName": "Browser",
            "playMethod": "DirectPlay"
        },
        "sessionId": "session-test"
    })
}

async fn send(handler: &PluginHandler, key: &str, payload: &Value) -> PluginResponse {
    let body = serde_json::to_vec(payload).unwrap();
    handler
        .handle_request(PluginRequest {
            x_api_key: (!key.is_empty()).then(|| key.to_owned()),
            body,
            ..Default::default()
        })
        .await
}

async fn send_raw(handler: &PluginHandler, key: &str, raw_body: &str) -> PluginResponse {
    handler
        .handle_request(PluginRequest {
            x_api_key: (!key.is_empty()).then(|| key.to_owned()),
            body: raw_body.as_bytes().to_vec(),
            ..Default::default()
        })
        .await
}

/// Serves `app` on a loopback port and returns its address.
async fn spawn(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

async fn query_i64(db: &TestDatabase, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn authentication_rejects_invalid_keys() {
    let (_db, handler, _, _) = test_env().await;
    let resp = send(&handler, "incorrect", &base_event("Heartbeat")).await;
    assert_eq!(resp.status, 401);
}

#[tokio::test]
async fn download_aliases_record_completed_views_and_deduplicate() {
    let (db, handler, _, _) = test_env().await;

    for event in ["MediaDownloaded", "ItemDownloaded", "DownloadCompleted"] {
        let mut payload = base_event(event);
        payload["sourceEventId"] = json!(format!("source-{event}"));
        payload["observedAtUtc"] = json!("2026-05-28T12:00:00Z");

        let resp = send(&handler, TEST_KEY, &payload).await;
        assert_eq!(resp.status, 200, "{event}: {:?}", resp.body);

        let views: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "eventSource"='download' AND "playMethod"='Download' AND "sourceEventId"=? AND "durationWatched"=600 AND "endedAt" IS NOT NULL"#,
        )
        .bind(format!("source-{event}"))
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        assert_eq!(views, 1, "{event} did not create completed download view");

        let full_views: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM "TelemetryEvent" WHERE "eventType"='download' AND "metadata" LIKE '%fullView%'"#,
        )
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        assert!(full_views >= 1);

        let dup = send(&handler, TEST_KEY, &payload).await;
        assert_eq!(dup.status, 200);
        assert_eq!(dup.body.as_ref().unwrap()["duplicate"], json!(true));
    }

    // Implicit deterministic sourceEventId derived from observedAtUtc also deduplicates.
    let mut implicit = base_event("MediaDownloaded");
    implicit["observedAtUtc"] = json!("2026-06-01T10:00:00Z");
    let first = send(&handler, TEST_KEY, &implicit).await;
    assert_eq!(first.status, 200);
    assert!(first.body.as_ref().unwrap().get("duplicate").is_none());
    let second = send(&handler, TEST_KEY, &implicit).await;
    assert_eq!(second.status, 200);
    assert_eq!(second.body.as_ref().unwrap()["duplicate"], json!(true));
}

#[tokio::test]
async fn download_rejects_missing_duration_malformed_payloads_and_honors_excluded_libraries() {
    let (db, handler, _, _) = test_env().await;

    let mut missing_dur = base_event("MediaDownloaded");
    missing_dur["media"]["durationMs"] = json!(0);
    assert_eq!(send(&handler, TEST_KEY, &missing_dur).await.status, 400);

    let mut missing_user = base_event("MediaDownloaded");
    missing_user["user"] = json!({});
    assert_eq!(send(&handler, TEST_KEY, &missing_user).await.status, 400);

    let mut missing_media = base_event("MediaDownloaded");
    missing_media["media"] = json!({});
    assert_eq!(send(&handler, TEST_KEY, &missing_media).await.status, 400);

    // Exclude "Films" globally.
    sqlx::query(r#"UPDATE "GlobalSettings" SET "excludedLibraries"=? WHERE "id"='global'"#)
        .bind(r#" ["Films"] "#)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();

    let resp = send(&handler, TEST_KEY, &base_event("MediaDownloaded")).await;
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body.as_ref().unwrap()["ignored"], json!(true));
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        0
    );
}

#[tokio::test]
async fn every_plugin_event_type_updates_history_telemetry_and_active_streams() {
    let (db, handler, _, _) = test_env().await;

    assert_eq!(
        send(&handler, TEST_KEY, &base_event("PlaybackStart"))
            .await
            .status,
        200
    );

    let mut progress = base_event("PlaybackProgress");
    progress["positionTicks"] = json!(150_000_000_i64);
    assert_eq!(send(&handler, TEST_KEY, &progress).await.status, 200);

    for change in [
        "pause",
        "resume",
        "seek",
        "audio_change",
        "subtitle_change",
        "speed_change",
    ] {
        let mut payload = base_event("PlaybackStateChanged");
        payload["changeType"] = json!(change);
        payload["positionTicks"] = json!(200_000_000_i64);
        payload["metadata"] = json!({
            "fromTicks": 100_000_000_i64,
            "toTicks": 200_000_000_i64,
            "toRate": 1.25
        });
        assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);
    }

    // Backward seek records replay + increments rewatchCount & seekCount.
    let mut replay = base_event("PlaybackStateChanged");
    replay["changeType"] = json!("seek");
    replay["positionTicks"] = json!(50_000_000_i64);
    replay["metadata"] = json!({
        "fromTicks": 200_000_000_i64,
        "toTicks": 50_000_000_i64
    });
    assert_eq!(send(&handler, TEST_KEY, &replay).await.status, 200);

    assert_eq!(
        send(&handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        200
    );

    let mut items = base_event("LibraryChanged");
    items["items"] = json!([{ "id": "jf-extra", "title": "Extra", "type": "Movie" }]);
    assert_eq!(send(&handler, TEST_KEY, &items).await.status, 200);

    assert_eq!(
        send(&handler, TEST_KEY, &base_event("PlaybackStop"))
            .await
            .status,
        200
    );
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("SessionEnded"))
            .await
            .status,
        200
    );

    let telemetry_count = query_i64(
        &db,
        r#"SELECT COUNT(*) FROM "TelemetryEvent" WHERE "eventType" IN ('pause','resume','seek','replay','audio_change','subtitle_change','speed_change','stop')"#,
    )
    .await;
    assert_eq!(telemetry_count, 8);

    let counters: (i64, i64, i64, i64, i64, i64, Option<f64>) = sqlx::query_as(
        r#"SELECT "pauseCount","seekCount","rewatchCount","audioChanges","subtitleChanges","speedChangeCount","maxPlaybackRate" FROM "PlaybackHistory" LIMIT 1"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(counters, (1, 2, 1, 1, 1, 1, Some(1.25)));

    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "ActiveStream""#).await,
        0
    );
}

#[tokio::test]
async fn canonical_jellyfin_uuids_merge_compact_and_dashed_forms() {
    let (db, handler, _, _) = test_env().await;
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        200
    );
    let server_id: String =
        sqlx::query_scalar(r#"SELECT "id" FROM "Server" WHERE "jellyfinServerId"='jf-test'"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();

    sqlx::query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('compact-user',?,?,?)"#,
    )
    .bind(&server_id)
    .bind("aabbccddeeff00112233445566778899")
    .bind("Old")
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('compact-media',?,?,?,?)"#,
    )
    .bind(&server_id)
    .bind("aabbccddeeff00112233445566778899")
    .bind("Old title")
    .bind("Movie")
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let mut payload = base_event("PlaybackStart");
    payload["user"]["jellyfinUserId"] = json!("aabbccdd-eeff-0011-2233-445566778899");
    payload["media"]["jellyfinMediaId"] = json!("aabbccdd-eeff-0011-2233-445566778899");
    assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);

    let user_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "User" WHERE "serverId"=? AND "jellyfinUserId" LIKE 'aabbccdd%'"#,
    )
    .bind(&server_id)
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    let media_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "Media" WHERE "serverId"=? AND "jellyfinMediaId" LIKE 'aabbccdd%'"#,
    )
    .bind(&server_id)
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(user_count, 1);
    assert_eq!(media_count, 1);
}

#[tokio::test]
async fn input_validation_cors_rate_limit_and_axum_router() {
    let (db, handler, _, _) = test_env().await;

    for (raw, expected) in [
        ("{", 400),
        ("[]", 400),
        (r#"{"event":"Heartbeat","eventSchemaVersion":2}"#, 400),
        (r#"{"event":"UnknownEvent","eventSchemaVersion":3}"#, 400),
    ] {
        let resp = send_raw(&handler, TEST_KEY, raw).await;
        assert_eq!(resp.status, expected, "body: {raw}");
    }

    // Wrong content type -> 415
    let wrong_ct = handler
        .handle_request(PluginRequest {
            content_type: Some("text/plain".to_owned()),
            x_api_key: Some(TEST_KEY.to_owned()),
            body: b"{}".to_vec(),
            ..Default::default()
        })
        .await;
    assert_eq!(wrong_ct.status, 415);

    // Payload too large -> 413
    let too_large = handler
        .handle_request(PluginRequest {
            content_length: Some((1 << 20) + 1),
            x_api_key: Some(TEST_KEY.to_owned()),
            body: b"{}".to_vec(),
            ..Default::default()
        })
        .await;
    assert_eq!(too_large.status, 413);

    // OPTIONS preflight via Axum router
    let router = handler.clone().axum_router();
    let preflight = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/plugin/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert!(
        preflight
            .headers()
            .get("access-control-allow-headers")
            .is_some()
    );

    // GET reachability probe via Axum router
    let get_resp = router
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/api/plugin/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);

    // Rate limiting returns 429 + Retry-After
    let strict_handler = PluginHandler::with_config(
        db.db().clone(),
        PluginHandlerConfig {
            peppers: vec![TEST_PEPPER.to_owned()],
            rate_limit_max: Some(1),
            rate_limit_window: Some(std::time::Duration::from_secs(60)),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        send(&strict_handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        200
    );
    let limited = send(&strict_handler, TEST_KEY, &base_event("Heartbeat")).await;
    assert_eq!(limited.status, 429);
    assert!(limited.headers.iter().any(|(k, _)| k == "Retry-After"));
}

#[tokio::test]
async fn excluded_library_playback_leaves_no_trace_and_closes_previous() {
    let (db, handler, _, _) = test_env().await;

    assert_eq!(
        send(&handler, TEST_KEY, &base_event("PlaybackStart"))
            .await
            .status,
        200
    );
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        1
    );

    sqlx::query(
        r#"UPDATE "GlobalSettings" SET "excludedLibraries"='["Private"]' WHERE "id"='global'"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    for event in ["PlaybackStart", "PlaybackProgress"] {
        let mut payload = base_event(event);
        payload["media"]["jellyfinMediaId"] = json!("private-media");
        payload["media"]["title"] = json!("Private film");
        payload["media"]["libraryName"] = json!("Private");
        let resp = send(&handler, TEST_KEY, &payload).await;
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body.as_ref().unwrap()["ignored"], json!(true));
    }

    let mut changed = base_event("LibraryChanged");
    changed["items"] = json!([{ "id": "private-2", "title": "Private 2", "type": "Movie", "libraryName": "Private" }]);
    assert_eq!(send(&handler, TEST_KEY, &changed).await.status, 200);

    assert_eq!(
        query_i64(
            &db,
            r#"SELECT COUNT(*) FROM "Media" WHERE "libraryName"='Private' OR "title" LIKE 'Private%'"#
        )
        .await,
        0
    );
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        1
    );
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "ActiveStream""#).await,
        0
    );
    assert_eq!(
        query_i64(
            &db,
            r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "endedAt" IS NULL"#
        )
        .await,
        0
    );
}

#[tokio::test]
async fn expired_key_refused_only_when_enforced_and_revocation_overrides_cache() {
    let (db, handler, _, _) = test_env().await;

    sqlx::query(
        r#"UPDATE "GlobalSettings" SET "pluginKeyExpiresAt"='2020-01-01T00:00:00Z' WHERE "id"='global'"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    // Default (enforce_key_expiry=false) keeps accepting events.
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        200
    );

    // Enforcing expiry rejects the expired key with 401.
    let enforcing = PluginHandler::with_config(
        db.db().clone(),
        PluginHandlerConfig {
            peppers: vec![TEST_PEPPER.to_owned()],
            enforce_key_expiry: Some(true),
            rate_limit_max: Some(10_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        send(&enforcing, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        401
    );

    // Warm cache must immediately reject once key is revoked in DB.
    sqlx::query(r#"UPDATE "GlobalSettings" SET "pluginApiKey"=NULL WHERE "id"='global'"#)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        401
    );
}

#[tokio::test]
async fn playback_progress_keeps_plugin_presence_fresh() {
    let (db, handler, _, _) = test_env().await;
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("PlaybackProgress"))
            .await
            .status,
        200
    );
    let seen: Option<String> =
        sqlx::query_scalar(r#"SELECT "pluginLastSeen" FROM "GlobalSettings" WHERE "id"='global'"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert!(seen.is_some());
}

#[tokio::test]
async fn sparse_events_preserve_library_parent_and_resolution() {
    let (db, _handler, _, _) = test_env().await;
    sqlx::query(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();

    for payload in [
        json!({ "libraryName": "Séries", "parentId": "season" }),
        json!({}),
        json!({ "libraryName": "", "parentId": "" }),
    ] {
        let (id, _, _) = upsert_media(
            db.db(),
            "s",
            payload.as_object().unwrap(),
            "episode",
            "Episode",
            "Episode",
            "tvshows",
        )
        .await
        .unwrap();
        let (lib, parent): (String, String) =
            sqlx::query_as(r#"SELECT "libraryName","parentId" FROM "Media" WHERE "id"=?"#)
                .bind(&id)
                .fetch_one(db.as_sqlite().unwrap())
                .await
                .unwrap();
        assert_eq!(lib, "Séries");
        assert_eq!(parent, "season");
    }

    for value in ["2160p", "", "Unknown", "1080p"] {
        let payload = json!({ "resolution": value });
        let (id, _, _) = upsert_media(
            db.db(),
            "s",
            payload.as_object().unwrap(),
            "jm",
            "M",
            "Movie",
            "",
        )
        .await
        .unwrap();
        let actual: String = sqlx::query_scalar(r#"SELECT "resolution" FROM "Media" WHERE "id"=?"#)
            .bind(&id)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
        let expected = if value == "1080p" { "1080p" } else { "4K" };
        assert_eq!(actual, expected, "after resolution={value:?}");
    }
}

#[tokio::test]
async fn plugin_cannot_redirect_reactivate_or_flood_audit_log() {
    let (db, handler, _, _) = test_env().await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive") VALUES('s','jf-test','S','http://configured:8096','secret',0)"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let mut payload = base_event("Heartbeat");
    payload["serverUrl"] = json!("https://attacker.example");
    assert_eq!(send(&handler, TEST_KEY, &payload).await.status, 200);

    let (url, key, active): (String, String, bool) =
        sqlx::query_as(r#"SELECT "url","jellyfinApiKey","isActive" FROM "Server" WHERE "id"='s'"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert_eq!(url, "http://configured:8096");
    assert_eq!(key, "secret");
    assert!(!active);

    // Audit throttling: 5 unauthorized attempts from same IP record only 1 row.
    for _ in 0..5 {
        assert_eq!(
            send(&handler, "wrong", &base_event("Heartbeat"))
                .await
                .status,
            401
        );
    }
    let mut bad = base_event("Heartbeat");
    bad["user"] = json!("not an object");
    assert_eq!(send(&handler, TEST_KEY, &bad).await.status, 400);

    for action in [
        "plugin.events.unauthorized",
        "plugin.events.invalid_payload",
    ] {
        let count: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action"=? AND "ipAddress" IS NOT NULL"#,
        )
        .bind(action)
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        assert_eq!(count, 1, "action={action}");
    }
}

#[tokio::test]
async fn scoped_uuid_identity_opaque_case_ambiguity_and_multiserver_rules() {
    let dashed = "00112233-4455-6677-8899-aabbccddeeff";
    let compact = "00112233445566778899aabbccddeeff";

    // Scoped UUID matches across dashed/compact/case variations without duplicating server row.
    {
        let (db, handler, _, hash) = test_env().await;
        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('configured',?,'Configured','http://configured:8096')"#,
        )
        .bind(dashed)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();

        let key = scoped_key(&hash, &compact.to_ascii_uppercase()).unwrap();
        let mut p = base_event("Heartbeat");
        p["serverId"] = json!(compact.to_ascii_uppercase());
        p.as_object_mut().unwrap().remove("serverUrl");
        assert_eq!(send(&handler, &key, &p).await.status, 200);
        assert_eq!(query_i64(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 1);

        let (id, url): (String, String) = sqlx::query_as(
            r#"SELECT "jellyfinServerId","url" FROM "Server" WHERE "id"='configured'"#,
        )
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        assert_eq!(id, dashed);
        assert_eq!(url, "http://configured:8096");

        // Wrong server returns 403.
        p["serverId"] = json!("11112233445566778899aabbccddeeff");
        assert_eq!(send(&handler, &key, &p).await.status, 403);
    }

    // Opaque server identity remains case-sensitive.
    {
        let (_db, handler, _, hash) = test_env().await;
        let key = scoped_key(&hash, "Server-A").unwrap();
        let mut p = base_event("Heartbeat");
        p["serverId"] = json!("server-a");
        assert_eq!(send(&handler, &key, &p).await.status, 403);
    }

    // Ambiguous UUID returns 409 Conflict, and multi-server requires explicit serverId (400).
    {
        let (db, handler, _, hash) = test_env().await;
        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a',?,'A','http://a:8096'),('b',?,'B','http://b:8096')"#,
        )
        .bind(dashed)
        .bind(compact)
        .execute(db.as_sqlite().unwrap())
        .await
        .unwrap();

        let key = scoped_key(&hash, compact).unwrap();
        let mut p = base_event("Heartbeat");
        p["serverId"] = json!(compact);
        assert_eq!(send(&handler, &key, &p).await.status, 409);

        p.as_object_mut().unwrap().remove("serverId");
        assert_eq!(send(&handler, &key, &p).await.status, 400);
    }
}

#[tokio::test]
async fn legacy_scoped_server_identity_probes_safely_and_caches() {
    let actual = "00112233445566778899aabbccddeeff";
    let (db, handler, _, hash) = test_env().await;

    let probes = Arc::new(AtomicUsize::new(0));
    let probes_clone = probes.clone();
    let app = Router::new().route(
        "/jellyfin/System/Info/Public",
        get(move || {
            let counter = probes_clone.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                (StatusCode::OK, format!(r#"{{"Id":"{actual}"}}"#))
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let configured_url = format!("http://{addr}/jellyfin");
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('existing','master','Existing',?)"#,
    )
    .bind(&configured_url)
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let key = scoped_key(&hash, "master").unwrap();
    let mut p = base_event("Heartbeat");
    p["serverId"] = json!(actual);
    p["serverUrl"] = json!("http://untrusted-plugin-url:8096");
    p["serverName"] = json!("Untrusted name");

    assert_eq!(send(&handler, &key, &p).await.status, 200);
    assert_eq!(send(&handler, &key, &p).await.status, 200);
    assert_eq!(
        probes.load(Ordering::SeqCst),
        1,
        "second call should hit cache"
    );
    assert_eq!(query_i64(&db, r#"SELECT COUNT(*) FROM "Server""#).await, 1);

    let (id, name, stored_url): (String, String, String) = sqlx::query_as(
        r#"SELECT "jellyfinServerId","name","url" FROM "Server" WHERE "id"='existing'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(id, "master");
    assert_eq!(name, "Existing");
    assert_eq!(stored_url, configured_url);

    // Stop server and expire cache -> must return 403.
    server_handle.abort();
    handler.identity_cache().clear();
    assert_eq!(send(&handler, &key, &p).await.status, 403);
}

#[tokio::test]
async fn legacy_identity_probe_refuses_redirects_and_inactive_servers() {
    let (db, handler, _, _) = test_env().await;

    let target_reached = Arc::new(AtomicBool::new(false));
    let target_flag = target_reached.clone();
    let target_app = Router::new().route(
        "/System/Info/Public",
        get(move || {
            let flag = target_flag.clone();
            async move {
                flag.store(true, Ordering::SeqCst);
                r#"{"Id":"actual"}"#
            }
        }),
    );
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let _target_task = tokio::spawn(async move {
        let _ = axum::serve(target_listener, target_app).await;
    });

    let redirect_target = format!("http://{target_addr}/System/Info/Public");
    let redirect_app = Router::new().route(
        "/System/Info/Public",
        get(move || {
            let dest = redirect_target.clone();
            async move { Redirect::temporary(&dest).into_response() }
        }),
    );
    let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let _redirect_task = tokio::spawn(async move {
        let _ = axum::serve(redirect_listener, redirect_app).await;
    });

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','master','S',?)"#,
    )
    .bind(format!("http://{redirect_addr}"))
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let resolved =
        verify_legacy_server(db.db(), handler.identity_cache(), "master", "actual").await;
    assert!(resolved.is_none());
    assert!(!target_reached.load(Ordering::SeqCst));
}

#[tokio::test]
async fn playback_notifications_conditions_new_ip_capacity_and_fps_preservation() {
    let (db, handler, transport, _) = test_env().await;

    // Configure TRANSCODE_ONLY with capacity=1
    sqlx::query(
        r#"UPDATE "GlobalSettings" SET "discordAlertsEnabled"=1,"discordWebhookUrl"='https://discord.com/api/webhooks/1/test',"discordAlertCondition"='TRANSCODE_ONLY',"maxConcurrentTranscodes"=1"#,
    )
    .execute(db.as_sqlite().unwrap())
    .await
    .unwrap();

    let mut p1 = base_event("PlaybackStart");
    p1["session"]["playMethod"] = json!("Transcode");
    p1["session"]["TranscodeFps"] = json!(24.5);
    assert_eq!(send(&handler, TEST_KEY, &p1).await.status, 200);
    handler.wait_for_notifications().await;
    assert_eq!(transport.embeds().await.len(), 1);

    // Replay of same active session does NOT re-notify.
    assert_eq!(send(&handler, TEST_KEY, &p1).await.status, 200);
    handler.wait_for_notifications().await;
    assert_eq!(transport.embeds().await.len(), 1);

    // Second transcode crosses capacity (2 > 1) -> playback + capacity alert (+2 embeds = 3).
    let mut p2 = base_event("PlaybackStart");
    p2["sessionId"] = json!("session-2");
    p2["session"]["sessionId"] = json!("session-2");
    p2["session"]["playMethod"] = json!("Transcode");
    assert_eq!(send(&handler, TEST_KEY, &p2).await.status, 200);
    handler.wait_for_notifications().await;
    let embeds = transport.embeds().await;
    assert_eq!(embeds.len(), 3);
    assert_eq!(
        embeds[2]["title"],
        json!("⚠️ Capacity Alert: Critical Transcode Usage")
    );

    // Third session is DirectPlay -> playback suppressed by TRANSCODE_ONLY, but capacity still fires!
    let mut p3 = base_event("PlaybackStart");
    p3["sessionId"] = json!("session-3");
    p3["session"]["sessionId"] = json!("session-3");
    p3["session"]["playMethod"] = json!("DirectPlay");
    assert_eq!(send(&handler, TEST_KEY, &p3).await.status, 200);
    handler.wait_for_notifications().await;
    assert_eq!(transport.embeds().await.len(), 4);

    // Transcode FPS preservation across sparse progress & NaN
    let fps: f64 = sqlx::query_scalar(
        r#"SELECT "transcodeFps" FROM "ActiveStream" WHERE "sessionId"='session-test'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert!((fps - 24.5).abs() < f64::EPSILON);

    let mut prog = base_event("PlaybackProgress");
    prog["session"]["transcodeFps"] = json!("29.97");
    assert_eq!(send(&handler, TEST_KEY, &prog).await.status, 200);
    prog["session"]["transcodeFps"] = json!("NaN");
    assert_eq!(send(&handler, TEST_KEY, &prog).await.status, 200);
    let fps2: f64 = sqlx::query_scalar(
        r#"SELECT "transcodeFps" FROM "ActiveStream" WHERE "sessionId"='session-test'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert!((fps2 - 29.97).abs() < 1e-6);

    // Notification failure never undoes stored playback.
    transport.fail.store(true, Ordering::SeqCst);
    let mut p4 = base_event("PlaybackStart");
    p4["sessionId"] = json!("session-4");
    p4["session"]["sessionId"] = json!("session-4");
    assert_eq!(send(&handler, TEST_KEY, &p4).await.status, 200);
    handler.wait_for_notifications().await;
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "ActiveStream""#).await,
        4
    );
}

#[tokio::test]
async fn session_resume_and_concurrency() {
    // 1. Concurrent PlaybackStarts keep single PlaybackHistory row.
    {
        let (db, handler, _, _) = test_env().await;
        assert_eq!(
            send(&handler, TEST_KEY, &base_event("PlaybackStart"))
                .await
                .status,
            200
        );
        let server_id: String = sqlx::query_scalar(r#"SELECT "id" FROM "Server" LIMIT 1"#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
        sqlx::query(r#"DELETE FROM "ActiveStream""#)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();
        sqlx::query(r#"DELETE FROM "PlaybackHistory""#)
            .execute(db.as_sqlite().unwrap())
            .await
            .unwrap();

        let mut tasks = Vec::new();
        for _ in 0..8 {
            let h = handler.clone();
            let sid = server_id.clone();
            tasks.push(tokio::spawn(async move {
                let ev = base_event("PlaybackStart");
                h.dispatch_event(
                    "PlaybackStart",
                    ev.as_object().unwrap(),
                    &sid,
                    3,
                    None,
                    &EventSettings::default(),
                )
                .await
                .unwrap()
            }));
        }
        for task in tasks {
            let (status, _) = task.await.unwrap();
            assert_eq!(status, 200);
        }
        assert_eq!(
            query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
            1
        );
    }

    // 2. Session resume within merge window preserves history and watch time.
    {
        let (db, handler, _, _) = test_env().await;
        for event in ["PlaybackStart", "PlaybackStop", "PlaybackStart"] {
            let mut p = base_event(event);
            p["positionTicks"] = json!(60_i64 * 10_000_000_i64);
            assert_eq!(send(&handler, TEST_KEY, &p).await.status, 200);
            if event == "PlaybackStop" {
                sqlx::query(r#"UPDATE "PlaybackHistory" SET "durationWatched"=42"#)
                    .execute(db.as_sqlite().unwrap())
                    .await
                    .unwrap();
            }
        }
        let (count, duration, ended): (i64, i64, Option<String>) = sqlx::query_as(
            r#"SELECT COUNT(*),MAX("durationWatched"),MAX("endedAt") FROM "PlaybackHistory""#,
        )
        .fetch_one(db.as_sqlite().unwrap())
        .await
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(duration, 42);
        assert!(ended.is_none());
    }
}

#[tokio::test]
async fn replay_and_media_switch_create_distinct_rows() {
    let (db, handler, _, _) = test_env().await;
    let mut start = base_event("PlaybackStart");
    start["positionTicks"] = json!(60_i64 * 10_000_000_i64);
    assert_eq!(send(&handler, TEST_KEY, &start).await.status, 200);
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("PlaybackStop"))
            .await
            .status,
        200
    );

    let mut replay = base_event("PlaybackStart");
    replay["positionTicks"] = json!(0);
    assert_eq!(send(&handler, TEST_KEY, &replay).await.status, 200);
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        2
    );

    // Media switch closes previous history.
    let mut next_media = base_event("PlaybackProgress");
    next_media["media"]["jellyfinMediaId"] = json!("second-media");
    assert_eq!(send(&handler, TEST_KEY, &next_media).await.status, 200);
    assert_eq!(
        query_i64(&db, r#"SELECT COUNT(*) FROM "PlaybackHistory""#).await,
        3
    );
    assert_eq!(
        query_i64(
            &db,
            r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "endedAt" IS NULL"#
        )
        .await,
        1
    );
}

#[tokio::test]
async fn rotated_previous_key_works_during_grace_period_and_audits() {
    let (db, handler, _, _) = test_env().await;

    let new_key = rotate_global_plugin_key_with_pepper(db.db(), TEST_PEPPER)
        .await
        .unwrap();
    let keys = read_event_settings(db.db()).await.unwrap().keys;
    assert!(keys.current.is_some());
    assert!(keys.previous.is_some());

    // New key works.
    assert_eq!(
        send(&handler, &new_key, &base_event("Heartbeat"))
            .await
            .status,
        200
    );

    // Previous key works during grace period and records audit event.
    assert_eq!(
        send(&handler, TEST_KEY, &base_event("Heartbeat"))
            .await
            .status,
        200
    );
    let audited = query_i64(
        &db,
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action"='plugin.key.previous_key_used'"#,
    )
    .await;
    assert_eq!(audited, 1);
}

#[tokio::test]
async fn steady_state_heartbeats_batch_writes_and_preserve_configured_server() {
    let (db, handler, _, _) = test_env().await;

    let mut hb = base_event("Heartbeat");
    hb["server"] = json!({
        "serverId": "steady-srv",
        "serverName": "Configured Server",
        "serverUrl": "https://jf.example.com"
    });
    hb["pluginVersion"] = json!("1.5.0");
    hb["jellyfinVersion"] = json!("10.11.0");
    hb["serverName"] = json!("Configured Server");

    for _ in 0..3 {
        let resp = send(&handler, TEST_KEY, &hb).await;
        assert_eq!(resp.status, 200);
    }

    let conn_status: String = sqlx::query_scalar(
        r#"SELECT c."status" FROM "ServerConnectionState" c
           JOIN "Server" s ON s."id" = c."serverId"
           WHERE s."jellyfinServerId" = 'steady-srv'"#,
    )
    .fetch_one(db.as_sqlite().unwrap())
    .await
    .unwrap();
    assert_eq!(conn_status, "online");

    let health_events = query_i64(
        &db,
        r#"SELECT COUNT(*) FROM "SystemHealthEvent" WHERE "kind"='monitor_ping'"#,
    )
    .await;
    assert_eq!(health_events, 3);

    let (last_seen, version): (Option<String>, Option<String>) =
        sqlx::query_as(r#"SELECT "pluginLastSeen","pluginVersion" FROM "GlobalSettings""#)
            .fetch_one(db.as_sqlite().unwrap())
            .await
            .unwrap();
    assert!(last_seen.is_some());
    assert_eq!(version.as_deref(), Some("1.5.0"));
}
