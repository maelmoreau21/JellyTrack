#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

//! Integration tests for local admin authentication, sessions, cookies, CSRF,
//! origin validation, role middleware, identity resolution, and account linking.
//!
//! Mirrors Go's `auth_test.go`, `accounts_test.go`, `identity_test.go`,
//! `settings_resolution_test.go`, and `sso_label_test.go`.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::middleware;
use axum::routing::get;
use chrono::{Duration, Utc};
use jellytrack_auth::{
    AdminPrincipal, AuthManager, EnvLookup, Principal, RequestPeerInfo, SESSION_COOKIE_NAME,
    cleanup_expired_sessions, detect_base_url_with, global_identity_allowed_with, linked_accounts,
    require_admin, require_auth, resolve_account, revoke_all_sessions, same_origin_with,
    stable_user_id, strong_password,
};
use jellytrack_db::{TestDatabase, format_utc};
use serde_json::{Value, json};
use tower::ServiceExt as _;

#[derive(Clone, Default)]
struct TestEnv {
    vars: Arc<RwLock<HashMap<String, String>>>,
}

impl TestEnv {
    fn new(pairs: &[(&str, &str)]) -> Self {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Self {
            vars: Arc::new(RwLock::new(map)),
        }
    }

    fn set(&self, key: &str, value: &str) {
        self.vars
            .write()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
    }

    fn remove(&self, key: &str) {
        self.vars.write().unwrap().remove(key);
    }

    fn lookup(&self) -> EnvLookup {
        let vars = Arc::clone(&self.vars);
        Arc::new(move |key: &str| vars.read().unwrap().get(key).cloned())
    }
}

async fn test_manager() -> (Arc<AuthManager>, TestDatabase, TestEnv) {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("JELLYTRACK_LOCAL_ADMIN_USER", "admin"),
        (
            "JELLYTRACK_LOCAL_ADMIN_PASSWORD",
            "A-strong-passphrase-2026!",
        ),
    ]);
    let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));
    (mgr, tdb, env)
}

async fn body_json(resp: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn find_set_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with(&prefix))
        .map(str::to_owned)
}

fn cookie_pair_from_set_cookie(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[test]
fn stable_user_id_preserves_distinct_users_and_handles_short_ids() {
    assert_ne!(
        stable_user_id("server-prefix-123", "alice"),
        stable_user_id("server-prefix-123", "bob")
    );
    assert_ne!(stable_user_id("s", "u"), "");
    assert!(stable_user_id("s", "u").starts_with("usr_"));
}

#[test]
fn strong_password_policy_matches_go() {
    assert!(strong_password("admin", "A-strong-passphrase-2026!"));
    assert!(!strong_password("admin", "short1!"));
    assert!(!strong_password("admin", "alllowercaseletters"));
    assert!(!strong_password("LongAdmin123!", "longadmin123!"));
}

#[tokio::test]
async fn login_cookie_attributes_and_csrf_protected_logout() {
    let (mgr, _tdb, _env) = test_manager().await;
    let app = Arc::clone(&mgr).router();

    let payload = json!({"username": "admin", "password": "A-strong-passphrase-2026!"});
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::HOST, "localhost:3000")
        .header(header::ORIGIN, "http://localhost:3000")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let set_cookie = find_set_cookie(resp.headers(), SESSION_COOKIE_NAME).unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(!set_cookie.contains("; Secure"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Max-Age=86400"));
    let cookie_pair = cookie_pair_from_set_cookie(&set_cookie);

    let result: Principal = serde_json::from_value(body_json(resp).await).unwrap();
    assert_eq!(result.username, "admin");
    assert_eq!(result.role, "super_admin");
    assert_ne!(result.csrf_token, "");

    // Login over HTTPS sets Secure cookie
    let mut https_req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::HOST, "jellytrack.example.com")
        .header(header::ORIGIN, "https://jellytrack.example.com")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    https_req.extensions_mut().insert(RequestPeerInfo {
        remote_addr: "192.0.2.10:5000".to_owned(),
        is_tls: true,
    });
    let https_resp = app.clone().oneshot(https_req).await.unwrap();
    assert_eq!(https_resp.status(), StatusCode::OK);
    let https_cookie = find_set_cookie(https_resp.headers(), SESSION_COOKIE_NAME).unwrap();
    assert!(https_cookie.contains("; Secure"));

    // CSRF-protected logout succeeds
    let logout_req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/logout")
        .header(header::HOST, "localhost:3000")
        .header(header::ORIGIN, "http://localhost:3000")
        .header("x-csrf-token", &result.csrf_token)
        .header(header::COOKIE, &cookie_pair)
        .body(Body::empty())
        .unwrap();
    let logout_resp = app.clone().oneshot(logout_req).await.unwrap();
    assert_eq!(logout_resp.status(), StatusCode::OK);

    // Cookie no longer authenticates after logout
    let mut hdrs = HeaderMap::new();
    hdrs.insert(header::COOKIE, HeaderValue::from_str(&cookie_pair).unwrap());
    assert!(mgr.authenticate_headers(&hdrs).await.is_none());
}

#[tokio::test]
async fn remember_me_sets_thirty_day_persistent_cookie() {
    let (mgr, _tdb, _env) = test_manager().await;
    let app = Arc::clone(&mgr).router();

    let payload = json!({
        "username": "admin",
        "password": "A-strong-passphrase-2026!",
        "rememberMe": true
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::HOST, "localhost:3000")
        .header(header::ORIGIN, "http://localhost:3000")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let set_cookie = find_set_cookie(resp.headers(), SESSION_COOKIE_NAME).unwrap();
    assert!(set_cookie.contains("Max-Age=2592000"));

    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&set_cookie)).unwrap(),
    );
    assert!(mgr.authenticate_headers(&hdrs).await.is_some());
}

