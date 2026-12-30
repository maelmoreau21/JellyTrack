//! OIDC login start (`/api/auth/oidc/start`) and callback (`/api/auth/oidc/callback`,
//! `/api/auth/callback/oidc`, `/api/auth/callback/sso`) handlers.

use jellytrack_core::requestip::PeerInfo;
use std::sync::Arc;

use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use jellytrack_core::security::constant_time_eq;
use jellytrack_db::log_audit;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tracing::{error, info, warn};

use crate::error::AuthError;
use crate::identity::{eq_fold, stable_user_id, upsert_user};
use crate::login_policy::oidc_identity_proven_with;
use crate::manager::oidc_exchange::{OidcLogin, exchange_and_verify_oidc};
use crate::manager::{AuthManager, json_response, peer_info_from_extensions, redirect_response};
use crate::oidc::{
    OIDC_FLOW_COOKIE, build_authorization_url, build_redirect_url, fetch_discovery,
    generate_pkce_verifier,
};
use crate::origin::{
    CookieOptions, SameSite, build_set_cookie, client_ip_from_headers_with, cookie_secure_with,
    detect_base_url_with, extract_cookie, request_host,
};
use crate::password::random_base64url;
use crate::roles::{Principal, ResolvedOidcConfig, global_identity_allowed_with};
use crate::server_selection::selectable_server_with;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OidcStartQuery {
    #[serde(default)]
    server_id: String,
}

#[derive(Deserialize)]
pub(crate) struct OidcCallbackQuery {
    #[serde(default)]
    state: String,
    #[serde(default)]
    code: String,
}

