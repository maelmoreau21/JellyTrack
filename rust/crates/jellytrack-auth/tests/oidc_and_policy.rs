#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::struct_excessive_bools
)]

//! Integration tests for Jellyfin login policy, OIDC PKCE/state/nonce/JWKS
//! signature verification, group claims, display-name impersonation protection,
//! and stale session revocation.
//!
//! Mirrors Go's `login_policy_test.go`, `oidc_impersonation_test.go`,
//! `oidc_name_test.go`, `oidc_policy_test.go`, and `session_check_test.go`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use jellytrack_auth::{
    AuthError, AuthManager, EnvLookup, OIDC_FLOW_COOKIE, Principal, SESSION_COOKIE_NAME,
    authenticate_local, extract_groups_from_claims, oidc_account_name_with,
    oidc_identity_proven_with, oidc_profile_name, pkce_s256_challenge, revoke_stale_sessions_with,
};
use jellytrack_core::requestip::PeerInfo;
use jellytrack_db::TestDatabase;
use jellytrack_jellyfin::client::{
    AuthenticatedUser, AuthenticatedUserPolicy, LDAP_AUTHENTICATION_PROVIDER,
    LOCAL_AUTHENTICATION_PROVIDER,
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::PrivateKey;
use rsa::pkcs1::EncodeRsaPrivateKey as _;
use rsa::traits::PublicKeyParts as _;
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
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

    fn lookup(&self) -> EnvLookup {
        let vars = Arc::clone(&self.vars);
        Arc::new(move |key: &str| vars.read().unwrap().get(key).cloned())
    }
}

async fn spawn_mock_server(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

fn policy_user(provider: &str, disabled: bool, admin: bool) -> AuthenticatedUser {
    AuthenticatedUser {
        id: "0123456789abcdef0123456789abcdef".to_owned(),
        name: "alice".to_owned(),
        policy: AuthenticatedUserPolicy {
            is_administrator: admin,
            authentication_provider_id: provider.to_owned(),
            is_disabled: disabled,
            enable_all_folders: false,
            enabled_folders: Vec::new(),
        },
    }
}

struct TestRsaSigner {
    encoding_key: EncodingKey,
    n_b64: String,
    e_b64: String,
}

impl TestRsaSigner {
    fn generate() -> Self {
        let private_key = PrivateKey::new(&mut rand::rng(), 2048).unwrap();
        let der = private_key.to_pkcs1_der().unwrap();
        let encoding_key = EncodingKey::from_rsa_der(der.as_bytes());
        let n_b64 = URL_SAFE_NO_PAD.encode(private_key.n().to_be_bytes_trimmed_vartime());
        let e_b64 = URL_SAFE_NO_PAD.encode(private_key.e().to_be_bytes_trimmed_vartime());
        Self {
            encoding_key,
            n_b64,
            e_b64,
        }
    }

    fn jwks_json(&self) -> Value {
        json!({
            "keys": [{
                "kty": "RSA",
                "kid": "key1",
                "use": "sig",
                "alg": "RS256",
                "n": self.n_b64,
                "e": self.e_b64,
            }]
        })
    }

    fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("key1".to_owned());
        encode(&header, claims, &self.encoding_key).unwrap()
    }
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

/// Identity provider whose token carries `claims`, completed with the standard ones
/// expected by a `state.nonce.verifier` flow.
async fn spawn_idp(signer: &TestRsaSigner, mut claims: Value, userinfo: Option<Value>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap());
    claims["iss"] = json!(issuer);
    claims["aud"] = json!("test-client");
    claims["exp"] = json!((Utc::now() + Duration::hours(1)).timestamp());
    claims["iat"] = json!(Utc::now().timestamp());
    claims["nonce"] = json!("nonce");

    let mut discovery = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "id_token_signing_alg_values_supported": ["RS256"]
    });
    if userinfo.is_some() {
        discovery["userinfo_endpoint"] = json!(format!("{issuer}/userinfo"));
    }
    let token = json!({
        "access_token": "opaque",
        "token_type": "Bearer",
        "id_token": signer.sign(&claims)
    });

    let reply = |body: Value| move || std::future::ready(axum::Json(body.clone()));
    let router = Router::new()
        .route("/.well-known/openid-configuration", get(reply(discovery)))
        .route("/jwks", get(reply(signer.jwks_json())))
        .route("/token", post(reply(token)))
        .route("/userinfo", get(reply(userinfo.unwrap_or_default())));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    issuer
}

#[test]
fn pkce_s256_matches_rfc7636_test_vector() {
    // RFC 7636 Appendix B
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    assert_eq!(pkce_s256_challenge(verifier), expected);
}

#[test]
fn extract_groups_from_claims_matches_go_rules() {
    let claims: Map<String, Value> = serde_json::from_value(json!({
        "groups": ["jellyfin-users", "media"],
        "https://goauthentik.io/groups": ["authentik-admins"],
        "realm_access": { "roles": ["keycloak-user"] }
    }))
    .unwrap();
    let extracted = extract_groups_from_claims(&claims);
    for want in [
        "jellyfin-users",
        "media",
        "authentik-admins",
        "keycloak-user",
    ] {
        assert!(extracted.iter().any(|g| g == want), "missing {want}");
    }

    // Scalar claims are never split on spaces or commas
    for (val, want) in [
        (json!(" admins "), vec!["admins"]),
        (json!("media admins"), vec!["media admins"]),
        (json!("users,admins"), vec!["users,admins"]),
        (json!([" users ", "admins"]), vec!["users", "admins"]),
        (json!(true), Vec::<&str>::new()),
    ] {
        let mut m = Map::new();
        m.insert("groups".to_owned(), val);
        assert_eq!(extract_groups_from_claims(&m), want);
    }
}

