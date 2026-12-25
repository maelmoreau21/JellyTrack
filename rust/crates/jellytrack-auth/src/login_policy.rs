//! Jellyfin password authentication policy, LDAP SSO-only enforcement, and OIDC
//! account reconciliation.
//!
//! Mirrors Go's `internal/auth/login_policy.go`.

use std::collections::HashSet;
use std::time::Duration;

use jellytrack_core::config::{environment_bool, environment_override_with};
use jellytrack_db::Database;
use jellytrack_jellyfin::client::{
    AuthenticatedUser, AuthenticatedUserPolicy, Client as JellyfinClient,
    LDAP_AUTHENTICATION_PROVIDER, LOCAL_AUTHENTICATION_PROVIDER,
    authenticate as jellyfin_authenticate,
};
use serde_json::{Map, Value};
use tracing::warn;

use crate::error::AuthError;
use crate::identity::same_jellyfin_id;
use crate::password::first_non_empty;

const JELLYFIN_AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// Reports whether classic Jellyfin username/password login is enabled (`JELLYFIN_AUTH_ENABLED`,
/// defaults to `true`).
pub fn jellyfin_login_enabled() -> bool {
    jellyfin_login_enabled_with(|k| std::env::var(k).ok())
}

/// Custom-env variant of [`jellyfin_login_enabled`].
pub fn jellyfin_login_enabled_with<F>(get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let (value, set) = environment_override_with("true", &["JELLYFIN_AUTH_ENABLED"], get);
    !set || environment_bool(&value)
}

/// Reports whether `LDAP_SSO_ONLY` is active (defaults to `true`).
pub fn ldap_sso_only() -> bool {
    ldap_sso_only_with(|k| std::env::var(k).ok())
}

/// Custom-env variant of [`ldap_sso_only`].
pub fn ldap_sso_only_with<F>(get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let (value, set) = environment_override_with("true", &["LDAP_SSO_ONLY"], get);
    !set || environment_bool(&value)
}

/// Returns `true` if a Jellyfin authentication provider ID is permitted to sign in via SSO.
pub fn sso_provider_allowed(provider: &str, ldap_only: bool) -> bool {
    provider == LDAP_AUTHENTICATION_PROVIDER
        || (!ldap_only && provider == LOCAL_AUTHENTICATION_PROVIDER)
}

/// Returns `true` if a Jellyfin authentication provider ID is permitted to sign in via password.
pub fn password_provider_allowed(provider: &str, ldap_only: bool) -> bool {
    provider == LOCAL_AUTHENTICATION_PROVIDER
        || (!ldap_only && provider == LDAP_AUTHENTICATION_PROVIDER)
}

