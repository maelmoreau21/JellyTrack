//! Every endpoint must answer the same thing on SQLite and PostgreSQL: booleans,
//! arrays, JSON columns, timestamps and numeric aggregates are typed differently,
//! and a query valid on one may fail on the other.
//!
//! Port of Go's `internal/api/driver_parity_test.go`. Skipped unless
//! `JELLYTRACK_TEST_POSTGRES_URL` points to a local PostgreSQL server.

#![allow(clippy::unwrap_used, clippy::panic, clippy::type_complexity)]

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use axum::http::{Method, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Duration, DurationRound as _, Utc};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver;
use jellytrack_db::testdb::{TEST_POSTGRES_URL_ENV, TestDatabase};
use jellytrack_db::{Database, format_utc, parse_time};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::state::AppState;
use serde_json::{Value, json};
use tower::ServiceExt as _;

const IGNORED_FIELDS: &[&str] = &[
    "latencyMs",
    "generatedAt",
    "uptimeSeconds",
    "memory",
    "checkedAt",
    "serverTime",
    "databaseSizeBytes",
    "databaseSize",
    "dbSize",
    "databaseType",
    "database",
    "driver",
    "databaseMode",
    "databaseDriver",
    "now",
    "timestamp",
    "keyCreatedAt",
    "previousKeyGraceUntil",
    "keyExpiresAt",
    "pluginApiKey",
    "apiKey",
    "sessionsRevokedAt",
];

struct Fixture {
    test_db: TestDatabase,
    app: Router,
    cookie: String,
    csrf: String,
}

fn list(db: &Database, values: &[&str]) -> String {
    let quoted: Vec<String> = values.iter().map(|value| format!("\"{value}\"")).collect();
    let joined = quoted.join(",");
    match db {
        Database::Sqlite(_) => format!("'[{joined}]'"),
        Database::Postgres(_) => format!("'{{{joined}}}'"),
    }
}

fn text(value: &str) -> String {
    if value.is_empty() {
        "NULL".to_owned()
    } else {
        format!("'{value}'")
    }
}

async fn execute(db: &Database, sql: String) {
    let result = match db {
        Database::Sqlite(pool) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
            .execute(pool)
            .await
            .map(|_| ()),
        Database::Postgres(pool) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
            .execute(pool)
            .await
            .map(|_| ()),
    };
    result.unwrap_or_else(|err| panic!("{} seed: {err}\n{sql}", db.driver()));
}

