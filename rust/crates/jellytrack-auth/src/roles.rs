//! Authenticated principal representation, role checks, and global admin grants.

use serde::{Deserialize, Serialize};

use crate::identity::{eq_fold, same_jellyfin_id};

/// Current authenticated session principal.
///
/// This JSON is stored in `"AuthSession"."identity"` and answered by `/api/auth/me`:
/// sessions opened by earlier versions rely on the same field names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    /// Client address of the current request, for audit entries (never stored).
    #[serde(skip)]
    pub client_ip: String,
    /// Display username associated with this session.
    #[serde(default)]
    pub username: String,
    /// Role (`"user"`, `"server_admin"`, `"admin"`, or `"super_admin"`).
    #[serde(default)]
    pub role: String,
    /// Session-bound CSRF token returned by login / `/api/auth/me`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub csrf_token: String,
    /// Associated Jellyfin user ID (or `"local-admin"` / `"oidc-<sub>"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub jellyfin_user_id: String,
    /// JellyTrack server ID on which this principal authenticated.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_server_id: String,
    /// Authentication method (`"local-admin"`, `"jellyfin"`, `"oidc"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_method: String,
    /// Verified OIDC issuer URL when authenticated via OIDC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oidc_issuer: String,
    /// Verified OIDC subject (`sub`) when authenticated via OIDC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oidc_subject: String,
    /// OIDC admin group matched at login time.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub oidc_admin_group: String,
    /// Session identity schema version (`2` for current policy-verified sessions).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub identity_version: i32,
    /// Display name of the authenticating server (or `"Local Admin"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth_server_name: String,
    /// Whether the authenticating server is the primary server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_server_is_primary: Option<bool>,
    /// Internal opaque session identifier (never serialized or deserialized).
    #[serde(skip)]
    pub session_id: String,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(v: &i32) -> bool {
    *v == 0
}

impl Principal {
    /// Creates a minimal [`Principal`] with the given username and role.
    pub fn new(username: impl Into<String>, role: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            role: role.into(),
            ..Self::default()
        }
    }
    /// Returns `true` if the principal holds global JellyTrack administration privileges.
    ///
    /// `"super_admin"` is always global admin,
    /// while legacy `"admin"` is global only for a local session.
    pub fn is_admin(&self) -> bool {
        self.role == "super_admin" || (self.role == "admin" && self.is_local_session())
    }

    /// Reports whether this session comes from JellyTrack itself. Listing the local
    /// methods keeps every media server or SSO method, present or future, out.
    pub(crate) fn is_local_session(&self) -> bool {
        self.auth_server_id.is_empty() && matches!(self.auth_method.as_str(), "" | "local-admin")
    }

    /// Returns `true` if the principal can administer `server_id`.
    ///
    /// A server administrator never inherits global administration from Jellyfin.
    pub fn can_admin_server(&self, server_id: &str) -> bool {
        self.is_admin()
            || (self.role == "server_admin"
                && !self.auth_server_id.is_empty()
                && self.auth_server_id == server_id)
    }

    /// Returns the internal session identifier associated with this authenticated principal.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Attaches a session ID (used internally by session verification and tests).
    pub(crate) fn with_session_id(mut self, session_id: String) -> Self {
        self.session_id = session_id;
        self
    }
}

/// Resolved runtime OIDC configuration (strictly environment-driven, ignoring DB `ssoSettings`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedOidcConfig {
    /// Whether OIDC login is enabled.
    pub enabled: bool,
    /// OIDC issuer discovery URL.
    pub issuer: String,
    /// OAuth2 client ID.
    pub client_id: String,
    /// OAuth2 client secret (may be empty for public PKCE clients).
    pub client_secret: String,
    /// Optional required OIDC group for regular users.
    pub user_group: String,
    /// Optional OIDC group granting global `super_admin`.
    pub admin_group: String,
    /// Whether the login UI should auto-redirect to OIDC.
    pub auto_redirect: bool,
}

/// Checks whether a session's recorded OIDC global-admin grant is still valid under
/// the active OIDC configuration.
///
/// Changing the configured admin group or issuer immediately revokes the grant. A trailing
/// slash is not a change: discovery accepts the issuer with or without it.
pub fn oidc_admin_allowed(principal: &Principal, cfg: &ResolvedOidcConfig) -> bool {
    if principal.auth_method != "oidc"
        || principal.oidc_admin_group.is_empty()
        || principal.oidc_issuer.is_empty()
        || principal.oidc_subject.is_empty()
    {
        return false;
    }
    cfg.enabled
        && !cfg.admin_group.is_empty()
        && eq_fold(&principal.oidc_admin_group, &cfg.admin_group)
        && principal.oidc_issuer.trim_end_matches('/') == cfg.issuer.trim_end_matches('/')
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GlobalIdentityGrant {
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    user_id: String,
}

/// Reports whether `(server_id, user_id)` holds an explicit operator-configured global
/// `super_admin` grant in `JELLYTRACK_SUPER_ADMIN_IDENTITIES`.
pub fn global_identity_allowed_with<F>(server_id: &str, user_id: &str, get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    if server_id.is_empty() || user_id.is_empty() {
        return false;
    }
    let Some(raw) = get("JELLYTRACK_SUPER_ADMIN_IDENTITIES") else {
        return false;
    };
    let Ok(grants) = serde_json::from_str::<Vec<GlobalIdentityGrant>>(&raw) else {
        return false;
    };
    grants
        .iter()
        .any(|grant| grant.server_id == server_id && same_jellyfin_id(&grant.user_id, user_id))
}

#[cfg(test)]
mod tests {
    use super::{Principal, ResolvedOidcConfig, oidc_admin_allowed};

    #[test]
    fn admin_role_is_global_only_for_local_sessions() {
        let admin = |auth_method: &str| Principal {
            auth_method: auth_method.to_owned(),
            ..Principal::new("alice", "admin")
        };
        for local in ["", "local-admin"] {
            assert!(admin(local).is_admin(), "{local}");
        }
        for remote in ["jellyfin", "oidc", "emby", "plex", "unknown"] {
            assert!(!admin(remote).is_admin(), "{remote}");
        }
    }

    #[test]
    fn a_trailing_slash_in_the_issuer_does_not_revoke_an_administrator() {
        let principal = Principal {
            auth_method: "oidc".to_owned(),
            oidc_issuer: "https://sso.example/application/o/jellytrack/".to_owned(),
            oidc_subject: "42".to_owned(),
            oidc_admin_group: "admins".to_owned(),
            ..Principal::new("alice", "super_admin")
        };
        for (issuer, allowed) in [
            ("https://sso.example/application/o/jellytrack/", true),
            ("https://sso.example/application/o/jellytrack", true),
            ("https://sso.example/application/o/other/", false),
            ("", false),
        ] {
            let config = ResolvedOidcConfig {
                enabled: true,
                issuer: issuer.to_owned(),
                admin_group: "admins".to_owned(),
                ..ResolvedOidcConfig::default()
            };
            assert_eq!(oidc_admin_allowed(&principal, &config), allowed, "{issuer}");
        }
    }
}
