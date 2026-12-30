#![allow(dead_code, clippy::unwrap_used)]

//! Helpers shared by the integration tests: environment, mock servers and an
//! OpenID Connect provider with its signing key.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, header};
use axum::response::IntoResponse as _;
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use jellytrack_auth::{AuthManager, EnvLookup, OIDC_FLOW_COOKIE};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::PrivateKey;
use rsa::pkcs1::EncodeRsaPrivateKey as _;
use rsa::traits::PublicKeyParts as _;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

#[derive(Clone, Default)]
pub struct TestEnv {
    vars: Arc<RwLock<HashMap<String, String>>>,
}

impl TestEnv {
    pub fn new(pairs: &[(&str, &str)]) -> Self {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Self {
            vars: Arc::new(RwLock::new(map)),
        }
    }

    pub fn set(&self, key: &str, value: &str) {
        self.vars
            .write()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
    }

    pub fn remove(&self, key: &str) {
        self.vars.write().unwrap().remove(key);
    }

    pub fn lookup(&self) -> EnvLookup {
        let vars = Arc::clone(&self.vars);
        Arc::new(move |key: &str| vars.read().unwrap().get(key).cloned())
    }
}

pub fn find_set_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with(&prefix))
        .map(str::to_owned)
}

pub fn cookie_pair_from_set_cookie(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

pub async fn spawn_mock_server(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{addr}")
}

pub struct TestRsaSigner {
    encoding_key: EncodingKey,
    n_b64: String,
    e_b64: String,
}

impl TestRsaSigner {
    pub fn generate() -> Self {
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

    pub fn jwks_json(&self) -> Value {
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

    pub fn sign(&self, claims: &Value) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("key1".to_owned());
        encode(&header, claims, &self.encoding_key).unwrap()
    }
}

/// Finishes a `state.nonce.verifier` flow and returns the page the browser is sent to.
pub async fn finish_oidc_login(manager: Arc<AuthManager>) -> String {
    let request = Request::builder()
        .uri("/api/auth/callback/oidc?state=state&code=code")
        .header(header::HOST, "localhost")
        .header(
            header::COOKIE,
            format!("{OIDC_FLOW_COOKIE}=state.nonce.verifier"),
        )
        .body(Body::empty())
        .unwrap();
    let response = manager.router().oneshot(request).await.unwrap();
    response.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .to_owned()
}

/// Identity provider whose token carries `claims`, completed with the standard ones
/// expected by a `state.nonce.verifier` flow. A `userinfo` string is served as a JWT.
pub async fn spawn_idp(
    signer: &TestRsaSigner,
    mut claims: Value,
    userinfo: Option<Value>,
) -> String {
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
        .route(
            "/userinfo",
            get(move || {
                std::future::ready(match userinfo.clone().unwrap_or_default() {
                    Value::String(jwt) => {
                        ([(header::CONTENT_TYPE, "application/jwt")], jwt).into_response()
                    }
                    claims => axum::Json(claims).into_response(),
                })
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    issuer
}