pub(crate) async fn handle_oidc_start(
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
    let Ok(redirect_uri) = build_redirect_url(&base_url).inspect_err(log_login_failure) else {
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
    )
    .inspect_err(log_login_failure) else {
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

pub(crate) async fn handle_oidc_callback(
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
    let fail = |code: &str| {
        redirect_response(
            StatusCode::SEE_OTHER,
            &format!("/login?error={code}"),
            std::slice::from_ref(&clear_flow),
        )
    };

    let cfg = m.resolve_oidc();
    if !cfg.enabled || m.secret.is_empty() {
        warn!("OIDC callback rejected: disabled or secret missing");
        return fail("OAuthSignin");
    }

    let Some(flow_value) = extract_cookie(&headers, OIDC_FLOW_COOKIE) else {
        warn!("OIDC callback missing flow cookie");
        return fail("OAuthCallback");
    };
    let parts: Vec<&str> = flow_value.split('.').collect();
    if (parts.len() != 3 && parts.len() != 4)
        || !constant_time_eq(parts[0].as_bytes(), query.state.as_bytes())
        || query.code.is_empty()
    {
        warn!("OIDC state mismatch or code missing");
        return fail("OAuthCallback");
    }

    let base_url =
        detect_base_url_with(Some(&headers), &host, &peer.remote_addr, peer.is_tls, |k| {
            (m.env)(k)
        });
    let Ok(redirect_uri) = build_redirect_url(&base_url).inspect_err(log_login_failure) else {
        return fail("OAuthSignin");
    };

    let OidcLogin {
        token: verified,
        username,
        groups,
    } = match exchange_and_verify_oidc(&m, &cfg, &redirect_uri, &query.code, parts[2], parts[1])
        .await
    {
        Ok(login) => login,
        Err(code) => return fail(code),
    };
    let raw_claims = verified.claims;

    info!(
        username = %username,
        groups = ?groups,
        required_user_group = %cfg.user_group,
        required_admin_group = %cfg.admin_group,
        "OIDC extracted claims"
    );

    let role = resolve_group_role(&groups, &cfg);
    let ip = client_ip_from_headers_with(&peer.remote_addr, &headers, |k| (m.env)(k));
    if role.is_empty() {
        log_oidc_group_denied(&m, &username, &groups, &cfg, &ip).await;
        return fail("AccessDeniedGroup");
    }

    let Ok(selected_server) = decode_selected_server(&m, parts.get(3).copied()).await else {
        return fail("AccessDenied");
    };

    finalize_oidc_session(
        &m,
        cfg,
        &raw_claims,
        verified.issuer,
        verified.subject,
        &username,
        role,
        &groups,
        selected_server.as_deref(),
        &headers,
        &peer,
        &ip,
        clear_flow,
    )
    .await
}

fn log_login_failure(err: &AuthError) {
    error!(error = %err, "OIDC login cannot continue");
}

async fn log_oidc_group_denied(
    m: &AuthManager,
    username: &str,
    groups: &[String],
    cfg: &ResolvedOidcConfig,
    ip: &str,
) {
    let details = json!({
        "userGroups": groups,
        "requiredUserGroup": cfg.user_group,
        "requiredAdminGroup": cfg.admin_group,
    });
    let _ = log_audit(
        &m.db,
        "SSO Login Denied (Unauthorized Group)",
        None,
        Some(username),
        None,
        Some(ip),
        Some(&details),
    )
    .await;
    warn!(
        username = %username,
        groups = ?groups,
        required_user_group = %cfg.user_group,
        required_admin_group = %cfg.admin_group,
        "OIDC SSO Login Denied: user not in required group"
    );
}

fn resolve_oidc_final_role(
    m: &AuthManager,
    cfg: &ResolvedOidcConfig,
    raw_claims: &Map<String, Value>,
    account: &jellytrack_jellyfin::client::AuthenticatedUser,
    resolved_server_id: &str,
    mut role: String,
) -> (String, String) {
    let proven = oidc_identity_proven_with(raw_claims, account, |k| (m.env)(k));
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
        oidc_admin_group.clone_from(&cfg.admin_group);
    } else if role == "admin" {
        "server_admin".clone_into(&mut role);
    }

    if proven && global_identity_allowed_with(resolved_server_id, &account.id, |k| (m.env)(k)) {
        "super_admin".clone_into(&mut role);
    }
    (role, oidc_admin_group)
}

#[allow(clippy::too_many_arguments)]
async fn finalize_oidc_session(
    m: &AuthManager,
    cfg: ResolvedOidcConfig,
    raw_claims: &Map<String, Value>,
    issuer: String,
    subject: String,
    username: &str,
    role: String,
    groups: &[String],
    selected_server: Option<&str>,
    headers: &axum::http::HeaderMap,
    peer: &PeerInfo,
    ip: &str,
    clear_flow: String,
) -> Response {
    let fail = |code: &str| {
        redirect_response(
            StatusCode::SEE_OTHER,
            &format!("/login?error={code}"),
            std::slice::from_ref(&clear_flow),
        )
    };

    let (account, resolved_server_id) = match m
        .resolve_oidc_account(raw_claims, selected_server)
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
            return fail(code);
        }
    };

    let (role, oidc_admin_group) =
        resolve_oidc_final_role(m, &cfg, raw_claims, &account, &resolved_server_id, role);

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
        return fail("OAuthSignin");
    }

    let session_principal = Principal {
        username: final_username.clone(),
        role: role.clone(),
        jellyfin_user_id: resolved_jf_id.clone(),
        auth_server_id: resolved_server_id,
        auth_method: "oidc".to_owned(),
        oidc_issuer: issuer,
        oidc_subject: subject,
        oidc_admin_group,
        ..Principal::default()
    };

    let session_cookie = match m
        .create_session_identity(
            session_principal,
            false,
            Some(headers),
            &peer.remote_addr,
            peer.is_tls,
        )
        .await
    {
        Ok((cookie_hdr, _, _)) => cookie_hdr,
        Err(err) => {
            error!(error = %err, "OIDC session identity creation failed");
            return fail("OAuthSignin");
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
        Some(ip),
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

fn resolve_group_role(groups: &[String], cfg: &ResolvedOidcConfig) -> String {
    let mut role = String::new();
    for group in groups {
        if !cfg.admin_group.is_empty() && eq_fold(group, &cfg.admin_group) {
            "admin".clone_into(&mut role);
            break;
        }
        if !cfg.user_group.is_empty() && eq_fold(group, &cfg.user_group) {
            "user".clone_into(&mut role);
        }
    }
    if role.is_empty() && cfg.admin_group.is_empty() && cfg.user_group.is_empty() {
        "user".clone_into(&mut role);
    }
    role
}

async fn decode_selected_server(
    m: &AuthManager,
    encoded: Option<&str>,
) -> Result<Option<String>, ()> {
    let Some(raw) = encoded else {
        return Ok(None);
    };
    let decoded_bytes = URL_SAFE_NO_PAD.decode(raw).map_err(|_| ())?;
    let decoded = String::from_utf8(decoded_bytes).map_err(|_| ())?;
    if !selectable_server_with(&m.db, &decoded, |k| (m.env)(k)).await {
        return Err(());
    }
    Ok(Some(decoded))
}