#[allow(clippy::too_many_lines)]
async fn seed(db: &Database, jellyfin_url: &str, now: DateTime<Utc>) {
    let at = |ago: Duration| format!("'{}'", format_utc(now - ago));
    let hours = Duration::hours;
    let mut sql = vec![
        format!(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","isActive","createdAt","updatedAt") VALUES('s1','jf1','One','{jellyfin_url}','key',TRUE,{0},{0})"#,
            at(hours(2000))
        ),
        format!(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","isActive","createdAt","updatedAt") VALUES('s2','jf2','Two','http://127.0.0.1:1',FALSE,{0},{0})"#,
            at(hours(1999))
        ),
    ];
    for (i, name) in ["Alice", "Bob", "alice"].iter().enumerate() {
        let n = i + 1;
        let active = at(hours(i64::try_from(n).unwrap()));
        sql.push(format!(
            r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username","isActive","lastActive","createdAt","updatedAt") VALUES('u{n}','s1','ju{n}','{name}',TRUE,{active},{0},{0})"#,
            at(hours(1000))
        ));
    }
    let media: [(&str, &str, &str, &str, &str, &str, &str, &[&str]); 8] = [
        (
            "m1",
            "Interstellar",
            "Movie",
            "Films",
            "",
            "",
            "4K",
            &["Science-Fiction", "Drama, epic"],
        ),
        (
            "m2",
            "Old Film",
            "Movie",
            "Films",
            "",
            "",
            "1080p",
            &["Drama"],
        ),
        ("ser", "Show", "Series", "Series", "", "", "", &["Comedy"]),
        ("sea", "Season 1", "Season", "Series", "jser", "", "", &[]),
        (
            "ep1",
            "Pilot",
            "Episode",
            "Series",
            "jsea",
            "",
            "1080p",
            &["Comedy"],
        ),
        (
            "alb",
            "Album",
            "MusicAlbum",
            "Music",
            "",
            "Artist",
            "",
            &["Rock"],
        ),
        (
            "tr1",
            "Track",
            "Audio",
            "Music",
            "jalb",
            "Artist",
            "",
            &["Rock"],
        ),
        (
            "hid",
            "Hidden",
            "Movie",
            "Secret",
            "",
            "",
            "720p",
            &["Drama"],
        ),
    ];
    for (i, (id, title, kind, library, parent, artist, resolution, genres)) in
        media.into_iter().enumerate()
    {
        let added = at(hours(2000 + i64::try_from(i).unwrap()));
        sql.push(format!(
            r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","collectionType","libraryName","genres","resolution","durationMs","size","directors","actors","studios","parentId","artist","dateAdded","createdAt","updatedAt") VALUES('{id}','s1','j{id}','{title}','{kind}','movies','{library}',{},{},{},{},{},{},{},{},{},{added},{added},{})"#,
            list(db, genres),
            text(resolution),
            3_600_000 + i,
            1_000_000 * (i + 1),
            list(db, &["Christopher Nolan"]),
            list(db, &[&format!("Actor {id}"), "Shared"]),
            list(db, &["Studio"]),
            text(parent),
            text(artist),
            at(hours(1)),
        ));
    }
    for (i, media) in ["m1", "ep1", "tr1", "m1", "m2", "ep1", "hid"]
        .iter()
        .enumerate()
    {
        let start = hours(24 * i64::try_from(i).unwrap() + 5);
        let method = ["DirectPlay", "Transcode"][i % 2];
        sql.push(format!(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","audioLanguage","audioCodec","subtitleLanguage","subtitleCodec","bitrate","pauseCount") VALUES('p{i}','s1','u{}','{media}','{method}','Web','Chrome','203.0.113.9','France','Paris',{},{},{},'fra','aac','eng','srt',8000,1)"#,
            i % 2 + 1,
            1800 + i,
            at(start),
            at(start - hours(1)),
        ));
        sql.push(format!(
            r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES('t{i}','s1','p{i}','pause',1000,'{{"x":1}}',{})"#,
            at(start - Duration::minutes(1)),
        ));
    }
    let minute = at(Duration::minutes(1));
    let hour = at(hours(1));
    let day = (now - Duration::days(1)).format("%Y-%m-%d");
    let excluded = list(db, &["Secret"]);
    sql.extend([
        format!(r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES('live','s1','u1','m1','Transcode',10,{minute})"#),
        format!(r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playbackId","playMethod","clientName","deviceName","ipAddress","country","city","bitrate","positionTicks","startedAt","lastPingAt") VALUES('a1','s1','sess','u1','m1','live','Transcode','Web','Chrome','203.0.113.9','France','Paris',8000,600000000,{minute},{})"#, at(Duration::seconds(1))),
        format!(r#"INSERT INTO "DailyStats"("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","updatedAt") VALUES('d1','{day}','u1','Films','Movie',2,3600,{hour})"#),
        format!(r#"INSERT INTO "GlobalSettings"("id","excludedLibraries","discordAlertsEnabled","resolutionThresholds","pluginLastSeen","pluginVersion","updatedAt") VALUES('global',{excluded},TRUE,'{{"schedulerIntervals":{{"backupEveryHours":12}},"ipAttemptThreshold":5}}',{hour},'1.0',{hour})"#),
        format!(r#"INSERT INTO "AdminAuditLog"("id","action","actorUsername","ipAddress","details","createdAt") VALUES('l1','plugin.events.unauthorized','x','203.0.113.9','{{"a":1}}',{hour})"#),
        format!(r#"INSERT INTO "SystemHealthState"("id","monitor","sync","backup","updatedAt") VALUES('global','{{}}','{{}}','{{}}',{hour}) ON CONFLICT("id") DO UPDATE SET "updatedAt"=excluded."updatedAt""#),
        format!(r#"INSERT INTO "SystemHealthEvent"("id","source","kind","message","details","createdAt") VALUES('h1','plugin','error','failed','{{"a":1}}',{hour})"#),
    ]);
    for statement in sql {
        execute(db, statement).await;
    }
}

async fn fake_jellyfin() -> String {
    let info = || async { Json(json!({"Id":"jf1","ServerName":"One","Version":"10.11.0"})) };
    let users = || async {
        Json(json!([
            {"Id":"ju1","Name":"Alice","Policy":{}},
            {"Id":"ju2","Name":"Bob","Policy":{}},
            {"Id":"ju3","Name":"alice","Policy":{}}
        ]))
    };
    let app = Router::new()
        .route("/System/Info", get(info))
        .route("/System/Info/Public", get(info))
        .route("/Users", get(users))
        .route("/Sessions", get(|| async { Json(json!([])) }))
        .route(
            "/Library/VirtualFolders",
            get(|| async {
                Json(json!([{"ItemId":"films","Name":"Films","CollectionType":"movies"}]))
            }),
        )
        .route(
            "/Items",
            get(|| async { Json(json!({"Items":[],"TotalRecordCount":0})) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

impl Fixture {
    async fn new(test_db: TestDatabase, jellyfin_url: &str, now: DateTime<Utc>) -> Self {
        let db = test_db.db().clone();
        seed(&db, jellyfin_url, now).await;
        let auth = Arc::new(AuthManager::with_env(
            db.clone(),
            Arc::new(|key: &str| (key == "JELLYTRACK_SECRET").then(|| "parity-secret".repeat(4))),
        ));
        let principal = Principal {
            username: "root".to_owned(),
            role: "super_admin".to_owned(),
            jellyfin_user_id: "local-admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        };
        let (set_cookie, csrf, _) = auth
            .create_session_identity(principal, false, None, "127.0.0.1:1234", false)
            .await
            .unwrap();
        let state = AppState::with_components(
            db.clone(),
            Config::default(),
            auth,
            Arc::new(PluginHandler::new(db).unwrap()),
            Arc::new(Resolver::empty()),
        );
        Self {
            test_db,
            app: build_router(state),
            cookie: set_cookie.split(';').next().unwrap().to_owned(),
            csrf,
        }
    }

    async fn call(&self, method: &Method, target: &str, body: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(target)
            .header(HOST, "example.com")
            .header(ORIGIN, "http://example.com")
            .header(CONTENT_TYPE, "application/json")
            .header(COOKIE, &self.cookie)
            .header("x-csrf-token", &self.csrf)
            .body(Body::from(body.to_owned()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 64 << 20).await.unwrap();
        // Exports are compared by their status only.
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// Values read from the clock differ by the delay between the two calls; the
/// fixture dates are 59 seconds apart or more, so this cannot hide a wrong one.
fn same_clock_reading(path: &str, a: &Value, b: &Value) -> bool {
    if path.ends_with(".gapSec") {
        return a
            .as_f64()
            .zip(b.as_f64())
            .is_some_and(|(a, b)| (a - b).abs() <= 10.0);
    }
    let time = |value: &Value| value.as_str().and_then(|raw| parse_time(raw).ok());
    time(a)
        .zip(time(b))
        .is_some_and(|(a, b)| (a - b).abs() <= Duration::seconds(10))
}

fn collect_differences(path: &str, sqlite: &Value, postgres: &Value, out: &mut Vec<String>) {
    match (sqlite, postgres) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            for key in keys
                .into_iter()
                .filter(|key| !IGNORED_FIELDS.contains(&key.as_str()))
            {
                let missing = Value::String("<missing>".to_owned());
                collect_differences(
                    &format!("{path}.{key}"),
                    a.get(key).unwrap_or(&missing),
                    b.get(key).unwrap_or(&missing),
                    out,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                collect_differences(&format!("{path}[{i}]"), a, b, out);
            }
        }
        // PostgreSQL divides in NUMERIC, SQLite in binary floating point.
        (Value::Number(a), Value::Number(b))
            if a.as_f64()
                .zip(b.as_f64())
                .is_some_and(|(a, b)| (a - b).abs() <= a.abs() * 1e-12) => {}
        // Measured duration of the synchronization itself.
        _ if path.contains(".sync.") && path.ends_with(".durationMs") => {}
        _ if sqlite == postgres || same_clock_reading(path, sqlite, postgres) => {}
        _ => {
            let short = |value: &Value| value.to_string().chars().take(160).collect::<String>();
            out.push(format!(
                "{path}: sqlite={} postgres={}",
                short(sqlite),
                short(postgres)
            ));
        }
    }
}

const READS: &str = "
    /api/navigation /api/users /api/users/u1 /api/users/u1/active-stream /api/wrapped/u1
    /api/media /api/media?genre=Drama /api/media?search=nolan /api/media/popular /api/media/server-options /api/media/artist/Artist /api/media/collections
    /api/media/m1 /api/media/ser /api/media/alb /api/media/tr1 /api/media/m1?part=overview /api/media-metadata/m1 /api/media/analysis
    /api/history /api/history?search=inter /api/history?dateFrom=2020-01-01 /api/history?days=3 /api/search?q=inter /api/search?q=nolan /api/search?q=ALICE /api/search?q=50%25 /api/jellyfin/sessions
    /api/newsletter /api/dashboard /api/dashboard?timeRange=24h /api/dashboard?timeRange=all /api/admin/cleanup /api/hardware /api/admin/health /api/admin/security/overview /api/admin/security/audit
    /api/admin/security/smart-settings /api/admin/users/duplicates /api/predictions /api/metadata-audit /api/settings/sso
    /api/admin/auth/session-policy /api/plugin/api-key /api/logs/system /api/logs/export /api/logs/export?format=json /api/admin/plugin/health
    /api/stats/deep /api/stats/granular /api/stats/analysis /api/stats/network /api/geo-stats /api/heatmap-detail /api/heatmap-detail?day=1&hour=10
    /api/streams /api/streams/telemetry /api/settings /api/settings/jellyfin-servers /api/admin/server-compare";

const WRITES: &[(Method, &str, &str)] = &[
    (
        Method::POST,
        "/api/settings",
        r#"{"excludedLibraries":["Secret","Mus,ic \"x\""],"wrappedVisible":false,"discordAlertsEnabled":false,"pluginTelemetrySettings":{},"schedulerIntervals":{"backupEveryHours":24},"defaultLocale":"fr"}"#,
    ),
    (Method::GET, "/api/settings", ""),
    (Method::POST, "/api/settings", r#"{"excludedLibraries":[]}"#),
    (Method::GET, "/api/search?q=hidden", ""),
    (
        Method::PATCH,
        "/api/admin/security/smart-settings",
        r#"{"thresholds":{"ipAttemptThreshold":7}}"#,
    ),
    (Method::GET, "/api/settings", ""),
    (Method::GET, "/api/admin/auth/session-policy", ""),
    (Method::POST, "/api/plugin/api-key", ""),
    (
        Method::POST,
        "/api/settings/jellyfin-servers/plugin-key",
        r#"{"id":"s1"}"#,
    ),
    (Method::DELETE, "/api/plugin/api-key", ""),
    (
        Method::PATCH,
        "/api/settings/jellyfin-servers",
        r#"{"id":"s2","name":"Second","isActive":true}"#,
    ),
    (Method::POST, "/api/sync", r#"{"mode":"full"}"#),
    (Method::GET, "/api/admin/health", ""),
    (Method::POST, "/api/admin/users/duplicates", ""),
    (
        Method::POST,
        "/api/admin/users/merge",
        r#"{"sourceUserId":"u3","targetUserId":"u1"}"#,
    ),
    (Method::POST, "/api/admin/users/sync-deleted", ""),
    (Method::POST, "/api/admin/consolidate-history", "{}"),
    (Method::POST, "/api/admin/integrity-cleanup", ""),
    (Method::GET, "/api/streams", ""),
    (Method::GET, "/api/backup/export", ""),
    (Method::DELETE, "/api/admin/users/u2", ""),
    (Method::DELETE, "/api/settings/jellyfin-servers/s2", ""),
    (Method::DELETE, "/api/logs/system", ""),
    (Method::GET, "/api/users", ""),
    (Method::GET, "/api/dashboard", ""),
];

#[tokio::test(flavor = "multi_thread")]
async fn endpoints_answer_the_same_on_both_databases() {
    let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        eprintln!("skipped: {TEST_POSTGRES_URL_ENV} is not set");
        return;
    };
    let now = Utc::now().duration_trunc(Duration::hours(1)).unwrap() - Duration::hours(1);
    let jellyfin = fake_jellyfin().await;
    let sqlite = TestDatabase::sqlite_temp().await.unwrap();
    let sqlite = Fixture::new(sqlite, &jellyfin, now).await;
    let postgres = Fixture::new(postgres, &jellyfin, now).await;

    let reads = READS
        .split_whitespace()
        .map(|target| (Method::GET, target, ""));
    let mut failures = Vec::new();
    for (method, target, body) in reads.chain(WRITES.iter().cloned()) {
        let (expected_status, expected) = sqlite.call(&method, target, body).await;
        let (status, actual) = postgres.call(&method, target, body).await;
        if status != expected_status
            || expected_status.is_server_error()
            || expected_status == StatusCode::NOT_FOUND
        {
            failures.push(format!(
                "{method} {target}: sqlite={expected_status} postgres={status} {actual}"
            ));
            continue;
        }
        let mut differences = Vec::new();
        collect_differences("$", &expected, &actual, &mut differences);
        differences.truncate(8);
        if !differences.is_empty() {
            failures.push(format!(
                "{method} {target}:\n  {}",
                differences.join("\n  ")
            ));
        }
    }
    sqlite.test_db.close().await.unwrap();
    postgres.test_db.close().await.unwrap();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}