#[test]
fn oidc_profile_name_and_username_claim_and_proven_identity() {
    for (val, want) in [
        (
            json!({"name": " Maël Moreau ", "preferred_username": "mmoreau", "email": "mail@example.test", "sub": "subject"}),
            "Maël Moreau",
        ),
        (
            json!({"name": " ", "preferred_username": "mmoreau", "sub": "subject"}),
            "mmoreau",
        ),
        (
            json!({"username": "login", "nickname": "nickname"}),
            "login",
        ),
        (
            json!({"name": 42, "email": "mail@example.test"}),
            "mail@example.test",
        ),
        (json!({"sub": "subject"}), "subject"),
        (json!({}), ""),
    ] {
        let map = val.as_object().unwrap();
        assert_eq!(oidc_profile_name(map), want);
    }

    // OIDC_USERNAME_CLAIM has no fallback
    let env = TestEnv::new(&[("OIDC_USERNAME_CLAIM", "preferred_username")]);
    let c1 = json!({"name": "Admin", "preferred_username": " eve ", "sub": "s"});
    assert_eq!(
        oidc_account_name_with(c1.as_object().unwrap(), |k| (env.lookup())(k)),
        "eve"
    );
    let c2 = json!({"name": "Admin", "sub": "s"});
    assert_eq!(
        oidc_account_name_with(c2.as_object().unwrap(), |k| (env.lookup())(k)),
        ""
    );

    // Editable profile claims do not prove identity
    let admin = AuthenticatedUser {
        id: "admin-id".to_owned(),
        name: "Admin".to_owned(),
        policy: AuthenticatedUserPolicy::default(),
    };
    let cases: &[(&str, &str, Value, bool)] = &[
        (
            "display name set to another account",
            "",
            json!({"name": "Admin", "preferred_username": "eve", "sub": "s"}),
            false,
        ),
        (
            "nickname",
            "",
            json!({"nickname": "admin", "sub": "s"}),
            false,
        ),
        (
            "unverified email",
            "",
            json!({"email": "admin", "email_verified": false, "sub": "s"}),
            false,
        ),
        (
            "verified email",
            "",
            json!({"email": "admin", "email_verified": true, "sub": "s"}),
            true,
        ),
        (
            "login name",
            "",
            json!({"name": "Admin", "preferred_username": "admin", "sub": "s"}),
            true,
        ),
        (
            "signed Jellyfin ID",
            "",
            json!({"name": "Other", "jellyfin_user_id": "admin-id", "sub": "s"}),
            true,
        ),
        (
            "linked account",
            "",
            json!({"jellyfin_accounts": [{"serverId": "x", "userId": "admin-id"}]}),
            true,
        ),
        (
            "unrelated linked account",
            "",
            json!({"name": "Admin", "jellyfin_accounts": [{"serverId": "x", "userId": "other"}]}),
            false,
        ),
        (
            "claim vouched by operator",
            "name",
            json!({"name": "Admin", "preferred_username": "eve", "sub": "s"}),
            true,
        ),
    ];
    for (name, claim, claims_val, want) in cases {
        let e = TestEnv::new(&[("OIDC_USERNAME_CLAIM", claim)]);
        assert_eq!(
            oidc_identity_proven_with(claims_val.as_object().unwrap(), &admin, |k| (e.lookup())(k)),
            *want,
            "case {name}"
        );
    }

    let synth = AuthenticatedUser {
        id: "oidc-s".to_owned(),
        name: "Eve".to_owned(),
        policy: AuthenticatedUserPolicy::default(),
    };
    assert!(oidc_identity_proven_with(
        json!({"name": "Eve", "sub": "s"}).as_object().unwrap(),
        &synth,
        |_| None
    ));
}

