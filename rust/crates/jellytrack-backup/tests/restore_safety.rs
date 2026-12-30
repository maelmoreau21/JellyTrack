#![allow(clippy::unwrap_used)]

//! On SQLite and PostgreSQL, a refused backup changes nothing, and a complete one
//! keeps every credential when it moves to the other database.

use jellytrack_backup::{
    BackupKey, BackupKeyRing, RestoreMode, create_encrypted_backup_with_key,
    export_global_settings, restore_backup_buffer, restore_backup_buffer_with_keys,
};
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};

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

async fn postgres() -> Option<TestDatabase> {
    TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
}

const KEPT: &str = r#"SELECT "name" FROM "Server" WHERE "id"='keep'"#;

async fn check_refused_backups(db: &Database) {
    run(db, r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('keep','keep','Keep','http://fixture')"#).await;

    for payload in [
        "{}",
        "null",
        r#"{"unrelated":true}"#,
        r#"{"servers":null}"#,
        r#"{"servers":[{}]}"#,
        r#"{"servers":[],"users":["invalid"]}"#,
        r#"{"servers":[],"media":{}}"#,
        r#"{"settings":{"defaultLocale":"en"},"users":[]}"#,
        r#"{"servers":[],"telemetryEvents":[{"id":"e","serverId":"missing","playbackId":"missing"}]}"#,
        r#"{"servers":[],"dailyStats":[{"id":"duplicate","date":"2026-10-14"},{"id":"duplicate","date":"2026-10-14"}]}"#,
        r#"{"servers":[],"adminAuditLogs":[{"id":"duplicate","action":"TEST"},{"id":"duplicate","action":"TEST"}]}"#,
        // The tables are already replaced when the settings turn out to be invalid.
        r#"{"servers":[],"settings":{"defaultLocale":null}}"#,
        r#"{"snapshotFormat":1,"servers":[],"users":[],"media":[],"playbackHistory":[],"telemetryEvents":[],"dailyStats":[],"adminAuditLogs":[],"personAccounts":[],"settings":{"defaultLocale":null}}"#,
    ] {
        assert!(
            restore_backup_buffer(db, payload, 0).await.is_err(),
            "invalid backup accepted: {payload}"
        );
        assert_eq!(text(db, KEPT).await, "Keep", "changed by {payload}");
    }

    // Settings alone never clear the rest.
    let mode = restore_backup_buffer(db, r#"{"settings":{"defaultLocale":"en"}}"#, 0)
        .await
        .unwrap();
    assert_eq!(mode, RestoreMode::Json);
    assert_eq!(text(db, KEPT).await, "Keep");
    assert_eq!(
        text(db, r#"SELECT "defaultLocale" FROM "GlobalSettings""#).await,
        "en"
    );
}

#[tokio::test]
async fn a_refused_backup_changes_nothing() {
    let sqlite = TestDatabase::sqlite_temp().await.unwrap();
    check_refused_backups(&sqlite).await;
    sqlite.close().await.unwrap();

    if let Some(postgres) = postgres().await {
        check_refused_backups(&postgres).await;
        postgres.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_encrypted_backup_moves_every_credential_between_databases() {
    let Some(source) = postgres().await else {
        return;
    };
    run(&source, r#"
        INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','j','Server','http://server','private-server-key');
        INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","genres","isAvailable") VALUES('m','s','jm','Film','Movie',ARRAY['Drama','L''été, "noir"'],0);
        INSERT INTO "GlobalSettings"("id","pluginApiKey","pluginPreviousApiKey","pluginKeyExpiresAt","discordWebhookUrl","ssoSettings","excludedLibraries","pluginAutoRotateEnabled","newsletterAccess")
        VALUES('global','private-plugin-key','private-old-key','2027-01-02T03:04:05Z','private-webhook','{"clientSecret":"private-oidc-key"}',ARRAY['Privé'],TRUE,'post');
    "#).await;
    let expected = export_global_settings(&source).await.unwrap();

    let key = BackupKey::from_bytes([42; 32]);
    let ring = BackupKeyRing::from_keys(Some(key.clone()), Vec::new());
    let sqlite = TestDatabase::sqlite_temp().await.unwrap();
    let postgres = postgres().await.unwrap();
    for (from, to) in [(&source, &sqlite), (&sqlite, &postgres)] {
        let backup = create_encrypted_backup_with_key(from, &key).await.unwrap();
        restore_backup_buffer_with_keys(to, backup, 0, Some(&ring))
            .await
            .unwrap();
        assert_eq!(
            text(to, r#"SELECT "jellyfinApiKey" FROM "Server""#).await,
            "private-server-key"
        );
        assert_eq!(
            text(to, r#"SELECT CAST("isAvailable" AS TEXT) FROM "Media""#).await,
            "0"
        );
        let restored = export_global_settings(to).await.unwrap();
        for field in [
            "pluginApiKey",
            "pluginPreviousApiKey",
            "discordWebhookUrl",
            "ssoSettings",
            "excludedLibraries",
            "pluginAutoRotateEnabled",
            "newsletterAccess",
        ] {
            assert_eq!(restored[field], expected[field], "{field}");
        }
        assert_eq!(
            jellytrack_db::api_time(restored["pluginKeyExpiresAt"].as_str().unwrap().to_owned()),
            "2027-01-02T03:04:05Z"
        );
    }
    assert_eq!(
        text(&postgres, r#"SELECT "genres"::text FROM "Media""#).await,
        r#"{Drama,"L'été, \"noir\""}"#
    );
    for db in [source, sqlite, postgres] {
        db.close().await.unwrap();
    }
}