/// Prefers the environment API key for the primary server matching `JELLYFIN_URL`.
///
/// Mirrors Go's `serverAPIKey`.
pub fn server_api_key(server_url: &str, stored: &str) -> String {
    server_api_key_with(server_url, stored, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`server_api_key`].
pub fn server_api_key_with<F>(server_url: &str, stored: &str, get: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let primary = get("JELLYFIN_URL").map_or_default(|v| v.trim().trim_end_matches('/').to_owned());
    if !primary.is_empty()
        && server_url
            .trim_end_matches('/')
            .eq_ignore_ascii_case(&primary)
    {
        let k1 = get("JELLYFIN_API_KEY");
        let k2 = get("JELLYTRACK_JELLYFIN_API_KEY");
        return first_non_empty(&[k1.as_deref(), k2.as_deref(), Some(stored)]);
    }
    stored.to_owned()
}

/// Failure returned by [`authenticate_local`], distinguishing terminal policy/metadata
/// refusals (`denied == true`, which abort fallback immediately) from ordinary bad credentials.
#[derive(Debug)]
pub struct LocalAuthFailure {
    /// When `true`, caller must refuse login (403) without attempting fallback servers.
    pub denied: bool,
    /// Underlying error detail.
    pub error: AuthError,
}

/// Verifies Jellyfin username/password login with preflight and post-login administrative
/// policy checks.
///
/// Mirrors Go's `authenticateLocal`:
/// 1. Enumerates `/Users` with the admin API key; metadata errors are terminal (`denied = true`).
/// 2. Requires a unique case-insensitive username match, enabled account, and allowed provider.
/// 3. Authenticates credentials via `POST /Users/AuthenticateByName`.
/// 4. Re-reads `/Users/{id}` with the admin API key to confirm the identity and provider did not change.
pub async fn authenticate_local(
    base_url: &str,
    api_key: &str,
    username: &str,
    password: &str,
    ldap_only: bool,
) -> Result<AuthenticatedUser, LocalAuthFailure> {
    let fut = async {
        let client = JellyfinClient::new(base_url, api_key).map_err(|e| LocalAuthFailure {
            denied: true,
            error: AuthError::PasswordLoginForbidden(e.to_string()),
        })?;

        let users = client
            .authentication_users()
            .await
            .map_err(|e| LocalAuthFailure {
                denied: true,
                error: AuthError::PasswordLoginForbidden(e.to_string()),
            })?;

        let mut matched: Option<&AuthenticatedUser> = None;
        for u in &users {
            if u.name.eq_ignore_ascii_case(username) {
                if matched.is_some() {
                    return Err(LocalAuthFailure {
                        denied: true,
                        error: AuthError::AmbiguousIdentity("ambiguous identity".to_owned()),
                    });
                }
                matched = Some(u);
            }
        }

        let Some(matched) = matched else {
            return Err(LocalAuthFailure {
                denied: false,
                error: AuthError::InvalidCredentials,
            });
        };

        if matched.id.is_empty()
            || matched.policy.is_disabled
            || !password_provider_allowed(&matched.policy.authentication_provider_id, ldap_only)
        {
            return Err(LocalAuthFailure {
                denied: true,
                error: AuthError::PasswordLoginForbidden("password login forbidden".to_owned()),
            });
        }

        let authed = jellyfin_authenticate(base_url, username, password)
            .await
            .map_err(|_| LocalAuthFailure {
                denied: false,
                error: AuthError::InvalidCredentials,
            })?;

        if !same_jellyfin_id(&authed.id, &matched.id) {
            return Err(LocalAuthFailure {
                denied: true,
                error: AuthError::PasswordLoginForbidden("identity changed".to_owned()),
            });
        }

        let current =
            client
                .authentication_user(&authed.id)
                .await
                .map_err(|_| LocalAuthFailure {
                    denied: true,
                    error: AuthError::PasswordLoginForbidden(
                        "unverifiable local identity".to_owned(),
                    ),
                })?;

        if current.name.is_empty()
            || !same_jellyfin_id(&current.id, &matched.id)
            || current.policy.is_disabled
            || !password_provider_allowed(&current.policy.authentication_provider_id, ldap_only)
            || current.policy.authentication_provider_id
                != matched.policy.authentication_provider_id
        {
            return Err(LocalAuthFailure {
                denied: true,
                error: AuthError::PasswordLoginForbidden("unverifiable local identity".to_owned()),
            });
        }

        Ok(current)
    };

    tokio::time::timeout(JELLYFIN_AUTH_TIMEOUT, fut)
        .await
        .map_err(|_| LocalAuthFailure {
            denied: true,
            error: AuthError::PasswordLoginForbidden(
                "Jellyfin authentication timed out".to_owned(),
            ),
        })?
}

/// Returns the username looked up in Jellyfin for an OIDC claim set.
///
/// When `OIDC_USERNAME_CLAIM` is set, ONLY that claim is inspected (with zero fallback).
/// Otherwise falls back to [`oidc_profile_name`].
pub fn oidc_account_name(claims: &Map<String, Value>) -> String {
    oidc_account_name_with(claims, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`oidc_account_name`].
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
pub fn oidc_identity_proven(claims: &Map<String, Value>, account: &AuthenticatedUser) -> bool {
    oidc_identity_proven_with(claims, account, |k| std::env::var(k).ok())
}

/// Custom-env variant of [`oidc_identity_proven`].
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
            && val.trim().eq_ignore_ascii_case(account_name)
        {
            return true;
        }
    }

    false
}

#[derive(Debug, Clone)]
struct ServerCandidate {
    id: String,
    url: String,
    api_key: String,
}

