//! Integration tests for `jellytrack_web::routes::analytics_history`.
//!
//! Mirrors Go's `analytics_recovery_test.go`, `geo_recovery_test.go`,
//! `history_handlers_test.go`, `history_recovery_test.go`, `history_export_test.go`,
//! `history_audio_parity_test.go`, `navigation_test.go`, and `navigation_cleanup_test.go`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE};
use axum::http::{Method, Request, StatusCode};
use chrono::{Duration, FixedOffset, SecondsFormat, Utc};
use jellytrack_auth::{AuthManager, Principal};
use jellytrack_core::config::Config;
use jellytrack_core::geoip::Resolver as GeoIpResolver;
use jellytrack_db::{TestDatabase, format_utc};
use jellytrack_plugin::PluginHandler;
use jellytrack_web::build_router;
use jellytrack_web::routes::analytics_history::{
    CleanupNavigationMedia, WrappedTarget, cleanup_abandoned, cleanup_categories,
    historical_wrapped_visible, recorded_history_audio_bitrate, recovered_wrapped,
};
use jellytrack_web::state::AppState;
use serde_json::{Map, Value, json};
use tower::ServiceExt;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TEST_SESSION_SECRET: &str = "test-session-secret-with-at-least-32-characters-0123456789";

struct TestApp {
    tdb: TestDatabase,
    state: AppState,
    router: Router,
}

impl TestApp {
    async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let tdb = TestDatabase::sqlite_memory().await?;
        let env: jellytrack_auth::EnvLookup = Arc::new(|key| match key {
            "JELLYTRACK_SECRET" | "AUTH_SECRET" => Some(TEST_SESSION_SECRET.to_owned()),
            _ => None,
        });
        let auth = Arc::new(AuthManager::with_env(tdb.db().clone(), env));
        let plugin = Arc::new(PluginHandler::new(tdb.db().clone())?);
        let cfg = Config {
            geoip_database_path: "/nonexistent/jellytrack-test-absent.mmdb".to_owned(),
            ..Config::default()
        };
        let state = AppState::with_components(
            tdb.db().clone(),
            cfg,
            auth,
            plugin,
            Arc::new(GeoIpResolver::empty()),
        );
        let router = build_router(state.clone());
        Ok(Self { tdb, state, router })
    }

    async fn create_session_cookie(
        &self,
        _session_id: &str,
        username: &str,
        role: &str,
        _identity: Option<&str>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let principal = Principal {
            username: username.to_owned(),
            role: role.to_owned(),
            ..Principal::default()
        };
        let (set_cookie, _csrf, _id) = self
            .state
            .auth
            .create_session_identity(principal, false, None, "127.0.0.1:1234", false)
            .await?;
        let cookie_pair = set_cookie
            .split(';')
            .next()
            .ok_or("missing session cookie pair")?;
        Ok(cookie_pair.to_owned())
    }

    async fn get_with_cookie(
        &self,
        uri: &str,
        cookie: Option<&str>,
    ) -> Result<(StatusCode, axum::http::HeaderMap, Vec<u8>), Box<dyn std::error::Error>> {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        if let Some(c) = cookie {
            builder = builder.header(COOKIE, c);
        }
        let req = builder.body(Body::empty())?;
        let resp = self.router.clone().oneshot(req).await?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await?.to_vec();
        Ok((status, headers, bytes))
    }

    async fn get_json(
        &self,
        uri: &str,
        cookie: Option<&str>,
    ) -> Result<(StatusCode, Value), Box<dyn std::error::Error>> {
        let (status, _headers, bytes) = self.get_with_cookie(uri, cookie).await?;
        let parsed: Value = serde_json::from_slice(&bytes)?;
        Ok((status, parsed))
    }
}

