//! Authentication manager, Axum HTTP router, and session/admin middleware & extractors.
//!
//! Mirrors Go's `internal/auth/auth.go` (`Manager`, `Routes`, `Middleware`,
//! `AdminMiddleware`, `login`, `logout`, `me`, `oidcStart`, `oidcCallback`,
//! `authSession`, `authCSRF`, `authProviders`, and `/api/me/accounts*`).

use std::collections::HashSet;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use jellytrack_core::config::{environment_bool, environment_override_with, load_dotenv};
use jellytrack_core::security::{constant_time_eq, encode_hex};
use jellytrack_db::{Database, format_utc, parse_time};
use jellytrack_jellyfin::client::AuthenticatedUser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{error, info, warn};

use crate::accounts::{
    LinkedAccountView, create_account_proof, link_account, linked_accounts, unlink_account,
};
use crate::audit::log_audit;
use crate::error::AuthError;
use crate::identity::{resolve_account, stable_user_id, upsert_user};
use crate::login_policy::{
    authenticate_local, jellyfin_login_enabled_with, oidc_account, oidc_account_name_with,
    oidc_identity_proven_with,
};
use crate::oidc::{
    OIDC_FLOW_COOKIE, build_authorization_url, build_redirect_url, exchange_code,
    extract_groups_from_claims, fetch_discovery, fetch_jwks, fetch_userinfo,
    generate_pkce_verifier, verify_id_token,
};
use crate::origin::{
    CookieOptions, SameSite, build_set_cookie, client_ip_from_headers_with, cookie_secure_with,
    detect_base_url_with, extract_cookie, request_host, same_origin_with,
};
use crate::password::{
    LoginRateLimiter, first_non_empty, hash_password, random_base64url, secret_value,
    strong_password, verify_password,
};
use crate::roles::{
    Principal, ResolvedOidcConfig, global_identity_allowed_with, oidc_admin_allowed,
};
use crate::server_selection::{login_servers_with, selectable_server_with};
use crate::session::{
    NORMAL_SESSION_SECS, REMEMBER_ME_SESSION_SECS, SESSION_COOKIE_NAME, csrf_token,
    sign_session_cookie, verify_csrf_token, verify_session_cookie,
};
use crate::sso_label::sso_button_label;

const DEFAULT_OIDC_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LOGIN_BODY_BYTES: usize = 8192;
const MAX_LINK_BODY_BYTES: usize = 2048;

/// Environment lookup callback enabling race-free tests without mutating process env vars.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Optional request transport metadata (peer socket address and TLS indicator) that
/// `jellytrack-web` or tests can inject via request extensions.
#[derive(Debug, Clone, Default)]
pub struct RequestPeerInfo {
    /// Immediate TCP peer address (`ip:port` or `ip`).
    pub remote_addr: String,
    /// Whether the request arrived directly over TLS.
    pub is_tls: bool,
}

/// Central authentication & session manager shared across Axum routes and middleware.
pub struct AuthManager {
    db: Database,
    env: EnvLookup,
    secret: String,
    username: String,
    password_hash: Option<String>,
    oidc_issuer: String,
    oidc_client_id: String,
    oidc_client_secret: String,
    oidc_user_group: String,
    oidc_admin_group: String,
    oidc_enabled: bool,
    oidc_auto_redirect: bool,
    oidc_timeout: Duration,
    rate_limiter: LoginRateLimiter,
    http_client: reqwest::Client,
}

impl fmt::Debug for AuthManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthManager")
            .field("driver", &self.db.driver())
            .field("username", &self.username)
            .field("has_secret", &(!self.secret.is_empty()))
            .field("has_password_hash", &self.password_hash.is_some())
            .field("oidc_enabled", &self.oidc_enabled)
            .field("oidc_issuer", &self.oidc_issuer)
            .field("oidc_client_id", &self.oidc_client_id)
            .finish_non_exhaustive()
    }
}

impl AuthManager {
    /// Creates an [`AuthManager`] configured from `.env` + current process environment.
    ///
    /// Mirrors Go's `auth.New(db, driver)`.
    pub fn new(db: Database) -> Self {
        load_dotenv();
        Self::with_env(db, Arc::new(|k| std::env::var(k).ok()))
    }

    /// Creates an [`AuthManager`] using a custom environment lookup function.
    ///
    /// Used by deterministic unit/integration tests and embedded setups.
    pub fn with_env(db: Database, env: EnvLookup) -> Self {
        let s1 = env("JELLYTRACK_SECRET");
        let s2 = env("AUTH_SECRET");
        let secret = secret_value(&[s1.as_deref(), s2.as_deref()]);

        let u1 = env("JELLYTRACK_LOCAL_ADMIN_USER");
        let u2 = env("LOCAL_ADMIN_USER");
        let u3 = env("JELLYGATE_LOCAL_ADMIN_USER");
        let username =
            first_non_empty(&[u1.as_deref(), u2.as_deref(), u3.as_deref(), Some("admin")]);

        let p1 = env("JELLYTRACK_LOCAL_ADMIN_PASSWORD");
        let p2 = env("LOCAL_ADMIN_PASSWORD");
        let p3 = env("JELLYGATE_LOCAL_ADMIN_PASSWORD");
        let password = first_non_empty(&[p1.as_deref(), p2.as_deref(), p3.as_deref()]);

        let password_hash = if strong_password(&username, &password)
            && secret.len() >= 32
            && !secret.starts_with("CHANGE_ME")
        {
            hash_password(&password).ok()
        } else {
            None
        };

        let i1 = env("OIDC_ISSUER");
        let i2 = env("OIDC_URL");
        let i3 = env("AUTHENTIK_URL");
        let i4 = env("JELLYTRACK_AUTHENTIK_URL");
        let issuer = first_non_empty(&[i1.as_deref(), i2.as_deref(), i3.as_deref(), i4.as_deref()]);

        let oidc_env_raw = env("OIDC_ENABLED").unwrap_or_default();
        let oidc_env = environment_bool(&oidc_env_raw);

        let cid = env("OIDC_CLIENT_ID");
        let client_id = first_non_empty(&[cid.as_deref(), Some("jellytrack")]);

        let ar1 = env("OIDC_AUTO_REDIRECT");
        let ar2 = env("OIDC_AUTO_LOGIN");
        let auto_redir_raw = first_non_empty(&[ar1.as_deref(), ar2.as_deref()]);
        let auto_redirect = auto_redir_raw.eq_ignore_ascii_case("true") || auto_redir_raw == "1";

        let http_client = reqwest::Client::builder()
            .timeout(DEFAULT_OIDC_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            db,
            oidc_client_secret: env("OIDC_CLIENT_SECRET").unwrap_or_default(),
            oidc_user_group: env("OIDC_USER_GROUP").map_or_default(|v| v.trim().to_owned()),
            oidc_admin_group: env("OIDC_ADMIN_GROUP").map_or_default(|v| v.trim().to_owned()),
            oidc_enabled: oidc_env || !issuer.is_empty(),
            oidc_issuer: issuer,
            oidc_client_id: client_id,
            oidc_auto_redirect: auto_redirect,
            oidc_timeout: DEFAULT_OIDC_TIMEOUT,
            secret,
            username,
            password_hash,
            env,
            rate_limiter: LoginRateLimiter::default(),
            http_client,
        }
    }

