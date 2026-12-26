//! Jellyfin username/password authentication (`POST /Users/AuthenticateByName`).

use std::time::Duration;

use jellytrack_core::security::validate_safe_server_url;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};

use crate::error::{JellyfinError, JellyfinResult};

use super::build_endpoint_url;
use super::types::AuthenticatedUser;
use crate::http::{read_bounded_body, upstream_client};

const MAX_LOGIN_RESPONSE_BYTES: usize = 64 << 10;
const AUTH_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Deserialize)]
struct AuthenticateResponse {
    #[serde(rename = "User")]
    user: AuthenticatedUser,
}

#[derive(Serialize)]
struct AuthenticateRequest<'a> {
    #[serde(rename = "Username")]
    username: &'a str,
    #[serde(rename = "Pw")]
    password: &'a str,
}

/// Authenticates a user against a Jellyfin server via `POST /Users/AuthenticateByName`.
///
/// Used by `jellytrack-auth` for Jellyfin credential login.
pub async fn authenticate(
    base_url: &str,
    username: &str,
    password: &str,
) -> JellyfinResult<AuthenticatedUser> {
    let trimmed_url = base_url.trim().trim_end_matches('/');
    if trimmed_url.is_empty() || username.is_empty() || password.is_empty() {
        return Err(JellyfinError::InvalidConfig(
            "Jellyfin URL, username, and password are required".to_owned(),
        ));
    }
    let parsed_base = validate_safe_server_url(trimmed_url)?;
    let endpoint = build_endpoint_url(&parsed_base, "/Users/AuthenticateByName", &[])?;

    let version = env!("CARGO_PKG_VERSION");
    let auth_header = format!(
        r#"MediaBrowser Client="JellyTrack", Device="Server", DeviceId="JellyTrack-1", Version="{version}""#
    );

    let resp = upstream_client(&parsed_base)?
        .post(endpoint)
        .timeout(AUTH_TIMEOUT)
        .header(ACCEPT, "application/json")
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, auth_header)
        .json(&AuthenticateRequest { username, password })
        .send()
        .await?;

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(JellyfinError::InvalidCredentials);
    }
    if !status.is_success() {
        return Err(JellyfinError::HttpStatus {
            status: status.as_u16(),
            path: "/Users/AuthenticateByName".to_owned(),
        });
    }

    let bytes = read_bounded_body(resp, MAX_LOGIN_RESPONSE_BYTES).await?;
    let decoded: AuthenticateResponse =
        serde_json::from_slice(&bytes).map_err(|source| JellyfinError::InvalidJson {
            path: "/Users/AuthenticateByName".to_owned(),
            source,
        })?;

    if decoded.user.id.is_empty() || decoded.user.name.is_empty() {
        return Err(JellyfinError::Sync(
            "Jellyfin login response has no user".to_owned(),
        ));
    }
    Ok(decoded.user)
}
