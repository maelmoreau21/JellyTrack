//! OIDC claim-to-Jellyfin account reconciliation and identity-proof rules.

use jellytrack_core::provider::ProviderKind;
use jellytrack_db::Database;
use jellytrack_jellyfin::client::{
    AuthenticatedUser, AuthenticatedUserPolicy, Client as JellyfinClient,
};
use serde_json::{Map, Value};
use tracing::warn;

use crate::error::AuthError;
use crate::identity::{eq_fold, same_jellyfin_id};
use crate::login_policy::{
    JELLYFIN_AUTH_TIMEOUT, ldap_sso_only_with, server_api_key_with, sso_provider_allowed,
};
use crate::server_selection::{ServerCandidate, server_candidates};

/// Returns the username looked up in Jellyfin for an OIDC claim set.
///
/// When `OIDC_USERNAME_CLAIM` is set, ONLY that claim is inspected (with zero fallback).
/// Otherwise falls back to [`oidc_profile_name`].
pub fn oidc_account_name_with<F>(claims: &Map<String, Value>, get: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(claim) = get("OIDC_USERNAME_CLAIM") {
        let claim = claim.trim();
        if !claim.is_empty() {
            return claims
                .get(claim)
                .and_then(Value::as_str)
                .map_or_default(str::trim)
                .to_owned();
        }
    }
    oidc_profile_name(claims)
}

/// Matches JellyTrack's historical OIDC profile claim preference order:
/// `name`, `preferred_username`, `username`, `nickname`, `email`, `sub`.
pub fn oidc_profile_name(claims: &Map<String, Value>) -> String {
    for key in [
        "name",
        "preferred_username",
        "username",
        "nickname",
        "email",
        "sub",
    ] {
        if let Some(val) = claims.get(key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    String::new()
}

/// Reports whether `account` was selected by an identity claim that the end user
/// cannot freely edit at the provider (signed Jellyfin IDs, operator-vouched
/// `OIDC_USERNAME_CLAIM`, `sub`, `preferred_username`, `username`, or `email` when
/// `email_verified == true`).
///
/// Mirrors Go's `oidcIdentityProven`.
pub fn oidc_identity_proven_with<F>(
    claims: &Map<String, Value>,
    account: &AuthenticatedUser,
    get: F,
) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(id) = claims.get("jellyfin_user_id").and_then(Value::as_str)
        && same_jellyfin_id(id, &account.id)
    {
        return true;
    }

    if let Some(linked) = claims.get("jellyfin_accounts").and_then(Value::as_array) {
        for raw in linked {
            if let Some(entry) = raw.as_object()
                && let Some(id) = entry.get("userId").and_then(Value::as_str)
                && same_jellyfin_id(id, &account.id)
            {
                return true;
            }
        }
    }

    if get("OIDC_USERNAME_CLAIM").is_some_and(|v| !v.trim().is_empty()) {
        return true;
    }

    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !subject.is_empty() && account.id == format!("oidc-{subject}") {
        return true;
    }

    let mut keys: Vec<&str> = vec!["preferred_username", "username", "sub"];
    if claims
        .get("email_verified")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        keys.push("email");
    }

    let account_name = account.name.trim();
    for key in keys {
        if let Some(val) = claims.get(key).and_then(Value::as_str)
            && eq_fold(val.trim(), account_name)
        {
            return true;
        }
    }

    false
}

/// Reconciles verified OIDC ID-token claims to a Jellyfin account and server ID.
///
/// Mirrors Go's `Manager.oidcAccount`.
pub async fn oidc_account<F>(
    db: &Database,
    claims: &Map<String, Value>,
    selected_server: Option<&str>,
    get: F,
) -> Result<(AuthenticatedUser, String), AuthError>
where
    F: Fn(&str) -> Option<String>,
{
    let (server_id, user_id, subject) = extract_explicit_claims(claims, selected_server)?;
    let ldap_only = ldap_sso_only_with(&get);

    if !server_id.is_empty() && !user_id.is_empty() {
        return verify_explicit_oidc_account(db, &server_id, &user_id, ldap_only, &get).await;
    }
    if !server_id.is_empty() || !user_id.is_empty() {
        return Err(AuthError::Oidc(
            "incomplete Jellyfin identity claims in token".to_owned(),
        ));
    }

    reconcile_oidc_account_by_name(db, claims, &subject, ldap_only, &get).await
}