    /// Borrows the underlying database pool.
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Resolves effective OIDC configuration from environment overrides only
    /// (ignoring legacy database `GlobalSettings.ssoSettings`).
    ///
    /// Mirrors Go's `Manager.resolveOIDC`.
    pub fn resolve_oidc(&self) -> ResolvedOidcConfig {
        let mut cfg = ResolvedOidcConfig {
            enabled: self.oidc_enabled,
            issuer: self.oidc_issuer.clone(),
            client_id: self.oidc_client_id.clone(),
            client_secret: self.oidc_client_secret.clone(),
            user_group: self.oidc_user_group.clone(),
            admin_group: self.oidc_admin_group.clone(),
            auto_redirect: self.oidc_auto_redirect,
        };

        let get = |k: &str| (self.env)(k);
        let (enabled_val, enabled_set) = environment_override_with("", &["OIDC_ENABLED"], get);
        if enabled_set {
            cfg.enabled = environment_bool(&enabled_val);
        }
        (cfg.issuer, _) = environment_override_with(
            &cfg.issuer,
            &[
                "OIDC_ISSUER",
                "OIDC_URL",
                "AUTHENTIK_URL",
                "JELLYTRACK_AUTHENTIK_URL",
            ],
            get,
        );
        (cfg.client_id, _) = environment_override_with(&cfg.client_id, &["OIDC_CLIENT_ID"], get);
        (cfg.client_secret, _) =
            environment_override_with(&cfg.client_secret, &["OIDC_CLIENT_SECRET"], get);
        (cfg.user_group, _) = environment_override_with(&cfg.user_group, &["OIDC_USER_GROUP"], get);
        (cfg.admin_group, _) =
            environment_override_with(&cfg.admin_group, &["OIDC_ADMIN_GROUP"], get);
        let (ar_val, ar_set) =
            environment_override_with("", &["OIDC_AUTO_REDIRECT", "OIDC_AUTO_LOGIN"], get);
        if ar_set {
            cfg.auto_redirect = environment_bool(&ar_val);
        }
        cfg
    }

    /// Returns whether local administrator credentials are configured.
    pub fn has_local_admin(&self) -> bool {
        self.password_hash.is_some()
            || (self.env)("JELLYTRACK_LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
            || (self.env)("LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
            || (self.env)("JELLYGATE_LOCAL_ADMIN_PASSWORD").is_some_and(|v| !v.trim().is_empty())
    }

    /// Computes the CSRF token bound to `session_id`.
    pub fn csrf_for_session(&self, session_id: &str) -> Result<String, AuthError> {
        csrf_token(&self.secret, session_id)
    }

    /// Verifies `X-CSRF-Token` header and `SameOrigin` for `principal`.
    pub fn check_csrf(
        &self,
        headers: &HeaderMap,
        host: &str,
        remote_addr: &str,
        principal: &Principal,
    ) -> bool {
        let given = headers
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        verify_csrf_token(&self.secret, principal.session_id(), given)
            && same_origin_with(headers, host, remote_addr, |k| (self.env)(k))
    }

    /// Creates a new `"AuthSession"` row, returning `(set_cookie_header, csrf_token, session_id)`.
    pub async fn create_session_identity(
        &self,
        mut principal: Principal,
        remember_me: bool,
        headers: Option<&HeaderMap>,
        remote_addr: &str,
        is_tls: bool,
    ) -> Result<(String, String, String), AuthError> {
        if self.secret.is_empty() {
            return Err(AuthError::MissingSecret);
        }

        principal.identity_version = 2;
        let id = random_base64url(32);

        let remember_thirty: bool = match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query_scalar(
                    r#"SELECT "authRememberThirtyDaysEnabled" FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .unwrap_or(false)
            }
            Database::Postgres(pool) => {
                sqlx::query_scalar(
                    r#"SELECT "authRememberThirtyDaysEnabled" FROM "GlobalSettings" WHERE "id"='global'"#,
                )
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .unwrap_or(false)
            }
        };

        let duration_secs = if remember_me || remember_thirty {
            REMEMBER_ME_SESSION_SECS
        } else {
            NORMAL_SESSION_SECS
        };

        let now = Utc::now();
        let expires = now + chrono::Duration::seconds(duration_secs);
        let identity_json = serde_json::to_string(&principal)?;

        let insert_sql = self.db.bind(
            r#"INSERT INTO "AuthSession" ("id","username","role","expiresAt","createdAt","identity") VALUES (?,?,?,?,?,?)"#,
        );
        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(&insert_sql)
                    .bind(&id)
                    .bind(&principal.username)
                    .bind(&principal.role)
                    .bind(format_utc(expires))
                    .bind(format_utc(now))
                    .bind(&identity_json)
                    .execute(pool)
                    .await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(&insert_sql)
                    .bind(&id)
                    .bind(&principal.username)
                    .bind(&principal.role)
                    .bind(expires)
                    .bind(now)
                    .bind(&identity_json)
                    .execute(pool)
                    .await?;
            }
        }

