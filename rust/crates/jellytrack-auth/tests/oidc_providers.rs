#![allow(clippy::unwrap_used)]

//! Compatibility with the OpenID Connect providers met in the field, and secrecy of
//! the credentials sent to media servers.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::response::Redirect;
use axum::routing::{any, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;
use jellytrack_auth::{AuthManager, authenticate_local, exchange_code, verify_id_token};
use jellytrack_db::TestDatabase;
use jellytrack_jellyfin::client::LDAP_AUTHENTICATION_PROVIDER;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;
use tower::ServiceExt as _;

use common::{TestEnv, TestRsaSigner, finish_oidc_login, spawn_idp, spawn_mock_server};

const SECRET: &str = "s3cret+/ é";

/// Token endpoint that accepts the client credentials in one place only.
async fn spawn_token_endpoint(in_header: bool) -> String {
    let answer = move |headers: HeaderMap, body: String| {
        let form: Vec<(String, String)> = url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect();
        let field = |name: &str| form.iter().find(|(key, _)| key == name).map(|(_, v)| v);
        let basic = format!(
            "Basic {}",
            STANDARD.encode("jelly%3Atrack:s3cret%2B%2F+%C3%A9")
        );
        let header_ok = headers
            .get(header::AUTHORIZATION)
            .is_some_and(|value| value == basic.as_str());
        let body_ok = field("client_id").is_some_and(|id| id == "jelly:track")
            && field("client_secret").is_some_and(|secret| secret == SECRET);
        let accepted = if in_header {
            header_ok && !body_ok
        } else {
            body_ok && !headers.contains_key(header::AUTHORIZATION)
        };
        let answer = if accepted && field("code_verifier").is_some_and(|v| v == "verifier") {
            (StatusCode::OK, Json(json!({"access_token": "opaque"})))
        } else {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "invalid_client"})),
            )
        };
        std::future::ready(answer)
    };
    spawn_mock_server(Router::new().route("/token", post(answer))).await
}

async fn exchange(url: &str, secret: &str) -> Result<String, String> {
    exchange_code(
        &reqwest::Client::new(),
        &format!("{url}/token"),
        "jelly:track",
        secret,
        "http://localhost/api/auth/oidc/callback",
        "code",
        "verifier",
    )
    .await
    .map(|token| token.access_token)
    .map_err(|err| err.to_string())
}

#[tokio::test]
async fn client_credentials_reach_providers_that_accept_a_single_method() {
    for in_header in [true, false] {
        let url = spawn_token_endpoint(in_header).await;
        assert_eq!(
            exchange(&url, SECRET).await.unwrap(),
            "opaque",
            "{in_header}"
        );
        // The provider's own explanation is what the operator needs in the log.
        let refusal = exchange(&url, "wrong").await.unwrap_err();
        assert!(refusal.contains("invalid_client"), "{refusal}");
    }
}

/// Signs in with a required group that only UserInfo mentions.
async fn login_with_userinfo(signer: &TestRsaSigner, userinfo: Value) -> String {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','j1','One','http://127.0.0.1:1')"#,
    )
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();
    let issuer = spawn_idp(signer, json!({"sub": "s", "name": "Alice"}), Some(userinfo)).await;
    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("OIDC_ISSUER", &issuer),
        ("OIDC_CLIENT_ID", "test-client"),
        ("OIDC_USER_GROUP", "media"),
    ]);
    finish_oidc_login(Arc::new(AuthManager::with_env(
        tdb.db().clone(),
        env.lookup(),
    )))
    .await
}

#[tokio::test]
async fn groups_are_read_from_plain_and_signed_userinfo() {
    let signer = TestRsaSigner::generate();
    let claims = json!({"sub": "s", "groups": ["media"]});
    assert_eq!(login_with_userinfo(&signer, claims.clone()).await, "/");
    let jwt = Value::String(signer.sign(&claims));
    assert_eq!(login_with_userinfo(&signer, jwt).await, "/");

    let forged = Value::String(TestRsaSigner::generate().sign(&claims));
    assert_eq!(
        login_with_userinfo(&signer, forged).await,
        "/login?error=AccessDeniedGroup"
    );
}