#[tokio::test]
async fn password_policy_preflight_and_recheck() {
    struct Case {
        name: &'static str,
        provider: &'static str,
        after: &'static str,
        disabled: bool,
        outage: bool,
        ldap_only: bool,
        success: bool,
        calls: usize,
    }

    let cases = [
        Case {
            name: "local",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            after: LOCAL_AUTHENTICATION_PROVIDER,
            disabled: false,
            outage: false,
            ldap_only: true,
            success: true,
            calls: 1,
        },
        Case {
            name: "ldap",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            after: "",
            disabled: false,
            outage: false,
            ldap_only: true,
            success: false,
            calls: 0,
        },
        Case {
            name: "ldap classic allowed",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            after: LDAP_AUTHENTICATION_PROVIDER,
            disabled: false,
            outage: false,
            ldap_only: false,
            success: true,
            calls: 1,
        },
        Case {
            name: "missing",
            provider: "",
            after: "",
            disabled: false,
            outage: false,
            ldap_only: true,
            success: false,
            calls: 0,
        },
        Case {
            name: "unknown",
            provider: "other",
            after: "",
            disabled: false,
            outage: false,
            ldap_only: true,
            success: false,
            calls: 0,
        },
        Case {
            name: "disabled",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            after: "",
            disabled: true,
            outage: false,
            ldap_only: true,
            success: false,
            calls: 0,
        },
        Case {
            name: "outage",
            provider: "",
            after: "",
            disabled: false,
            outage: true,
            ldap_only: true,
            success: false,
            calls: 0,
        },
        Case {
            name: "provider changed",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            after: LDAP_AUTHENTICATION_PROVIDER,
            disabled: false,
            outage: false,
            ldap_only: true,
            success: false,
            calls: 1,
        },
    ];

    for tc in cases {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_auth = Arc::clone(&calls);
        let provider = tc.provider.to_owned();
        let provider_auth = provider.clone();
        let after = tc.after.to_owned();
        let disabled = tc.disabled;
        let outage = tc.outage;

        let router = Router::new()
            .route(
                "/Users/AuthenticateByName",
                post(move || {
                    let c = Arc::clone(&calls_auth);
                    let p = provider_auth.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        axum::Json(json!({"User": policy_user(&p, false, false)}))
                    }
                }),
            )
            .route(
                "/Users",
                get(move |headers: HeaderMap| {
                    let p = provider.clone();
                    async move {
                        assert_eq!(
                            headers
                                .get("x-mediabrowser-token")
                                .and_then(|v| v.to_str().ok()),
                            Some("test-key")
                        );
                        if outage {
                            return (StatusCode::SERVICE_UNAVAILABLE, String::new());
                        }
                        let body =
                            serde_json::to_string(&vec![policy_user(&p, disabled, false)]).unwrap();
                        (StatusCode::OK, body)
                    }
                }),
            )
            .route(
                "/Users/{id}",
                get(move || {
                    let a = after.clone();
                    async move {
                        if outage {
                            return (StatusCode::SERVICE_UNAVAILABLE, String::new());
                        }
                        let body = serde_json::to_string(&policy_user(&a, false, false)).unwrap();
                        (StatusCode::OK, body)
                    }
                }),
            );

        let url = spawn_mock_server(router).await;
        let res = authenticate_local(&url, "test-key", "ALICE", "correct", tc.ldap_only).await;
        assert_eq!(res.is_ok(), tc.success, "case {}", tc.name);
        if let Err(fail) = res {
            assert!(fail.denied, "expected terminal denial for {}", tc.name);
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            tc.calls,
            "password calls mismatch for {}",
            tc.name
        );
    }
}

