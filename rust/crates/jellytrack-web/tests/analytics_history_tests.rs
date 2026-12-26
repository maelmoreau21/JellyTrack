//! Integration tests for `jellytrack_web::routes::analytics_history`.
//!
//! Mirrors Go's `analytics_recovery_test.go`, `geo_recovery_test.go`,
//! `navigation_test.go`, and `navigation_cleanup_test.go`.

mod support;

use std::collections::HashMap;

use axum::body::to_bytes;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use chrono::{Duration, FixedOffset, SecondsFormat, Utc};
use jellytrack_auth::Principal;
use jellytrack_db::format_utc;
use jellytrack_web::routes::analytics_history::{
    WrappedTarget, historical_wrapped_visible, recovered_wrapped,
};
use serde_json::Value;

use support::{TestApp, TestResult};

#[tokio::test]
async fn auth_and_admin_middleware_enforced_on_all_routes() -> TestResult {
    let app = TestApp::new().await?;
    let user_cookie = app.create_session_cookie("Alice", "user").await?;
    let admin_cookie = app.create_session_cookie("Admin", "admin").await?;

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
    let admin = app.create_session_cookie("Admin", "admin").await?;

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
        "timeRange=abc",
    ] {
        let (status, body) = app
            .get_json(&format!("/api/dashboard?{q}"), Some(&admin))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "query={q}");
        if q == "timeRange=abc" {
            assert_eq!(body["error"], "Période invalide.");
        }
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
async fn binge_analysis_ignores_unknown_viewers() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app.create_session_cookie("Admin", "admin").await?;
    for q in [
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','jf','S','http://s')"#,
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','User')"#,
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","parentId") VALUES('known','s','k','Known','Episode','season-k'),('unknown','s','x','Unknown','Episode','season-x')"#,
    ] {
        sqlx::query(q).execute(pool).await?;
    }
    for (media, user) in [("known", Some("u")), ("unknown", None)] {
        for episode in 0..3 {
            let started = Utc::now() - Duration::hours(5) + Duration::minutes(30 * episode);
            sqlx::query(
                r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","durationWatched","startedAt") VALUES(?,'s',?,?,'DirectPlay',1500,?)"#,
            )
            .bind(format!("{media}{episode}"))
            .bind(user)
            .bind(media)
            .bind(format_utc(started))
            .execute(pool)
            .await?;
        }
    }

    let (status, body) = app.get_json("/api/stats/analysis", Some(&admin)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["binge"]["totalBingeSessionsMonth"], 1);
    assert_eq!(body["binge"]["allBingedSeries"][0]["seriesTitle"], "Known");

    app.tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn newsletter_excludes_zapping_but_preserves_downloads() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app.create_session_cookie("Admin", "admin").await?;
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
    let admin = app.create_session_cookie("Admin", "admin").await?;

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
    let admin = app.create_session_cookie("Admin", "admin").await?;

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

    for (hour, want) in [(15, 1), (16, 0)] {
        let uri = format!("/api/heatmap-detail?timeRange=all&day=0&hour={hour}");
        let (status, body) = app.get_json(&uri, Some(&admin)).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["sessions"].as_array().map(Vec::len), Some(want));
    }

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
        // 29 February does not exist in 2027: the window ends on 1 March.
        ("2026-12-15T12:00:00+02:00", 12, 1, 2, 29, true),
        ("2026-11-30T12:00:00+02:00", 12, 1, 2, 29, false),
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
    let user = app.create_session_cookie("Alice", "user").await?;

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
    assert_eq!(obj.len(), 5);
    assert_eq!(obj["multiServer"], true);
    assert_eq!(obj["wrappedVisible"], true);
    assert!(obj["newsletterVisible"].is_boolean());
    assert!(obj["newsletterPost"].is_boolean());
    assert!(obj.get("pluginApiKey").is_none());
    assert!(obj.get("discordWebhookUrl").is_none());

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

    let admin = app.create_session_cookie("Admin", "admin").await?;
    let (status, cleanup) = app.get_json("/api/admin/cleanup", Some(&admin)).await?;
    assert_eq!(status, StatusCode::OK);
    let abandoned = cleanup["abandonedMedia"]
        .as_array()
        .ok_or("abandoned list")?;
    let duplicates = cleanup["duplicateMedia"]
        .as_array()
        .ok_or("duplicate list")?;
    assert_eq!(abandoned.len(), 1);
    assert_eq!(abandoned[0]["maxCompletion"], 15.0);
    assert_eq!(abandoned[0]["title"], "Series — Episode");
    // MusicAlbums excluded from duplicates; Series1 + Series2 are duplicates
    assert_eq!(duplicates.len(), 2);
    assert!(duplicates.iter().all(|m| m["type"] == "Series"));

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
