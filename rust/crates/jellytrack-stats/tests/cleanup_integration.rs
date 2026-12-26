//! SQLite integration tests for `jellytrack_stats::cleanup`.
//!
//! Mirrors Go's `internal/cleanup/cleanup_test.go`.

use chrono::{Duration, TimeZone, Utc};
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase, format_utc};
use jellytrack_stats::cleanup::{
    cleanup_orphaned_sessions, consolidate_playback_history, purge_expired, telemetry_retention,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn cleanup_and_consolidation() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb
        .as_sqlite()
        .ok_or("expected sqlite pool in test database")?;

    // Seed server, user, media
    sqlx::query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv1','jsrv1','Test Server','http://localhost')"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u1','srv1','ju1','TestUser')"#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES ('m1','srv1','jm1','Big Movie','Movie',7200000)"#,
    )
    .execute(pool)
    .await?;

    // 1. Test cleanup_orphaned_sessions
    let stale_ping = format_utc(Utc::now() - Duration::hours(1));
    sqlx::query(
        r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playMethod","lastPingAt") VALUES ('str1','srv1','sess1','u1','m1','DirectPlay',?)"#,
    )
    .bind(&stale_ping)
    .execute(pool)
    .await?;

    let stale_start = format_utc(Utc::now() - Duration::hours(2));
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","startedAt","endedAt","durationWatched") VALUES ('ph1','srv1','u1','m1','DirectPlay',?,NULL,300)"#,
    )
    .bind(&stale_start)
    .execute(pool)
    .await?;

    let orphaned = cleanup_orphaned_sessions(tdb.db(), 600).await?;
    assert_eq!(orphaned.deleted_streams, 1);
    assert_eq!(orphaned.closed_sessions, 1);

    // 2. Test consolidate_playback_history with dedicated media m2
    sqlx::query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES ('m2','srv1','jm2','Second Movie','Movie',7200000)"#,
    )
    .execute(pool)
    .await?;

    let t1 = Utc::now() - Duration::minutes(30);
    let t2 = t1 + Duration::minutes(10);
    let t3 = t2 + Duration::minutes(5);
    let t4 = t3 + Duration::minutes(10);

    sqlx::query(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","startedAt","endedAt","durationWatched","pauseCount") VALUES
        ('p_a','srv1','u1','m2','DirectPlay',?,?,600,1),
        ('p_b','srv1','u1','m2','DirectPlay',?,?,600,0)"#,
    )
    .bind(format_utc(t1))
    .bind(format_utc(t2))
    .bind(format_utc(t3))
    .bind(format_utc(t4))
    .execute(pool)
    .await?;

    let consolidated = consolidate_playback_history(tdb.db(), 60).await?;
    assert_eq!(consolidated.clusters_merged, 1);
    assert_eq!(consolidated.sessions_pruned, 1);

    let (dur, pauses): (i64, i32) = sqlx::query_as(
        r#"SELECT "durationWatched", "pauseCount" FROM "PlaybackHistory" WHERE "id" = 'p_a'"#,
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(dur, 1200);
    assert_eq!(pauses, 2); // 1 original + 1 merged gap

    // 3. Test telemetry_retention
    let old_date = format_utc(Utc::now() - Duration::days(100));
    sqlx::query(
        r#"INSERT INTO "TelemetryEvent" ("id","serverId","playbackId","eventType","positionMs","createdAt") VALUES ('t1','srv1','p_a','pause',1000,?)"#,
    )
    .bind(&old_date)
    .execute(pool)
    .await?;

    let deleted_tel = telemetry_retention(tdb.db(), 90).await?;
    assert_eq!(deleted_tel, 1);

    tdb.close().await?;
    Ok(())
}

/// The plugin writes `lastPingAt` with `CURRENT_TIMESTAMP`, which SQLite prints
/// with a space where bound parameters use `T`.
async fn assert_live_stream_survives(db: &Database) -> TestResult {
    let statements = [
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('s','j','S','http://s')"#,
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u','s','ju','U')"#,
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('live','s','1','Live','Movie'),('old','s','2','Old','Movie')"#,
        r#"INSERT INTO "ActiveStream" ("id","serverId","sessionId","userId","mediaId","playMethod","lastPingAt") VALUES ('live','s','live','u','live','DirectPlay',CURRENT_TIMESTAMP),('old','s','old','u','old','DirectPlay','2020-01-01T00:00:00Z')"#,
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","startedAt") VALUES ('live','s','u','live','DirectPlay',CURRENT_TIMESTAMP),('old','s','u','old','DirectPlay',CURRENT_TIMESTAMP)"#,
    ];
    let still_open = r#"SELECT "id" FROM "PlaybackHistory" WHERE "endedAt" IS NULL"#;
    for sql in statements {
        match db {
            Database::Sqlite(pool) => sqlx::query(sql).execute(pool).await.map(|_| ())?,
            Database::Postgres(pool) => sqlx::query(sql).execute(pool).await.map(|_| ())?,
        }
    }

    let result = cleanup_orphaned_sessions(db, 600).await?;
    assert_eq!(result.deleted_streams, 1);
    assert_eq!(result.closed_sessions, 1);
    let open: Vec<String> = match db {
        Database::Sqlite(pool) => sqlx::query_scalar(still_open).fetch_all(pool).await?,
        Database::Postgres(pool) => sqlx::query_scalar(still_open).fetch_all(pool).await?,
    };
    assert_eq!(open, ["live"]);
    Ok(())
}