        let signed = sign_session_cookie(&self.secret, &id, expires.timestamp())?;
        let secure = cookie_secure_with(headers, remote_addr, is_tls, |k| (self.env)(k));
        let cookie_header = build_set_cookie(
            SESSION_COOKIE_NAME,
            &signed,
            &CookieOptions {
                path: "/",
                expires: Some(expires),
                max_age: Some(duration_secs),
                http_only: true,
                secure,
                same_site: SameSite::Lax,
            },
        );
        let csrf = self.csrf_for_session(&id)?;
        Ok((cookie_header, csrf, id))
    }

    /// Authenticates an incoming request from its `Cookie` headers.
    ///
    /// Mirrors Go's `Manager.authenticate`:
    /// - Verifies HMAC signature and cookie expiration.
    /// - Loads the session from `"AuthSession"` and validates DB expiration matches cookie expiry.
    /// - Fails closed if `"GlobalSettings"."authSessionsRevokedAt"` cannot be queried.
    /// - Rejects and deletes sessions created before `authSessionsRevokedAt`.
    /// - Rejects pre-policy sessions (`identity_version < 2`).
    /// - Downgrades legacy remote `"admin"` to `"server_admin"`, and revokes `"super_admin"`
    ///   if neither `local-admin`, explicit `JELLYTRACK_SUPER_ADMIN_IDENTITIES`, nor active OIDC admin group.
    pub async fn authenticate_headers(&self, headers: &HeaderMap) -> Option<Principal> {
        let cookie_val = extract_cookie(headers, SESSION_COOKIE_NAME)?;
        let now = Utc::now();
        let (id, expiry_unix) = verify_session_cookie(&self.secret, &cookie_val, now)?;

        let select_sql = self.db.bind(
            r#"SELECT "username", "role", CAST("expiresAt" AS TEXT), CAST("createdAt" AS TEXT), "identity" FROM "AuthSession" WHERE "id"=?"#,
        );
        let row: Option<(String, String, String, String, Option<String>)> = match &self.db {
            Database::Sqlite(pool) => sqlx::query_as(&select_sql)
                .bind(&id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
            Database::Postgres(pool) => sqlx::query_as(&select_sql)
                .bind(&id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten(),
        };

        let (username, role, expires_str, created_str, identity_opt) = row?;
        let parsed_exp = parse_time(&expires_str).ok()?;
        if parsed_exp <= now || parsed_exp.timestamp() != expiry_unix {
            return None;
        }

        // Fail closed if revocation timestamp cannot be queried (missing table / DB error).
        let revoke_sql = r#"SELECT CAST("authSessionsRevokedAt" AS TEXT) FROM "GlobalSettings" WHERE "id"='global'"#;
        let revoked_res: Result<Option<Option<String>>, sqlx::Error> = match &self.db {
            Database::Sqlite(pool) => sqlx::query_scalar(revoke_sql).fetch_optional(pool).await,
            Database::Postgres(pool) => sqlx::query_scalar(revoke_sql).fetch_optional(pool).await,
        };
        let revoked_opt = match revoked_res {
            Ok(val) => val.flatten(),
            Err(_) => return None,
        };

        if let Some(revoked_str) = revoked_opt
            && !revoked_str.is_empty()
            && let (Ok(r_time), Ok(c_time)) = (parse_time(&revoked_str), parse_time(&created_str))
            && c_time < r_time
        {
            let _ = self.delete_session(&id).await;
            return None;
        }

        let mut principal = Principal {
            username,
            role,
            ..Principal::default()
        }
        .with_session_id(id);

        if let Some(identity_json) = identity_opt
            && let Ok(stored) = serde_json::from_str::<Principal>(&identity_json)
        {
            principal.jellyfin_user_id = stored.jellyfin_user_id;
            principal.auth_server_id = stored.auth_server_id;
            principal.auth_server_name = stored.auth_server_name;
            principal.auth_server_is_primary = stored.auth_server_is_primary;
            principal.identity_version = stored.identity_version;
            principal.auth_method = stored.auth_method;
            principal.oidc_issuer = stored.oidc_issuer;
            principal.oidc_subject = stored.oidc_subject;
            principal.oidc_admin_group = stored.oidc_admin_group;
        }

        // Pre-policy sessions require a fresh login.
        if principal.identity_version < 2 {
            return None;
        }

        if principal.role == "admin"
            && (!principal.auth_server_id.is_empty()
                || principal.auth_method == "oidc"
                || principal.auth_method == "jellyfin")
        {
            "server_admin".clone_into(&mut principal.role);
        }

        let oidc_cfg = self.resolve_oidc();
        if principal.role == "super_admin"
            && principal.auth_method != "local-admin"
            && !global_identity_allowed_with(
                &principal.auth_server_id,
                &principal.jellyfin_user_id,
                |k| (self.env)(k),
            )
            && !oidc_admin_allowed(&principal, &oidc_cfg)
        {
            "user".clone_into(&mut principal.role);
        }

        Some(principal)
    }

    /// Deletes a single session by ID from `"AuthSession"`.
    pub async fn delete_session(&self, session_id: &str) -> Result<(), AuthError> {
        let sql = self.db.bind(r#"DELETE FROM "AuthSession" WHERE "id"=?"#);
        match &self.db {
            Database::Sqlite(pool) => {
                sqlx::query(&sql).bind(session_id).execute(pool).await?;
            }
            Database::Postgres(pool) => {
                sqlx::query(&sql).bind(session_id).execute(pool).await?;
            }
        }
        Ok(())
    }

    /// Builds an Axum [`Router`] exposing all `/api/auth/*` and `/api/me/accounts*` endpoints.
    ///
    /// Mirrors Go's `Manager.Routes(mux)`.
    pub fn router(self: Arc<Self>) -> Router {
        let protected_accounts = Router::new()
            .route("/api/me/accounts", get(handle_linked_accounts))
            .route("/api/me/accounts/proof", post(handle_account_proof))
            .route("/api/me/accounts/link", post(handle_link_account))
            .route("/api/me/accounts/{id}", delete(handle_unlink_account))
            .layer(middleware::from_fn_with_state(
                Arc::clone(&self),
                require_auth,
            ));

        Router::new()
            .merge(protected_accounts)
            .route("/api/auth/options", get(handle_auth_options))
            .route("/api/auth/sso/config", get(handle_sso_config))
            .route("/api/auth/status", get(handle_auth_status))
            .route("/api/auth/login", post(handle_login))
            .route("/api/auth/me", get(handle_me))
            .route("/api/auth/logout", post(handle_logout))
            .route("/api/auth/signout", post(handle_logout))
            .route("/api/auth/oidc/start", get(handle_oidc_start))
            .route("/api/auth/oidc/callback", get(handle_oidc_callback))
            .route("/api/auth/callback/oidc", get(handle_oidc_callback))
            .route("/api/auth/callback/sso", get(handle_oidc_callback))
            .route("/api/auth/session", get(handle_auth_session))
            .route("/api/auth/csrf", get(handle_auth_csrf))
            .route("/api/auth/providers", get(handle_auth_providers))
            .with_state(self)
    }

    /// Reconciles OIDC claims directly (exposed for tests and callers outside HTTP).
    pub async fn resolve_oidc_account(
        &self,
        claims: &serde_json::Map<String, Value>,
        selected_server: Option<&str>,
    ) -> Result<(AuthenticatedUser, String), AuthError> {
        oidc_account(&self.db, claims, selected_server, |k| (self.env)(k)).await
    }
}

/// Axum middleware enforcing a valid session cookie and CSRF + `SameOrigin` on
/// mutating HTTP methods (`POST`, `PUT`, `PATCH`, `DELETE`).
///
/// Inserts the verified [`Principal`] into request extensions.
pub async fn require_auth(
    State(manager): State<Arc<AuthManager>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(principal) = manager.authenticate_headers(req.headers()).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };

    let method = req.method();
    if method != Method::GET && method != Method::HEAD && method != Method::OPTIONS {
        let host = request_host(req.headers(), req.uri());
        let remote = peer_info_from_extensions(req.extensions()).remote_addr;
        if !manager.check_csrf(req.headers(), &host, &remote, &principal) {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Jeton CSRF invalide."}),
            );
        }
    }

    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// Axum middleware enforcing [`require_auth`] plus global admin privileges (`principal.is_admin()`).
pub async fn require_admin(
    State(manager): State<Arc<AuthManager>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(principal) = manager.authenticate_headers(req.headers()).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };

    let method = req.method();
    if method != Method::GET && method != Method::HEAD && method != Method::OPTIONS {
        let host = request_host(req.headers(), req.uri());
        let remote = peer_info_from_extensions(req.extensions()).remote_addr;
        if !manager.check_csrf(req.headers(), &host, &remote, &principal) {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Jeton CSRF invalide."}),
            );
        }
    }

    if !principal.is_admin() {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Droits administrateur requis."}),
        );
    }

    req.extensions_mut().insert(principal);
    next.run(req).await
}

/// Axum extractor retrieving the authenticated [`Principal`] inserted by [`require_auth`]
/// or [`require_admin`].
#[derive(Debug, Clone)]
pub struct AuthenticatedPrincipal(pub Principal);

