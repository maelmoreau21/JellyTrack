#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

//! Integration tests for `jellytrack_auth::users` (listing, lookup, duplicate
//! detection, atomic merging, and unambiguous deletion).
//!
//! Mirrors Go's `internal/users/users_test.go`.

use chrono::Utc;
use jellytrack_auth::{
    UserError, delete_user, detect_duplicates, find_user_by_id, list_users, merge_users,
};
use jellytrack_db::{TestDatabase, format_utc};

#[tokio::test]
async fn user_duplicate_detection_and_atomic_merge() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let pool = tdb.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('srv1','jfsrv1','Server A','http://a'), ('srv2','jfsrv2','Server B','http://b')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('u1','srv1','jfu1','Bob'), ('u2','srv2','jfu2','Bob')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "Media" ("id","serverId","jellyfinMediaId","title","type") VALUES ('m1','srv1','jfm1','Movie 1','Movie')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let now = format_utc(Utc::now());
    sqlx::query(
        r#"INSERT INTO "PlaybackHistory" ("id","serverId","userId","mediaId","playMethod","eventSource","durationWatched","startedAt") VALUES ('p1','srv1','u1','m1','DirectPlay','playback',300,?)"#,
    )
    .bind(&now)
    .execute(pool)
    .await
    .unwrap();

    let today = Utc::now().format("%Y-%m-%d").to_string();
    sqlx::query(
        r#"INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","uniqueMedia") VALUES ('d1',?,'u1','Movies','Movie',2,600,1)"#,
    )
    .bind(&today)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "DailyStats" ("id","date","userId","libraryName","mediaType","totalPlays","totalDuration","uniqueMedia") VALUES ('d2',?,'u2','Movies','Movie',3,900,2)"#,
    )
    .bind(&today)
    .execute(pool)
    .await
    .unwrap();

    // Listing & lookup helpers
    let all = list_users(tdb.db(), None, true).await.unwrap();
    assert_eq!(all.len(), 2);
    let srv1_only = list_users(tdb.db(), Some("srv1"), true).await.unwrap();
    assert_eq!(srv1_only.len(), 1);
    assert_eq!(srv1_only[0].id, "u1");
    assert_eq!(
        find_user_by_id(tdb.db(), "u2")
            .await
            .unwrap()
            .unwrap()
            .server_name,
        "Server B"
    );

    // Cross-server same usernames are not duplicates
    let dups = detect_duplicates(tdb.db()).await.unwrap();
    assert_eq!(dups, Vec::new());

    // Self-merge rejected
    assert!(matches!(
        merge_users(tdb.db(), "u1", "u1", None, None).await,
        Err(UserError::SelfMerge)
    ));

    // Cross-server merge rejected atomically
    assert!(matches!(
        merge_users(tdb.db(), "u1", "u2", None, None).await,
        Err(UserError::CrossServerMerge)
    ));
    let owner: String =
        sqlx::query_scalar(r#"SELECT "userId" FROM "PlaybackHistory" WHERE "id"='p1'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(owner, "u1");

    // Move u2 onto srv1 -> now detected as same-server duplicate
    sqlx::query(r#"UPDATE "User" SET "serverId"='srv1' WHERE "id"='u2'"#)
        .execute(pool)
        .await
        .unwrap();
    let dups = detect_duplicates(tdb.db()).await.unwrap();
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].count, 2);
    assert_eq!(dups[0].username, "Bob");

    // Merge u1 into u2
    let res = merge_users(tdb.db(), "u1", "u2", Some("admin"), None)
        .await
        .unwrap();
    assert_eq!(res.sessions_moved, 1);
    assert_eq!(res.daily_stats_updated, 1);

    // u1 deleted
    assert!(find_user_by_id(tdb.db(), "u1").await.unwrap().is_none());

    // PlaybackHistory reassigned to u2
    let hist_owner: String =
        sqlx::query_scalar(r#"SELECT "userId" FROM "PlaybackHistory" WHERE "id"='p1'"#)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(hist_owner, "u2");

    // Merged DailyStats: plays=5, duration=1500, uniqueMedia=2
    let (plays, dur, uniq): (i64, i64, i64) = sqlx::query_as(
        r#"SELECT "totalPlays", "totalDuration", "uniqueMedia" FROM "DailyStats" WHERE "userId"='u2'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!((plays, dur, uniq), (5, 1500, 2));

    // Audit log recorded
    let audit_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "AdminAuditLog" WHERE "action"='admin.users.merge' AND "actorUsername"='admin' AND "target"='u2'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(audit_count, 1);
}

#[tokio::test]
async fn delete_user_never_reaches_another_server() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let pool = tdb.as_sqlite().unwrap();

    sqlx::query(
        r#"INSERT INTO "Server" ("id","jellyfinServerId","name","url") VALUES ('a','ja','A','http://a'),('b','jb','B','http://b')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "User" ("id","serverId","jellyfinUserId","username") VALUES ('ua','a','same','X'),('ub','b','same','X'),('uc','b','only','Y')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    assert!(matches!(
        delete_user(tdb.db(), "same").await,
        Err(UserError::Ambiguous)
    ));
    assert!(matches!(
        delete_user(tdb.db(), "missing").await,
        Err(UserError::NotFound)
    ));

    delete_user(tdb.db(), "ua").await.unwrap();
    delete_user(tdb.db(), "only").await.unwrap();

    let remaining: Vec<String> = sqlx::query_scalar(r#"SELECT "id" FROM "User""#)
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(remaining, vec!["ub"]);
}
