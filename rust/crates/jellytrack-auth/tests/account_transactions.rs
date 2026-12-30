#![allow(clippy::unwrap_used, clippy::panic)]

//! User merge and personal account linking under concurrent writes, on both databases.

use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderMap, HeaderValue, header};
use jellytrack_auth::{
    AuthError, AuthManager, Principal, create_account_proof, link_account, linked_accounts,
    merge_users,
};
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_db::{Database, TestDatabase};

const SEED: &str = r#"
INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','j1','One','http://one'),('s2','j2','Two','http://two');
INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('a','s1','ja','Alice'),('b','s2','jb','Alice'),('u1','s1','ju1','Bob'),('u2','s1','ju2','Bob');
INSERT INTO "DailyStats"("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","uniqueMedia") VALUES('d1','2026-10-07','u1','Films','Movie',2,600,1),('d2','2026-10-07','u2','Films','Movie',3,900,2);
"#;

async fn seed(db: &Database) {
    match db {
        Database::Sqlite(pool) => sqlx::raw_sql(SEED).execute(pool).await.map(|_| ()),
        Database::Postgres(pool) => sqlx::raw_sql(SEED).execute(pool).await.map(|_| ()),
    }
    .unwrap();
}

/// Session of one account, as the middleware would hand it to a route.
async fn sign_in(db: &Database, server: &str, user: &str) -> Principal {
    let manager = AuthManager::with_env(
        db.clone(),
        Arc::new(|key| {
            (key == "JELLYTRACK_SECRET").then(|| "0123456789abcdef0123456789abcdef".to_owned())
        }),
    );
    let principal = Principal {
        jellyfin_user_id: user.to_owned(),
        auth_server_id: server.to_owned(),
        auth_method: "jellyfin".to_owned(),
        ..Principal::new("Alice", "user")
    };
    let (cookie, _, _) = manager
        .create_session_identity(principal, false, None, "", false)
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
    manager.authenticate_headers(&headers).await.unwrap()
}

async fn merge(db: Database) {
    let merged = merge_users(&db, "u1", "u2", Some("admin"), None)
        .await
        .unwrap();
    assert_eq!(merged.daily_stats_updated, 1);
}

async fn link(db: Database) {
    let alice = sign_in(&db, "s1", "ja").await;
    let other = sign_in(&db, "s2", "jb").await;
    let proof = create_account_proof(&db, &other).await.unwrap();
    link_account(&db, &alice, &proof.code).await.unwrap();
    assert_eq!(linked_accounts(&db, &alice).await.unwrap().len(), 2);
}

#[tokio::test]
async fn merge_and_link_work_on_postgres() {
    let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    seed(tdb.db()).await;
    merge(tdb.db().clone()).await;
    link(tdb.db().clone()).await;
    tdb.close().await.unwrap();
}

#[tokio::test]
async fn a_serialization_conflict_asks_to_retry_on_postgres() {
    let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    else {
        return;
    };
    seed(tdb.db()).await;
    let alice = sign_in(tdb.db(), "s1", "ja").await;
    let other = sign_in(tdb.db(), "s2", "jb").await;
    let proof = create_account_proof(tdb.db(), &other).await.unwrap();

    // Another transaction consumes the proof while the link is waiting for that row.
    let Database::Postgres(pool) = tdb.db() else {
        panic!("not a PostgreSQL database");
    };
    let mut rival = pool.begin().await.unwrap();
    sqlx::query(r#"DELETE FROM "AccountLinkProof""#)
        .execute(&mut *rival)
        .await
        .unwrap();
    let db = tdb.db().clone();
    let rival_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *rival)
        .await
        .unwrap();
    let link = tokio::spawn(async move { link_account(&db, &alice, &proof.code).await });
    loop {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
        )
        .bind(rival_pid)
        .fetch_one(pool)
        .await
        .unwrap();
        if blocked > 0 {
            break;
        }
        assert!(!link.is_finished(), "the link did not wait for the proof");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    rival.commit().await.unwrap();

    let err = link.await.unwrap().unwrap_err();
    assert!(matches!(err, AuthError::LinkConflict(_)), "{err}");
    tdb.close().await.unwrap();
}

/// Runs `operation` while another connection writes, and commits after the operation had
/// time to read: a read transaction could not be upgraded to a write one any more.
async fn during_a_write<F>(tdb: &TestDatabase, operation: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let mut writer = tdb
        .as_sqlite()
        .unwrap()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    sqlx::query(r#"UPDATE "Server" SET "name"='Busy'"#)
        .execute(&mut *writer)
        .await
        .unwrap();
    let operation = tokio::spawn(operation);
    tokio::time::sleep(Duration::from_millis(300)).await;
    writer.commit().await.unwrap();
    operation.await.unwrap();
}

#[tokio::test]
async fn merge_waits_for_a_concurrent_writer() {
    let tdb = TestDatabase::sqlite_temp().await.unwrap();
    seed(tdb.db()).await;
    during_a_write(&tdb, merge(tdb.db().clone())).await;
}

#[tokio::test]
async fn link_waits_for_a_concurrent_writer() {
    let tdb = TestDatabase::sqlite_temp().await.unwrap();
    seed(tdb.db()).await;
    let alice = sign_in(tdb.db(), "s1", "ja").await;
    let other = sign_in(tdb.db(), "s2", "jb").await;
    let proof = create_account_proof(tdb.db(), &other).await.unwrap();
    let db = tdb.db().clone();
    during_a_write(&tdb, async move {
        link_account(&db, &alice, &proof.code).await.unwrap();
    })
    .await;
}