impl<S> FromRequestParts<S> for AuthenticatedPrincipal
where
    S: Send + Sync,
{
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(
            parts
                .extensions
                .get::<Principal>()
                .cloned()
                .map(Self)
                .ok_or_else(|| {
                    json_response(
                        StatusCode::UNAUTHORIZED,
                        json!({"error": "Session requise."}),
                    )
                }),
        )
    }
}

/// Axum extractor enforcing global administration privileges on the [`Principal`].
#[derive(Debug, Clone)]
pub struct AdminPrincipal(pub Principal);

impl<S> FromRequestParts<S> for AdminPrincipal
where
    S: Send + Sync,
{
    type Rejection = Response;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let Some(principal) = parts.extensions.get::<Principal>().cloned() else {
            return std::future::ready(Err(json_response(
                StatusCode::UNAUTHORIZED,
                json!({"error": "Session requise."}),
            )));
        };
        if !principal.is_admin() {
            return std::future::ready(Err(json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Droits administrateur requis."}),
            )));
        }
        std::future::ready(Ok(Self(principal)))
    }
}

fn peer_info_from_extensions(extensions: &axum::http::Extensions) -> RequestPeerInfo {
    if let Some(info) = extensions.get::<RequestPeerInfo>() {
        return info.clone();
    }
    if let Some(ConnectInfo(addr)) = extensions.get::<ConnectInfo<SocketAddr>>() {
        return RequestPeerInfo {
            remote_addr: addr.to_string(),
            is_tls: false,
        };
    }
    RequestPeerInfo::default()
}