#[tokio::test]
async fn ldap_password_cannot_reach_fallback_and_disabled_jellyfin_login_never_dials() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let fallback_calls = Arc::new(AtomicUsize::new(0));
    let fb_counter = Arc::clone(&fallback_calls);

    let primary_url = spawn_mock_server(Router::new().route(
        "/Users",
        get(|| async {
            axum::Json(vec![policy_user(
                LDAP_AUTHENTICATION_PROVIDER,
                false,
                false,
            )])
        }),
    ))
    .await;

    let fallback_url = spawn_mock_server(Router::new().fallback(move || {
        let c = Arc::clone(&fb_counter);
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }))
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey","allowAuthFallback") VALUES('s1','jf1','Fallback',?,'test-key',TRUE)"#,
    )
    .bind(&fallback_url)
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();

    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("JELLYTRACK_LOCAL_ADMIN_USER", "admin"),
        (
            "JELLYTRACK_LOCAL_ADMIN_PASSWORD",
            "A-strong-passphrase-2026!",
        ),
        ("JELLYFIN_URL", &primary_url),
        ("JELLYFIN_API_KEY", "test-key"),
    ]);
    let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));
    let app = mgr.router();

    for (idx, username) in ["alice", "admin"].into_iter().enumerate() {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/login")
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, "http://localhost")
            .body(Body::from(
                json!({"username": username, "password": "correct"}).to_string(),
            ))
            .unwrap();
        req.extensions_mut().insert(PeerInfo {
            remote_addr: format!("192.0.2.{}:1000", 12 + idx),
            is_tls: false,
            ..PeerInfo::default()
        });
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_ne!(resp.status(), StatusCode::OK);
        assert!(find_set_cookie(resp.headers(), SESSION_COOKIE_NAME).is_none());
    }
    let sessions: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "AuthSession""#)
        .fetch_one(tdb.as_sqlite().unwrap())
        .await
        .unwrap();
    assert_eq!(sessions, 0);
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);

    // Disabled Jellyfin login returns 403 and hides credentials provider
    env.set("JELLYFIN_AUTH_ENABLED", "false");
    let mut dis_req = Request::builder()
        .method(Method::POST)
        .uri("/api/auth/login")
        .header(header::HOST, "localhost")
        .header(header::ORIGIN, "http://localhost")
        .body(Body::from(r#"{"username":"alice","password":"password"}"#))
        .unwrap();
    dis_req.extensions_mut().insert(PeerInfo {
        remote_addr: "198.51.100.20:1234".to_owned(),
        is_tls: false,
        ..PeerInfo::default()
    });
    let dis_resp = app.clone().oneshot(dis_req).await.unwrap();
    assert_eq!(dis_resp.status(), StatusCode::FORBIDDEN);

    let prov_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/providers")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(prov_resp.into_body(), 65536)
        .await
        .unwrap();
    let prov_json: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(prov_json.get("credentials").is_none());
}

#[tokio::test]
async fn pre_policy_session_requires_fresh_login() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let env = TestEnv::new(&[("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef")]);
    let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));

    let (cookie, _, _) = mgr
        .create_session_identity(
            Principal {
                username: "alice".to_owned(),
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

    sqlx::query(
        r#"UPDATE "AuthSession" SET "identity"='{"identityVersion":1,"jellyfinUserId":"ldap-user"}'"#,
    )
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();

    let mut hdrs = HeaderMap::new();
    hdrs.insert(
        header::COOKIE,
        HeaderValue::from_str(&cookie_pair_from_set_cookie(&cookie)).unwrap(),
    );
    assert!(mgr.authenticate_headers(&hdrs).await.is_none());
}

#[tokio::test]
async fn oidc_reconciles_authentik_full_name_and_refuses_ambiguity_or_native() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let duplicate = Arc::new(AtomicBool::new(false));
    let dup_flag = Arc::clone(&duplicate);

    let jf_url = spawn_mock_server(Router::new().route(
        "/Users",
        get(move || {
            let dup = Arc::clone(&dup_flag);
            async move {
                let mut users = vec![
                    AuthenticatedUser {
                        id: "login-account".to_owned(),
                        name: "mmoreau".to_owned(),
                        policy: AuthenticatedUserPolicy {
                            authentication_provider_id: LDAP_AUTHENTICATION_PROVIDER.to_owned(),
                            ..AuthenticatedUserPolicy::default()
                        },
                    },
                    AuthenticatedUser {
                        id: "full-name-account".to_owned(),
                        name: "Maël Moreau".to_owned(),
                        policy: AuthenticatedUserPolicy {
                            authentication_provider_id: LDAP_AUTHENTICATION_PROVIDER.to_owned(),
                            ..AuthenticatedUserPolicy::default()
                        },
                    },
                ];
                if dup.load(Ordering::SeqCst) {
                    users.push(AuthenticatedUser {
                        id: "duplicate".to_owned(),
                        name: "Maël Moreau".to_owned(),
                        policy: AuthenticatedUserPolicy {
                            authentication_provider_id: LDAP_AUTHENTICATION_PROVIDER.to_owned(),
                            ..AuthenticatedUserPolicy::default()
                        },
                    });
                }
                axum::Json(users)
            }
        }),
    ))
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','Server',?,'test-key')"#,
    )
    .bind(&jf_url)
    .execute(tdb.as_sqlite().unwrap())
    .await
    .unwrap();

    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("LDAP_SSO_ONLY", "true"),
        ("JELLYFIN_URL", &jf_url),
        ("JELLYFIN_API_KEY", "test-key"),
        ("JELLYFIN_SERVER_ID", "s1"),
    ]);
    let mgr = AuthManager::with_env(tdb.db().clone(), env.lookup());
    let claims = json!({"name": "Maël Moreau", "preferred_username": "mmoreau", "sub": "subject"});
    let (account, sid) = mgr
        .resolve_oidc_account(claims.as_object().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(sid, "s1");
    assert_eq!(account.id, "full-name-account");
    assert_eq!(account.name, "Maël Moreau");

    duplicate.store(true, Ordering::SeqCst);
    assert!(
        mgr.resolve_oidc_account(claims.as_object().unwrap(), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn oidc_name_never_creates_synthetic_account_on_refusal_or_outage() {
    struct Case {
        name: &'static str,
        provider: &'static str,
        ldap_only: &'static str,
        disabled: bool,
        down: bool,
        known: bool,
        want_id: &'static str,
        expect_sso_refused: bool,
        expect_unreachable: bool,
    }

    let cases = [
        Case {
            name: "ldap",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            ldap_only: "true",
            disabled: false,
            down: false,
            known: true,
            want_id: "u1",
            expect_sso_refused: false,
            expect_unreachable: false,
        },
        Case {
            name: "native reserved for password",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            ldap_only: "true",
            disabled: false,
            down: false,
            known: true,
            want_id: "",
            expect_sso_refused: true,
            expect_unreachable: false,
        },
        Case {
            name: "native allowed",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            ldap_only: "false",
            disabled: false,
            down: false,
            known: true,
            want_id: "u1",
            expect_sso_refused: false,
            expect_unreachable: false,
        },
        Case {
            name: "server down",
            provider: "",
            ldap_only: "true",
            disabled: false,
            down: true,
            known: false,
            want_id: "",
            expect_sso_refused: false,
            expect_unreachable: true,
        },
        Case {
            name: "unknown everywhere",
            provider: "",
            ldap_only: "true",
            disabled: false,
            down: false,
            known: false,
            want_id: "oidc-subject",
            expect_sso_refused: false,
            expect_unreachable: false,
        },
        Case {
            name: "disabled",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            ldap_only: "true",
            disabled: true,
            down: false,
            known: true,
            want_id: "",
            expect_sso_refused: false,
            expect_unreachable: false,
        },
    ];

    for tc in cases {
        let tdb = TestDatabase::sqlite_memory().await.unwrap();
        let down = tc.down;
        let known = tc.known;
        let disabled = tc.disabled;
        let provider = tc.provider.to_owned();

        let jf_url = spawn_mock_server(Router::new().route(
            "/Users",
            get(move || {
                let p = provider.clone();
                async move {
                    if down {
                        return (StatusCode::BAD_GATEWAY, String::new());
                    }
                    let mut users = vec![AuthenticatedUser {
                        id: "other".to_owned(),
                        name: "Other".to_owned(),
                        policy: AuthenticatedUserPolicy::default(),
                    }];
                    if known {
                        users.push(AuthenticatedUser {
                            id: "u1".to_owned(),
                            name: "Alice".to_owned(),
                            policy: AuthenticatedUserPolicy {
                                authentication_provider_id: p,
                                is_disabled: disabled,
                                ..AuthenticatedUserPolicy::default()
                            },
                        });
                    }
                    (StatusCode::OK, serde_json::to_string(&users).unwrap())
                }
            }),
        ))
        .await;

        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')"#,
        )
        .bind(&jf_url)
        .execute(tdb.as_sqlite().unwrap())
        .await
        .unwrap();

        let env = TestEnv::new(&[
            ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
            ("LDAP_SSO_ONLY", tc.ldap_only),
        ]);
        let mgr = AuthManager::with_env(tdb.db().clone(), env.lookup());
        let claims = json!({"name": "Alice", "sub": "subject"});
        let res = mgr
            .resolve_oidc_account(claims.as_object().unwrap(), None)
            .await;

        if tc.want_id.is_empty() {
            let err = res.unwrap_err();
            if tc.expect_sso_refused {
                assert!(
                    matches!(err, AuthError::SsoProviderRefused),
                    "case {}",
                    tc.name
                );
            }
            if tc.expect_unreachable {
                assert!(
                    matches!(err, AuthError::ServerUnreachable),
                    "case {}",
                    tc.name
                );
            }
        } else {
            let (acc, _) = res.expect(tc.name);
            assert_eq!(acc.id, tc.want_id, "case {}", tc.name);
        }
    }
}

#[tokio::test]
async fn signed_oidc_start_and_callback_enforce_pkce_state_nonce_and_policy() {
    struct Case {
        name: &'static str,
        provider: &'static str,
        group_claim: Option<Value>,
        missing: bool,
        tamper: bool,
        bad_nonce: bool,
        bad_state: bool,
        success: bool,
        admin: bool,
        unrestricted: bool,
        required_group: bool,
    }

    let signer = Arc::new(TestRsaSigner::generate());

    let cases = [
        Case {
            name: "ldap",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: true,
            admin: false,
            unrestricted: false,
            required_group: false,
        },
        Case {
            name: "local refused",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: false,
            admin: false,
            unrestricted: false,
            required_group: false,
        },
        Case {
            name: "local unrestricted",
            provider: LOCAL_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: true,
            admin: false,
            unrestricted: true,
            required_group: false,
        },
        Case {
            name: "admin without groups",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: true,
            admin: true,
            unrestricted: false,
            required_group: false,
        },
        Case {
            name: "jellyfin admin cannot bypass explicit group",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: false,
            admin: true,
            unrestricted: false,
            required_group: true,
        },
        Case {
            name: "signed scalar admin group",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: Some(json!("admins")),
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: true,
            admin: true,
            unrestricted: false,
            required_group: true,
        },
        Case {
            name: "signed array admin group grants global admin",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: Some(json!(["admins"])),
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: true,
            admin: false,
            unrestricted: false,
            required_group: true,
        },
        Case {
            name: "forged admin group rejected",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: Some(json!(["admins"])),
            missing: false,
            tamper: true,
            bad_nonce: false,
            bad_state: false,
            success: false,
            admin: false,
            unrestricted: false,
            required_group: true,
        },
        Case {
            name: "signed scalar comma group does not split",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: Some(json!("users,admins")),
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: false,
            admin: true,
            unrestricted: false,
            required_group: true,
        },
        Case {
            name: "missing stable claim",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: true,
            tamper: false,
            bad_nonce: false,
            bad_state: false,
            success: false,
            admin: false,
            unrestricted: false,
            required_group: false,
        },
        Case {
            name: "nonce mismatch rejected",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: true,
            bad_state: false,
            success: false,
            admin: false,
            unrestricted: false,
            required_group: false,
        },
        Case {
            name: "state mismatch rejected",
            provider: LDAP_AUTHENTICATION_PROVIDER,
            group_claim: None,
            missing: false,
            tamper: false,
            bad_nonce: false,
            bad_state: true,
            success: false,
            admin: false,
            unrestricted: false,
            required_group: false,
        },
    ];

    for tc in cases {
        let tdb = TestDatabase::sqlite_memory().await.unwrap();
        let provider = tc.provider.to_owned();
        let admin_flag = tc.admin;

        let jf_url = spawn_mock_server(Router::new().route(
            "/Users/{id}",
            get(move || {
                let p = provider.clone();
                async move { axum::Json(policy_user(&p, false, admin_flag)) }
            }),
        ))
        .await;

        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')"#,
        )
        .bind(&jf_url)
        .execute(tdb.as_sqlite().unwrap())
        .await
        .unwrap();

        let issuer_slot: Arc<RwLock<String>> = Arc::new(RwLock::new(String::new()));
        let token_slot: Arc<RwLock<String>> = Arc::new(RwLock::new(String::new()));
        let pkce_ok = Arc::new(AtomicBool::new(false));

        let iss_disc = Arc::clone(&issuer_slot);
        let jwks_val = signer.jwks_json();
        let tok_ep = Arc::clone(&token_slot);
        let pkce_ep = Arc::clone(&pkce_ok);

        let idp_url = spawn_mock_server(
            Router::new()
                .route(
                    "/.well-known/openid-configuration",
                    get(move || {
                        let iss = iss_disc.read().unwrap().clone();
                        async move {
                            axum::Json(json!({
                                "issuer": iss,
                                "authorization_endpoint": format!("{iss}/authorize"),
                                "token_endpoint": format!("{iss}/token"),
                                "jwks_uri": format!("{iss}/jwks"),
                                "id_token_signing_alg_values_supported": ["RS256"]
                            }))
                        }
                    }),
                )
                .route(
                    "/jwks",
                    get(move || {
                        let j = jwks_val.clone();
                        async move { axum::Json(j) }
                    }),
                )
                .route(
                    "/token",
                    post(move |body: String| {
                        let t = tok_ep.read().unwrap().clone();
                        let ok = Arc::clone(&pkce_ep);
                        async move {
                            let pairs: HashMap<String, String> =
                                url::form_urlencoded::parse(body.as_bytes())
                                    .into_owned()
                                    .collect();
                            if pairs.get("code_verifier").map(String::as_str) == Some("verifier") {
                                ok.store(true, Ordering::SeqCst);
                            }
                            axum::Json(json!({
                                "access_token": "opaque",
                                "token_type": "Bearer",
                                "id_token": t
                            }))
                        }
                    }),
                ),
        )
        .await;

        *issuer_slot.write().unwrap() = idp_url.clone();

        let mut claims = json!({
            "iss": idp_url,
            "aud": "test-client",
            "sub": "immutable-subject",
            "exp": (Utc::now() + Duration::hours(1)).timestamp(),
            "iat": Utc::now().timestamp(),
            "nonce": if tc.bad_nonce { "wrong-nonce" } else { "nonce" },
            "preferred_username": "different-name",
            "jellyfin_server_id": "s1",
            "jellyfin_user_id": policy_user(tc.provider, false, false).id,
        });
        if let Some(ref grp) = tc.group_claim {
            claims["groups"] = grp.clone();
        }
        if tc.missing {
            claims.as_object_mut().unwrap().remove("jellyfin_user_id");
        }
        let mut raw_token = signer.sign(&claims);
        if tc.tamper {
            let cut = raw_token.len() - 8;
            raw_token.truncate(cut);
            raw_token.push_str("AAAAAAAA");
        }
        *token_slot.write().unwrap() = raw_token;

        let env = TestEnv::new(&[
            ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
            ("JELLYTRACK_SUPER_ADMIN_IDENTITIES", "[]"),
            ("OIDC_ENABLED", "true"),
            ("OIDC_ISSUER", &idp_url),
            ("OIDC_CLIENT_ID", "test-client"),
            (
                "LDAP_SSO_ONLY",
                if tc.unrestricted { "false" } else { "true" },
            ),
            (
                "OIDC_ADMIN_GROUP",
                if tc.required_group { "admins" } else { "" },
            ),
        ]);
        let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));
        let app = Arc::clone(&mgr).router();

        // Also verify /api/auth/oidc/start produces PKCE S256 redirect + flow cookie on first case
        if tc.name == "ldap" {
            let start_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/auth/oidc/start")
                        .header(header::HOST, "localhost")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(start_resp.status(), StatusCode::FOUND);
            let loc = start_resp
                .headers()
                .get(header::LOCATION)
                .unwrap()
                .to_str()
                .unwrap();
            assert!(loc.contains("code_challenge_method=S256"));
            assert!(loc.contains("nonce="));
            assert!(find_set_cookie(start_resp.headers(), OIDC_FLOW_COOKIE).is_some());
        }

        let query_state = if tc.bad_state { "wrong-state" } else { "state" };
        let cb_req = Request::builder()
            .uri(format!(
                "/api/auth/callback/oidc?state={query_state}&code=code"
            ))
            .header(header::HOST, "localhost")
            .header(
                header::COOKIE,
                format!("{OIDC_FLOW_COOKIE}=state.nonce.verifier"),
            )
            .body(Body::empty())
            .unwrap();
        let cb_resp = app.oneshot(cb_req).await.unwrap();
        let loc = cb_resp
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();

        let count: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM "AuthSession""#)
            .fetch_one(tdb.as_sqlite().unwrap())
            .await
            .unwrap();

        if tc.success {
            assert_eq!(count, 1, "case {}", tc.name);
            assert_eq!(loc, "/", "case {}", tc.name);
            assert!(pkce_ok.load(Ordering::SeqCst), "PKCE verifier missing");

            let sess_cookie = find_set_cookie(cb_resp.headers(), SESSION_COOKIE_NAME).unwrap();
            let mut hdrs = HeaderMap::new();
            hdrs.insert(
                header::COOKIE,
                HeaderValue::from_str(&cookie_pair_from_set_cookie(&sess_cookie)).unwrap(),
            );
            let p = mgr.authenticate_headers(&hdrs).await.unwrap();
            assert_eq!(p.is_admin(), tc.required_group, "case {}", tc.name);
            assert_eq!(
                p.role == "server_admin",
                tc.admin && !tc.required_group,
                "case {}",
                tc.name
            );
            assert_eq!(p.username, "alice");
            assert_eq!(p.auth_server_id, "s1");
            assert_eq!(p.oidc_subject, "immutable-subject");
            assert_eq!(p.oidc_issuer, idp_url);

            if tc.required_group {
                env.set("OIDC_ADMIN_GROUP", "other-admins");
                let revoked = mgr.authenticate_headers(&hdrs).await.unwrap();
                assert!(!revoked.is_admin(), "changed group retained admin");

                env.set("OIDC_ADMIN_GROUP", "admins");
                env.set("OIDC_ISSUER", &format!("{idp_url}/other"));
                let revoked2 = mgr.authenticate_headers(&hdrs).await.unwrap();
                assert!(!revoked2.is_admin(), "changed issuer retained admin");
            }
        } else {
            assert_eq!(count, 0, "forbidden SSO created session for {}", tc.name);
            assert_ne!(loc, "/", "forbidden SSO redirected to / for {}", tc.name);
        }
    }
}