#[tokio::test]
async fn orphan_cleanup_keeps_streams_pinged_by_the_plugin() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    assert_live_stream_survives(tdb.db()).await?;
    tdb.close().await?;

    if let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV).await? {
        assert_live_stream_survives(tdb.db()).await?;
        tdb.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn orphan_cleanup_keeps_an_end_written_by_a_stop_event() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb.as_sqlite().ok_or("expected sqlite pool")?;
    for sql in [
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('s','j','S','http://s')"#,
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('m','s','1','M','Movie')"#,
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","mediaId","playMethod","startedAt","durationWatched") VALUES ('a','s','m','DirectPlay','2026-01-01T00:00:00Z',10),('b','s','m','DirectPlay','2026-01-01T00:00:00Z',10)"#,
        // Closing `a` stops `b`, as a stop event landing during the loop would.
        r#"CREATE TRIGGER "stopDuringCleanup" AFTER UPDATE ON "PlaybackHistory" WHEN NEW."id"='a' BEGIN UPDATE "PlaybackHistory" SET "endedAt"='2026-01-01T01:00:00Z', "durationWatched"=3600 WHERE "id"='b'; END"#,
    ] {
        sqlx::query(sql).execute(pool).await?;
    }

    let result = cleanup_orphaned_sessions(tdb.db(), 600).await?;
    assert_eq!(result.closed_sessions, 1);
    let kept: (String, i64) = sqlx::query_as(
        r#"SELECT "endedAt", "durationWatched" FROM "PlaybackHistory" WHERE "id"='b'"#,
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(kept, ("2026-01-01T01:00:00Z".to_owned(), 3600));

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn consolidation_keeps_real_views() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb
        .as_sqlite()
        .ok_or("expected sqlite pool in test database")?;

    for query in [
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('s','j','S','http://s')"#,
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u','s','ju','U')"#,
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","durationMs") VALUES ('song','s','1','Song','Audio',180000),('film','s','2','Film','Movie',6000000),('short','s','3','Short','Movie',600000)"#,
    ] {
        sqlx::query(query).execute(pool).await?;
    }

    let start = Utc
        .with_ymd_and_hms(2026, 5, 1, 20, 0, 0)
        .single()
        .ok_or("invalid date")?;

    let plays = [
        ("song1", "song", "playback", 0_i64, 60_i64),
        ("song2", "song", "playback", 3, 60),
        ("film1", "film", "playback", 0, 1200),
        ("film2", "film", "playback", 30, 1200),
        ("filmDownload", "film", "download", 40, 6000),
        ("short1", "short", "playback", 0, 600),
        ("short2", "short", "playback", 15, 600),
    ];

    for (id, media, source, minute, seconds) in plays {
        let at = start + Duration::minutes(minute);
        let ended = at + Duration::seconds(seconds);
        sqlx::query(
            r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","startedAt","endedAt","durationWatched") VALUES (?,'s','u',?,'DirectPlay',?,?,?,?)"#,
        )
        .bind(id)
        .bind(media)
        .bind(source)
        .bind(format_utc(at))
        .bind(format_utc(ended))
        .bind(seconds)
        .execute(pool)
        .await?;
    }

    let res = consolidate_playback_history(tdb.db(), 60).await?;
    assert_eq!(res.clusters_merged, 1);
    assert_eq!(res.sessions_pruned, 1);

    let left: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "PlaybackHistory" WHERE "id" IN ('song1','song2','film1','filmDownload','short1','short2')"#,
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(left, 6);

    tdb.close().await?;
    Ok(())
}

#[tokio::test]
async fn purge_keeps_what_is_still_useful() -> TestResult {
    let tdb = TestDatabase::sqlite_memory().await?;
    let pool = tdb
        .as_sqlite()
        .ok_or("expected sqlite pool in test database")?;

    sqlx::query(r#"INSERT INTO "SystemHealthState" ("id") VALUES ('global')"#)
        .execute(pool)
        .await?;

    for days in [-400_i64, 10_i64] {
        let ts = format_utc(Utc::now() + Duration::days(days));
        sqlx::query(
            r#"INSERT INTO "AuthSession" ("id","username","role","expiresAt") VALUES (?,'u','user',?)"#,
        )
        .bind(&ts)
        .bind(&ts)
        .execute(pool)
        .await?;
        sqlx::query(r#"INSERT INTO "AdminAuditLog" ("id","action","createdAt") VALUES (?,'x',?)"#)
            .bind(&ts)
            .bind(&ts)
            .execute(pool)
            .await?;
        sqlx::query(
            r#"INSERT INTO "SystemHealthEvent" ("id","source","kind","message","createdAt") VALUES (?,'monitor','monitor_ping','x',?)"#,
        )
        .bind(&ts)
        .bind(&ts)
        .execute(pool)
        .await?;
    }

    let purged = purge_expired(tdb.db()).await?;
    assert_eq!(purged, 3);

    tdb.close().await?;
    Ok(())
}