#[tokio::test]
async fn auth_and_admin_middleware_enforced_on_all_routes() -> TestResult {
    let app = TestApp::new().await?;
    let user_cookie = app
        .create_session_cookie("sess-user", "Alice", "user", None)
        .await?;
    let admin_cookie = app
        .create_session_cookie("sess-admin", "Admin", "admin", None)
        .await?;

    // Unauthenticated requests return 401
    for path in [
        "/api/navigation",
        "/api/history",
        "/api/dashboard",
        "/api/newsletter",
        "/api/stats/deep",
        "/api/stats/granular",
        "/api/stats/analysis",
        "/api/stats/network",
        "/api/geo-stats",
        "/api/heatmap-detail",
        "/api/logs/export",
    ] {
        let (status, _, _) = app.get_with_cookie(path, None).await?;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "path={path}");
    }

    // Standard user gets 403 on all admin routes
    for path in [
        "/api/dashboard",
        "/api/newsletter",
        "/api/stats/deep",
        "/api/stats/granular",
        "/api/stats/analysis",
        "/api/stats/network",
        "/api/geo-stats",
        "/api/heatmap-detail",
        "/api/logs/export",
    ] {
        let (status, _, _) = app.get_with_cookie(path, Some(&user_cookie)).await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "path={path}");
    }

    // Standard user gets 200 on /api/navigation
    let (nav_status, _, _) = app
        .get_with_cookie("/api/navigation", Some(&user_cookie))
        .await?;
    assert_eq!(nav_status, StatusCode::OK);

    // Admin gets 200 on all admin routes
    for path in [
        "/api/dashboard",
        "/api/newsletter",
        "/api/stats/deep",
        "/api/stats/deep?catalogue=true",
        "/api/stats/granular",
        "/api/stats/analysis",
        "/api/stats/network",
        "/api/geo-stats",
        "/api/heatmap-detail",
        "/api/logs/export",
    ] {
        let (status, _, _) = app.get_with_cookie(path, Some(&admin_cookie)).await?;
        assert_eq!(status, StatusCode::OK, "admin path={path}");
    }

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn dashboard_cache_server_activity_and_custom_date_validation() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-a", "Admin", "admin", None)
        .await?;

    let started = format_utc(Utc::now() - Duration::hours(1));
    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','Primary','http://one')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','ju1','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","genres","directors","actors","studios") VALUES('m1','s1','jm1','Inception','Movie',7200000,'["Sci-Fi"]','["Christopher Nolan"]','["Leonardo DiCaprio"]','["Warner Bros"]')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES('p1','s1','u1','m1','DirectPlay',3600,?)"#,
    )
    .bind(&started)
    .execute(pool)
    .await?;

    // Invalid custom periods return 400
    for q in [
        "timeRange=custom",
        "from=2026-01-03&to=2026-01-01",
        "from=bad&to=2026-01-01",
    ] {
        let (status, _) = app
            .get_json(&format!("/api/dashboard?{q}"), Some(&admin))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "query={q}");
    }

    // Valid dashboard returns KPIs, serverActivity, and private cache header
    let (status, headers, bytes) = app
        .get_with_cookie("/api/dashboard?timeRange=7d", Some(&admin))
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("private, no-store")
    );
    let body: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(body["totalPlays"], 1);
    assert_eq!(body["serverActivity"][0]["serverId"], "s1");
    assert_eq!(body["serverActivity"][0]["name"], "Primary");
    assert_eq!(body["serverActivity"][0]["plays"], 1);

    // Second call hits DashboardCache with identical bytes
    let (status2, _, bytes2) = app
        .get_with_cookie("/api/dashboard?timeRange=7d", Some(&admin))
        .await?;
    assert_eq!(status2, StatusCode::OK);
    assert_eq!(bytes, bytes2);

    // Catalogue deep stats ranks by distinct catalog titles
    let (cat_status, cat_body) = app
        .get_json("/api/stats/deep?catalogue=true", Some(&admin))
        .await?;
    assert_eq!(cat_status, StatusCode::OK);
    assert_eq!(cat_body["topDirectors"][0]["name"], "Christopher Nolan");
    assert_eq!(cat_body["topDirectors"][0]["count"], 1);
    assert_eq!(cat_body["topActors"][0]["name"], "Leonardo DiCaprio");
    assert_eq!(cat_body["topStudios"][0]["name"], "Warner Bros");

    // Analysis endpoint returns content/resolutions/binge/smartInsights/deep
    let (an_status, an_body) = app.get_json("/api/stats/analysis", Some(&admin)).await?;
    assert_eq!(an_status, StatusCode::OK);
    assert_eq!(an_body["content"]["totalMedia"], 1);
    assert_eq!(an_body["content"]["uniqueGenres"], 1);
    assert_eq!(an_body["smartInsights"]["topGenres"][0]["name"], "Sci-Fi");

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn newsletter_excludes_zapping_but_preserves_downloads() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-n", "Admin", "admin", None)
        .await?;
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','Fixture','http://127.0.0.1:9')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','Film','Movie')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    for (id, method, src, dur) in [
        ("p", "DirectPlay", "playback", 3600_i64),
        ("zap", "DirectPlay", "playback", 5),
        ("download", "Download", "download", 0),
    ] {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","eventSource","durationWatched","startedAt","endedAt") VALUES(?,'s','u','m',?,?,?,?,?)"#,
        )
        .bind(id)
        .bind(method)
        .bind(src)
        .bind(dur)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;
    }

    let (status, body) = app.get_json("/api/newsletter", Some(&admin)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["totalPlays"], 2);
    assert_eq!(body["totalHours"], 1.0);

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn geo_stats_distinguishes_local_located_and_missing() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-g", "Admin", "admin", None)
        .await?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','U')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','M','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","country","city","ipAddress","playMethod") VALUES('a','s','u','m','Unknown','Unknown','192.168.1.2','DirectPlay'),('b','s','u','m','Unknown','Unknown','8.8.8.8','DirectPlay'),('c','s','u','m','France',NULL,'1.2.3.4','DirectPlay'),('d','s','u','m',NULL,NULL,NULL,'DirectPlay')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let (status, body) = app.get_json("/api/geo-stats", Some(&admin)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["totalSessions"], 4);
    assert_eq!(body["localSessions"], 1);
    assert_eq!(body["unlocatedSessions"], 2);
    assert_eq!(body["geoipAvailable"], false);
    assert_ne!(body["message"].as_str().unwrap_or(""), "");

    if let Some(locs) = body["locations"].as_array() {
        for loc in locs {
            assert_ne!(loc["country"], "Unknown");
            assert_ne!(loc["city"], "Unknown");
        }
    }

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn heatmap_detail_summary_cell_date_and_validation() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-hm", "Admin", "admin", None)
        .await?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','S','http://s')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','Matrix','Movie')"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","durationWatched","startedAt") VALUES('p1','s','u','m','DirectPlay','Web',1200,'2026-01-04T15:00:00Z')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let (bad_date, _) = app
        .get_json("/api/heatmap-detail?date=invalid", Some(&admin))
        .await?;
    assert_eq!(bad_date, StatusCode::BAD_REQUEST);

    let (bad_day, _) = app
        .get_json("/api/heatmap-detail?day=9&hour=15", Some(&admin))
        .await?;
    assert_eq!(bad_day, StatusCode::BAD_REQUEST);

    let (sum_status, sum_body) = app
        .get_json("/api/heatmap-detail?timeRange=all", Some(&admin))
        .await?;
    assert_eq!(sum_status, StatusCode::OK);
    assert_eq!(sum_body["heatmap"][0]["dayOfWeek"], 0); // 2026-01-04 is Sunday
    assert_eq!(sum_body["heatmap"][0]["hour"], 15);
    assert_eq!(sum_body["heatmap"][0]["count"], 1);

    let (date_status, date_body) = app
        .get_json("/api/heatmap-detail?date=2026-01-04", Some(&admin))
        .await?;
    assert_eq!(date_status, StatusCode::OK);
    assert_eq!(date_body["date"], "2026-01-04");
    assert_eq!(date_body["sessions"][0]["mediaTitle"], "Matrix");
    assert_eq!(date_body["sessions"][0]["durationMin"], 20);

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn history_filters_drilldowns_telemetry_and_alerts() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-h", "Admin", "admin", None)
        .await?;

    let now = format_utc(Utc::now());
    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','Server','http://server')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","durationMs","resolution","libraryName") VALUES('m','s','jm','Movie','Movie',600000,'4K','Films'),('a','s','ja','Audio','Audio',600000,NULL,'Music')"#,
        r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds") VALUES('global','{"smartSecurityThresholds":{"ipAttemptThreshold":1,"ipWindowMinutes":1440,"newCountryGraceMinutes":5}}')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","clientName","deviceName","ipAddress","country","city","durationWatched","startedAt","endedAt","audioCodec","audioLanguage","subtitleCodec","subtitleLanguage","bitrate","pauseCount","audioChanges","subtitleChanges") VALUES('p','s','u','m','DirectPlay','Jellyfin Web','Browser','8.8.8.8','France','Paris',570,?,?,'aac','fre','subrip','eng',256000,2,3,4),('pa','s','u','a','DirectPlay','Android','Phone','192.168.1.2','France','Paris',60,?,?,'flac','eng',NULL,NULL,128000,0,0,0)"#,
    )
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;
    sqlx::query(
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","metadata","createdAt") VALUES('t','s','p','audio_change',12300,'{"from":{"language":"eng"},"to":{"language":"fre"},"versionName":"Director cut","audioBitrateKbps":320}','2026-10-10T12:00:00Z')"#,
    )
    .execute(pool)
    .await?;

    for (query, want_total) in [
        ("query=8.8.8.8", 1_i64),
        ("q=browser", 0),
        ("device=Browser", 1),
        ("type=Movie,Audio", 2),
        ("audio=fre&subtitle=eng&resolution=4K", 1),
        ("audio=FR%20(aac)&subtitle=EN%20(subrip)", 1),
        ("subtitle=OFF", 0),
        ("libraryCategory=movies", 1),
        ("completion=finished", 1),
        ("completion=abandoned", 0),
        ("completion=almost", 0),
        ("completion=skipped", 1),
        ("excludeTypes=Audio", 1),
        ("excludeLibs=Films", 1),
    ] {
        let (status, body) = app
            .get_json(&format!("/api/history?days=all&{query}"), Some(&admin))
            .await?;
        assert_eq!(status, StatusCode::OK, "query={query}");
        assert_eq!(body["total"], want_total, "query={query}");

        if query == "query=8.8.8.8" {
            let item = &body["items"][0];
            assert_eq!(item["ipAddress"], "8.8.8.8");
            assert_eq!(item["resolution"], "4K");
            assert_eq!(item["pauseCount"], 2);
            assert_eq!(item["bitrate"], 256.0);
            assert_eq!(item["audioBitrateKbps"], 320.0);
            assert_eq!(item["versionName"], "Director cut");
            assert_eq!(item["telemetryEvents"].as_array().map(Vec::len), Some(1));
        }
    }

    // Alerts ignore private IP 192.168.1.2 and flag 8.8.8.8
    let (_, all_body) = app.get_json("/api/history?days=all", Some(&admin)).await?;
    assert_eq!(all_body["newCountryAlerts"], 2);
    assert_eq!(all_body["topHotIps"].as_array().map(Vec::len), Some(1));
    assert_eq!(all_body["topHotIps"][0]["ipAddress"], "8.8.8.8");

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn history_export_csv_injection_json_live_fallback_and_batch_boundary() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app
        .create_session_cookie("sess-exp", "Admin", "admin", None)
        .await?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','js','Server','http://server')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','=Alice')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","resolution") VALUES('video','s','jv','Video','Movie','4K'),('audio','s','ja','Song','Audio',NULL)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","bitrate") VALUES('v1','s','u','video','DirectPlay',125,'2020-01-02T12:00:00Z','2020-01-02T12:03:00Z',600000),('a1','s','u','audio','DirectPlay',120,'2020-01-02T12:00:00Z','2020-01-02T12:02:00Z',NULL)"#,
        r#"INSERT INTO "ActiveStream"("id","serverId","sessionId","userId","mediaId","playMethod","bitrate","audioCodec","startedAt","lastPingAt") VALUES('as1','s','sess','u','audio','DirectPlay',256000,'aac','2020-01-02','2020-01-02')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    // JSON export ignores page limit=1 and applies audio-only live fallback
    let (j_status, j_headers, j_bytes) = app
        .get_with_cookie("/api/logs/export?format=json&limit=1", Some(&admin))
        .await?;
    assert_eq!(j_status, StatusCode::OK);
    assert_eq!(
        j_headers
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some(r#"attachment; filename="jellytrack_logs_export.json""#)
    );
    let items: Vec<Value> = serde_json::from_slice(&j_bytes)?;
    assert_eq!(items.len(), 2);
    let by_id: HashMap<&str, &Value> = items
        .iter()
        .filter_map(|v| Some((v["id"].as_str()?, v)))
        .collect();
    assert!(by_id["v1"]["audioBitrateKbps"].is_null());
    assert_eq!(by_id["a1"]["audioBitrateKbps"], 256.0);
    assert_eq!(by_id["a1"]["audioCodec"], "aac");

    // CSV export has 17 columns and escapes leading '=' formula injection
    let (c_status, c_headers, c_bytes) = app
        .get_with_cookie("/api/logs/export?sort=date_asc", Some(&admin))
        .await?;
    assert_eq!(c_status, StatusCode::OK);
    assert_eq!(
        c_headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()),
        Some("text/csv; charset=utf-8")
    );
    assert_eq!(
        c_headers
            .get(CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok()),
        Some(r#"attachment; filename="jellytrack_logs_export.csv""#)
    );
    let csv_text = std::str::from_utf8(&c_bytes)?;
    let lines: Vec<&str> = csv_text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].split(',').count(), 17);
    assert!(lines[1].contains("'=Alice"));

    // Verify 501-row batch boundary retains telemetry on p500
    let mut tx = pool.begin().await?;
    for i in 0..501 {
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES(?,'s','video','DirectPlay',120,'2020-01-03T12:00:00Z','2020-01-03T12:02:00Z')"#,
        )
        .bind(format!("p{i:03}"))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    sqlx::query(
        r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","createdAt","metadata") VALUES('endbatch','s','p500','start',0,'2020-01-03T12:00:00Z','{"audioBitrateKbps":192}')"#,
    )
    .execute(pool)
    .await?;

    let (_, _, batch_bytes) = app
        .get_with_cookie(
            "/api/logs/export?format=json&dateFrom=2020-01-03&dateTo=2020-01-03&limit=1",
            Some(&admin),
        )
        .await?;
    let batch_items: Vec<Value> = serde_json::from_slice(&batch_bytes)?;
    assert_eq!(batch_items.len(), 501);
    let p500 = batch_items
        .iter()
        .find(|v| v["id"] == "p500")
        .ok_or("missing p500")?;
    assert_eq!(p500["audioBitrateKbps"], 192.0);

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn navigation_context_hides_secrets_and_honors_wrapped_boundaries() -> TestResult {
    let tz = FixedOffset::east_opt(2 * 3600).ok_or("offset")?;
    for (iso, sm, sd, em, ed, want) in [
        ("2026-10-09T12:00:00+02:00", 12, 1, 1, 31, false),
        ("2026-12-01T00:00:00+02:00", 12, 1, 1, 31, true),
        ("2026-01-09T12:00:00+02:00", 12, 1, 1, 31, false),
        ("2026-10-09T00:00:00+02:00", 10, 1, 10, 9, true),
        ("2026-10-09T00:00:01+02:00", 10, 1, 10, 9, false),
        ("2026-12-01T00:00:00+02:00", 0, 0, 0, 0, true),
    ] {
        let dt = chrono::DateTime::parse_from_rfc3339(iso)?.with_timezone(&tz);
        assert_eq!(
            historical_wrapped_visible(&dt, sm, sd, em, ed),
            want,
            "date={iso}"
        );
    }

    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let user = app
        .create_session_cookie("sess-nav", "Alice", "user", None)
        .await?;

    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","wrappedVisible","wrappedPeriodEnabled","pluginApiKey","discordWebhookUrl") VALUES('global',1,0,'secret-plugin','secret-discord')"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('a','ja','A','http://a'),('b','jb','B','http://b')"#,
    )
    .execute(pool)
    .await?;

    let (status, body) = app.get_json("/api/navigation", Some(&user)).await?;
    assert_eq!(status, StatusCode::OK);
    let obj = body.as_object().ok_or("expected object")?;
    assert_eq!(obj.len(), 3);
    assert_eq!(obj["multiServer"], true);
    assert_eq!(obj["wrappedVisible"], true);
    assert!(obj.get("pluginApiKey").is_none());

    sqlx::query(r#"UPDATE "GlobalSettings" SET "wrappedVisible"=0"#)
        .execute(pool)
        .await?;
    let (_, hidden) = app.get_json("/api/navigation", Some(&user)).await?;
    assert_eq!(hidden["wrappedVisible"], false);

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn cleanup_categories_and_wrapped_helpers_match_go_parity() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;

    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','s1','One','http://one'),('s2','s2','Two','http://two')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s1','jf-u','User')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","createdAt","durationMs","parentId") VALUES
            ('series1','s1','series','Series','Series','2020-01-01 00:00:00',NULL,NULL),
            ('series2','s2','series','Series','Series','2020-01-01 00:00:00',NULL,NULL),
            ('episode','s1','episode','Episode','Episode','2020-01-01 00:00:00',1000000,'series'),
            ('a1','s1','a1','Shared','MusicAlbum','2020-01-01 00:00:00',NULL,NULL),
            ('a2','s1','a2','Shared','MusicAlbum','2020-01-01 00:00:00',NULL,NULL)"#,
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt","endedAt","clientName","deviceName") VALUES
            ('p1','s1','u','episode','DirectPlay',100,'2025-01-02T10:00:00Z','2025-01-02T10:02:00Z','Web','TV'),
            ('p2','s1','u','episode','DirectPlay',50,'2025-01-03T10:00:00Z','2025-01-03T10:01:00Z','Web','TV')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }

    let (abandoned, duplicates) = cleanup_categories(app.tdb.db()).await?;
    assert_eq!(abandoned.len(), 1);
    assert!((abandoned[0].max_completion - 15.0).abs() < 1e-9);
    assert_eq!(abandoned[0].title, "Series — Episode");
    // MusicAlbums excluded from duplicates; Series1 + Series2 are duplicates
    assert_eq!(duplicates.len(), 2);
    assert!(duplicates.iter().all(|m| m.media_type == "Series"));

    // Custom completion rules test
    let audio_item = CleanupNavigationMedia {
        id: "aud".to_owned(),
        server_id: "s1".to_owned(),
        jellyfin_media_id: "ja".to_owned(),
        title: "Track".to_owned(),
        media_type: "Audio".to_owned(),
        duration_ms: 100_000,
        max_completion: 15.0,
        ..Default::default()
    };
    assert!(cleanup_abandoned(&audio_item, None));
    let disabled_rules = json!({ "libraries": { "music": { "completionEnabled": false } } });
    assert!(!cleanup_abandoned(&audio_item, disabled_rules.as_object()));

    // Wrapped helper returns continuous years and parent series title
    let admin_principal = Principal {
        username: "Admin".to_owned(),
        role: "admin".to_owned(),
        ..Default::default()
    };
    let mut wrapped_q = HashMap::new();
    wrapped_q.insert("year".to_owned(), "2025".to_owned());
    let resp = recovered_wrapped(
        &app.state,
        Some(&admin_principal),
        &wrapped_q,
        WrappedTarget {
            uid: "u",
            username: "User",
            jellyfin_user_id: "jf-u",
            server_id: "s1",
        },
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let wrapped_bytes = to_bytes(resp.into_body(), usize::MAX).await?;
    let wrapped: Value = serde_json::from_slice(&wrapped_bytes)?;
    assert_eq!(wrapped["totalPlays"], 1); // p2 (50s) zapped
    assert_eq!(wrapped["totalSeconds"], 100);
    assert_eq!(wrapped["topSeries"][0]["title"], "Series");
    assert_eq!(wrapped["topDevice"], "Web");
    assert_eq!(wrapped["topPhysicalDevice"], "TV");

    app.tdb.close().await?;
    Ok(())
}

#[test]
fn recorded_history_audio_bitrate_only_uses_explicit_positive_values() {
    let check = |v: Value| -> Option<f64> {
        let obj: Map<String, Value> = v.as_object()?.clone();
        recorded_history_audio_bitrate(&obj)
    };
    assert_eq!(check(json!({ "audioBitrate": 192_000.0 })), Some(192.0));
    assert_eq!(check(json!({ "audioBitrate": 256.0 })), Some(256.0));
    assert_eq!(
        check(json!({ "audioBitrateKbps": 12_000.0 })),
        Some(12_000.0)
    );
    assert_eq!(check(json!({ "bitrate": 256_000.0 })), None);
    assert_eq!(check(json!({ "audioBitrateKbps": -128.0 })), None);
    assert_eq!(check(json!({ "audioBitrateKbps": "256" })), None);
}