fn json_response(status: StatusCode, body: impl Serialize) -> Response {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = (status, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn redirect_response(status: StatusCode, location: &str, cookies: &[String]) -> Response {
    let mut resp = status.into_response();
    if let Ok(val) = HeaderValue::from_str(location) {
        resp.headers_mut().insert(header::LOCATION, val);
    }
    for cookie in cookies {
        if let Ok(val) = HeaderValue::from_str(cookie) {
            resp.headers_mut().append(header::SET_COOKIE, val);
        }
    }
    resp
}

fn append_cookie(resp: &mut Response, cookie: &str) {
    if let Ok(val) = HeaderValue::from_str(cookie) {
        resp.headers_mut().append(header::SET_COOKIE, val);
    }
}

async fn handle_auth_options(State(m): State<Arc<AuthManager>>) -> Response {
    let cfg = m.resolve_oidc();
    let servers = login_servers_with(&m.db, |k| (m.env)(k)).await;
    let label = sso_button_label(&m.db).await;
    json_response(
        StatusCode::OK,
        json!({
            "jellyfin": jellyfin_login_enabled_with(|k| (m.env)(k)),
            "servers": servers,
            "oidc": cfg.enabled,
            "ssoButtonLabel": label,
            "autoRedirect": cfg.auto_redirect,
            "localAdmin": m.has_local_admin(),
        }),
    )
}

async fn handle_sso_config(State(m): State<Arc<AuthManager>>) -> Response {
    let cfg = m.resolve_oidc();
    json_response(
        StatusCode::OK,
        json!({
            "enabled": cfg.enabled,
            "autoRedirect": cfg.auto_redirect,
            "issuer": cfg.issuer,
            "clientId": cfg.client_id,
        }),
    )
}

async fn handle_auth_status(State(m): State<Arc<AuthManager>>, headers: HeaderMap) -> Response {
    if let Some(p) = m.authenticate_headers(&headers).await {
        return json_response(
            StatusCode::OK,
            json!({
                "authenticated": true,
                "username": p.username,
                "role": p.role,
                "isAdmin": p.is_admin(),
            }),
        );
    }
    json_response(StatusCode::OK, json!({"authenticated": false}))
}

async fn handle_auth_session(State(m): State<Arc<AuthManager>>, headers: HeaderMap) -> Response {
    let Some(mut p) = m.authenticate_headers(&headers).await else {
        return json_response(StatusCode::OK, json!({}));
    };

    let exp_sql =
        m.db.bind(r#"SELECT CAST("expiresAt" AS TEXT) FROM "AuthSession" WHERE "id"=?"#);
    let expires_str: String = match &m.db {
        Database::Sqlite(pool) => sqlx::query_scalar(&exp_sql)
            .bind(p.session_id())
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_scalar(&exp_sql)
            .bind(p.session_id())
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
    };

    let mut resolved_jf_id = p.jellyfin_user_id.clone();
    if let Ok(identity) = resolve_account(&m.db, &p).await {
        resolved_jf_id = identity.jellyfin_user_id;
        p.auth_server_id = identity.server_id;
    }

    json_response(
        StatusCode::OK,
        json!({
            "user": {
                "name": p.username,
                "username": p.username,
                "role": p.role,
                "isAdmin": p.is_admin(),
                "jellyfinUserId": resolved_jf_id,
                "authServerId": p.auth_server_id,
            },
            "expires": expires_str,
        }),
    )
}

async fn handle_auth_csrf(State(m): State<Arc<AuthManager>>, headers: HeaderMap) -> Response {
    let token = if let Some(p) = m.authenticate_headers(&headers).await {
        m.csrf_for_session(p.session_id()).unwrap_or_default()
    } else {
        encode_hex(b"anonymous-csrf")
    };
    json_response(StatusCode::OK, json!({"csrfToken": token}))
}

async fn handle_auth_providers(State(m): State<Arc<AuthManager>>) -> Response {
    let cfg = m.resolve_oidc();
    let mut providers = serde_json::Map::new();

    if jellyfin_login_enabled_with(|k| (m.env)(k)) {
        providers.insert(
            "credentials".to_owned(),
            json!({
                "id": "credentials",
                "name": "Credentials",
                "type": "credentials",
            }),
        );
    }
    if m.has_local_admin() {
        providers.insert(
            "local-credentials".to_owned(),
            json!({
                "id": "local-credentials",
                "name": "Local Admin",
                "type": "credentials",
            }),
        );
    }
    if cfg.enabled {
        providers.insert(
            "oidc".to_owned(),
            json!({
                "id": "oidc",
                "name": "SSO",
                "type": "oauth",
                "signinUrl": "/api/auth/oidc/start",
                "callbackUrl": "/api/auth/callback/oidc",
            }),
        );
    }

    json_response(StatusCode::OK, Value::Object(providers))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginInput {
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    remember_me: Value,
}

#[derive(Debug, Clone)]
struct LoginCandidate {
    id: String,
    name: String,
    url: String,
    api_key: String,
    is_primary: bool,
    allow_auth_fallback: bool,
}

#[allow(clippy::too_many_lines)]
async fn handle_login(State(m): State<Arc<AuthManager>>, req: Request) -> Response {
    let headers = req.headers().clone();
    let host = request_host(&headers, req.uri());
    let peer = peer_info_from_extensions(req.extensions());
    let ip = client_ip_from_headers_with(&peer.remote_addr, &headers, |k| (m.env)(k));

    if let Err(AuthError::RateLimited { retry_after_secs }) =
        m.rate_limiter.check_and_increment(&ip)
    {
        let mut resp = json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({"error": "Trop de tentatives. Réessayez dans 15 minutes."}),
        );
        if let Ok(val) = HeaderValue::from_str(&retry_after_secs.to_string()) {
            resp.headers_mut().insert(header::RETRY_AFTER, val);
        }
        return resp;
    }

    let Ok(body_bytes) = axum::body::to_bytes(req.into_body(), MAX_LOGIN_BODY_BYTES).await else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "Requête invalide."}),
        );
    };
    let Ok(input) = parse_strict_json::<LoginInput>(&body_bytes) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "Requête invalide."}),
        );
    };
    if input.username.len() > 128 || input.password.len() > 1024 || input.server_id.len() > 128 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "Requête invalide."}),
        );
    }

    if m.secret.is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "Définissez un secret de session d’au moins 32 caractères."}),
        );
    }

    if !same_origin_with(&headers, &host, &peer.remote_addr, |k| (m.env)(k)) {
        return json_response(StatusCode::FORBIDDEN, json!({"error": "Origine refusée."}));
    }

    let remember_me = match &input.remember_me {
        Value::Bool(b) => *b,
        Value::String(s) => s.eq_ignore_ascii_case("true") || s == "1",
        _ => false,
    };

    let user_ok = constant_time_eq(input.username.as_bytes(), m.username.as_bytes());
    if user_ok
        && let Some(ref hash) = m.password_hash
        && verify_password(&input.password, hash)
    {
        let principal = Principal {
            username: m.username.clone(),
            role: "super_admin".to_owned(),
            jellyfin_user_id: "local-admin".to_owned(),
            auth_server_name: "Local Admin".to_owned(),
            auth_server_is_primary: Some(true),
            auth_method: "local-admin".to_owned(),
            ..Principal::default()
        };
        let Ok((cookie_hdr, csrf, _)) = m
            .create_session_identity(
                principal,
                remember_me,
                Some(&headers),
                &peer.remote_addr,
                peer.is_tls,
            )
            .await
        else {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "Erreur interne."}),
            );
        };

        m.rate_limiter.reset(&ip);
        let details = json!({"authType": "local-admin"});
        let _ = log_audit(
            &m.db,
            "Local Admin login successful",
            Some("local-admin"),
            Some(&m.username),
            None,
            Some(&ip),
            Some(&details),
        )
        .await;

        let mut resp = json_response(
            StatusCode::OK,
            Principal {
                username: m.username.clone(),
                role: "super_admin".to_owned(),
                csrf_token: csrf,
                jellyfin_user_id: "local-admin".to_owned(),
                auth_server_name: "Local Admin".to_owned(),
                auth_server_is_primary: Some(true),
                ..Principal::default()
            },
        );
        append_cookie(&mut resp, &cookie_hdr);
        return resp;
    }

    let p1 = (m.env)("JELLYTRACK_LOCAL_ADMIN_PASSWORD");
    let p2 = (m.env)("LOCAL_ADMIN_PASSWORD");
    let p3 = (m.env)("JELLYGATE_LOCAL_ADMIN_PASSWORD");
    let local_pass_env = first_non_empty(&[p1.as_deref(), p2.as_deref(), p3.as_deref()]);
    if m.password_hash.is_none() && user_ok && !local_pass_env.is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "Le mot de passe administrateur local est trop faible. Définissez un mot de passe de 12 caractères minimum, avec au moins trois types de caractères."
            }),
        );
    }

    if user_ok && m.password_hash.is_some() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Identifiants invalides."}),
        );
    }

    if !jellyfin_login_enabled_with(|k| (m.env)(k)) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "La connexion Jellyfin classique est désactivée. Utilisez le SSO."}),
        );
    }

    let mut candidates = collect_login_candidates(&m).await;
    if !input.server_id.is_empty() {
        let selected: Vec<LoginCandidate> = candidates
            .into_iter()
            .filter(|c| c.id == input.server_id && (c.is_primary || c.allow_auth_fallback))
            .collect();
        if selected.len() != 1 {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Authentification par ce serveur non autorisée."}),
            );
        }
        candidates = selected;
    }

    let ldap_only = crate::login_policy::ldap_sso_only_with(|k| (m.env)(k));
    let mut authed: Option<(AuthenticatedUser, LoginCandidate)> = None;

    for candidate in candidates.iter().filter(|c| c.is_primary) {
        match authenticate_local(
            &candidate.url,
            &candidate.api_key,
            &input.username,
            &input.password,
            ldap_only,
        )
        .await
        {
            Ok(user) => {
                authed = Some((user, candidate.clone()));
                break;
            }
            Err(fail) if fail.denied => {
                return json_response(
                    StatusCode::FORBIDDEN,
                    json!({
                        "error": "Connexion par mot de passe refusée. Utilisez le SSO pour les comptes LDAP ; la politique Jellyfin doit être vérifiable."
                    }),
                );
            }
            Err(_) => {}
        }
    }

    if authed.is_none() {
        for candidate in candidates
            .iter()
            .filter(|c| !c.is_primary && c.allow_auth_fallback)
        {
            match authenticate_local(
                &candidate.url,
                &candidate.api_key,
                &input.username,
                &input.password,
                ldap_only,
            )
            .await
            {
                Ok(user) => {
                    authed = Some((user, candidate.clone()));
                    break;
                }
                Err(fail) if fail.denied => {
                    return json_response(
                        StatusCode::FORBIDDEN,
                        json!({"error": "Connexion par mot de passe refusée."}),
                    );
                }
                Err(_) => {}
            }
        }
    }

    if let Some((auth_user, auth_candidate)) = authed {
        let mut role = if auth_user.policy.is_administrator {
            "server_admin".to_owned()
        } else {
            "user".to_owned()
        };
        if global_identity_allowed_with(&auth_candidate.id, &auth_user.id, |k| (m.env)(k)) {
            "super_admin".clone_into(&mut role);
        }

        let session_principal = Principal {
            username: auth_user.name.clone(),
            role: role.clone(),
            jellyfin_user_id: auth_user.id.clone(),
            auth_server_id: auth_candidate.id.clone(),
            auth_server_name: auth_candidate.name.clone(),
            auth_server_is_primary: Some(auth_candidate.is_primary),
            auth_method: "jellyfin".to_owned(),
            ..Principal::default()
        };

        let Ok((cookie_hdr, csrf, _)) = m
            .create_session_identity(
                session_principal,
                remember_me,
                Some(&headers),
                &peer.remote_addr,
                peer.is_tls,
            )
            .await
        else {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "Erreur interne."}),
            );
        };

        m.rate_limiter.reset(&ip);

        if !auth_candidate.id.is_empty() {
            let stable_uid = stable_user_id(&auth_candidate.id, &auth_user.id);
            let _ = upsert_user(
                &m.db,
                &stable_uid,
                &auth_candidate.id,
                &auth_user.id,
                &auth_user.name,
                Utc::now(),
            )
            .await;
        }

        let details = json!({
            "server": auth_candidate.name,
            "isPrimary": auth_candidate.is_primary,
        });
        let _ = log_audit(
            &m.db,
            "Login successful",
            Some(&auth_user.id),
            Some(&auth_user.name),
            None,
            Some(&ip),
            Some(&details),
        )
        .await;

        let mut resp = json_response(
            StatusCode::OK,
            Principal {
                username: auth_user.name,
                role,
                csrf_token: csrf,
                jellyfin_user_id: auth_user.id,
                auth_server_id: auth_candidate.id,
                auth_server_name: auth_candidate.name,
                auth_server_is_primary: Some(auth_candidate.is_primary),
                ..Principal::default()
            },
        );
        append_cookie(&mut resp, &cookie_hdr);
        return resp;
    }

    let details = json!({"reason": "bad_credentials"});
    let _ = log_audit(
        &m.db,
        "Login failed",
        None,
        Some(&input.username),
        None,
        Some(&ip),
        Some(&details),
    )
    .await;

    json_response(
        StatusCode::UNAUTHORIZED,
        json!({"error": "Identifiants invalides."}),
    )
}

