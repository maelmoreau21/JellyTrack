//! Runs the media, admin and settings routes on SQLite and PostgreSQL with the same
//! data and requires the same JSON. Skipped when `JELLYTRACK_TEST_POSTGRES_URL` is unset.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_TYPE, COOKIE};
use axum::http::{Method, Request, StatusCode};
use axum::routing::{delete, get, post};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

const READ_ROUTES: &[&str] = &[
    "/api/media",
    "/api/media?sortBy=quality&q=dream",
    "/api/media?resolution=1080p&genre=sci-fi",
    "/api/media/m-movie",
    "/api/media/m-series",
    "/api/media/m-movie?part=overview",
    "/api/media/popular",
    "/api/media/artist/Daft%20Punk",
    "/api/media/collections",
    "/api/media/analysis",
    "/api/media/server-options",
    "/api/media-metadata/m-movie?part=header",
    "/api/search?q=incep",
    "/api/streams",
    "/api/streams/telemetry?mediaId=jf-movie",
    "/api/streams/telemetry?playbackId=p1",
    "/api/admin/health",
    "/api/admin/plugin/health",
    "/api/admin/server-compare",
    "/api/admin/cleanup",
    "/api/admin/security/overview",
    "/api/admin/security/audit",
    "/api/admin/security/smart-settings",
    "/api/admin/auth/session-policy",
    "/api/admin/users/duplicates",
    "/api/logs/system",
    "/api/predictions",
    "/api/metadata-audit",
    "/api/settings",
    "/api/settings/jellyfin-servers",
    "/api/plugin/api-key",
];

struct Harness {
    test_db: TestDatabase,
    app: Router,
    cookie: String,
    csrf: String,
}

impl Harness {
    async fn new(test_db: TestDatabase, now: DateTime<Utc>) -> Self {
        for sql in seed_statements(now) {
            execute(test_db.db(), &sql).await;
        }
        let auth = Arc::new(AuthManager::with_env(
            test_db.db().clone(),
            Arc::new(|key| match key {
                "JELLYTRACK_SECRET" => Some("driver-parity-secret-0123456789abcdef".to_owned()),
                "ALLOW_MISSING_ORIGIN_FOR_MUTATIONS" => Some("true".to_owned()),
                _ => None,
            }),
        ));
        let principal = Principal {
            username: "admin".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        };
        let (set_cookie, csrf, _) = auth
            .create_session_identity(principal, false, None, "127.0.0.1:1234", false)
            .await
            .unwrap();
        let plugin = Arc::new(PluginHandler::new(test_db.db().clone()).unwrap());
        let state = AppState::with_components(
            test_db.db().clone(),
            Config::default(),
            auth,
            plugin,
            Arc::new(GeoIpResolver::empty()),
        );
        Self {
            app: build_router(state),
            cookie: set_cookie.split(';').next().unwrap().to_owned(),
            csrf,
            test_db,
        }
    }

