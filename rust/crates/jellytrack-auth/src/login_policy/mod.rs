//! Media server password authentication policy, LDAP SSO-only enforcement, and OIDC
//! account reconciliation. [`authenticate_provider_local`] is the extension point for
//! future media server authentication providers (Plex / Emby).

mod oidc_reconcile;

use std::time::Duration;

use jellytrack_core::config::{environment_bool, environment_override_with};
use jellytrack_core::provider::ProviderKind;
use jellytrack_jellyfin::client::{
    AuthenticatedUser, Client as JellyfinClient, LDAP_AUTHENTICATION_PROVIDER,
    LOCAL_AUTHENTICATION_PROVIDER, authenticate as jellyfin_authenticate,
};

use crate::error::AuthError;
use crate::identity::{eq_fold, same_jellyfin_id};
use crate::password::first_non_empty;

pub use oidc_reconcile::{
    oidc_account, oidc_account_name_with, oidc_identity_proven_with, oidc_profile_name,
};

pub(crate) const JELLYFIN_AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// Dispatches credential login by media server [`ProviderKind`].
///
/// Today only [`ProviderKind::Jellyfin`] is implemented; `Emby` and `Plex` fail without
/// receiving the credentials, and leave the remaining servers a chance (`denied: false`).
pub async fn authenticate_provider_local(
    provider: ProviderKind,
    base_url: &str,
    api_key: &str,
    username: &str,
    password: &str,
    ldap_only: bool,
) -> Result<AuthenticatedUser, LocalAuthFailure> {
    match provider {
        ProviderKind::Jellyfin => {
            authenticate_local(base_url, api_key, username, password, ldap_only).await
        }
        ProviderKind::Emby | ProviderKind::Plex => Err(LocalAuthFailure {
            denied: false,
            error: AuthError::PasswordLoginForbidden(format!(
                "{} password authentication is not supported yet",
                provider.display_name()
            )),
        }),
    }
}

/// Reports whether classic Jellyfin username/password login is enabled (`JELLYFIN_AUTH_ENABLED`,
/// defaults to `true`).
pub fn jellyfin_login_enabled_with<F>(get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let (value, set) = environment_override_with("true", &["JELLYFIN_AUTH_ENABLED"], get);
    !set || environment_bool(&value)
}

/// Reports whether `LDAP_SSO_ONLY` is active (defaults to `true`).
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
    let deadline = tokio::time::Instant::now() + JELLYFIN_AUTH_TIMEOUT;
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
            if eq_fold(&u.name, username) {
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

        // The account is already known to be allowed: a password check without an answer
        // counts as a wrong password and leaves the other servers a chance.
        let login = jellyfin_authenticate(base_url, username, password);
        let Ok(Ok(authed)) = tokio::time::timeout_at(deadline, login).await else {
            return Err(LocalAuthFailure {
                denied: false,
                error: AuthError::InvalidCredentials,
            });
        };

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

    tokio::time::timeout_at(deadline, fut)
        .await
        .map_err(|_| LocalAuthFailure {
            denied: true,
            error: AuthError::PasswordLoginForbidden(
                "Jellyfin authentication timed out".to_owned(),
            ),
        })?
}