#[tokio::test]
async fn weak_admin_password_disables_local_login_with_503() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("JELLYTRACK_LOCAL_ADMIN_USER", "admin"),
        ("JELLYTRACK_LOCAL_ADMIN_PASSWORD", "password"),
    ]);
    let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));
    let app = mgr.router();

    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::HOST, "localhost")
        .header(header::ORIGIN, "http://localhost")
        .body(Body::from(r#"{"username":"admin","password":"password"}"#))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn login_rate_limiting_returns_429_after_five_failures() {
    let (mgr, _tdb, _env) = test_manager().await;
    let app = mgr.router();

    for attempt in 0..6 {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://localhost")
            .body(Body::from(
                r#"{"username":"admin","password":"wrong-password"}"#,
            ))
            .unwrap();
        req.extensions_mut().insert(RequestPeerInfo {
            remote_addr: "198.51.100.77:42000".to_owned(),
            is_tls: false,
        });
        let resp = app.clone().oneshot(req).await.unwrap();
        if attempt < 5 {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(
                resp.headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()),
                Some("900")
            );
        }
    }
}

#[tokio::test]
async fn admin_middleware_enforces_role_and_csrf_protection() {
    let (mgr, _tdb, _env) = test_manager().await;

    let (user_cookie, _user_csrf, _) = mgr
        .create_session_identity(
            Principal {
                username: "regular_user".to_owned(),
                role: "user".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();

    let (admin_cookie, admin_csrf, _) = mgr
        .create_session_identity(
            Principal {
                username: "admin_user".to_owned(),
                role: "admin".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();

    let admin_router = Router::new()
        .route(
            "/api/admin/test",
            get(|AdminPrincipal(p): AdminPrincipal| async move { p.username }),
        )
        .layer(middleware::from_fn_with_state(
            Arc::clone(&mgr),
            require_admin,
        ));

    // User role -> 403
    let req_user = Request::builder()
        .uri("/api/admin/test")
        .header(header::COOKIE, cookie_pair_from_set_cookie(&user_cookie))
        .body(Body::empty())
        .unwrap();
    let resp_user = admin_router.clone().oneshot(req_user).await.unwrap();
    assert_eq!(resp_user.status(), StatusCode::FORBIDDEN);

    // Admin role -> 200
    let req_admin = Request::builder()
        .uri("/api/admin/test")
        .header(header::COOKIE, cookie_pair_from_set_cookie(&admin_cookie))
        .body(Body::empty())
        .unwrap();
    let resp_admin = admin_router.oneshot(req_admin).await.unwrap();
    assert_eq!(resp_admin.status(), StatusCode::OK);

    // Mutation without CSRF token -> 403; with valid CSRF token -> 200
    let protected_post = Router::new()
        .route("/api/test", axum::routing::post(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&mgr),
            require_auth,
        ));

    let post_no_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/test")
        .header(header::HOST, "localhost:3000")
        .header(header::ORIGIN, "http://localhost:3000")
        .header(header::COOKIE, cookie_pair_from_set_cookie(&admin_cookie))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        protected_post
            .clone()
            .oneshot(post_no_csrf)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let post_with_csrf = Request::builder()
        .method(Method::POST)
        .uri("/api/test")
        .header(header::HOST, "localhost:3000")
        .header(header::ORIGIN, "http://localhost:3000")
        .header("x-csrf-token", &admin_csrf)
        .header(header::COOKIE, cookie_pair_from_set_cookie(&admin_cookie))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        protected_post
            .oneshot(post_with_csrf)
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn auth_metadata_endpoints_and_sso_label_exposure() {
    let (mgr, tdb, _env) = test_manager().await;
    let pool = tdb.as_sqlite().unwrap();
    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","resolutionThresholds") VALUES('global','{"ssoButtonLabel":"Connexion Authentik","private":"secret"}')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let app = Arc::clone(&mgr).router();

    // /api/auth/options exposes only ssoButtonLabel
    let opt_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/options")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(opt_resp.status(), StatusCode::OK);
    let opt_json = body_json(opt_resp).await;
    assert_eq!(opt_json["ssoButtonLabel"], "Connexion Authentik");
    assert!(opt_json.get("private").is_none());
    assert_eq!(opt_json["localAdmin"], true);

    // /api/auth/csrf without session
    let csrf_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/csrf")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(csrf_resp.status(), StatusCode::OK);
    assert!(body_json(csrf_resp).await["csrfToken"].is_string());

    // /api/auth/providers
    let prov_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/providers")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prov_resp.status(), StatusCode::OK);
    let prov_json = body_json(prov_resp).await;
    assert!(prov_json.get("credentials").is_some());
    assert!(prov_json.get("local-credentials").is_some());

    // /api/auth/session unauthenticated -> 200 {}
    let sess_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/session")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sess_resp.status(), StatusCode::OK);
    assert_eq!(body_json(sess_resp).await, json!({}));

    // /api/auth/session authenticated
    let (cookie, _, _) = mgr
        .create_session_identity(
            Principal {
                username: "testuser".to_owned(),
                role: "user".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    let auth_sess_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/session")
                .header(header::COOKIE, cookie_pair_from_set_cookie(&cookie))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_sess_resp.status(), StatusCode::OK);
    let sess_data = body_json(auth_sess_resp).await;
    assert_eq!(sess_data["user"]["name"], "testuser");
    assert_eq!(sess_data["user"]["role"], "user");
    assert_eq!(sess_data["user"]["isAdmin"], false);
}

#[tokio::test]
async fn revoked_and_expired_sessions_rejected_and_fail_closed() {
    let (mgr, tdb, _env) = test_manager().await;
    let pool = tdb.as_sqlite().unwrap();

    let (cookie, _, session_id) = mgr
        .create_session_identity(
            Principal {
                username: "revoked_user".to_owned(),
                role: "admin".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&cookie)).unwrap(),
    );
    assert_eq!(
        mgr.authenticate_headers(&hdrs).await.unwrap().username,
        "revoked_user"
    );

    // Revoke via future authSessionsRevokedAt
    let future_revoke = format_utc(Utc::now() + Duration::seconds(2));
    sqlx::query(
        r#"INSERT INTO "GlobalSettings" ("id","authSessionsRevokedAt") VALUES ('global',?) ON CONFLICT("id") DO UPDATE SET "authSessionsRevokedAt"=excluded."authSessionsRevokedAt""#,
    )
    .bind(&future_revoke)
    .execute(pool)
    .await
    .unwrap();
    assert!(mgr.authenticate_headers(&hdrs).await.is_none());

    // Cleanup of expired sessions
    let past = format_utc(Utc::now() - Duration::minutes(5));
    sqlx::query(
        r#"INSERT INTO "AuthSession"("id","username","role","expiresAt","createdAt","identity") VALUES('expired-1','old','user',?,?,'{"identityVersion":2}')"#,
    )
    .bind(&past)
    .bind(&past)
    .execute(pool)
    .await
    .unwrap();
    let deleted = cleanup_expired_sessions(tdb.db()).await.unwrap();
    assert_eq!(deleted, 1);
    let _ = session_id;

    // Revoke all sessions helper
    let (c2, _, _) = mgr
        .create_session_identity(
            Principal {
                username: "user2".to_owned(),
                role: "user".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    revoke_all_sessions(tdb.db()).await.unwrap();
    let mut h2 = HeaderMap::new();
    h2.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&c2)).unwrap(),
    );
    assert!(mgr.authenticate_headers(&h2).await.is_none());

    // Fail-closed when GlobalSettings table is unavailable
    let (mgr2, tdb2, _env2) = test_manager().await;
    let (c3, _, _) = mgr2
        .create_session_identity(
            Principal {
                username: "user".to_owned(),
                role: "admin".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    let mut h3 = HeaderMap::new();
    h3.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&c3)).unwrap(),
    );
    assert!(mgr2.authenticate_headers(&h3).await.is_some());
    sqlx::query(r#"ALTER TABLE "GlobalSettings" RENAME TO "Unavailable""#)
        .execute(tdb2.as_sqlite().unwrap())
        .await
        .unwrap();
    assert!(mgr2.authenticate_headers(&h3).await.is_none());
}

#[test]
fn reverse_proxy_origin_and_detect_base_url_require_trusted_peer() {
    let env = TestEnv::new(&[
        ("TRUST_PROXY_HEADERS", "true"),
        ("TRUSTED_PROXY_CIDRS", "10.0.0.0/8"),
    ]);

    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        "x-forwarded-host",
        HeaderValue::from_static("attacker.example"),
    );
    hdrs.insert(
        header::ORIGIN,
        HeaderValue::from_static("https://attacker.example"),
    );

    assert!(!same_origin_with(
        &hdrs,
        "internal",
        "203.0.113.10:2000",
        |k| (env.lookup())(k)
    ));
    assert!(same_origin_with(&hdrs, "internal", "10.0.0.2:2000", |k| {
        (env.lookup())(k)
    }));

    let env2 = TestEnv::new(&[
        ("TRUST_PROXY_HEADERS", "true"),
        ("TRUSTED_PROXY_CIDRS", "192.0.2.0/24"),
        ("JELLYTRACK_URL", "https://custom.jellytrack.io"),
    ]);
    assert_eq!(
        detect_base_url_with(None, "", "", false, |k| (env2.lookup())(k)),
        "https://custom.jellytrack.io"
    );

    env2.set("JELLYTRACK_URL", "http://localhost:3000");
    let mut fwd = HeaderMap::new();
    fwd.insert(
        "x-forwarded-host",
        HeaderValue::from_static("jellytrack.nas.lan"),
    );
    fwd.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert_eq!(
        detect_base_url_with(Some(&fwd), "localhost:3000", "192.0.2.5:1234", false, |k| {
            (env2.lookup())(k)
        }),
        "https://jellytrack.nas.lan"
    );
}

#[tokio::test]
async fn sso_environment_only_ignores_database_settings() {
    let (mgr, tdb, env) = test_manager().await;
    sqlx::query(
        r#"INSERT INTO "GlobalSettings"("id","ssoSettings") VALUES('global','{"enabled":true,"url":"https://issuer.example","clientSecret":"database-secret","userGroup":"members"}')"#,
    )
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();

    let cfg = mgr.resolve_oidc();
    assert!(!cfg.enabled);
    assert_eq!(cfg.issuer, "");
    assert_eq!(cfg.client_secret, "");
    assert_eq!(cfg.user_group, "");

    env.set("OIDC_ENABLED", "true");
    env.set("OIDC_URL", "https://env.example");
    env.set("OIDC_CLIENT_SECRET", "env-secret");
    let cfg = mgr.resolve_oidc();
    assert!(cfg.enabled);
    assert_eq!(cfg.issuer, "https://env.example");
    assert_eq!(cfg.client_secret, "env-secret");

    env.set("OIDC_ISSUER", "");
    assert_eq!(mgr.resolve_oidc().issuer, "");
    env.remove("OIDC_ISSUER");
}

#[tokio::test]
async fn account_resolution_pins_server_and_normalizes_only_uuids() {
    let (mgr, tdb, _env) = test_manager().await;
    let pool = tdb.as_sqlite().unwrap();
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','jf1','One','http://one'),('s2','jf2','Two','http://two')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('u1','s1','01234567-89ab-cdef-0123-456789abcdef','Same'),('u2','s2','01234567-89ab-cdef-0123-456789abcdef','Same')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let bound = Principal {
        username: "Same".to_owned(),
        role: "user".to_owned(),
        auth_server_id: "s1".to_owned(),
        jellyfin_user_id: "0123456789ABCDEF0123456789ABCDEF".to_owned(),
        ..Principal::default()
    };
    let identity = resolve_account(tdb.db(), &bound).await.unwrap();
    assert_eq!(identity.id, "u1");
    assert_eq!(identity.server_id, "s1");

    for alias in [
        "u1",
        "me",
        "@me",
        "Same",
        "0123456789ABCDEF0123456789ABCDEF",
        "01234567-89ab-cdef-0123-456789abcdef",
    ] {
        assert!(
            identity.matches(alias),
            "legitimate alias rejected: {alias}"
        );
    }
    for alias in [
        "u2",
        "0123456-789ab-cdef-0123-456789abcdef",
        "0123456789abcdef0123456789abcdeff",
    ] {
        assert!(!identity.matches(alias), "bad alias accepted: {alias}");
    }

    // Ambiguous legacy session rejected
    let ambiguous = Principal {
        username: "Same".to_owned(),
        role: "user".to_owned(),
        ..Principal::default()
    };
    assert!(resolve_account(tdb.db(), &ambiguous).await.is_err());

    let (cookie, _, _) = mgr
        .create_session_identity(bound.clone(), false, None, "", false)
        .await
        .unwrap();
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&cookie)).unwrap(),
    );
    let restored = mgr.authenticate_headers(&hdrs).await.unwrap();
    assert_eq!(restored.auth_server_id, "s1");
    assert_eq!(restored.jellyfin_user_id, bound.jellyfin_user_id);
}