    async fn send(&self, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(COOKIE, &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .header(CONTENT_TYPE, "application/json")
            .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 16 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// `[[a,b]]` stands for a text list: JSON on SQLite, `TEXT[]` on PostgreSQL.
async fn execute(db: &Database, sql: &str) {
    match db {
        Database::Sqlite(pool) => {
            let sql = sql
                .replace("[[]]", "[]")
                .replace("[[", "[\"")
                .replace("]]", "\"]");
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .execute(pool)
                .await
                .unwrap();
        }
        Database::Postgres(pool) => {
            let sql = sql.replace("[[", "{").replace("]]", "}");
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .execute(pool)
                .await
                .unwrap();
        }
    }
}

fn seed_statements(now: DateTime<Utc>) -> Vec<String> {
    let ago = |minutes: i64| {
        (now - Duration::minutes(minutes)).to_rfc3339_opts(SecondsFormat::Secs, true)
    };
    vec![
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","createdAt") VALUES
            ('s1','js1','Primary','http://127.0.0.1:9',NULL,'2026-01-01T00:00:00Z'),
            ('s2','js2','Backup','http://127.0.0.2:9',NULL,'2026-01-02T00:00:00Z')"#.to_owned(),
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES
            ('u1','s1','ju1','Alice'),('u2','s1','ju2','Bob'),('u3','s1','ju3','Chloe')"#.to_owned(),
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName","collectionType","genres","directors","actors","studios","resolution","durationMs","size","dateAdded","createdAt","providerIds","parentId","artist") VALUES
            ('m-movie','s1','jf-movie','Inception','Movie','Films','movies','[[Sci-Fi]]','[[Nolan]]','[[DiCaprio]]','[[Dreamworks]]','1080p',8880000,5000000,'2023-01-01T00:00:00Z','2023-01-01T00:00:00Z','{"Tmdb":"27205"}',NULL,NULL),
            ('m-copy','s2','jf-copy','Inception','Movie','Films','movies','[[Sci-Fi]]','[[Nolan]]','[[]]','[[]]','4K',8880000,9000000,'2023-01-02T00:00:00Z','2023-01-02T00:00:00Z','{"Tmdb":"27205"}',NULL,NULL),
            ('m-series','s1','jf-series','Dark','Series','Séries','tvshows','[[Sci-Fi]]','[[Odar]]','[[Hofmann]]','[[Netflix]]','',NULL,NULL,'2026-01-03T00:00:00Z','2026-01-03T00:00:00Z','{}',NULL,NULL),
            ('m-season','s1','jf-season','Season 1','Season','Séries','tvshows','[[]]','[[]]','[[]]','[[]]','',NULL,NULL,'2026-01-03T00:00:00Z','2026-01-03T00:00:00Z','{}','jf-series',NULL),
            ('m-ep','s1','jf-ep','Secrets','Episode','Séries','tvshows','[[Sci-Fi]]','[[]]','[[]]','[[]]','1080p',3000000,1500000,'2026-01-03T01:00:00Z','2026-01-03T01:00:00Z','{}','m-season',NULL),
            ('m-album','s1','jf-album','Discovery','MusicAlbum','Musiques','music','[[Electronic]]','[[]]','[[]]','[[]]','',NULL,NULL,'2026-01-04T00:00:00Z','2026-01-04T00:00:00Z','{}',NULL,'Daft Punk'),
            ('m-track','s1','jf-track','One More Time','Audio','Musiques','music','[[Electronic]]','[[]]','[[]]','[[]]','',320000,8000000,'2026-01-04T01:00:00Z','2026-01-04T01:00:00Z','{}','jf-album','Daft Punk')"#.to_owned(),
        format!(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","ipAddress","audioLanguage","audioCodec","pauseCount","maxPlaybackRate") VALUES
            ('p1','s1','u1','m-movie','DirectPlay',4200,'{}','{}','203.0.113.1','fra','dts',1,1.5),
            ('p2','s1','u1','m-ep','Transcode',1200,'{}','{}','203.0.113.2','fra','dts',0,NULL),
            ('p3','s1','u1','m-ep','DirectPlay',1200,'{}',NULL,'203.0.113.2',NULL,NULL,2,NULL),
            ('p4','s1','u1','m-ep','DirectPlay',1200,'{}','{}','203.0.113.2',NULL,NULL,0,NULL),
            ('p5','s1','u2','m-track','DirectPlay',300,'{}','{}','203.0.113.3',NULL,NULL,0,NULL),
            ('p6','s1','u1','m-track','DirectPlay',10,'{}','{}',NULL,NULL,NULL,0,NULL),
            ('p7','s1','u2','m-track','DirectPlay',11,'{}','{}',NULL,NULL,NULL,0,NULL),
            ('p8','s1','u3','m-track','DirectPlay',12,'{}',NULL,NULL,NULL,NULL,0,NULL)"#,
            ago(400), ago(300), ago(90), ago(70), ago(65), ago(40), ago(20), ago(50), ago(45),
            ago(44), ago(43), ago(42), ago(41), ago(39)
        ),
        format!(
            r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES
            ('e1','s1','p1','seek',60000,'{{"fromMs":60000,"toMs":120000}}','{}'),
            ('e2','s1','p1','speed_change',120000,'{{"toRate":1.5}}','{}')"#,
            ago(390), ago(380)
        ),
        format!(
            r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","bitrate","positionTicks","startedAt","lastPingAt") VALUES('a1','s1','sess','u1','m-ep','p3','Transcode',8000000,15000000000,'{}','{}')"#,
            ago(65), ago(1)
        ),
        format!(
            r#"INSERT INTO "GlobalSettings"("id","pluginApiKey","pluginLastSeen","pluginVersion","pluginKeyCreatedAt","pluginKeyExpiresAt","pluginPreviousApiKeyExpiresAt","authSessionsRevokedAt","resolutionThresholds") VALUES('global','hash','{}','2.3.0','2026-01-01T00:00:00Z','2099-01-01T00:00:00Z','2026-01-02T00:00:00Z','2025-01-01T00:00:00Z','{{"completionRules":{{"movies":{{"abandonedThreshold":5}}}}}}')"#,
            ago(2)
        ),
        r#"INSERT INTO "SystemHealthState"("id") VALUES('global') ON CONFLICT DO NOTHING"#.to_owned(),
        format!(
            r#"INSERT INTO "SystemHealthEvent"("id","source","kind","message","details","createdAt") VALUES
            ('h1','monitor','monitor_ping','ok','{{"heartbeatIntervalSeconds":3600}}','{}'),
            ('h2','monitor','monitor_ping','ok','{{"heartbeatIntervalSeconds":null}}','{}'),
            ('h3','sync','sync_error','boom','{{"count":2}}','{}')"#,
            ago(120), ago(2), ago(30)
        ),
        format!(
            r#"INSERT INTO "AdminAuditLog"("id","action","actorUsername","ipAddress","details","createdAt") VALUES
            ('l1','plugin.events.unauthorized',NULL,'203.0.113.9','{{"reason":"key"}}','{}'),
            ('l2','plugin.key.rotated','admin',NULL,NULL,'{}')"#,
            ago(10), ago(100)
        ),
    ]
}

/// Removes what legitimately differs between two runs or two drivers.
fn comparable(mut value: Value) -> Value {
    const VOLATILE: &[&str] = &[
        "driver",
        "timestamp",
        "generatedAt",
        "gapSec",
        "heartbeatGapSec",
        "updatedAt",
        "files",
    ];
    match &mut value {
        Value::Object(map) => {
            map.retain(|key, _| !VOLATILE.contains(&key.as_str()));
            for child in map.values_mut() {
                *child = comparable(child.take());
            }
        }
        Value::Array(list) => {
            for child in list {
                *child = comparable(child.take());
            }
        }
        // `100` and `100.0` are the same for every client; decimals may differ by one ulp.
        Value::Number(number) => return json!((number.as_f64().unwrap() * 1e6).round() / 1e6),
        // Stored JSON text differs only by whitespace and key order.
        Value::String(text) if text.starts_with('{') => {
            if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                return comparable(parsed);
            }
        }
        _ => {}
    }
    value
}

#[tokio::test]
async fn read_routes_return_the_same_json_on_both_drivers() {
    let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    let now = Utc::now();
    let sqlite = Harness::new(TestDatabase::sqlite_memory().await.unwrap(), now).await;
    let postgres = Harness::new(postgres, now).await;

    let mut failures = Vec::new();
    for uri in READ_ROUTES {
        let (want_status, want) = sqlite.send(Method::GET, uri, None).await;
        let (got_status, got) = postgres.send(Method::GET, uri, None).await;
        assert_eq!(want_status, StatusCode::OK, "sqlite {uri}: {want}");
        let (want, got) = (comparable(want), comparable(got));
        if got_status != StatusCode::OK || got != want {
            failures.push(format!(
                "{uri} ({got_status})\n  {}",
                differences("", &want, &got).join("\n  ")
            ));
        }
    }
    postgres.test_db.close().await.unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Writes go through typed parameters on PostgreSQL, so each one must be exercised there.
#[tokio::test]
async fn settings_writes_behave_the_same_on_both_drivers() {
    let mut databases = vec![TestDatabase::sqlite_memory().await.unwrap()];
    databases.extend(
        TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
            .await
            .unwrap(),
    );
    for test_db in databases {
        let harness = Harness::new(test_db, Utc::now()).await;
        for (method, uri, body) in [
            (
                Method::PATCH,
                "/api/admin/security/smart-settings",
                json!({ "thresholds": { "ipWindowMinutes": 30 } }),
            ),
            (
                Method::POST,
                "/api/settings",
                json!({ "excludedLibraries": ["Photos"], "wrappedStartDay": 2, "wrappedVisible": false, "timeFormat": "12h" }),
            ),
            (
                Method::PATCH,
                "/api/settings/jellyfin-servers",
                json!({ "id": "s1", "name": "Renamed", "apiKey": "key" }),
            ),
            (
                Method::POST,
                "/api/admin/auth/session-policy",
                json!({ "rememberThirtyDays": false }),
            ),
            (Method::POST, "/api/plugin/api-key", json!({})),
            (Method::POST, "/api/admin/integrity-cleanup", json!({})),
        ] {
            let (status, answer) = harness.send(method, uri, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
        }

        let (_, settings) = harness.send(Method::GET, "/api/settings", None).await;
        assert_eq!(settings["excludedLibraries"], json!(["Photos"]));
        assert_eq!(settings["wrappedStartDay"], 2);
        assert_eq!(settings["wrappedVisible"], false);
        assert_eq!(settings["timeFormat"], "12h");
        let thresholds = &settings["resolutionThresholds"];
        assert_eq!(thresholds["ipWindowMinutes"], 30);
        assert_eq!(
            thresholds["completionRules"]["movies"]["abandonedThreshold"],
            5
        );
        harness.test_db.close().await.unwrap();
    }
}

/// Starts a media server that knows only the account `ju1` and accepts every command.
async fn spawn_media_server(id: &'static str) -> String {
    let ok = || async { "{}" };
    let app = Router::new()
        .route(
            "/System/Info",
            get(move || async move { format!(r#"{{"Id":"{id}","Version":"12.0.0"}}"#) }),
        )
        .route(
            "/Users",
            get(|| async { r#"[{"Id":"ju1","Name":"Alice"}]"# }),
        )
        .route("/Items/{id}", delete(ok))
        .route("/PosterRotator/Pools/{id}/RotateNow", post(ok))
        .route("/Sessions/{id}/Playing/Stop", post(ok));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

#[tokio::test]
async fn media_server_actions_behave_the_same_on_both_drivers() {
    let mut databases = vec![TestDatabase::sqlite_memory().await.unwrap()];
    databases.extend(
        TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
            .await
            .unwrap(),
    );
    for test_db in databases {
        let harness = Harness::new(test_db, Utc::now()).await;
        let servers = "/api/settings/jellyfin-servers";
        for (id, remote_id) in [("s1", "js1"), ("s2", "js2")] {
            let url = spawn_media_server(remote_id).await;
            let body = json!({ "id": id, "url": url, "apiKey": "key" });
            let (status, answer) = harness.send(Method::PATCH, servers, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
        }

        let mut answers = Vec::new();
        for (uri, body) in [
            (
                servers,
                json!({ "url": spawn_media_server("js3").await, "apiKey": "key" }),
            ),
            (
                "/api/jellyfin/kill-stream",
                json!({ "sessionId": "sess", "serverId": "s1" }),
            ),
            ("/api/media/m-ep/poster-rotator/rotate", json!({})),
            (
                "/api/admin/cleanup/delete-stale-movies",
                json!({ "mediaIds": ["m-copy"], "confirmation": "DELETE" }),
            ),
            ("/api/admin/users/sync-deleted", json!({})),
        ] {
            let (status, answer) = harness.send(Method::POST, uri, Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
            answers.push(answer);
        }
        assert_eq!(answers[3]["deletedIds"], json!(["m-copy"]));
        assert_eq!(answers[4]["result"]["totalPruned"], 2);
        assert_eq!(answers[4]["result"]["skippedServers"], json!([]));

        let (_, listed) = harness.send(Method::GET, servers, None).await;
        let states: Vec<&Value> = listed["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|server| &server["connectionState"])
            .collect();
        assert_eq!(states, ["online", "online", "online"]);
        harness.test_db.close().await.unwrap();
    }
}

#[tokio::test]
async fn seeded_library_reports_expected_details() {
    let harness = Harness::new(TestDatabase::sqlite_memory().await.unwrap(), Utc::now()).await;

    // 4200 s watched out of 8880 s is 47 %.
    let (_, movie) = harness.send(Method::GET, "/api/media/m-movie", None).await;
    assert_eq!(movie["completion"], json!([{ "percent": 40, "count": 1 }]));

    let (_, predictions) = harness.send(Method::GET, "/api/predictions", None).await;
    let subtitles: Vec<(&str, &str)> = predictions["trendingMedia"]
        .as_array()
        .unwrap()
        .iter()
        .map(|media| {
            (
                media["title"].as_str().unwrap(),
                media["mediaSubtitle"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        subtitles,
        [
            ("Secrets", "Dark — Season 1"),
            ("Inception", ""),
            ("One More Time", "Daft Punk — Discovery"),
        ]
    );
}

fn differences(path: &str, want: &Value, got: &Value) -> Vec<String> {
    match (want, got) {
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .flat_map(|(key, value)| {
                differences(
                    &format!("{path}.{key}"),
                    value,
                    b.get(key).unwrap_or(&Value::Null),
                )
            })
            .collect(),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .flat_map(|(idx, (x, y))| differences(&format!("{path}[{idx}]"), x, y))
            .collect(),
        _ if want == got => Vec::new(),
        _ => vec![format!("{path}: sqlite {want} / postgres {got}")],
    }
}