type ServerCandidateRow = (String, String, String, String, bool);

async fn collect_login_candidates(m: &AuthManager) -> Vec<LoginCandidate> {
    let mut candidates: Vec<LoginCandidate> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();

    let primary_url =
        (m.env)("JELLYFIN_URL").map_or_default(|v| v.trim().trim_end_matches('/').to_owned());
    let primary_name = (m.env)("JELLYFIN_SERVER_NAME")
        .map(|v| v.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Primary Jellyfin".to_owned());

    if !primary_url.is_empty() {
        let k1 = (m.env)("JELLYFIN_API_KEY");
        let k2 = (m.env)("JELLYTRACK_JELLYFIN_API_KEY");
        seen_urls.insert(primary_url.to_ascii_lowercase());
        candidates.push(LoginCandidate {
            id: String::new(),
            name: primary_name,
            url: primary_url,
            api_key: first_non_empty(&[k1.as_deref(), k2.as_deref()]),
            is_primary: true,
            allow_auth_fallback: false,
        });
    }

    let query = r#"SELECT "id", "name", "url", COALESCE("jellyfinApiKey", ''), "allowAuthFallback" FROM "Server" WHERE "isActive" = TRUE ORDER BY "createdAt", "id""#;
    let rows: Result<Vec<ServerCandidateRow>, sqlx::Error> = match &m.db {
        Database::Sqlite(pool) => sqlx::query_as(query).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(query).fetch_all(pool).await,
    };

    if let Ok(rows) = rows {
        for (sid, sname, surl, skey, allow_fallback) in rows {
            let trimmed_url = surl.trim().trim_end_matches('/').to_owned();
            let norm = trimmed_url.to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            if seen_urls.insert(norm) {
                let is_primary = candidates.is_empty();
                candidates.push(LoginCandidate {
                    id: sid,
                    name: sname,
                    url: trimmed_url,
                    api_key: skey,
                    is_primary,
                    allow_auth_fallback: allow_fallback,
                });
            } else {
                for existing in &mut candidates {
                    if existing
                        .url
                        .trim_end_matches('/')
                        .eq_ignore_ascii_case(&trimmed_url)
                        && existing.id.is_empty()
                    {
                        existing.id.clone_from(&sid);
                        if existing.api_key.is_empty() {
                            existing.api_key.clone_from(&skey);
                        }
                    }
                }
            }
        }
    }

    candidates
}

async fn handle_me(State(m): State<Arc<AuthManager>>, headers: HeaderMap) -> Response {
    let Some(mut p) = m.authenticate_headers(&headers).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };
    p.csrf_token = m.csrf_for_session(p.session_id()).unwrap_or_default();
    if let Ok(identity) = resolve_account(&m.db, &p).await {
        p.jellyfin_user_id = identity.jellyfin_user_id;
        p.auth_server_id = identity.server_id;
        if p.auth_server_name.is_empty() {
            p.auth_server_name = identity.server_name;
        }
    }
    json_response(StatusCode::OK, p)
}

async fn handle_logout(State(m): State<Arc<AuthManager>>, req: Request) -> Response {
    let headers = req.headers().clone();
    let host = request_host(&headers, req.uri());
    let peer = peer_info_from_extensions(req.extensions());

    let Some(p) = m.authenticate_headers(&headers).await else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Session requise."}),
        );
    };
    if !m.check_csrf(&headers, &host, &peer.remote_addr, &p) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Jeton CSRF invalide."}),
        );
    }

    let _ = m.delete_session(p.session_id()).await;
    let secure = cookie_secure_with(Some(&headers), &peer.remote_addr, peer.is_tls, |k| {
        (m.env)(k)
    });
    let clear_cookie = build_set_cookie(
        SESSION_COOKIE_NAME,
        "",
        &CookieOptions {
            path: "/",
            expires: DateTime::<Utc>::from_timestamp(0, 0),
            max_age: Some(-1),
            http_only: true,
            secure,
            same_site: SameSite::Lax,
        },
    );
    let mut resp = json_response(StatusCode::OK, json!({"ok": true}));
    append_cookie(&mut resp, &clear_cookie);
    resp
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OidcStartQuery {
    #[serde(default)]
    server_id: String,
}

async fn handle_oidc_start(
    State(m): State<Arc<AuthManager>>,
    Query(query): Query<OidcStartQuery>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let host = request_host(&headers, req.uri());
    let peer = peer_info_from_extensions(req.extensions());
    let cfg = m.resolve_oidc();

    if !cfg.enabled || m.secret.is_empty() {
        warn!(
            enabled = cfg.enabled,
            has_secret = !m.secret.is_empty(),
            "OIDC start rejected"
        );
        return redirect_response(StatusCode::SEE_OTHER, "/login?error=OAuthSignin", &[]);
    }

    let base_url =
        detect_base_url_with(Some(&headers), &host, &peer.remote_addr, peer.is_tls, |k| {
            (m.env)(k)
        });
    let Ok(redirect_uri) = build_redirect_url(&base_url) else {
        return redirect_response(StatusCode::SEE_OTHER, "/login?error=OAuthSignin", &[]);
    };

    let discovery =
        match tokio::time::timeout(m.oidc_timeout, fetch_discovery(&m.http_client, &cfg.issuer))
            .await
        {
            Ok(Ok(doc)) => doc,
            Ok(Err(err)) => {
                error!(issuer = %cfg.issuer, error = %err, "OIDC provider initialization failed");
                return redirect_response(StatusCode::SEE_OTHER, "/login?error=OAuthSignin", &[]);
            }
            Err(_) => {
                error!(issuer = %cfg.issuer, "OIDC discovery timed out");
                return redirect_response(StatusCode::SEE_OTHER, "/login?error=OAuthSignin", &[]);
            }
        };

    let state = random_base64url(32);
    let nonce = random_base64url(32);
    let verifier = generate_pkce_verifier();
    let mut flow = format!("{state}.{nonce}.{verifier}");

    if !query.server_id.is_empty() {
        if !selectable_server_with(&m.db, &query.server_id, |k| (m.env)(k)).await {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({"error": "Authentification par ce serveur non autorisée."}),
            );
        }
        flow.push('.');
        flow.push_str(&URL_SAFE_NO_PAD.encode(query.server_id.as_bytes()));
    }

    let Ok(auth_url) = build_authorization_url(
        &discovery.authorization_endpoint,
        &cfg.client_id,
        &redirect_uri,
        &state,
        &nonce,
        &verifier,
    ) else {
        return redirect_response(StatusCode::SEE_OTHER, "/login?error=OAuthSignin", &[]);
    };

    let secure = cookie_secure_with(Some(&headers), &peer.remote_addr, peer.is_tls, |k| {
        (m.env)(k)
    });
    let flow_cookie = build_set_cookie(
        OIDC_FLOW_COOKIE,
        &flow,
        &CookieOptions {
            path: "/api/auth",
            expires: None,
            max_age: Some(600),
            http_only: true,
            secure,
            same_site: SameSite::Lax,
        },
    );

    redirect_response(StatusCode::FOUND, &auth_url, &[flow_cookie])
}