#[tokio::test]
async fn legacy_remote_admin_downgraded_and_explicit_global_grant_is_revocable() {
    let (mgr, _tdb, env) = test_manager().await;

    let remote_admin = Principal {
        username: "alice".to_owned(),
        role: "admin".to_owned(),
        auth_server_id: "secondary".to_owned(),
        auth_method: "jellyfin".to_owned(),
        ..Principal::default()
    };
    assert!(!remote_admin.is_admin());

    let (cookie, _, _) = mgr
        .create_session_identity(remote_admin, false, None, "", false)
        .await
        .unwrap();
    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&cookie)).unwrap(),
    );
    let restored = mgr.authenticate_headers(&hdrs).await.unwrap();
    assert_eq!(restored.role, "server_admin");
    assert!(!restored.is_admin());

    // Explicit global grant
    env.set(
        "JELLYTRACK_SUPER_ADMIN_IDENTITIES",
        r#"[{"serverId":"s","userId":"opaque-ID"}]"#,
    );
    let (g_cookie, _, _) = mgr
        .create_session_identity(
            Principal {
                username: "alice".to_owned(),
                role: "super_admin".to_owned(),
                auth_method: "jellyfin".to_owned(),
                auth_server_id: "s".to_owned(),
                jellyfin_user_id: "opaque-ID".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    let mut g_hdrs = HeaderMap::new();
    g_hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&g_cookie)).unwrap(),
    );
    assert!(mgr.authenticate_headers(&g_hdrs).await.unwrap().is_admin());
    assert!(!global_identity_allowed_with("other", "opaque-ID", |k| {
        (env.lookup())(k)
    }));
    assert!(!global_identity_allowed_with("s", "opaque-id", |k| {
        (env.lookup())(k)
    }));

    env.set("JELLYTRACK_SUPER_ADMIN_IDENTITIES", "[]");
    assert!(!mgr.authenticate_headers(&g_hdrs).await.unwrap().is_admin());
}

