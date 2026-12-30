#![allow(clippy::unwrap_used)]

//! Opening databases created by earlier versions, with their data.

use std::fmt::Write as _;
use std::path::Path;

use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};
use sqlx::PgPool;
use tempfile::TempDir;
use url::Url;

/// Last migration shipped with version 3.0.0.
const RELEASE_3_0: u32 = 7;

const ROWS: &str = r#"
INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','j','One','http://one');
INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice');
INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type") VALUES('m','s','jm','Film','Movie');
INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","playMethod","startedAt") VALUES('old','s','u','m','DirectPlay','2026-01-02 03:04:05'),('new','s','u','m','DirectPlay','2026-01-02T03:04:05.5Z');
INSERT INTO "GlobalSettings"("id","defaultLocale") VALUES('global','fr');
INSERT INTO "AuthSession"("id","username","role","expiresAt") VALUES('session','Alice','admin','2999-01-01T00:00:00Z');
"#;

/// Script leaving an empty database exactly as version 3.0.0 did, with `ROWS`.
fn release_3_0(driver: &str) -> String {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../migrations")
        .join(driver);
    let mut names: Vec<String> = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();

    let version_type = if driver == "postgres" {
        "BIGINT"
    } else {
        "INTEGER"
    };
    let mut script = format!(
        r#"CREATE TABLE "schema_migrations" ("version" {version_type} PRIMARY KEY, "applied_at" TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP);"#
    );
    for name in names {
        let version: u32 = name[..3].parse().unwrap();
        if version <= RELEASE_3_0 {
            script.push_str(&std::fs::read_to_string(directory.join(&name)).unwrap());
            write!(
                script,
                r#"INSERT INTO "schema_migrations"("version") VALUES({version});"#
            )
            .unwrap();
        }
    }
    script + ROWS
}

async fn text(db: &Database, sql: &'static str) -> String {
    match db {
        Database::Sqlite(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
        Database::Postgres(pool) => sqlx::query_scalar(sql).fetch_one(pool).await,
    }
    .unwrap()
}

async fn assert_upgraded(db: &Database) {
    for (sql, expected) in [
        (
            r#"SELECT CAST(MAX("version") AS TEXT) FROM "schema_migrations""#,
            "13",
        ),
        (r#"SELECT "provider" FROM "Server""#, "jellyfin"),
        (r#"SELECT "defaultLocale" FROM "GlobalSettings""#, "fr"),
        (
            r#"SELECT "newsletterAccess" FROM "GlobalSettings""#,
            "admins",
        ),
        (
            r#"SELECT CAST(COUNT(*) AS TEXT) FROM "PlaybackHistory""#,
            "2",
        ),
        // The roles changed in version 3.1: every session must sign in again.
        (r#"SELECT CAST(COUNT(*) AS TEXT) FROM "AuthSession""#, "0"),
    ] {
        assert_eq!(text(db, sql).await, expected, "{sql}");
    }
}

#[tokio::test]
async fn a_3_0_sqlite_database_upgrades_with_its_data() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("jellytrack.db");
    let old = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(release_3_0("sqlite")))
        .execute(&old)
        .await
        .unwrap();
    old.close().await;

    let db = Database::open_sqlite(&path).await.unwrap();
    assert_upgraded(&db).await;
    // Text dates must share one form to be compared by the period filters.
    assert_eq!(
        text(
            &db,
            r#"SELECT group_concat("startedAt") FROM (SELECT "startedAt" FROM "PlaybackHistory" ORDER BY "id" DESC)"#
        )
        .await,
        "2026-01-02T03:04:05Z,2026-01-02T03:04:05.5Z"
    );
    db.close().await;
}

/// Creates an empty schema on the test server, and the URL that selects it with
/// `search_path`, as `DATABASE_URL` may.
async fn postgres_schema(name: &str) -> Option<(PgPool, String)> {
    let raw = std::env::var(TEST_POSTGRES_URL_ENV).ok()?;
    // Refuses anything but a local server.
    TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()?
        .close()
        .await
        .unwrap();
    let admin = PgPool::connect(&raw).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        r#"DROP SCHEMA IF EXISTS "{name}" CASCADE; CREATE SCHEMA "{name}""#
    )))
    .execute(&admin)
    .await
    .unwrap();
    let mut url = Url::parse(&raw).unwrap();
    url.query_pairs_mut()
        .append_pair("search_path", name)
        .append_pair("options", "-c timezone=Europe/Paris");
    Some((admin, url.into()))
}

#[tokio::test]
async fn a_3_0_postgres_database_upgrades_with_its_data() {
    let schema = format!("jellytrack_upgrade_{}", std::process::id());
    let Some((admin, url)) = postgres_schema(&schema).await else {
        return;
    };
    let mut old = admin.acquire().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        r#"SET search_path="{schema}"; SET timezone='UTC'; {}"#,
        release_3_0("postgres")
    )))
    .execute(&mut *old)
    .await
    .unwrap();
    old.close().await.unwrap();

    let db = Database::open_postgres(&url).await.unwrap();
    assert_eq!(text(&db, "SELECT current_schema()::text").await, schema);
    assert_eq!(text(&db, "SELECT current_setting('timezone')").await, "UTC");
    assert_upgraded(&db).await;
    db.close().await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        r#"DROP SCHEMA "{schema}" CASCADE"#
    )))
    .execute(&admin)
    .await
    .unwrap();
    admin.close().await;
}
