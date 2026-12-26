//! `import-postgres` against a real PostgreSQL (skipped without a test instance).

use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase, import_postgres};
use tempfile::TempDir;
use url::Url;

#[tokio::test]
async fn import_accepts_a_source_older_than_the_last_migrations() {
    let Some(source) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    let Database::Postgres(pool) = source.db() else {
        panic!("PostgreSQL expected");
    };
    sqlx::raw_sql(
        r#"
        INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s','j','One','http://one');
        INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice');
        ALTER TABLE "Server" DROP COLUMN "provider";
        "#,
    )
    .execute(pool)
    .await
    .unwrap();

    let schema: String = sqlx::query_scalar("SELECT current_schema()::text")
        .fetch_one(pool)
        .await
        .unwrap();
    let mut url = Url::parse(&std::env::var(TEST_POSTGRES_URL_ENV).unwrap()).unwrap();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));

    let directory = TempDir::new().unwrap();
    let target = directory.path().join("imported.db");
    let counts = import_postgres(url.as_str(), &target).await.unwrap();
    assert_eq!(counts["User"].target, 1);

    let imported = Database::open_sqlite(&target).await.unwrap();
    let provider: String = sqlx::query_scalar(r#"SELECT "provider" FROM "Server""#)
        .fetch_one(imported.as_sqlite().unwrap())
        .await
        .unwrap();
    assert_eq!(provider, "jellyfin");
    imported.close().await;
    source.close().await.unwrap();
}
