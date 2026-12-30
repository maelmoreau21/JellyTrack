#![allow(clippy::unwrap_used)]

//! Login against several media servers: provider dispatch, server order and names
//! outside ASCII.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use jellytrack_auth::{AuthManager, login_servers_with};
use jellytrack_core::provider::ProviderKind;
use jellytrack_db::Database;
use jellytrack_db::TestDatabase;
use jellytrack_db::testdb::TEST_POSTGRES_URL_ENV;
use jellytrack_jellyfin::client::LOCAL_AUTHENTICATION_PROVIDER;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

/// Jellyfin server knowing one native account, whatever the password.
async fn spawn_jellyfin(name: &str) -> String {
    let user = json!({
        "Id": "0123456789abcdef0123456789abcdef",
        "Name": name,
        "Policy": {"AuthenticationProviderId": LOCAL_AUTHENTICATION_PROVIDER}
    });
    let reply = |body: Value| move || std::future::ready(Json(body.clone()));
    let router = Router::new()
        .route("/Users", get(reply(json!([user]))))
        .route("/Users/{id}", get(reply(user.clone())))
        .route(
            "/Users/AuthenticateByName",
            post(reply(json!({"User": user}))),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    url
}

async fn add_server(db: &Database, id: &str, provider: &str, url: &str) {
    let sql = db.bind(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","provider","allowAuthFallback") VALUES(?,?,?,?,'key',?,TRUE)"#,
    );
    match db {
        Database::Sqlite(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .bind(id)
                .bind(id)
                .bind(url)
                .bind(provider)
                .execute(pool)
                .await
                .unwrap();
        }
        Database::Postgres(pool) => {
            sqlx::query(sqlx::AssertSqlSafe(&*sql))
                .bind(id)
                .bind(id)
                .bind(id)
                .bind(url)
                .bind(provider)
                .execute(pool)
                .await
                .unwrap();
        }
    }
}

fn manager(db: &Database, primary_url: &str) -> Arc<AuthManager> {
    let primary_url = primary_url.to_owned();
    Arc::new(AuthManager::with_env(
        db.clone(),
        Arc::new(move |key| match key {
            "JELLYTRACK_SECRET" => Some("0123456789abcdef0123456789abcdef".to_owned()),
            "JELLYFIN_URL" => Some(primary_url.clone()),
            "JELLYFIN_API_KEY" => Some("key".to_owned()),
            "LDAP_SSO_ONLY" => Some("false".to_owned()),
            _ => None,
        }),
    ))
}

async fn login(manager: &Arc<AuthManager>, username: &str) -> (StatusCode, Value) {
    let request = Request::post("/api/auth/login")
        .header(header::HOST, "localhost")
        .header(header::ORIGIN, "http://localhost")
        .body(Body::from(
            json!({"username": username, "password": "password"}).to_string(),
        ))
        .unwrap();
    let response = Arc::clone(manager).router().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 65_536)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

async fn check_provider_order(db: &Database) {
    let jellyfin = spawn_jellyfin("Alice").await;
    add_server(db, "a-emby", "emby", "http://127.0.0.1:1").await;
    add_server(db, "b-jellyfin", "jellyfin", &jellyfin).await;
    add_server(db, "c-future", "from-a-later-version", "http://127.0.0.1:2").await;

    let offered = login_servers_with(db, |_| None).await;
    let offered: Vec<_> = offered
        .iter()
        .map(|server| (server.id.as_str(), server.provider))
        .collect();
    assert_eq!(
        offered,
        [
            ("a-emby", ProviderKind::Emby),
            ("b-jellyfin", ProviderKind::Jellyfin)
        ]
    );

    let (status, session) = login(&manager(db, ""), "alice").await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["authServerId"], "b-jellyfin");
}

#[tokio::test]
async fn an_unsupported_provider_leaves_the_next_server_a_chance() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    check_provider_order(tdb.db()).await;

    if let Some(tdb) = TestDatabase::postgres_from_env(TEST_POSTGRES_URL_ENV)
        .await
        .unwrap()
    {
        check_provider_order(tdb.db()).await;
        tdb.close().await.unwrap();
    }
}

#[tokio::test]
async fn environment_server_takes_the_id_of_its_row() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let jellyfin = spawn_jellyfin("Alice").await;
    add_server(tdb.db(), "older", "jellyfin", "http://127.0.0.1:1").await;
    add_server(tdb.db(), "row", "jellyfin", &format!("{jellyfin}/")).await;

    let manager = manager(tdb.db(), &jellyfin);
    let (status, session) = login(&manager, "alice").await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["authServerId"], "row");
    assert_eq!(session["authServerIsPrimary"], true);

    let claims = json!({"name": "Alice", "sub": "subject"});
    let (_, server_id) = manager
        .resolve_oidc_account(claims.as_object().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(server_id, "row");
}

#[tokio::test]
async fn accented_names_match_whatever_their_case() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let jellyfin = spawn_jellyfin("Éric").await;
    add_server(tdb.db(), "s1", "jellyfin", &jellyfin).await;
    let manager = manager(tdb.db(), "");

    let (status, session) = login(&manager, "éric").await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["username"], "Éric");

    let claims = json!({"name": "éric", "sub": "subject"});
    let (account, _) = manager
        .resolve_oidc_account(claims.as_object().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(account.id, "0123456789abcdef0123456789abcdef");
}

#[tokio::test]
async fn a_password_check_that_hangs_leaves_the_next_server_a_chance() {
    let account = json!([{
        "Id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "Name": "Alice",
        "Policy": {"AuthenticationProviderId": LOCAL_AUTHENTICATION_PROVIDER}
    }]);
    let router = Router::new()
        .route("/Users", get(move || std::future::ready(Json(account))))
        .route(
            "/Users/AuthenticateByName",
            post(std::future::pending::<StatusCode>),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hanging = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let working = spawn_jellyfin("Alice").await;
    add_server(tdb.db(), "s2", "jellyfin", &working).await;
    let (status, body) = login(&manager(tdb.db(), &hanging), "Alice").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["authServerId"], "s2");
}
