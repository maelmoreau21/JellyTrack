//! Local admin & media-server credential login handlers.

use jellytrack_core::requestip::PeerInfo;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use chrono::Utc;
use jellytrack_core::security::constant_time_eq;
use jellytrack_db::log_audit;
use jellytrack_jellyfin::client::AuthenticatedUser;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::AuthError;
use crate::identity::{stable_user_id, upsert_user};
use crate::login_policy::{
    authenticate_provider_local, jellyfin_login_enabled_with, ldap_sso_only_with,
};
use crate::manager::{AuthManager, append_cookie, json_response, peer_info_from_extensions};
use crate::origin::{client_ip_from_headers_with, request_host, same_origin_with};
use crate::password::{first_non_empty, verify_password_blocking};
use crate::roles::{Principal, global_identity_allowed_with};
use crate::server_selection::{ServerCandidate, server_candidates};

const MAX_LOGIN_BODY_BYTES: usize = 8192;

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

pub(crate) async fn handle_login(State(m): State<Arc<AuthManager>>, req: Request) -> Response {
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

    if let Some(resp) = try_local_admin_login(&m, &input, remember_me, &headers, &peer, &ip).await {
        return resp;
    }

    if !jellyfin_login_enabled_with(|k| (m.env)(k)) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({"error": "La connexion Jellyfin classique est désactivée. Utilisez le SSO."}),
        );
    }

    complete_provider_login(&m, &input, remember_me, &headers, &peer, &ip).await
}

async fn try_local_admin_login(
    m: &AuthManager,
    input: &LoginInput,
    remember_me: bool,
    headers: &HeaderMap,
    peer: &PeerInfo,
    ip: &str,
) -> Option<Response> {
    if !constant_time_eq(input.username.as_bytes(), m.username.as_bytes()) {
        return None;
    }

    if let Some(ref hash) = m.password_hash {
        if verify_password_blocking(&input.password, hash).await {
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
                    Some(headers),
                    &peer.remote_addr,
                    peer.is_tls,
                )
                .await
            else {
                return Some(json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "Erreur interne."}),
                ));
            };

            m.rate_limiter.reset(ip);
            let details = json!({"authType": "local-admin"});
            let _ = log_audit(
                &m.db,
                "Local Admin login successful",
                Some("local-admin"),
                Some(&m.username),
                None,
                Some(ip),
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
            return Some(resp);
        }
        return Some(json_response(
            StatusCode::UNAUTHORIZED,
            json!({"error": "Identifiants invalides."}),
        ));
    }

    let p1 = (m.env)("JELLYTRACK_LOCAL_ADMIN_PASSWORD");
    let p2 = (m.env)("LOCAL_ADMIN_PASSWORD");
    let p3 = (m.env)("JELLYGATE_LOCAL_ADMIN_PASSWORD");
    let local_pass_env = first_non_empty(&[p1.as_deref(), p2.as_deref(), p3.as_deref()]);
    if !local_pass_env.is_empty() {
        return Some(json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error": "Le mot de passe administrateur local est trop faible. Définissez un mot de passe de 12 caractères minimum, avec au moins trois types de caractères."
            }),
        ));
    }

    None
}

async fn complete_provider_login(
    m: &AuthManager,
    input: &LoginInput,
    remember_me: bool,
    headers: &HeaderMap,
    peer: &PeerInfo,
    ip: &str,
) -> Response {
    let mut candidates = server_candidates(&m.db, &|k: &str| (m.env)(k), String::new()).await;
    if !input.server_id.is_empty() {
        let selected: Vec<ServerCandidate> = candidates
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

    let ldap_only = ldap_sso_only_with(|k| (m.env)(k));
    match authenticate_candidates(&candidates, input, ldap_only).await {
        Ok(Some((auth_user, auth_candidate))) => {
            issue_provider_session(m, auth_user, auth_candidate, remember_me, headers, peer, ip)
                .await
        }
        Ok(None) => {
            let details = json!({"reason": "bad_credentials"});
            let _ = log_audit(
                &m.db,
                "Login failed",
                None,
                Some(&input.username),
                None,
                Some(ip),
                Some(&details),
            )
            .await;
            json_response(
                StatusCode::UNAUTHORIZED,
                json!({"error": "Identifiants invalides."}),
            )
        }
        Err(resp) => resp,
    }
}

async fn authenticate_candidates(
    candidates: &[ServerCandidate],
    input: &LoginInput,
    ldap_only: bool,
) -> Result<Option<(AuthenticatedUser, ServerCandidate)>, Response> {
    let primaries = candidates.iter().filter(|c| c.is_primary);
    let fallbacks = candidates
        .iter()
        .filter(|c| !c.is_primary && c.allow_auth_fallback);
    for candidate in primaries.chain(fallbacks) {
        match authenticate_provider_local(
            candidate.provider,
            &candidate.url,
            &candidate.api_key,
            &input.username,
            &input.password,
            ldap_only,
        )
        .await
        {
            Ok(user) => return Ok(Some((user, candidate.clone()))),
            Err(fail) if fail.denied => {
                let message = if candidate.is_primary {
                    "Connexion par mot de passe refusée. Utilisez le SSO pour les comptes LDAP ; la politique Jellyfin doit être vérifiable."
                } else {
                    "Connexion par mot de passe refusée."
                };
                return Err(json_response(
                    StatusCode::FORBIDDEN,
                    json!({"error": message}),
                ));
            }
            Err(_) => {}
        }
    }

    Ok(None)
}

async fn issue_provider_session(
    m: &AuthManager,
    auth_user: AuthenticatedUser,
    auth_candidate: ServerCandidate,
    remember_me: bool,
    headers: &HeaderMap,
    peer: &PeerInfo,
    ip: &str,
) -> Response {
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
        auth_method: auth_candidate.provider.as_str().to_owned(),
        ..Principal::default()
    };

    let Ok((cookie_hdr, csrf, _)) = m
        .create_session_identity(
            session_principal,
            remember_me,
            Some(headers),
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

    m.rate_limiter.reset(ip);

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
        Some(ip),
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
    resp
}

/// Parses a single JSON value from `bytes`, rejecting trailing non-whitespace tokens
/// (matching Go's double `dec.Decode` check in `login`).
fn parse_strict_json<T: for<'de> Deserialize<'de>>(bytes: &Bytes) -> Result<T, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = T::deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}
