//! OpenID Connect (OIDC) discovery, PKCE (`S256`), code exchange, claim group
//! extraction, and UserInfo helpers.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::AuthError;
use crate::id_token::verify_signed_userinfo;
use crate::password::random_base64url;

pub use crate::id_token::{JwkKey, JwkSet, VerifiedIdToken, verify_id_token};

/// Temporary cookie storing `state.nonce.verifier[.base64url(serverId)]` during OIDC login.
pub const OIDC_FLOW_COOKIE: &str = "jellytrack_oidc_flow";

/// Generates an RFC 7636 PKCE code verifier (43 unpadded base64url characters).
pub fn generate_pkce_verifier() -> String {
    random_base64url(32)
}

/// Computes the RFC 7636 `S256` PKCE code challenge for `verifier`.
pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Extracts group/role names from OIDC ID-token or UserInfo claims.
///
/// - Inspects `groups`, `user_groups`, `roles`, `memberOf`, `group`,
///   `https://goauthentik.io/groups`, `groups_list`, and Keycloak `realm_access.roles`.
/// - Scalar string claims are treated as one exact group name (trimmed); spaces or
///   commas are NEVER split into multiple group memberships.
pub fn extract_groups_from_claims(raw_claims: &Map<String, Value>) -> Vec<String> {
    let mut results = Vec::new();
    let candidate_keys = [
        "groups",
        "user_groups",
        "roles",
        "memberOf",
        "group",
        "https://goauthentik.io/groups",
        "groups_list",
    ];

    for key in candidate_keys {
        let Some(val) = raw_claims.get(key) else {
            continue;
        };
        match val {
            Value::String(s) => {
                let name = s.trim();
                if !name.is_empty() {
                    results.push(name.to_owned());
                }
            }
            Value::Array(list) => {
                for item in list {
                    match item {
                        Value::String(s) => {
                            let name = s.trim();
                            if !name.is_empty() {
                                results.push(name.to_owned());
                            }
                        }
                        Value::Object(obj) => {
                            for prop in ["name", "value", "id"] {
                                if let Some(name) = obj.get(prop).and_then(Value::as_str) {
                                    let trimmed = name.trim();
                                    if !trimmed.is_empty() {
                                        results.push(trimmed.to_owned());
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if let Some(realm_access) = raw_claims.get("realm_access").and_then(Value::as_object)
        && let Some(roles) = realm_access.get("roles").and_then(Value::as_array)
    {
        for item in roles {
            if let Some(s) = item.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    results.push(trimmed.to_owned());
                }
            }
        }
    }

    results
}

/// OpenID Connect Discovery document (`/.well-known/openid-configuration`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcDiscovery {
    /// Authoritative issuer identifier.
    pub issuer: String,
    /// OAuth 2.0 authorization endpoint URL.
    pub authorization_endpoint: String,
    /// OAuth 2.0 token endpoint URL.
    pub token_endpoint: String,
    /// JSON Web Key Set URL for ID-token signature verification.
    pub jwks_uri: String,
    /// Optional OIDC UserInfo endpoint URL.
    #[serde(default)]
    pub userinfo_endpoint: Option<String>,
    /// Supported ID-token signing algorithms advertised by the provider.
    #[serde(default)]
    pub id_token_signing_alg_values_supported: Vec<String>,
}

/// OAuth 2.0 token endpoint JSON response.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TokenResponse {
    /// Bearer access token (used for optional UserInfo lookup).
    #[serde(default)]
    pub access_token: String,
    /// Signed OIDC ID token (JWT compact serialization).
    #[serde(default)]
    pub id_token: Option<String>,
    /// Token type (typically `"Bearer"`).
    #[serde(default)]
    pub token_type: Option<String>,
}

/// Fetches the OIDC Discovery document for `issuer`, falling back to toggling a
/// trailing slash: providers such as Authentik treat both spellings as distinct.
pub async fn fetch_discovery(
    client: &reqwest::Client,
    issuer: &str,
) -> Result<OidcDiscovery, AuthError> {
    let trimmed = issuer.trim();
    if trimmed.is_empty() {
        return Err(AuthError::Oidc("OIDC issuer is empty".to_owned()));
    }

    match try_fetch_discovery(client, trimmed).await {
        Ok(doc) => Ok(doc),
        Err(first_err) => {
            let alt_issuer = if let Some(stripped) = trimmed.strip_suffix('/') {
                stripped.to_owned()
            } else {
                format!("{trimmed}/")
            };
            try_fetch_discovery(client, &alt_issuer)
                .await
                .map_err(|_| first_err)
        }
    }
}

async fn try_fetch_discovery(
    client: &reqwest::Client,
    expected_issuer: &str,
) -> Result<OidcDiscovery, AuthError> {
    let base = expected_issuer.trim_end_matches('/');
    let url = format!("{base}/.well-known/openid-configuration");
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC discovery returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let doc: OidcDiscovery = resp.json().await?;
    if doc.issuer != expected_issuer {
        return Err(AuthError::Oidc(format!(
            "OIDC discovery issuer mismatch: got {:?}, expected {:?}",
            doc.issuer, expected_issuer
        )));
    }
    if doc.authorization_endpoint.is_empty()
        || doc.token_endpoint.is_empty()
        || doc.jwks_uri.is_empty()
    {
        return Err(AuthError::Oidc(
            "OIDC discovery document missing required endpoints".to_owned(),
        ));
    }
    Ok(doc)
}

/// Validates `base_url` as an absolute HTTP(S) URL without embedded credentials and
/// returns `{base_url}/api/auth/oidc/callback`.
pub fn build_redirect_url(base_url: &str) -> Result<String, AuthError> {
    let parsed = Url::parse(base_url).map_err(|_| {
        AuthError::InvalidConfiguration("JELLYTRACK_URL must be an absolute HTTP(S) URL".to_owned())
    })?;
    if parsed.host_str().is_none_or(str::is_empty)
        || (parsed.scheme() != "http" && parsed.scheme() != "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(AuthError::InvalidConfiguration(
            "JELLYTRACK_URL must be an absolute HTTP(S) URL".to_owned(),
        ));
    }
    Ok(format!(
        "{}/api/auth/oidc/callback",
        base_url.trim_end_matches('/')
    ))
}

/// Builds the OIDC authorization redirect URL with `S256` PKCE challenge, `state`,
/// `nonce`, and standard `openid profile email groups` scopes.
pub fn build_authorization_url(
    authorization_endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    nonce: &str,
    verifier: &str,
) -> Result<String, AuthError> {
    let mut url = Url::parse(authorization_endpoint)
        .map_err(|e| AuthError::Oidc(format!("invalid authorization_endpoint: {e}")))?;
    let challenge = pkce_s256_challenge(verifier);
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", "openid profile email groups")
        .append_pair("state", state)
        .append_pair("nonce", nonce)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(url.into())
}

/// Exchanges an authorization `code` and PKCE `code_verifier` at `token_endpoint`.
///
/// The client credentials go in the `Authorization` header, then in the body if that is
/// refused: some providers (Authelia, for one) accept only the method configured for the
/// client, and the discovery document does not tell which.
pub async fn exchange_code(
    client: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse, AuthError> {
    let request = |in_header: bool| {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        form.append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_verifier", code_verifier);
        if !in_header {
            form.append_pair("client_id", client_id);
            if !client_secret.is_empty() {
                form.append_pair("client_secret", client_secret);
            }
        }
        let request = client
            .post(token_endpoint)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(ACCEPT, "application/json")
            .body(form.finish());
        if in_header {
            // RFC 6749 section 2.3.1 form-encodes both before the Base64 step.
            request.basic_auth(form_encode(client_id), Some(form_encode(client_secret)))
        } else {
            request
        }
    };

    let mut resp = request(!client_secret.is_empty()).send().await?;
    if !client_secret.is_empty() && !resp.status().is_success() {
        resp = request(false).send().await?;
    }
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        let reason: String = resp.text().await?.chars().take(500).collect();
        return Err(AuthError::Oidc(format!(
            "OIDC token endpoint returned HTTP {status}: {reason}"
        )));
    }
    Ok(resp.json().await?)
}

fn form_encode(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Fetches the JSON Web Key Set from `jwks_uri`.
pub async fn fetch_jwks(client: &reqwest::Client, jwks_uri: &str) -> Result<JwkSet, AuthError> {
    let resp = client.get(jwks_uri).send().await?;
    if !resp.status().is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC JWKS endpoint returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let jwks: JwkSet = resp.json().await?;
    Ok(jwks)
}

/// Fetches optional UserInfo claims using the OAuth 2.0 Bearer access token. An answer
/// sent as a JWT must be signed by one of the provider's `jwks`.
pub async fn fetch_userinfo(
    client: &reqwest::Client,
    userinfo_endpoint: &str,
    access_token: &str,
    jwks: &JwkSet,
) -> Result<Map<String, Value>, AuthError> {
    if access_token.is_empty() {
        return Err(AuthError::Oidc(
            "missing access_token for UserInfo".to_owned(),
        ));
    }
    let resp = client
        .get(userinfo_endpoint)
        .bearer_auth(access_token)
        .header(ACCEPT, "application/json")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC UserInfo endpoint returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let is_jwt = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("application/jwt"));
    if is_jwt {
        return verify_signed_userinfo(resp.text().await?.trim(), jwks);
    }
    Ok(resp.json().await?)
}
