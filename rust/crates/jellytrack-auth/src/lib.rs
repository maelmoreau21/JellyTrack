//! Authentication, session management, OIDC/SSO integration, role guards,
//! personal account linking, and user directory management.
//!
//! Ports Go's `internal/auth/*` and `internal/users/*` with full SQLite and
//! PostgreSQL parity.

pub mod accounts;
pub mod audit;
pub mod error;
pub mod identity;
pub mod login_policy;
pub mod manager;
pub mod oidc;
pub mod origin;
pub mod password;
pub mod roles;
pub mod server_selection;
pub mod session;
pub mod sso_label;
pub mod users;

pub use accounts::{
    AccountProof, LinkedAccountView, create_account_proof, link_account, linked_accounts,
    proof_hash, recent_account, unlink_account,
};
pub use audit::log_audit;
pub use error::{AuthError, UserError};
pub use identity::{
    AccountIdentity, jellyfin_id_forms, resolve_account, same_jellyfin_id, stable_user_id,
    upsert_user,
};
pub use login_policy::{
    LocalAuthFailure, authenticate_local, jellyfin_login_enabled, jellyfin_login_enabled_with,
    ldap_sso_only, ldap_sso_only_with, oidc_account, oidc_account_name, oidc_account_name_with,
    oidc_identity_proven, oidc_identity_proven_with, oidc_profile_name, password_provider_allowed,
    server_api_key, server_api_key_with, sso_provider_allowed,
};
pub use manager::{
    AdminPrincipal, AuthManager, AuthenticatedPrincipal, EnvLookup, RequestPeerInfo, require_admin,
    require_auth,
};
pub use oidc::{
    JwkKey, JwkSet, OIDC_FLOW_COOKIE, OidcDiscovery, TokenResponse, VerifiedIdToken,
    build_authorization_url, build_redirect_url, exchange_code, extract_groups_from_claims,
    fetch_discovery, fetch_jwks, fetch_userinfo, generate_pkce_verifier, pkce_s256_challenge,
    verify_id_token,
};
pub use origin::{
    CookieOptions, SameSite, build_set_cookie, client_ip_from_headers, client_ip_from_headers_with,
    cookie_secure, cookie_secure_with, detect_base_url, detect_base_url_with, extract_cookie,
    extract_origin, request_host, same_origin, same_origin_with,
};
pub use password::{
    LOGIN_RATE_LIMIT_WINDOW, LoginRateLimiter, MAX_LOGIN_ATTEMPTS, first_non_empty, hash_password,
    random_base64url, secret_value, strong_password, verify_password,
};
pub use roles::{
    Principal, ResolvedOidcConfig, global_identity_allowed, global_identity_allowed_with,
    oidc_admin_allowed,
};
pub use server_selection::{
    LoginServerOption, login_servers, login_servers_with, selectable_server, selectable_server_with,
};
pub use session::{
    NORMAL_SESSION_SECS, REMEMBER_ME_SESSION_SECS, SESSION_COOKIE_NAME, StaleRevocationReport,
    cleanup_expired_sessions, csrf_token, revoke_all_sessions, revoke_stale_sessions,
    revoke_stale_sessions_with, sign_session_cookie, verify_csrf_token, verify_session_cookie,
};
pub use sso_label::sso_button_label;
pub use users::{
    DuplicateGroup, DuplicateUser, MergeResult, UserSummary, delete_user, detect_duplicates,
    find_user_by_id, list_users, merge_users,
};
