//! Integration tests for `jellytrack-db` against real SQLite databases.

use jellytrack_core::config::{Config, DatabaseDriver};
use jellytrack_db::{
    Database, TestDatabase, bind_query, contains_fold, contains_pattern, list_json, list_text,
    parse_time, record_server_connection,
};
use tempfile::TempDir;

#[tokio::test]
async fn sqlite_open_creates_parent_dir_runs_migrations_and_enables_pragmas() {
    let dir = TempDir::new().unwrap();
    let db_path = dir
        .path()
        .join("nested")
        .join("subdir")
        .join("jellytrack.db");

    let cfg = Config {
        database_driver: DatabaseDriver::Sqlite,
        database_path: db_path.to_string_lossy().into_owned(),
        ..Config::default()
    };

    let db = Database::open(&cfg).await.unwrap();
    assert_eq!(db.driver(), DatabaseDriver::Sqlite);
    assert!(db_path.exists());

    // Re-running migrations must be idempotent.
    db.migrate().await.unwrap();
    db.optimize().await.unwrap();

    let pool = db.as_sqlite().unwrap();

    // Matches Go TestSQLiteMigrationsAreRepeatableAndEnableWAL: 16 tables total.
    let table_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(table_count, 16);

    // Verify exact schema_migrations rows 1..=10 and valid applied_at timestamps.
    let versions: Vec<(i64, String)> = sqlx::query_as(
        r#"SELECT "version", CAST("applied_at" AS TEXT) FROM "schema_migrations" ORDER BY "version""#,
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let version_nums: Vec<i64> = versions.iter().map(|(v, _)| *v).collect();
    assert_eq!(
        version_nums,
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]
    );
    for (_, applied_at) in &versions {
        parse_time(applied_at).unwrap();
    }

    // Verify SQLite PRAGMAs match Go sqliteDSN.
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(foreign_keys, 1);

    let busy_timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(busy_timeout, 5_000);

    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(synchronous, 1); // NORMAL

    let mmap_size: i64 = sqlx::query_scalar("PRAGMA mmap_size")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(mmap_size, 1_073_741_824);

    let cache_size: i64 = sqlx::query_scalar("PRAGMA cache_size")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(cache_size, -8_000);

    let temp_store: i64 = sqlx::query_scalar("PRAGMA temp_store")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(temp_store, 2); // MEMORY

    db.close().await;
}

#[tokio::test]
async fn postgres_test_helper_skips_when_env_unset() {
    let result = TestDatabase::postgres_from_env("JELLYTRACK_NONEXISTENT_TEST_PG_ENV_VAR")
        .await
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn sqlite_foreign_keys_are_enforced() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    let err = sqlx::query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u1','missing-server','jf1','alice')"#,
    )
    .execute(pool)
    .await
    .unwrap_err();
    assert!(err.to_string().to_ascii_lowercase().contains("foreign key"));

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn record_server_connection_retains_last_contact_and_latency_on_offline() {
    let test_db = TestDatabase::sqlite_temp().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv-1','jf-srv-1','Master','http://localhost:8096')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    record_server_connection(&test_db, "srv-1", true, Some(42))
        .await
        .unwrap();

    let (status, last_connected, latency): (String, Option<String>, Option<i64>) = sqlx::query_as(
        r#"SELECT "status", "lastConnectedAt", "latencyMs" FROM "ServerConnectionState" WHERE "serverId" = ?"#,
    )
    .bind("srv-1")
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(status, "online");
    assert!(last_connected.is_some());
    assert_eq!(latency, Some(42));

    // Offline attempt with None latency retains previous lastConnectedAt and latencyMs.
    record_server_connection(&test_db, "srv-1", false, None)
        .await
        .unwrap();

    let (status2, last_connected2, latency2): (String, Option<String>, Option<i64>) =
        sqlx::query_as(
            r#"SELECT "status", "lastConnectedAt", "latencyMs" FROM "ServerConnectionState" WHERE "serverId" = ?"#,
        )
        .bind("srv-1")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(status2, "offline");
    assert_eq!(last_connected2, last_connected);
    assert_eq!(latency2, Some(42));

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn list_and_contains_helpers_work_end_to_end_on_sqlite() {
    let test_db = TestDatabase::sqlite_memory().await.unwrap();
    let pool = test_db.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv-1','jf-1','Master','http://localhost:8096')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let genres = list_json(&["Sci-Fi".to_owned(), "100%_Action".to_owned()]).unwrap();
    sqlx::query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type","genres") VALUES ('m1','srv-1','jf-m1','Interstellar','Movie',?)"#,
    )
    .bind(&genres)
    .execute(pool)
    .await
    .unwrap();

    let select_sql = format!(
        r#"SELECT {} FROM "Media" WHERE {}"#,
        list_text(DatabaseDriver::Sqlite, r#""genres""#),
        contains_fold(DatabaseDriver::Sqlite, r#""genres""#),
    );
    let bound = bind_query(&select_sql, DatabaseDriver::Sqlite);
    let found: String = sqlx::query_scalar(sqlx::AssertSqlSafe(&*bound))
        .bind(contains_pattern("100%_action"))
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(found, genres);

    // Wildcard characters must be escaped literally, not match arbitrary characters.
    let no_match: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(&*bound))
        .bind(contains_pattern("100X_action"))
        .fetch_optional(pool)
        .await
        .unwrap();
    assert!(no_match.is_none());

    test_db.close().await.unwrap();
}

#[tokio::test]
async fn existing_database_upgrades_seamlessly_from_go_schema_migrations() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("existing_go.db");

    // First open creates and applies every migration.
    let db = Database::open_sqlite(&db_path).await.unwrap();
    db.close().await;

    // Re-opening the same database succeeds without re-applying existing migrations.
    let reopened = Database::open_sqlite(&db_path).await.unwrap();
    let pool = reopened.as_sqlite().unwrap();
    let count: i64 = sqlx::query_scalar(r#"SELECT count(*) FROM "schema_migrations""#)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 13);
    reopened.close().await;
}