fn extract_explicit_claims(
    claims: &Map<String, Value>,
    selected_server: Option<&str>,
) -> Result<(String, String, String), AuthError> {
    let mut server_id = claims
        .get("jellyfin_server_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut user_id = claims
        .get("jellyfin_user_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    if let Some(selected) = selected_server
        && !selected.is_empty()
        && selected != server_id
    {
        let accounts = claims
            .get("jellyfin_accounts")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                AuthError::Oidc(
                    "selected account is not uniquely present in signed claims".to_owned(),
                )
            })?;
        let mut count = 0usize;
        for raw in accounts {
            let Some(obj) = raw.as_object() else {
                return Err(AuthError::Oidc("invalid signed account claim".to_owned()));
            };
            let sid = obj
                .get("serverId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let uid = obj
                .get("userId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if sid == selected && !uid.is_empty() {
                sid.clone_into(&mut server_id);
                uid.clone_into(&mut user_id);
                count += 1;
            }
        }
        if count != 1 {
            return Err(AuthError::Oidc(
                "selected account is not uniquely present in signed claims".to_owned(),
            ));
        }
    }

    if subject.is_empty() {
        return Err(AuthError::Oidc(
            "missing stable identity claims: sub is required".to_owned(),
        ));
    }

    Ok((server_id, user_id, subject))
}

async fn verify_explicit_oidc_account<F>(
    db: &Database,
    server_id: &str,
    user_id: &str,
    ldap_only: bool,
    get: &F,
) -> Result<(AuthenticatedUser, String), AuthError>
where
    F: Fn(&str) -> Option<String>,
{
    let query = db.bind(
        r#"SELECT "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "id"=? AND "isActive"=TRUE AND "provider"='jellyfin'"#,
    );
    let row: Option<(String, String)> = match db {
        Database::Sqlite(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*query))
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
        Database::Postgres(pool) => {
            sqlx::query_as(sqlx::AssertSqlSafe(&*query))
                .bind(server_id)
                .fetch_optional(pool)
                .await?
        }
    };
    let (base_url, stored_key) = row.ok_or(AuthError::AccountNotFound)?;
    let api_key = server_api_key_with(&base_url, &stored_key, get);
    let client =
        JellyfinClient::new(&base_url, &api_key).map_err(|e| AuthError::Oidc(e.to_string()))?;

    let user = tokio::time::timeout(JELLYFIN_AUTH_TIMEOUT, client.authentication_user(user_id))
        .await
        .map_err(|_| AuthError::Oidc("Jellyfin identity lookup timed out".to_owned()))?
        .map_err(|e| AuthError::Oidc(e.to_string()))?;

    if !same_jellyfin_id(&user.id, user_id)
        || user.name.is_empty()
        || user.policy.is_disabled
        || !sso_provider_allowed(&user.policy.authentication_provider_id, ldap_only)
    {
        return Err(AuthError::Oidc(
            "SSO requires verified Jellyfin identity and allowed authentication provider"
                .to_owned(),
        ));
    }

    Ok((user, server_id.to_owned()))
}

async fn reconcile_oidc_account_by_name<F>(
    db: &Database,
    claims: &Map<String, Value>,
    subject: &str,
    ldap_only: bool,
    get: &F,
) -> Result<(AuthenticatedUser, String), AuthError>
where
    F: Fn(&str) -> Option<String>,
{
    let target_name = oidc_account_name_with(claims, get);
    if target_name.is_empty() {
        return Err(AuthError::Oidc("missing username in claims".to_owned()));
    }

    let servers = reconciliation_servers(db, get).await;
    let mut unreachable = false;

    for srv in &servers {
        let api_key = server_api_key_with(&srv.url, &srv.api_key, get);
        let client = match JellyfinClient::new(&srv.url, &api_key) {
            Ok(c) => c,
            Err(err) => {
                warn!(server = %srv.id, error = %err, "OIDC reconciliation jellyfin client init failed");
                continue;
            }
        };

        let users = match tokio::time::timeout(JELLYFIN_AUTH_TIMEOUT, client.authentication_users())
            .await
        {
            Ok(Ok(users)) => users,
            Ok(Err(err)) => {
                warn!(server = %srv.id, url = %srv.url, error = %err, "OIDC reconciliation fetching users failed");
                unreachable = unreachable || !api_key.is_empty();
                continue;
            }
            Err(_) => {
                warn!(server = %srv.id, url = %srv.url, "OIDC reconciliation fetching users timed out");
                unreachable = unreachable || !api_key.is_empty();
                continue;
            }
        };

        let mut matched: Option<AuthenticatedUser> = None;
        let mut match_count = 0usize;
        for u in users {
            if eq_fold(u.name.trim(), &target_name) && !u.id.is_empty() {
                matched = Some(u);
                match_count += 1;
            }
        }

        if match_count > 1 {
            return Err(AuthError::AmbiguousIdentity(
                "ambiguous Jellyfin name; explicit Jellyfin identity claims required".to_owned(),
            ));
        }

        if let Some(user) = matched {
            if user.policy.is_disabled {
                return Err(AuthError::Forbidden("Jellyfin account disabled".to_owned()));
            }
            if !sso_provider_allowed(&user.policy.authentication_provider_id, ldap_only) {
                return Err(AuthError::SsoProviderRefused);
            }
            return Ok((user, srv.id.clone()));
        }
    }

    if unreachable {
        return Err(AuthError::ServerUnreachable);
    }

    let fallback_server_id = servers
        .first()
        .map_or_else(|| "master".to_owned(), |s| s.id.clone());

    Ok((
        AuthenticatedUser {
            id: format!("oidc-{subject}"),
            name: target_name,
            policy: AuthenticatedUserPolicy::default(),
        },
        fallback_server_id,
    ))
}

/// Lists the Jellyfin servers searched by name. The environment server keeps
/// `JELLYFIN_SERVER_ID`, then its row ID, then the historical `"master"`.
async fn reconciliation_servers<F>(db: &Database, get: &F) -> Vec<ServerCandidate>
where
    F: Fn(&str) -> Option<String>,
{
    let primary_id = get("JELLYFIN_SERVER_ID")
        .map(|id| id.trim().to_owned())
        .filter(|id| id != "master")
        .unwrap_or_default();
    let mut servers = server_candidates(db, get, primary_id).await;
    servers.retain(|server| server.provider == ProviderKind::Jellyfin);
    for server in &mut servers {
        if server.id.is_empty() {
            "master".clone_into(&mut server.id);
        }
    }
    servers
}
