#![allow(clippy::unwrap_used)]

//! Backups across schema versions and databases: rows keep every column they have, and
//! columns added since an older backup take their default.

use jellytrack_backup::{
    BackupKey, BackupKeyRing, create_zip_backup, restore_backup_buffer,
    restore_backup_buffer_with_keys,
};
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use serde_json::json;

const SEED: &str = r#"
INSERT INTO "Server"("id","jellyfinServerId","name","url","provider","allowAuthFallback") VALUES('s','j','One','http://one','emby',TRUE);
INSERT INTO "User"("id","serverId","jellyfinUserId","username","lastActive") VALUES('u','s','ju','Alice','2026-01-02T03:04:05Z');
INSERT INTO "PersonAccount"("accountId","personId","createdAt") VALUES('u','p','2026-01-02T03:04:05Z');
INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","size") VALUES('m','s','jm','Film','Movie',9007199254740993);
INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","startedAt","maxPlaybackRate") VALUES('h','s','u','m','DirectPlay','2026-01-02T03:04:05Z',1.5);
INSERT INTO "TelemetryEvent"("id","serverId","playbackId","eventType","positionMs") VALUES('t','s','h','progress',42);
INSERT INTO "DailyStats"("id","date","userId","totalPlays") VALUES('d','2026-01-02','u',3);
INSERT INTO "AdminAuditLog"("id","action","details") VALUES('a','LOGIN','{"ip":"127.0.0.1"}');
INSERT INTO "GlobalSettings"("id","defaultLocale","wrappedVisible") VALUES('global','de',FALSE);
"#;

async fn run(db: &Database, sql: &'static str) {
    match db {
        Database::Sqlite(pool) => sqlx::raw_sql(sql).execute(pool).await.map(|_| ()),
        Database::Postgres(pool) => sqlx::raw_sql(sql).execute(pool).await.map(|_| ()),
    }
    .unwrap();
}

async fn text(db: &Database, sql: &'static str) -> String {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
    }
    .unwrap()
}