#[tokio::test]
async fn oidc_display_name_cannot_grant_administration() {
    let signer = Arc::new(TestRsaSigner::generate());

    for (name, login, username_claim, grants, want_role) in [
        ("renamed profile", "eve", "", "[]", "user"),
        (
            "renamed profile with global grant on target",
            "eve",
            "",
            r#"[{"serverId":"s1","userId":"admin-id"}]"#,
            "user",
        ),
        ("real login name", "admin", "", "[]", "server_admin"),
        (
            "real login name with global grant",
            "admin",
            "",
            r#"[{"serverId":"s1","userId":"admin-id"}]"#,
            "super_admin",
        ),
        (
            "name vouched by operator",
            "eve",
            "name",
            "[]",
            "server_admin",
        ),
    ] {
        let tdb = TestDatabase::sqlite_memory().await.unwrap();
        let jf_url = spawn_mock_server(Router::new().route(
            "/Users",
            get(|| async {
                axum::Json(vec![AuthenticatedUser {
                    id: "admin-id".to_owned(),
                    name: "Admin".to_owned(),
                    policy: AuthenticatedUserPolicy {
                        is_administrator: true,
                        authentication_provider_id: LDAP_AUTHENTICATION_PROVIDER.to_owned(),
                        ..AuthenticatedUserPolicy::default()
                    },
                }])
            }),
        ))
        .await;

        sqlx::query(
            r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')"#,
        )
        .bind(&jf_url)
        .execute(tdb.as_sqlite().unwrap())
        .await
        .unwrap();

        let claims = json!({"sub": "subject", "name": "Admin", "preferred_username": login});
        let idp_url = spawn_idp(&signer, claims, None).await;

        let env = TestEnv::new(&[
            ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
            ("OIDC_ENABLED", "true"),
            ("OIDC_ISSUER", &idp_url),
            ("OIDC_CLIENT_ID", "test-client"),
            ("OIDC_USERNAME_CLAIM", username_claim),
            ("JELLYTRACK_SUPER_ADMIN_IDENTITIES", grants),
        ]);
        let mgr = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup()));
        let app = Arc::clone(&mgr).router();

        let cb_req = Request::builder()
            .uri("/api/auth/callback/oidc?state=state&code=code")
            .header(header::HOST, "localhost")
            .header(
                header::COOKIE,
                format!("{OIDC_FLOW_COOKIE}=state.nonce.verifier"),
            )
            .body(Body::empty())
            .unwrap();
        let cb_resp = app.oneshot(cb_req).await.unwrap();
        assert_eq!(
            cb_resp
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/"),
            "case {name}"
        );

        let sess_cookie = find_set_cookie(cb_resp.headers(), SESSION_COOKIE_NAME).unwrap();
        let mut hdrs = HeaderMap::new();
        hdrs.insert(
            header::COOKIE,
            HeaderValue::from_str(&cookie_pair_from_set_cookie(&sess_cookie)).unwrap(),
        );
        let p = mgr.authenticate_headers(&hdrs).await.unwrap();
        assert_eq!(p.jellyfin_user_id, "admin-id", "case {name}");
        assert_eq!(p.role, want_role, "case {name}");
    }
}