#[tokio::test]
async fn voluntary_account_links_are_exclusive_revocable_and_do_not_merge_roles() {
    struct Sess {
        cookie_pair: String,
        csrf: String,
        principal: Principal,
    }

    let (mgr, tdb, _env) = test_manager().await;
    let pool = tdb.as_sqlite().unwrap();
    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url") VALUES('s1','js1','One','http://one'),('s2','js2','Two','http://two'),('s3','js3','Three','http://three')"#,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO "User"("id","serverId","jellyfinUserId","username") VALUES('a','s1','same','Alice'),('b','s2','same','Alice'),('c','s3','same','Alice')"#,
    )
    .execute(pool)
    .await
    .unwrap();

    let app = Arc::clone(&mgr).router();

    let make_session = |mgr: Arc<AuthManager>, server: &'static str, role: &'static str| async move {
        let p = Principal {
            username: "Alice".to_owned(),
            role: role.to_owned(),
            jellyfin_user_id: "same".to_owned(),
            auth_server_id: server.to_owned(),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        };
        let (set_cookie, csrf, _) = mgr
            .create_session_identity(p, false, None, "", false)
            .await
            .unwrap();
        let cookie_pair = cookie_pair_from_set_cookie(&set_cookie);
        let mut hdrs = HeaderMap::new();
        hdrs.insert(header::COOKIE, HeaderValue::from_str(&cookie_pair).unwrap());
        let principal = mgr.authenticate_headers(&hdrs).await.unwrap();
        Sess {
            cookie_pair,
            csrf,
            principal,
        }
    };

    let a = make_session(Arc::clone(&mgr), "s1", "user").await;
    let b = make_session(Arc::clone(&mgr), "s2", "server_admin").await;
    let c = make_session(Arc::clone(&mgr), "s3", "user").await;

    let call = |app: Router, s: &Sess, method: Method, path: &str, body: &str| {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "example.com")
            .header(header::ORIGIN, "http://example.com")
            .header(header::COOKIE, &s.cookie_pair)
            .header("x-csrf-token", &s.csrf)
            .body(Body::from(body.to_owned()))
            .unwrap();
        async move { app.oneshot(req).await.unwrap() }
    };

    // Name/ID collision never auto-links
    let before = linked_accounts(tdb.db(), &a.principal).await.unwrap();
    assert_eq!(before.len(), 1);

    // Proof from B -> Link into A
    let proof_resp = call(
        app.clone(),
        &b,
        Method::POST,
        "/api/me/accounts/proof",
        "{}",
    )
    .await;
    assert_eq!(proof_resp.status(), StatusCode::OK);
    let code = body_json(proof_resp).await["code"]
        .as_str()
        .unwrap()
        .to_owned();

    let link_resp = call(
        app.clone(),
        &a,
        Method::POST,
        "/api/me/accounts/link",
        &json!({"code": code}).to_string(),
    )
    .await;
    assert_eq!(link_resp.status(), StatusCode::OK);

    // One-time proof cannot be reused
    let replay_resp = call(
        app.clone(),
        &a,
        Method::POST,
        "/api/me/accounts/link",
        &json!({"code": code}).to_string(),
    )
    .await;
    assert_eq!(replay_resp.status(), StatusCode::BAD_REQUEST);

    // Explicit link present, roles remain isolated
    let after = linked_accounts(tdb.db(), &a.principal).await.unwrap();
    assert_eq!(after.len(), 2);
    assert!(!a.principal.is_admin());
    assert!(!a.principal.can_admin_server("s2"));
    assert!(b.principal.can_admin_server("s2"));
    assert!(!b.principal.can_admin_server("s1"));

    // Another person (C) cannot hijack already-associated account B -> 409
    let proof_b2 = call(
        app.clone(),
        &b,
        Method::POST,
        "/api/me/accounts/proof",
        "{}",
    )
    .await;
    let code_b2 = body_json(proof_b2).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let hijack = call(
        app.clone(),
        &c,
        Method::POST,
        "/api/me/accounts/link",
        &json!({"code": code_b2}).to_string(),
    )
    .await;
    assert_eq!(hijack.status(), StatusCode::CONFLICT);

    // Unrelated user C cannot unlink B -> 404
    let unauth_unlink = call(app.clone(), &c, Method::DELETE, "/api/me/accounts/b", "").await;
    assert_eq!(unauth_unlink.status(), StatusCode::NOT_FOUND);

    // Unlink B from A invalidates pending proofs for B
    let proof_b3 = call(
        app.clone(),
        &b,
        Method::POST,
        "/api/me/accounts/proof",
        "{}",
    )
    .await;
    let code_b3 = body_json(proof_b3).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let unlink = call(app.clone(), &a, Method::DELETE, "/api/me/accounts/b", "").await;
    assert_eq!(unlink.status(), StatusCode::OK);

    let after_unlink = linked_accounts(tdb.db(), &a.principal).await.unwrap();
    assert_eq!(after_unlink.len(), 1);

    let stale_proof = call(
        app.clone(),
        &a,
        Method::POST,
        "/api/me/accounts/link",
        &json!({"code": code_b3}).to_string(),
    )
    .await;
    assert_eq!(stale_proof.status(), StatusCode::BAD_REQUEST);

    // Session older than 10 minutes cannot prove ownership -> 403
    let old_time = format_utc(Utc::now() - Duration::minutes(11));
    sqlx::query(r#"UPDATE "AuthSession" SET "createdAt"=? WHERE "id"=?"#)
        .bind(&old_time)
        .bind(a.principal.session_id())
        .execute(pool)
        .await
        .unwrap();
    let old_proof = call(app, &a, Method::POST, "/api/me/accounts/proof", "{}").await;
    assert_eq!(old_proof.status(), StatusCode::FORBIDDEN);
}