async fn check_restored(db: &Database) {
    assert_eq!(text(db, r#"SELECT "provider" FROM "Server""#).await, "emby");
    assert_eq!(
        text(db, r#"SELECT CAST("size" AS TEXT) FROM "Media""#).await,
        "9007199254740993"
    );
    assert_eq!(
        text(
            db,
            r#"SELECT CAST("positionMs" AS TEXT) FROM "TelemetryEvent""#
        )
        .await,
        "42"
    );
    assert_eq!(
        text(db, r#"SELECT CAST("date" AS TEXT) FROM "DailyStats""#).await,
        "2026-01-02"
    );
    assert_eq!(
        text(db, r#"SELECT "defaultLocale" FROM "GlobalSettings""#).await,
        "de"
    );
    let started = text(
        db,
        r#"SELECT CAST("startedAt" AS TEXT) FROM "PlaybackHistory""#,
    )
    .await;
    assert_eq!(jellytrack_db::api_time(started), "2026-01-02T03:04:05Z");
}

/// A `snapshotFormat = 1` backup taken before migrations 011 and 012.
async fn check_old_snapshot(db: &Database) {
    let backup = json!({
        "snapshotFormat": 1,
        "servers": [{"id": "s", "jellyfinServerId": "j", "name": "One", "url": "http://one"}],
        "users": [],
        "media": [{"id": "m", "serverId": "s", "jellyfinMediaId": "jm", "title": "Film", "type": "Movie"}],
        "playbackHistory": [{"id": "h", "serverId": "s", "mediaId": "m", "playMethod": "DirectPlay", "startedAt": "2026-01-02 03:04:05"}],
        "telemetryEvents": [], "dailyStats": [], "adminAuditLogs": [], "personAccounts": [],
        "settings": {}
    });
    restore_backup_buffer(db, backup.to_string(), 0)
        .await
        .unwrap();
    assert_eq!(
        text(db, r#"SELECT "provider" FROM "Server""#).await,
        "jellyfin"
    );
    if matches!(db, Database::Sqlite(_)) {
        assert_eq!(
            text(db, r#"SELECT "startedAt" FROM "PlaybackHistory""#).await,
            "2026-01-02T03:04:05Z"
        );
    }
}

#[tokio::test]
async fn sqlite_round_trip_and_old_snapshot() {
    let tdb = TestDatabase::sqlite_temp().await.unwrap();
    run(tdb.db(), SEED).await;
    let backup = create_zip_backup(tdb.db()).await.unwrap();
    restore_backup_buffer(tdb.db(), backup, 0).await.unwrap();
    check_restored(tdb.db()).await;
    check_old_snapshot(tdb.db()).await;
}

#[tokio::test]
async fn postgres_and_sqlite_exchange_backups() {
    let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    let sqlite = TestDatabase::sqlite_temp().await.unwrap();
    run(postgres.db(), SEED).await;

    let from_postgres = create_zip_backup(postgres.db()).await.unwrap();
    restore_backup_buffer(sqlite.db(), from_postgres, 0)
        .await
        .unwrap();
    check_restored(sqlite.db()).await;

    let from_sqlite = create_zip_backup(sqlite.db()).await.unwrap();
    restore_backup_buffer(postgres.db(), from_sqlite, 0)
        .await
        .unwrap();
    check_restored(postgres.db()).await;
    check_old_snapshot(postgres.db()).await;

    let legacy = r#"{
        "servers": [{"id": "s", "name": "One", "url": "http://one"}],
        "users": [{"id": "u", "serverId": "s", "username": "Alice", "lastActive": "2026-01-02 03:04:05"}],
        "media": [{"id": "m", "serverId": "s", "title": "Film", "type": "Movie", "genres": ["Drama"]}],
        "playbackHistory": [{"id": "h", "serverId": "s", "userId": "u", "mediaId": "m", "startedAt": "2026-01-02 03:04:05"}],
        "telemetryEvents": [{"id": "t", "serverId": "s", "playbackId": "h", "positionMs": 42}],
        "dailyStats": [{"id": "d", "date": "2026-01-02", "userId": "u", "totalPlays": 3}],
        "adminAuditLogs": [{"id": "a", "action": "LOGIN", "details": {"ip": "127.0.0.1"}}],
        "personAccounts": [{"accountId": "u", "personId": "p"}],
        "settings": {"defaultLocale": "de"}
    }"#;
    restore_backup_buffer(postgres.db(), legacy, 0)
        .await
        .unwrap();
    assert_eq!(
        text(postgres.db(), r#"SELECT "personId" FROM "PersonAccount""#).await,
        "p"
    );
    postgres.close().await.unwrap();
}

/// Archives produced by the released 3.0.0 (plain), 3.1.0 (encryption v1) and 3.4.0
/// (encryption v2) binaries, before the backend was rewritten. Never regenerate them.
/// The PostgreSQL 3.1.0 one was taken on a server whose time zone is not UTC.
const RELEASED: [(&str, &[u8]); 5] = [
    (
        "3.0.0 sqlite",
        include_bytes!("fixtures/release-3.0.0-sqlite.zip"),
    ),
    (
        "3.1.0 sqlite",
        include_bytes!("fixtures/release-3.1.0-sqlite.jtb"),
    ),
    (
        "3.1.0 postgres",
        include_bytes!("fixtures/release-3.1.0-postgres.jtb"),
    ),
    (
        "3.4.0 sqlite",
        include_bytes!("fixtures/release-3.4.0-sqlite.jtb"),
    ),
    (
        "3.4.0 postgres",
        include_bytes!("fixtures/release-3.4.0-postgres.jtb"),
    ),
];

async fn check_released_archives(db: &Database) {
    let ring = BackupKeyRing::from_keys(Some(BackupKey::from_bytes([42; 32])), Vec::new());
    let genres = match db {
        Database::Sqlite(_) => r#"SELECT "genres" FROM "Media""#,
        Database::Postgres(_) => r#"SELECT to_json("genres")::text FROM "Media""#,
    };
    let secret = match db {
        Database::Sqlite(_) => {
            r#"SELECT json_extract("ssoSettings",'$.clientSecret') FROM "GlobalSettings""#
        }
        Database::Postgres(_) => r#"SELECT "ssoSettings"->>'clientSecret' FROM "GlobalSettings""#,
    };
    for (release, archive) in RELEASED {
        let restored = restore_backup_buffer_with_keys(db, archive, 0, Some(&ring)).await;
        assert!(restored.is_ok(), "{release}: {restored:?}");
        for (sql, expected) in [
            (r#"SELECT "url" FROM "Server""#, "http://one?a=1&b=2"),
            (r#"SELECT "username" FROM "User""#, "Alice"),
            (
                r#"SELECT CAST("size" AS TEXT) FROM "Media""#,
                "9007199254740993",
            ),
            (genres, r#"["Drama","L'été <\"noir\"> & co"]"#),
            (
                r#"SELECT CAST("durationWatched" AS TEXT) FROM "PlaybackHistory""#,
                "3600",
            ),
            (
                r#"SELECT CAST("maxPlaybackRate" AS TEXT) FROM "PlaybackHistory""#,
                "1.5",
            ),
            (r#"SELECT "defaultLocale" FROM "GlobalSettings""#, "de"),
            (
                r#"SELECT "pluginApiKey" FROM "GlobalSettings""#,
                "plugin-key",
            ),
            (secret, "oidc-key"),
        ] {
            assert_eq!(text(db, sql).await, expected, "{release}: {sql}");
        }
        let started = text(
            db,
            r#"SELECT CAST("startedAt" AS TEXT) FROM "PlaybackHistory""#,
        )
        .await;
        // SQLite compares this text with UTC bounds.
        assert!(
            started.starts_with("2026-01-02T03:04:05.25")
                || started.starts_with("2026-01-02 03:04:05.25"),
            "{release}: {started}"
        );
        // Version 3.0.0 only exported these five tables.
        if release != "3.0.0 sqlite" {
            assert_eq!(
                text(db, r#"SELECT "jellyfinApiKey" FROM "Server""#).await,
                "server-key"
            );
            assert_eq!(
                text(db, r#"SELECT "personId" FROM "PersonAccount""#).await,
                "p"
            );
            assert_eq!(
                text(db, r#"SELECT "metadata" FROM "TelemetryEvent""#).await,
                r#"{"from":"fr"}"#
            );
        }
    }
}

#[tokio::test]
async fn archives_of_released_versions_restore_on_both_databases() {
    let sqlite = TestDatabase::sqlite_temp().await.unwrap();
    check_released_archives(&sqlite).await;
    sqlite.close().await.unwrap();

    if let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    {
        check_released_archives(&postgres).await;
        postgres.close().await.unwrap();
    }
}

/// On the single worker of a one-CPU container, decoding must not hold the HTTP server.
#[tokio::test]
async fn restore_decodes_off_the_async_worker() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let mut restore = std::pin::pin!(restore_backup_buffer(tdb.db(), "not a backup", 0));
    tokio::select! {
        biased;
        _ = &mut restore => panic!("the backup was decoded on the async worker"),
        () = std::future::ready(()) => {}
    }
    assert!(restore.await.is_err());
}