#[tokio::test]
async fn unsigned_userinfo_cannot_supply_the_missing_username_claim() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let idp_url = spawn_idp(
        &TestRsaSigner::generate(),
        json!({"sub": "subject"}),
        Some(json!({"sub": "subject", "uid": "Admin"})),
    )
    .await;
    let env = TestEnv::new(&[
        ("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef"),
        ("OIDC_ISSUER", &idp_url),
        ("OIDC_CLIENT_ID", "test-client"),
        ("OIDC_USERNAME_CLAIM", "uid"),
    ]);
    let app = Arc::new(AuthManager::with_env(tdb.db().clone(), env.lookup())).router();

    let request = Request::builder()
        .uri("/api/auth/callback/oidc?state=state&code=code")
        .header(header::HOST, "localhost")
        .header(
            header::COOKIE,
            format!("{OIDC_FLOW_COOKIE}=state.nonce.verifier"),
        )
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(
        response.headers()[header::LOCATION],
        "/login?error=AccessDenied"
    );
}

#[tokio::test]
async fn stale_jellyfin_sessions_are_revoked() {
    let tdb = TestDatabase::sqlite_memory().await.unwrap();
    let pool = tdb.as_sqlite().unwrap();

    let status_slot = Arc::new(RwLock::new(StatusCode::INTERNAL_SERVER_ERROR));
    let users_slot: Arc<RwLock<Vec<AuthenticatedUser>>> = Arc::new(RwLock::new(Vec::new()));

    let st_ep = Arc::clone(&status_slot);
    let us_ep = Arc::clone(&users_slot);
    let jf_url = spawn_mock_server(Router::new().route(
        "/Users",
        get(move || {
            let st = *st_ep.read().unwrap();
            let us = us_ep.read().unwrap().clone();
            async move { (st, serde_json::to_string(&us).unwrap()) }
        }),
    ))
    .await;

    sqlx::query(
        r#"INSERT INTO "Server"("id","jellyfinServerId","name","url","jellyfinApiKey") VALUES('s1','jf1','One',?,'key')"#,
    )
    .bind(&jf_url)
    .execute(pool)
    .await
    .unwrap();

    let env = TestEnv::new(&[("JELLYTRACK_SECRET", "0123456789abcdef0123456789abcdef")]);
    let mgr = AuthManager::with_env(tdb.db().clone(), env.lookup());

    for (user, role) in [
        ("active", "user"),
        ("disabled", "user"),
        ("removed", "user"),
        ("admin", "server_admin"),
        ("demoted", "server_admin"),
        ("oidc-subject", "user"),
    ] {
        mgr.create_session_identity(
            Principal {
                username: user.to_owned(),
                role: role.to_owned(),
                jellyfin_user_id: user.to_owned(),
                auth_server_id: "s1".to_owned(),
                auth_method: "jellyfin".to_owned(),
                ..Principal::default()
            },
            false,
            None,
            "",
            false,
        )
        .await
        .unwrap();
    }
    mgr.create_session_identity(
        Principal {
            username: "local".to_owned(),
            role: "super_admin".to_owned(),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        },
        false,
        None,
        "",
        false,
    )
    .await
    .unwrap();

    // Server error revokes nothing and reports error
    let r1 = revoke_stale_sessions_with(tdb.db(), |_| None)
        .await
        .unwrap();
    assert_eq!(r1.revoked, 0);
    assert_ne!(r1.errors, Vec::<String>::new());

    // Empty account list revokes nothing
    *status_slot.write().unwrap() = StatusCode::OK;
    let r2 = revoke_stale_sessions_with(tdb.db(), |_| None)
        .await
        .unwrap();
    assert_eq!(r2.revoked, 0);
    assert_eq!(r2.errors, Vec::<String>::new());

    let mk = |id: &str, admin: bool, disabled: bool| AuthenticatedUser {
        id: id.to_owned(),
        name: id.to_owned(),
        policy: AuthenticatedUserPolicy {
            is_administrator: admin,
            is_disabled: disabled,
            ..AuthenticatedUserPolicy::default()
        },
    };
    *users_slot.write().unwrap() = vec![
        mk("active", false, false),
        mk("disabled", false, true),
        mk("admin", true, false),
        mk("demoted", false, false),
    ];

    let r3 = revoke_stale_sessions_with(tdb.db(), |_| None)
        .await
        .unwrap();
    assert_eq!(r3.revoked, 3);
    assert_eq!(r3.errors, Vec::<String>::new());

    let left: Vec<String> = sqlx::query_scalar(r#"SELECT "username" FROM "AuthSession""#)
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(left.len(), 4);
    for keep in ["active", "admin", "oidc-subject", "local"] {
        assert!(
            left.iter().any(|u| u == keep),
            "session of {keep} was closed"
        );
    }
}

#[tokio::test]
async fn multi_provider_login_policy_and_server_option_serialization() {
    use jellytrack_auth::{LoginServerOption, authenticate_provider_local};
    use jellytrack_core::provider::ProviderKind;

    // Jellyfin omits `"provider"` on the wire for 100% JSON backward compatibility
    let jf = LoginServerOption {
        id: "s1".to_owned(),
        name: "Primary".to_owned(),
        provider: ProviderKind::Jellyfin,
    };
    let jf_val = serde_json::to_value(&jf).unwrap();
    assert_eq!(jf_val, json!({"id": "s1", "name": "Primary"}));
    assert_eq!(
        serde_json::from_value::<LoginServerOption>(jf_val).unwrap(),
        jf
    );

    // Non-default providers serialize `"provider"` explicitly
    let plex = LoginServerOption {
        id: "s2".to_owned(),
        name: "Plex".to_owned(),
        provider: ProviderKind::Plex,
    };
    assert_eq!(
        serde_json::to_value(&plex).unwrap(),
        json!({"id": "s2", "name": "Plex", "provider": "plex"})
    );

    // Unimplemented providers refuse without dialing, and let the next server answer
    for provider in [ProviderKind::Emby, ProviderKind::Plex] {
        let err = authenticate_provider_local(
            provider,
            "http://127.0.0.1:1",
            "key",
            "alice",
            "pass",
            true,
        )
        .await
        .unwrap_err();
        assert!(!err.denied);
        assert!(matches!(err.error, AuthError::PasswordLoginForbidden(_)));
    }
}
