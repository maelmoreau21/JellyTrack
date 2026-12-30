//! Verification of the JWTs signed by the OpenID Connect provider (RS256 only).

use chrono::Utc;
use jellytrack_core::security::constant_time_eq;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::AuthError;

/// How far ahead the provider's clock may run when it sets `nbf`.
const NOT_BEFORE_LEEWAY_SECS: i64 = 300;
/// Google signs its tokens with either spelling of its issuer.
const GOOGLE_ISSUER: &str = "https://accounts.google.com";
const GOOGLE_ISSUER_WITHOUT_SCHEME: &str = "accounts.google.com";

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

/// Checks the RS256 signature of `raw_jwt` against every usable key of `jwks`, then the
/// claims required by `validation`.
fn verify_signed_claims(
    raw_jwt: &str,
    jwks: &JwkSet,
    validation: &Validation,
) -> Result<Map<String, Value>, AuthError> {
    let header =
        decode_header(raw_jwt).map_err(|e| AuthError::Oidc(format!("invalid JWT header: {e}")))?;

    if header.alg != Algorithm::RS256 {
        return Err(AuthError::Oidc(format!(
            "unsupported JWT signing algorithm: {:?}",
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
        match decode::<Map<String, Value>>(raw_jwt, &decoding_key, validation) {
            Ok(token_data) => {
                verified_claims = Some(token_data.claims);
                break;
            }
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
    }

    verified_claims.ok_or_else(|| {
        AuthError::Oidc(format!(
            "JWT signature or claim verification failed: {}",
            last_err.unwrap_or_else(|| "unknown error".to_owned())
        ))
    })
}

/// Reads a UserInfo answer that the provider signed instead of sending plain JSON.
pub(crate) fn verify_signed_userinfo(
    raw_jwt: &str,
    jwks: &JwkSet,
) -> Result<Map<String, Value>, AuthError> {
    // Neither an audience nor an expiry is required in a signed UserInfo answer.
    let mut validation = Validation::new(Algorithm::RS256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_aud = false;
    verify_signed_claims(raw_jwt, jwks, &validation)
}

/// Verifies an RS256-signed OIDC ID token against `jwks`, checking signature, `iss`,
/// `aud`, `exp`, `nbf`, non-empty `sub`, and constant-time `nonce` match.
pub fn verify_id_token(
    raw_jwt: &str,
    expected_issuer: &str,
    expected_client_id: &str,
    jwks: &JwkSet,
    expected_nonce: &str,
) -> Result<VerifiedIdToken, AuthError> {
    let mut issuers = vec![expected_issuer];
    if expected_issuer == GOOGLE_ISSUER {
        issuers.push(GOOGLE_ISSUER_WITHOUT_SCHEME);
    }
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_issuer(&issuers);
    validation.set_audience(&[expected_client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "sub", "aud"]);
    let claims = verify_signed_claims(raw_jwt, jwks, &validation)?;

    let latest_start = Utc::now().timestamp() + NOT_BEFORE_LEEWAY_SECS;
    if claims
        .get("nbf")
        .and_then(Value::as_i64)
        .is_some_and(|not_before| not_before > latest_start)
    {
        return Err(AuthError::Oidc("ID token is not valid yet".to_owned()));
    }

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