#[derive(Deserialize)]
struct OidcCallbackQuery {
    #[serde(default)]
    state: String,
    #[serde(default)]
    code: String,
}

#[allow(clippy::too_many_lines)]
async fn handle_oidc_callback(
    State(m): State<Arc<AuthManager>>,
    Query(query): Query<OidcCallbackQuery>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let host = request_host(&headers, req.uri());
    let peer = peer_info_from_extensions(req.extensions());
    let secure = cookie_secure_with(Some(&headers), &peer.remote_addr, peer.is_tls, |k| {
        (m.env)(k)
    });
    let clear_flow = build_set_cookie(
        OIDC_FLOW_COOKIE,
        "",
        &CookieOptions {
            path: "/api/auth",
            expires: None,
            max_age: Some(-1),
            http_only: true,
            secure,
            same_site: SameSite::Lax,
        },
    );

    let cfg = m.resolve_oidc();
    if !cfg.enabled || m.secret.is_empty() {
        warn!("OIDC callback rejected: disabled or secret missing");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthSignin",
            &[clear_flow],
        );
    }

    let Some(flow_value) = extract_cookie(&headers, OIDC_FLOW_COOKIE) else {
        warn!("OIDC callback missing flow cookie");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthCallback",
            &[clear_flow],
        );
    };

    let parts: Vec<&str> = flow_value.split('.').collect();
    if (parts.len() != 3 && parts.len() != 4)
        || !constant_time_eq(parts[0].as_bytes(), query.state.as_bytes())
        || query.code.is_empty()
    {
        warn!("OIDC state mismatch or code missing");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthCallback",
            &[clear_flow],
        );
    }

    let base_url =
        detect_base_url_with(Some(&headers), &host, &peer.remote_addr, peer.is_tls, |k| {
            (m.env)(k)
        });
    let Ok(redirect_uri) = build_redirect_url(&base_url) else {
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthSignin",
            &[clear_flow],
        );
    };

    let discovery =
        match tokio::time::timeout(m.oidc_timeout, fetch_discovery(&m.http_client, &cfg.issuer))
            .await
        {
            Ok(Ok(doc)) => doc,
            Ok(Err(err)) => {
                error!(error = %err, "OIDC provider re-init failed on callback");
                return redirect_response(
                    StatusCode::SEE_OTHER,
                    "/login?error=OAuthSignin",
                    &[clear_flow],
                );
            }
            Err(_) => {
                error!("OIDC provider re-init timed out on callback");
                return redirect_response(
                    StatusCode::SEE_OTHER,
                    "/login?error=OAuthSignin",
                    &[clear_flow],
                );
            }
        };

    let token = match tokio::time::timeout(
        m.oidc_timeout,
        exchange_code(
            &m.http_client,
            &discovery.token_endpoint,
            &cfg.client_id,
            &cfg.client_secret,
            &redirect_uri,
            &query.code,
            parts[2],
        ),
    )
    .await
    {
        Ok(Ok(tok)) => tok,
        Ok(Err(err)) => {
            error!(error = %err, "OIDC code exchange failed");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthSignin",
                &[clear_flow],
            );
        }
        Err(_) => {
            error!("OIDC code exchange timed out");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthSignin",
                &[clear_flow],
            );
        }
    };

    let Some(raw_id_token) = token.id_token.as_deref().filter(|s| !s.is_empty()) else {
        error!("OIDC missing id_token in token response");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthCallback",
            &[clear_flow],
        );
    };

    let jwks = match tokio::time::timeout(
        m.oidc_timeout,
        fetch_jwks(&m.http_client, &discovery.jwks_uri),
    )
    .await
    {
        Ok(Ok(jwks)) => jwks,
        Ok(Err(err)) => {
            error!(error = %err, "OIDC JWKS fetch failed");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthCallback",
                &[clear_flow],
            );
        }
        Err(_) => {
            error!("OIDC JWKS fetch timed out");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthCallback",
                &[clear_flow],
            );
        }
    };

    let verified = match verify_id_token(
        raw_id_token,
        &discovery.issuer,
        &cfg.client_id,
        &jwks,
        parts[1],
    ) {
        Ok(v) => v,
        Err(err) => {
            error!(error = %err, "OIDC id_token verification failed");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthCallback",
                &[clear_flow],
            );
        }
    };

    let mut raw_claims = verified.claims;
    let username = oidc_account_name_with(&raw_claims, |k| (m.env)(k));
    if username.is_empty() {
        warn!("OIDC missing username claim in token");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=AccessDenied",
            &[clear_flow],
        );
    }

    let mut groups = extract_groups_from_claims(&raw_claims);
    if groups.is_empty()
        && let Some(ref userinfo_url) = discovery.userinfo_endpoint
        && let Ok(Ok(userinfo_claims)) = tokio::time::timeout(
            m.oidc_timeout,
            fetch_userinfo(&m.http_client, userinfo_url, &token.access_token),
        )
        .await
    {
        groups = extract_groups_from_claims(&userinfo_claims);
        for (k, v) in userinfo_claims {
            raw_claims.entry(k).or_insert(v);
        }
    }

    info!(
        username = %username,
        groups = ?groups,
        required_user_group = %cfg.user_group,
        required_admin_group = %cfg.admin_group,
        "OIDC extracted claims"
    );

    let mut role = String::new();
    for group in &groups {
        if !cfg.admin_group.is_empty() && group.eq_ignore_ascii_case(&cfg.admin_group) {
            "admin".clone_into(&mut role);
            break;
        }
        if !cfg.user_group.is_empty() && group.eq_ignore_ascii_case(&cfg.user_group) {
            "user".clone_into(&mut role);
        }
    }
    if role.is_empty() && cfg.admin_group.is_empty() && cfg.user_group.is_empty() {
        "user".clone_into(&mut role);
    }

    let ip = client_ip_from_headers_with(&peer.remote_addr, &headers, |k| (m.env)(k));
    if role.is_empty() {
        let details = json!({
            "userGroups": groups,
            "requiredUserGroup": cfg.user_group,
            "requiredAdminGroup": cfg.admin_group,
        });
        let _ = log_audit(
            &m.db,
            "SSO Login Denied (Unauthorized Group)",
            None,
            Some(&username),
            None,
            Some(&ip),
            Some(&details),
        )
        .await;
        warn!(username = %username, "OIDC SSO Login Denied: user not in required group");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=AccessDeniedGroup",
            &[clear_flow],
        );
    }

    let selected_server = if parts.len() == 4 {
        let Ok(decoded_bytes) = URL_SAFE_NO_PAD.decode(parts[3]) else {
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=AccessDenied",
                &[clear_flow],
            );
        };
        let Ok(decoded) = String::from_utf8(decoded_bytes) else {
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=AccessDenied",
                &[clear_flow],
            );
        };
        if !selectable_server_with(&m.db, &decoded, |k| (m.env)(k)).await {
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=AccessDenied",
                &[clear_flow],
            );
        }
        Some(decoded)
    } else {
        None
    };

    let (account, resolved_server_id) = match m
        .resolve_oidc_account(&raw_claims, selected_server.as_deref())
        .await
    {
        Ok(pair) => pair,
        Err(policy_err) => {
            warn!(username = %username, error = %policy_err, "OIDC account reconciliation failed");
            let code = match policy_err {
                AuthError::SsoProviderRefused => "SSOProviderRefused",
                AuthError::ServerUnreachable => "ServerUnavailable",
                _ => "AccessDenied",
            };
            return redirect_response(
                StatusCode::SEE_OTHER,
                &format!("/login?error={code}"),
                &[clear_flow],
            );
        }
    };

    let proven = oidc_identity_proven_with(&raw_claims, &account, |k| (m.env)(k));
    if cfg.admin_group.is_empty() && cfg.user_group.is_empty() && account.policy.is_administrator {
        if proven {
            "admin".clone_into(&mut role);
        } else {
            warn!(
                username = %account.name,
                "OIDC administrator rights withheld: account matched by an editable profile claim; set OIDC_ADMIN_GROUP or OIDC_USERNAME_CLAIM"
            );
        }
    }

    let mut oidc_admin_group = String::new();
    if role == "admin" && !cfg.admin_group.is_empty() {
        "super_admin".clone_into(&mut role);
        oidc_admin_group = cfg.admin_group;
    } else if role == "admin" {
        "server_admin".clone_into(&mut role);
    }

    if proven && global_identity_allowed_with(&resolved_server_id, &account.id, |k| (m.env)(k)) {
        "super_admin".clone_into(&mut role);
    }

    let final_username = account.name;
    let resolved_jf_id = account.id;
    let stable_id = stable_user_id(&resolved_server_id, &resolved_jf_id);
    if let Err(err) = upsert_user(
        &m.db,
        &stable_id,
        &resolved_server_id,
        &resolved_jf_id,
        &final_username,
        Utc::now(),
    )
    .await
    {
        error!(username = %final_username, error = %err, "OIDC user upsert failed");
        return redirect_response(
            StatusCode::SEE_OTHER,
            "/login?error=OAuthSignin",
            &[clear_flow],
        );
    }

    let session_principal = Principal {
        username: final_username.clone(),
        role: role.clone(),
        jellyfin_user_id: resolved_jf_id.clone(),
        auth_server_id: resolved_server_id,
        auth_method: "oidc".to_owned(),
        oidc_issuer: verified.issuer,
        oidc_subject: verified.subject,
        oidc_admin_group,
        ..Principal::default()
    };

    let session_cookie = match m
        .create_session_identity(
            session_principal,
            false,
            Some(&headers),
            &peer.remote_addr,
            peer.is_tls,
        )
        .await
    {
        Ok((cookie_hdr, _, _)) => cookie_hdr,
        Err(err) => {
            error!(error = %err, "OIDC session identity creation failed");
            return redirect_response(
                StatusCode::SEE_OTHER,
                "/login?error=OAuthSignin",
                &[clear_flow],
            );
        }
    };

    let details = json!({
        "isAdmin": role == "super_admin",
        "groups": groups,
        "provider": "oidc",
    });
    let _ = log_audit(
        &m.db,
        "SSO Login successful",
        Some(&resolved_jf_id),
        Some(&final_username),
        None,
        Some(&ip),
        Some(&details),
    )
    .await;

    info!(
        username = %final_username,
        role = %role,
        jellyfin_user_id = %resolved_jf_id,
        "OIDC SSO Login successful"
    );

    redirect_response(StatusCode::SEE_OTHER, "/", &[session_cookie, clear_flow])
}

