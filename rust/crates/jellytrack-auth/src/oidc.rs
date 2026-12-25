//! OpenID Connect (OIDC) discovery, PKCE (`S256`), JWKS ID-token verification,
//! claim group extraction, and UserInfo helpers.
//!
//! Mirrors Go's `internal/auth/auth.go` OIDC flow (`oidcStart`, `oidcCallback`,
//! `extractGroupsFromClaims`, `oidcConfigWith`).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jellytrack_core::security::constant_time_eq;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::AuthError;
use crate::password::random_base64url;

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
/// Mirrors Go's `extractGroupsFromClaims`:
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

/// JSON Web Key Set response returned by `jwks_uri`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwkSet {
    /// Public verification keys advertised by the provider.
    #[serde(default)]
    pub keys: Vec<JwkKey>,
}

/// Individual JSON Web Key entry (supports RSA RS256 verification).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwkKey {
    /// Key type (e.g. `"RSA"`).
    #[serde(default)]
    pub kty: String,
    /// Key identifier (`kid`).
    #[serde(default)]
    pub kid: Option<String>,
    /// Key use (e.g. `"sig"`).
    #[serde(rename = "use", default)]
    pub key_use: Option<String>,
    /// Key algorithm (e.g. `"RS256"`).
    #[serde(default)]
    pub alg: Option<String>,
    /// RSA modulus (base64url-encoded).
    #[serde(default)]
    pub n: Option<String>,
    /// RSA public exponent (base64url-encoded).
    #[serde(default)]
    pub e: Option<String>,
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

/// Cryptographically verified OIDC ID token payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdToken {
    /// Verified `iss` claim.
    pub issuer: String,
    /// Verified `sub` claim.
    pub subject: String,
    /// All decoded JSON claims from the verified ID token.
    pub claims: Map<String, Value>,
}

/// Fetches the OIDC Discovery document for `issuer`, falling back to toggling a
/// trailing slash (matching Authentik / Go `oidcConfigWith` tolerance).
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
pub async fn exchange_code(
    client: &reqwest::Client,
    token_endpoint: &str,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse, AuthError> {
    let body = {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("client_id", client_id)
            .append_pair("code_verifier", code_verifier);
        if !client_secret.is_empty() {
            serializer.append_pair("client_secret", client_secret);
        }
        serializer.finish()
    };

    let resp = client
        .post(token_endpoint)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC token endpoint returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let token: TokenResponse = resp.json().await?;
    Ok(token)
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

/// Fetches optional UserInfo claims using the OAuth 2.0 Bearer access token.
pub async fn fetch_userinfo(
    client: &reqwest::Client,
    userinfo_endpoint: &str,
    access_token: &str,
) -> Result<Map<String, Value>, AuthError> {
    if access_token.is_empty() {
        return Err(AuthError::Oidc(
            "missing access_token for UserInfo".to_owned(),
        ));
    }
    let resp = client
        .get(userinfo_endpoint)
        .bearer_auth(access_token)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(AuthError::Oidc(format!(
            "OIDC UserInfo endpoint returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let claims: Map<String, Value> = resp.json().await?;
    Ok(claims)
}

/// Verifies an RS256-signed OIDC ID token against `jwks`, checking signature, `iss`,
/// `aud`, `exp`, non-empty `sub`, and constant-time `nonce` match.
///
/// Mirrors Go's `provider.Verifier(&oidc.Config{ClientID: cfg.clientID, SupportedSigningAlgs: []string{oidc.RS256}})`.
pub fn verify_id_token(
    raw_jwt: &str,
    expected_issuer: &str,
    expected_client_id: &str,
    jwks: &JwkSet,
    expected_nonce: &str,
) -> Result<VerifiedIdToken, AuthError> {
    let header = decode_header(raw_jwt)
        .map_err(|e| AuthError::Oidc(format!("invalid ID token header: {e}")))?;

    if header.alg != Algorithm::RS256 {
        return Err(AuthError::Oidc(format!(
            "unsupported ID token signing algorithm: {:?}",
            header.alg
        )));
    }

    let candidates: Vec<&JwkKey> = jwks
        .keys
        .iter()
        .filter(|k| {
            let is_rsa = k.kty.is_empty() || k.kty.eq_ignore_ascii_case("RSA");
            let use_ok = k
                .key_use
                .as_deref()
                .is_none_or(|u| u.eq_ignore_ascii_case("sig"));
            let alg_ok = k
                .alg
                .as_deref()
                .is_none_or(|a| a.eq_ignore_ascii_case("RS256"));
            let kid_ok = match (&header.kid, &k.kid) {
                (Some(h_kid), Some(k_kid)) => h_kid == k_kid,
                (Some(_), None) => false,
                (None, _) => true,
            };
            is_rsa && use_ok && alg_ok && kid_ok && k.n.is_some() && k.e.is_some()
        })
        .collect();

    if candidates.is_empty() {
        return Err(AuthError::Oidc(
            "no matching RS256 verification key found in JWKS".to_owned(),
        ));
    }

    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&[expected_issuer]);
    validation.set_audience(&[expected_client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "sub", "aud"]);

    let mut last_err: Option<String> = None;
    let mut verified_claims: Option<Map<String, Value>> = None;

    for key in candidates {
        let (Some(n), Some(e)) = (key.n.as_deref(), key.e.as_deref()) else {
            continue;
        };
        let decoding_key = match DecodingKey::from_rsa_components(n, e) {
            Ok(dk) => dk,
            Err(err) => {
                last_err = Some(err.to_string());
                continue;
            }
        };
        match decode::<Map<String, Value>>(raw_jwt, &decoding_key, &validation) {
            Ok(token_data) => {
                verified_claims = Some(token_data.claims);
                break;
            }
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
    }

    let claims = verified_claims.ok_or_else(|| {
        AuthError::Oidc(format!(
            "ID token signature or claim verification failed: {}",
            last_err.unwrap_or_else(|| "unknown error".to_owned())
        ))
    })?;

    let nonce = claims
        .get("nonce")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !constant_time_eq(nonce.as_bytes(), expected_nonce.as_bytes()) {
        return Err(AuthError::Oidc("OIDC nonce mismatch".to_owned()));
    }

    let issuer = claims
        .get("iss")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if subject.is_empty() {
        return Err(AuthError::Oidc("OIDC token missing sub claim".to_owned()));
    }

    Ok(VerifiedIdToken {
        issuer,
        subject,
        claims,
    })
}
