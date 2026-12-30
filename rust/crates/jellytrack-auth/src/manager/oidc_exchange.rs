//! Authorization code exchange and ID token verification for the OIDC callback.

use serde_json::{Map, Value};
use tracing::{error, warn};

use crate::login_policy::oidc_account_name_with;
use crate::manager::AuthManager;
use crate::oidc::{
    VerifiedIdToken, exchange_code, extract_groups_from_claims, fetch_discovery, fetch_jwks,
    fetch_userinfo, verify_id_token,
};
use crate::roles::ResolvedOidcConfig;

/// Verified login returned by [`exchange_and_verify_oidc`].
pub(super) struct OidcLogin {
    /// Signed claims, completed by UserInfo when the token carries no group.
    pub(super) token: VerifiedIdToken,
    /// Account name taken from the signed claims only.
    pub(super) username: String,
    pub(super) groups: Vec<String>,
}

pub(super) async fn exchange_and_verify_oidc(
    m: &AuthManager,
    cfg: &ResolvedOidcConfig,
    redirect_uri: &str,
    code: &str,
    verifier: &str,
    expected_nonce: &str,
) -> Result<OidcLogin, &'static str> {
    let discovery =
        match tokio::time::timeout(m.oidc_timeout, fetch_discovery(&m.http_client, &cfg.issuer))
            .await
        {
            Ok(Ok(doc)) => doc,
            Ok(Err(err)) => {
                error!(error = %err, "OIDC provider re-init failed on callback");
                return Err("OAuthSignin");
            }
            Err(_) => {
                error!("OIDC provider re-init timed out on callback");
                return Err("OAuthSignin");
            }
        };

    let token = match tokio::time::timeout(
        m.oidc_timeout,
        exchange_code(
            &m.http_client,
            &discovery.token_endpoint,
            &cfg.client_id,
            &cfg.client_secret,
            redirect_uri,
            code,
            verifier,
        ),
    )
    .await
    {
        Ok(Ok(tok)) => tok,
        Ok(Err(err)) => {
            error!(error = %err, "OIDC code exchange failed");
            return Err("OAuthSignin");
        }
        Err(_) => {
            error!("OIDC code exchange timed out");
            return Err("OAuthSignin");
        }
    };

    let Some(raw_id_token) = token.id_token.as_deref().filter(|s| !s.is_empty()) else {
        error!("OIDC missing id_token in token response");
        return Err("OAuthCallback");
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
            return Err("OAuthCallback");
        }
        Err(_) => {
            error!("OIDC JWKS fetch timed out");
            return Err("OAuthCallback");
        }
    };

    let mut id_token = match verify_id_token(
        raw_id_token,
        &discovery.issuer,
        &cfg.client_id,
        &jwks,
        expected_nonce,
    ) {
        Ok(v) => v,
        Err(err) => {
            error!(error = %err, "OIDC id_token verification failed");
            return Err("OAuthCallback");
        }
    };

    // UserInfo is not signed: it must not supply the name when the token lacks it.
    let username = oidc_account_name_with(&id_token.claims, |k| (m.env)(k));
    if username.is_empty() {
        warn!("OIDC missing username claim in token");
        return Err("AccessDenied");
    }

    let mut groups = extract_groups_from_claims(&id_token.claims);
    if groups.is_empty()
        && let Some(ref userinfo_url) = discovery.userinfo_endpoint
        && let Ok(Ok(userinfo_claims)) = tokio::time::timeout(
            m.oidc_timeout,
            fetch_userinfo(&m.http_client, userinfo_url, &token.access_token, &jwks),
        )
        .await
    {
        groups = merge_userinfo_claims(&mut id_token.claims, userinfo_claims);
    }

    Ok(OidcLogin {
        token: id_token,
        username,
        groups,
    })
}

fn merge_userinfo_claims(
    raw_claims: &mut Map<String, Value>,
    userinfo_claims: Map<String, Value>,
) -> Vec<String> {
    let groups = extract_groups_from_claims(&userinfo_claims);
    for (k, v) in userinfo_claims {
        raw_claims.entry(k).or_insert(v);
    }
    groups
}