/// Reconciles verified OIDC ID-token claims to a Jellyfin account and server ID.
///
/// Mirrors Go's `Manager.oidcAccount`:
/// 1. Validates `sub` is present; if `selected_server` is supplied and differs from
///    `jellyfin_server_id`, looks up a unique match in signed `jellyfin_accounts`.
/// 2. If explicit `(jellyfin_server_id, jellyfin_user_id)` claims are present, verifies
///    the user directly against that active Jellyfin server.
/// 3. Rejects incomplete pairs (only one of `jellyfin_server_id` / `jellyfin_user_id`).
/// 4. Otherwise reconciles by [`oidc_account_name`] across the primary server and active
///    DB servers; refuses with [`AuthError::SsoProviderRefused`] or
///    [`AuthError::ServerUnreachable`] instead of creating a conflicting synthetic account.
/// 5. Falls back to synthetic `oidc-<sub>` only when every reachable server confirmed no match.
#[allow(clippy::too_many_lines)]
pub async fn oidc_account<F>(
    db: &Database,
    claims: &Map<String, Value>,
    selected_server: Option<&str>,
    get: F,
) -> Result<(AuthenticatedUser, String), AuthError>
where
    F: Fn(&str) -> Option<String>,
{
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
                server_id = sid.to_owned();
                user_id = uid.to_owned();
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

    let ldap_only = ldap_sso_only_with(&get);

    // 1. Explicit signed server_id + user_id claims
    if !server_id.is_empty() && !user_id.is_empty() {
        let query = db.bind(
            r#"SELECT "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "id"=? AND "isActive"=TRUE"#,
        );
        let row: Option<(String, String)> = match db {
            Database::Sqlite(pool) => {
                sqlx::query_as(&query)
                    .bind(&server_id)
                    .fetch_optional(pool)
                    .await?
            }
            Database::Postgres(pool) => {
                sqlx::query_as(&query)
                    .bind(&server_id)
                    .fetch_optional(pool)
                    .await?
            }
        };
        let (base_url, stored_key) = row.ok_or(AuthError::AccountNotFound)?;
        let api_key = server_api_key_with(&base_url, &stored_key, &get);
        let client =
            JellyfinClient::new(&base_url, &api_key).map_err(|e| AuthError::Oidc(e.to_string()))?;

        let user =
            tokio::time::timeout(JELLYFIN_AUTH_TIMEOUT, client.authentication_user(&user_id))
                .await
                .map_err(|_| AuthError::Oidc("Jellyfin identity lookup timed out".to_owned()))?
                .map_err(|e| AuthError::Oidc(e.to_string()))?;

        if !same_jellyfin_id(&user.id, &user_id)
            || user.name.is_empty()
            || user.policy.is_disabled
            || !sso_provider_allowed(&user.policy.authentication_provider_id, ldap_only)
        {
            return Err(AuthError::Oidc(
                "SSO requires verified Jellyfin identity and allowed authentication provider"
                    .to_owned(),
            ));
        }

        return Ok((user, server_id));
    }

    // Reject incomplete explicit claims
    if !server_id.is_empty() || !user_id.is_empty() {
        return Err(AuthError::Oidc(
            "incomplete Jellyfin identity claims in token".to_owned(),
        ));
    }

    // 2. Automatic reconciliation fallback by OIDC account name
    let target_name = oidc_account_name_with(claims, &get);
    if target_name.is_empty() {
        return Err(AuthError::Oidc("missing username in claims".to_owned()));
    }

    let mut servers: Vec<ServerCandidate> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();

    let primary_url =
        get("JELLYFIN_URL").map_or_default(|v| v.trim().trim_end_matches('/').to_owned());
    let p_id_env = get("JELLYFIN_SERVER_ID");
    let primary_id = first_non_empty(&[p_id_env.as_deref(), Some("master")]);
    let k1 = get("JELLYFIN_API_KEY");
    let k2 = get("JELLYTRACK_JELLYFIN_API_KEY");
    let primary_key = first_non_empty(&[k1.as_deref(), k2.as_deref()]);

    if !primary_url.is_empty() {
        seen_urls.insert(primary_url.to_ascii_lowercase());
        servers.push(ServerCandidate {
            id: primary_id,
            url: primary_url,
            api_key: primary_key,
        });
    }

    let srv_query = r#"SELECT "id", "url", COALESCE("jellyfinApiKey", '') FROM "Server" WHERE "isActive"=TRUE ORDER BY "createdAt" ASC"#;
    let db_rows: Result<Vec<(String, String, String)>, sqlx::Error> = match db {
        Database::Sqlite(pool) => sqlx::query_as(srv_query).fetch_all(pool).await,
        Database::Postgres(pool) => sqlx::query_as(srv_query).fetch_all(pool).await,
    };
    if let Ok(rows) = db_rows {
        for (sid, raw_url, key) in rows {
            let trimmed_url = raw_url.trim().trim_end_matches('/').to_owned();
            let norm = trimmed_url.to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            if seen_urls.insert(norm) {
                servers.push(ServerCandidate {
                    id: sid,
                    url: trimmed_url,
                    api_key: key,
                });
            } else {
                for existing in &mut servers {
                    if existing
                        .url
                        .trim_end_matches('/')
                        .eq_ignore_ascii_case(&trimmed_url)
                    {
                        if existing.id == "master" || existing.id.is_empty() {
                            existing.id.clone_from(&sid);
                        }
                        if existing.api_key.is_empty() {
                            existing.api_key.clone_from(&key);
                        }
                    }
                }
            }
        }
    }

    let mut unreachable = false;
    for srv in &servers {
        let api_key = server_api_key_with(&srv.url, &srv.api_key, &get);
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
            if u.name.trim().eq_ignore_ascii_case(&target_name) && !u.id.is_empty() {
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