#[test]
fn id_token_dates_and_issuer_are_checked() {
    let signer = TestRsaSigner::generate();
    let jwks = serde_json::from_value(signer.jwks_json()).unwrap();
    let now = Utc::now().timestamp();
    let verified = |issuer: &str, claimed: &str, not_before: i64, expiry: i64| {
        let token = signer.sign(&json!({
            "iss": claimed, "aud": ["other", "client"], "sub": "s", "nonce": "n",
            "nbf": now + not_before, "exp": now + expiry,
        }));
        verify_id_token(&token, issuer, "client", &jwks, "n").is_ok()
    };
    assert!(verified("https://idp", "https://idp", 0, 3600));
    assert!(verified("https://idp", "https://idp", 240, 3600));
    assert!(!verified("https://idp", "https://idp", 600, 3600));
    assert!(!verified("https://idp", "https://idp", 0, -120));
    assert!(!verified("https://idp", "idp", 0, 3600));

    // Google documents both spellings.
    let google = "https://accounts.google.com";
    assert!(verified(google, google, 0, 3600));
    assert!(verified(google, "accounts.google.com", 0, 3600));
}

#[tokio::test]
async fn the_provider_is_contacted_with_tls_13_only() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("https://{}", listener.local_addr().unwrap());
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("OIDC_ISSUER", &issuer),
    ]);
    let app = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup())).router();
    let start = Request::builder()
        .uri("/api/auth/oidc/start")
        .header(header::HOST, "localhost")
        .body(Body::empty())
        .unwrap();
    let login = tokio::spawn(app.oneshot(start));

    let (mut connection, _) = listener.accept().await.unwrap();
    let mut record = [0; 5];
    connection.read_exact(&mut record).await.unwrap();
    let mut hello = vec![0; usize::from(u16::from_be_bytes([record[3], record[4]]))];
    connection.read_exact(&mut hello).await.unwrap();
    login.abort();
    // `supported_versions` extension (43) listing 0x0304 alone.
    let tls_13_only = [0x00, 0x2b, 0x00, 0x03, 0x02, 0x03, 0x04];
    assert!(
        hello
            .windows(tls_13_only.len())
            .any(|bytes| bytes == tls_13_only)
    );
}

#[tokio::test]
async fn signed_account_claims_must_be_complete() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let account = json!({
        "Id": "0123456789abcdef0123456789abcdef", "Name": "alice",
        "Policy": {"AuthenticationProviderId": LDAP_AUTHENTICATION_PROVIDER}
    });
    let users = move || std::future::ready(Json(account.clone()));
    let url = spawn_mock_server(Router::new().route("/Users/{id}", any(users))).await;
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','j1','One',?,'key')"#,
    )
    .bind(&url)
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();
    let manager = AuthManager::with_env(tdb.db().clone(), TestEnv::default().lookup());

    let complete = json!({
        "sub": "subject", "preferred_username": "unrelated-name",
        "jellyfin_server_id": "s1", "jellyfin_user_id": "0123456789abcdef0123456789abcdef"
    });
    let claims = complete.as_object().unwrap();
    let (user, server) = manager.resolve_oidc_account(claims, None).await.unwrap();
    assert_eq!((user.name.as_str(), server.as_str()), ("alice", "s1"));

    for missing in ["sub", "jellyfin_server_id", "jellyfin_user_id"] {
        let mut claims = claims.clone();
        claims.remove(missing);
        assert!(
            manager.resolve_oidc_account(&claims, None).await.is_err(),
            "{missing}"
        );
    }

    // The server picked by the visitor must be named once in the signed list.
    let on_s1 = json!({"serverId": "s1", "userId": "0123456789abcdef0123456789abcdef"});
    for (accounts, accepted) in [
        (json!([on_s1]), true),
        (json!([on_s1, on_s1]), false),
        (json!([]), false),
    ] {
        let claims = json!({"sub": "subject", "name": "alice", "jellyfin_accounts": accounts});
        let result = manager
            .resolve_oidc_account(claims.as_object().unwrap(), Some("s1"))
            .await;
        assert_eq!(result.is_ok(), accepted, "{claims}");
    }
}

#[tokio::test]
async fn a_redirect_never_receives_the_api_key_or_the_password() {
    let received = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&received);
    let target = spawn_mock_server(Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        std::future::ready(StatusCode::OK)
    }))
    .await;
    let source = spawn_mock_server(
        Router::new().fallback(move || std::future::ready(Redirect::temporary(&target))),
    )
    .await;

    let login = authenticate_local(&source, "private-key", "alice", "password", true);
    let refusal = tokio::time::timeout(Duration::from_secs(5), login)
        .await
        .unwrap()
        .unwrap_err();
    assert!(refusal.denied);
    assert_eq!(received.load(Ordering::SeqCst), 0);
}
