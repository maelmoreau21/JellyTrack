//! The monthly recap stays closed to standard users until an administrator opens it.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

mod support;
#[path = "support/users.rs"]
mod users;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use axum::http::{Method, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{Duration, Utc};
use jellytrack_auth::Principal;
use jellytrack_db::testdb::{TEST_POSTGRES_URL_ENV, TestDatabase};
use jellytrack_db::{Database, log_audit};
use jellytrack_web::newsletter_access::{NEWSLETTER_POSTED_ACTION, newsletter_posted_since};
use serde_json::json;
use support::TestApp;
use tower::ServiceExt as _;

async fn execute(db: &Database, sql: &str) {
    let sql = sqlx::AssertSqlSafe(sql.to_owned());
    match db {
        Database::Sqlite(pool) => {
            sqlx::raw_sql(sql).execute(pool).await.unwrap();
        }
        Database::Postgres(pool) => {
            sqlx::raw_sql(sql).execute(pool).await.unwrap();
        }
    }
}

async fn call(app: &TestApp, method: Method, uri: &str, who: &Principal) -> (StatusCode, String) {
    let (cookie, csrf) = users::session_cookie(&app.state, who.clone()).await;
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(HOST, "example.com")
        .header(ORIGIN, "http://example.com")
        .header(CONTENT_TYPE, "application/json")
        .header(COOKIE, cookie)
        .header("x-csrf-token", csrf)
        .body(Body::from("{}"))
        .unwrap();
    let response = app.router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn check(test_db: TestDatabase) {
    let jellyfin = users::spawn_mock_jellyfin(
        Router::new()
            .route(
                "/Users/ju",
                get(|| async { Json(json!({"Id":"ju","Policy":{"EnabledFolders":["films"]}})) }),
            )
            .route(
                "/Library/VirtualFolders",
                get(|| async {
                    Json(json!([{"ItemId":"films","Name":"Films"},{"ItemId":"music","Name":"Music"}]))
                }),
            ),
    )
    .await;
    let app = TestApp::on(test_db).unwrap();
    let db = app.tdb.db();
    let excluded = if db.is_postgres() {
        "{Kids}"
    } else {
        r#"["Kids"]"#
    };
    for sql in [
        format!(r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s','js','S','{jellyfin}','k')"#),
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u','s','ju','Alice'),('v','s','jv','Bob')"#.to_owned(),
        r#"INSERT INTO "Media"("id","serverId","jellyfinMediaId","title","type","libraryName") VALUES('film','s','jf','Allowed film','Movie','Films'),('track','s','jt','Hidden track','Audio','Music'),('kids','s','jk','Excluded film','Movie','Kids'),('loose','s','jl','Loose film','Movie',NULL)"#.to_owned(),
        r#"INSERT INTO "PlaybackHistory"("id","serverId","userId","mediaId","durationWatched","playMethod") VALUES('a','s','v','film',3600,'DirectPlay'),('b','s','v','track',7200,'DirectPlay'),('c','s','v','kids',9000,'DirectPlay'),('d','s','v','loose',60,'DirectPlay')"#.to_owned(),
        r#"INSERT INTO "GlobalSettings"("id") VALUES('global') ON CONFLICT DO NOTHING"#.to_owned(),
        format!(r#"UPDATE "GlobalSettings" SET "excludedLibraries"='{excluded}'"#),
    ] {
        execute(db, &sql).await;
    }
    let alice = Principal {
        username: "Alice".to_owned(),
        role: "user".to_owned(),
        jellyfin_user_id: "ju".to_owned(),
        auth_server_id: "s".to_owned(),
        auth_method: "jellyfin".to_owned(),
        identity_version: 2,
        ..Principal::default()
    };
    let admin = Principal {
        username: "root".to_owned(),
        role: "super_admin".to_owned(),
        jellyfin_user_id: "local-admin".to_owned(),
        auth_method: "local-admin".to_owned(),
        ..Principal::default()
    };
    let recap = "/api/newsletter";
    let publish = "/api/newsletter/discord-post";
    let allow = async |value: &str| {
        execute(
            db,
            &format!(r#"UPDATE "GlobalSettings" SET "newsletterAccess"='{value}'"#),
        )
        .await;
    };

    for closed in ["admins", "unexpected"] {
        allow(closed).await;
        let (status, _) = call(&app, Method::GET, recap, &alice).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{closed}");
    }
    let (status, body) = call(&app, Method::GET, recap, &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Hidden track") && body.contains("Bob"));
    assert!(!body.contains("Excluded film"), "{body}");
    assert!(body.contains(r#""totalPlays":3"#), "{body}");

    allow("view").await;
    let (status, body) = call(&app, Method::GET, recap, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Allowed film") && body.contains(r#""totalPlays":1"#));
    for secret in ["Hidden track", "Excluded film", "Bob"] {
        assert!(!body.contains(secret), "recap leaks {secret}: {body}");
    }
    let (status, _) = call(&app, Method::POST, publish, &alice).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, context) = call(&app, Method::GET, "/api/navigation", &alice).await;
    assert!(context.contains(r#""newsletterVisible":true"#));
    assert!(context.contains(r#""newsletterPost":false"#));

    allow("post").await;
    // No webhook is configured: 400 proves the permission check passed.
    let (status, _) = call(&app, Method::POST, publish, &alice).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    log_audit(db, NEWSLETTER_POSTED_ACTION, None, None, None, None, None)
        .await
        .unwrap();
    let (status, _) = call(&app, Method::POST, publish, &alice).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let (status, _) = call(&app, Method::POST, publish, &admin).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let later = Utc::now() + Duration::hours(1);
    assert!(!newsletter_posted_since(db, later).await.unwrap());
}

#[tokio::test]
async fn recap_permissions_on_sqlite() {
    check(TestDatabase::sqlite_memory().await.unwrap()).await;
}

#[tokio::test]
async fn recap_permissions_on_postgres() {
    if let Some(postgres) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    {
        check(postgres).await;
    }
}
