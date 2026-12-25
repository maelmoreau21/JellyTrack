//! Client application ecosystem helpers.
//!
//! Mirrors Go's `internal/stats/client_ecosystem.go`.

use serde::{Deserialize, Serialize};

/// A client application data point for the deep analytics ecosystem chart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationPoint {
    /// Display label (either `client` or `"{client} · {device}"` for recorded browsers).
    pub name: String,
    /// Session count.
    pub value: i64,
    /// Raw client application name.
    pub client: String,
    /// Recorded browser/OS string, omitted from JSON when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
}

/// Builds an [`ApplicationPoint`] for a playback `(client, device)` pair.
///
/// Browser identity explicitly recorded by Jellyfin is preserved for web clients.
/// Machine hostnames never identify an operating system and must never become
/// platform labels.
pub fn application_point(client: &str, device: &str) -> ApplicationPoint {
    let mut point = ApplicationPoint {
        name: client.to_owned(),
        value: 0,
        client: client.to_owned(),
        device: String::new(),
    };
    if client.to_ascii_lowercase().contains("web") && is_recorded_browser(device.trim()) {
        point.name = format!("{client} · {device}");
        device.clone_into(&mut point.device);
    }
    point
}

/// Reports whether `device` matches Jellyfin's recorded browser pattern:
/// `(?i)^(chrome|chromium|firefox|edge|safari|opera)(?: [0-9.]+)?(?: (?:on|sur) (?:windows|linux|macos|android|ios))?$`
pub fn is_recorded_browser(device: &str) -> bool {
    let lowered = device.to_ascii_lowercase();
    let tokens: Vec<&str> = lowered.split(' ').collect();
    let Some((&browser, rest)) = tokens.split_first() else {
        return false;
    };
    if !matches!(
        browser,
        "chrome" | "chromium" | "firefox" | "edge" | "safari" | "opera"
    ) {
        return false;
    }

    let is_version =
        |token: &str| !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let is_os_pair = |prep: &str, os: &str| {
        matches!(prep, "on" | "sur")
            && matches!(os, "windows" | "linux" | "macos" | "android" | "ios")
    };

    match rest {
        [] => true,
        [ver] => is_version(ver),
        [prep, os] => is_os_pair(prep, os),
        [ver, prep, os] => is_version(ver) && is_os_pair(prep, os),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_recorded_browser_but_never_infers_os_from_hostname() {
        let point = application_point("Jellyfin Web", "Firefox on Linux");
        assert_eq!(point.name, "Jellyfin Web · Firefox on Linux");
        assert_eq!(point.device, "Firefox on Linux");

        let versioned = application_point("Jellyfin Web", "Chrome 124.0.1 sur Windows");
        assert_eq!(versioned.name, "Jellyfin Web · Chrome 124.0.1 sur Windows");
        assert_eq!(versioned.device, "Chrome 124.0.1 sur Windows");

        for device in ["DESKTOP-MAEL", "Windows-PC", "Linux Server"] {
            let p = application_point("Jellyfin Media Player", device);
            assert_eq!(p.name, "Jellyfin Media Player");
            assert_eq!(p.device, "");

            let web_hostname = application_point("Jellyfin Web", device);
            assert_eq!(web_hostname.name, "Jellyfin Web");
            assert_eq!(web_hostname.device, "");
        }
    }

    #[test]
    fn omits_empty_device_from_json() -> Result<(), serde_json::Error> {
        let point = application_point("Jellyfin Media Player", "DESKTOP-MAEL");
        let encoded = serde_json::to_value(&point)?;
        assert_eq!(encoded["name"], "Jellyfin Media Player");
        assert_eq!(encoded["client"], "Jellyfin Media Player");
        assert_eq!(encoded["value"], 0);
        assert!(encoded.get("device").is_none());
        Ok(())
    }
}