async fn handle_linked_accounts(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    let Ok(accounts) = linked_accounts(&m.db, &principal).await else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Compte Jellyfin vérifiable requis."}),
        );
    };
    let Ok(current) = resolve_account(&m.db, &principal).await else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Compte indisponible."}),
        );
    };
    let result: Vec<LinkedAccountView> = accounts
        .into_iter()
        .map(|a| LinkedAccountView {
            current: a.id == current.id,
            id: a.id,
            server_id: a.server_id,
            username: a.username,
            server_name: a.server_name,
        })
        .collect();
    json_response(StatusCode::OK, json!({"accounts": result}))
}

async fn handle_account_proof(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
) -> Response {
    match create_account_proof(&m.db, &principal).await {
        Ok(proof) => json_response(StatusCode::OK, proof),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous à ce compte depuis moins de dix minutes."}),
        ),
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Association indisponible."}),
        ),
    }
}

#[derive(Deserialize)]
struct LinkAccountInput {
    #[serde(default)]
    code: String,
}

async fn handle_link_account(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    req: Request,
) -> Response {
    let Ok(body_bytes) = axum::body::to_bytes(req.into_body(), MAX_LINK_BODY_BYTES).await else {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "Code invalide."}));
    };
    let Ok(input) = serde_json::from_slice::<LinkAccountInput>(&body_bytes) else {
        return json_response(StatusCode::BAD_REQUEST, json!({"error": "Code invalide."}));
    };

    match link_account(&m.db, &principal, &input.code).await {
        Ok(()) => json_response(StatusCode::OK, json!({"linked": true})),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous avant d’associer un compte."}),
        ),
        Err(AuthError::InvalidLinkProof(msg)) => {
            json_response(StatusCode::BAD_REQUEST, json!({"error": msg}))
        }
        Err(AuthError::LinkConflict(msg)) => {
            json_response(StatusCode::CONFLICT, json!({"error": msg}))
        }
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Association indisponible."}),
        ),
    }
}

async fn handle_unlink_account(
    State(m): State<Arc<AuthManager>>,
    AuthenticatedPrincipal(principal): AuthenticatedPrincipal,
    Path(target_id): Path<String>,
) -> Response {
    match unlink_account(&m.db, &principal, &target_id).await {
        Ok(()) => json_response(StatusCode::OK, json!({"unlinked": true})),
        Err(AuthError::SessionNotRecent | AuthError::AccountNotFound) => json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "Reconnectez-vous avant de dissocier un compte."}),
        ),
        Err(AuthError::LinkNotFound) => json_response(
            StatusCode::NOT_FOUND,
            json!({"error": "Compte associé introuvable."}),
        ),
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "Dissociation indisponible."}),
        ),
    }
}

/// Parses a single JSON value from `bytes`, rejecting trailing non-whitespace tokens
/// (matching Go's double `dec.Decode` check in `login`).
fn parse_strict_json<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = T::deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}
