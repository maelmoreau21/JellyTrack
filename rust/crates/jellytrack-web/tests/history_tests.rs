//! Integration tests for `/api/history`, `/api/logs/export` and their enrichment.
//!
//! Mirrors Go's `history_handlers_test.go`, `history_recovery_test.go`,
//! `history_export_test.go`, and `history_audio_parity_test.go`.

mod support;

use std::collections::HashMap;

use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use chrono::Utc;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase, format_utc};
use jellytrack_web::enrichment::{MediaLineage, MediaRef, recorded_history_audio_bitrate};
use jellytrack_web::library_access::SqlFilterClause;
use serde_json::{Map, Value, json};

use support::{TestApp, TestResult};

#[tokio::test]
async fn history_filters_drilldowns_telemetry_and_alerts() -> TestResult {
    let app = TestApp::new().await?;
    let pool = app.tdb.as_sqlite().ok_or("sqlite pool")?;
    let admin = app.create_session_cookie("Admin", "admin").await?;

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
    let admin = app.create_session_cookie("Admin", "admin").await?;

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

/// Runs portable statements on either driver.
async fn seed(db: &Database, statements: &[&'static str]) -> TestResult {
    for &sql in statements {
        match db {
            Database::Sqlite(pool) => sqlx::query(sql).execute(pool).await.map(|_| ())?,
            Database::Postgres(pool) => sqlx::query(sql).execute(pool).await.map(|_| ())?,
        }
    }
    Ok(())
}

/// Two servers sharing remote IDs, so a lookup by ID alone mixes their titles.
const LINEAGE_SEED: &[&str] = &[
    r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','j1','One','http://one'),('s2','j2','Two','http://two')"#,
    r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","parentId","artist","libraryName") VALUES
        ('show1','s1','show','Show One','Series',NULL,NULL,'Shows'),
        ('season1','s1','season','Season One','Season','show',NULL,'Seasons'),
        ('ep1','s1','ep','Episode','Episode','season',NULL,'Shows'),
        ('extra1','s1','extra','Extra','Video','season',NULL,'Shows'),
        ('show2','s2','show','Show Two','Series',NULL,NULL,'Shows'),
        ('season2','s2','season','Season Two','Season','show',NULL,'Seasons'),
        ('ep2','s2','ep','Episode','Episode','season',NULL,'Shows'),
        ('album','s1','album','Album','MusicAlbum',NULL,'Album artist','Music'),
        ('track','s1','track','Track','Audio','album',NULL,'Music'),
        ('film','s1','film','Film','Movie',NULL,NULL,'Films')"#,
    r#"INSERT INTO "PlaybackHistory"("id","serverId","mediaId","playMethod","durationWatched","startedAt","endedAt") VALUES
        ('ep1','s1','ep1','DirectPlay',120,'2026-01-02T03:04:05.12Z','2026-01-02T04:00:00Z'),
        ('ep2','s2','ep2','DirectPlay',120,'2026-01-02T03:04:05Z','2026-01-02T04:00:00Z'),
        ('extra1','s1','extra1','DirectPlay',120,'2026-01-02T03:04:05Z','2026-01-02T04:00:00Z'),
        ('track','s1','track','DirectPlay',120,'2026-01-02T03:04:05Z','2026-01-02T04:00:00Z'),
        ('film','s1','film','DirectPlay',120,'2026-01-02T03:04:05Z',NULL)"#,
    r#"INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs","createdAt") VALUES('t','s1','ep1','pause',0,'2026-01-02T03:05:00Z')"#,
];

async fn assert_history_lineage_and_timestamps(app: &TestApp) -> TestResult {
    seed(app.tdb.db(), LINEAGE_SEED).await?;
    let admin = app.create_session_cookie("Admin", "admin").await?;

    let (status, body) = app.get_json("/api/history?days=all", Some(&admin)).await?;
    assert_eq!(status, StatusCode::OK);
    let items: HashMap<&str, &Value> = body["items"]
        .as_array()
        .ok_or("items")?
        .iter()
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect();
    for (id, subtitle) in [
        ("ep1", "Show One — Season One"),
        ("ep2", "Show Two — Season Two"),
        ("extra1", "Season One"),
        ("track", "Album artist — Album"),
        ("film", ""),
    ] {
        assert_eq!(items[id]["mediaSubtitle"], subtitle, "item={id}");
    }

    // Browsers parse RFC 3339 only, whatever text the database prints.
    assert_eq!(items["ep1"]["startedAt"], "2026-01-02T03:04:05.12Z");
    assert_eq!(items["ep1"]["endedAt"], "2026-01-02T04:00:00Z");
    assert!(items["film"]["endedAt"].is_null());
    assert_eq!(
        items["ep1"]["telemetryEvents"][0]["createdAt"],
        "2026-01-02T03:05:00Z"
    );
    let (_, _, csv) = app
        .get_with_cookie("/api/logs/export", Some(&admin))
        .await?;
    assert!(std::str::from_utf8(&csv)?.contains("ep1,2026-01-02T03:04:05.12Z,"));

    // A series in a library the viewer cannot see must not leak its title.
    let access = SqlFilterClause {
        clause: r#"m."libraryName" <> ?"#.to_owned(),
        args: vec!["Shows".to_owned()],
    };
    let episode = MediaRef {
        server_id: "s1",
        kind: "Episode",
        parent_id: "season",
    };
    let lineage = MediaLineage::load(app.tdb.db(), &access, std::iter::once(episode)).await;
    assert_eq!(lineage.subtitle(&episode, ""), "Season One");
    Ok(())
}

#[tokio::test]
async fn history_resolves_parents_per_server_and_prints_rfc3339() -> TestResult {
    let app = TestApp::new().await?;
    assert_history_lineage_and_timestamps(&app).await?;
    app.tdb.close().await?;

    if let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV).await? {
        let app = TestApp::on(tdb)?;
        assert_history_lineage_and_timestamps(&app).await?;
        app.tdb.close().await?;
    }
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
