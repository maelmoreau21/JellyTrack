//! Auth options, session status/metadata, CSRF, provider discovery, `/api/auth/me`, and logout.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, Utc};
use jellytrack_core::security::encode_hex;
use jellytrack_db::{Database, api_time};
use serde_json::{Value, json};

use crate::identity::resolve_account;
use crate::login_policy::jellyfin_login_enabled_with;
use crate::manager::{AuthManager, append_cookie, json_response, peer_info_from_extensions};
use crate::origin::{CookieOptions, SameSite, build_set_cookie, cookie_secure_with, request_host};
use crate::server_selection::login_servers_with;
use crate::session::SESSION_COOKIE_NAME;
use crate::sso_label::sso_button_label;

pub(crate) async fn handle_auth_options(State(m): State<Arc<AuthManager>>) -> Response {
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

pub(crate) async fn handle_sso_config(State(m): State<Arc<AuthManager>>) -> Response {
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

pub(crate) async fn handle_auth_status(
    State(m): State<Arc<AuthManager>>,
    headers: HeaderMap,
) -> Response {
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

pub(crate) async fn handle_auth_session(
    State(m): State<Arc<AuthManager>>,
    headers: HeaderMap,
) -> Response {
    let Some(mut p) = m.authenticate_headers(&headers).await else {
        return json_response(StatusCode::OK, json!({}));
    };

    let exp_sql =
        m.db.bind(r#"SELECT CAST("expiresAt" AS TEXT) FROM "AuthSession" WHERE "id"=?"#);
    let expires_str: String = match &m.db {
        Database::Sqlite(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(&*exp_sql))
            .bind(p.session_id())
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        Database::Postgres(pool) => sqlx::query_scalar(sqlx::AssertSqlSafe(&*exp_sql))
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
            "expires": api_time(expires_str),
        }),
    )
}

pub(crate) async fn handle_auth_csrf(
    State(m): State<Arc<AuthManager>>,
    headers: HeaderMap,
) -> Response {
    let token = if let Some(p) = m.authenticate_headers(&headers).await {
        m.csrf_for_session(p.session_id()).unwrap_or_default()
    } else {
        encode_hex(b"anonymous-csrf")
    };
    json_response(StatusCode::OK, json!({"csrfToken": token}))
}

pub(crate) async fn handle_auth_providers(State(m): State<Arc<AuthManager>>) -> Response {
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

pub(crate) async fn handle_me(State(m): State<Arc<AuthManager>>, headers: HeaderMap) -> Response {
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

pub(crate) async fn handle_logout(State(m): State<Arc<AuthManager>>, req: Request) -> Response {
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
