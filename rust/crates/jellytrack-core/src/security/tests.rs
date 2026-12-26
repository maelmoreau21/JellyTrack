use std::net::IpAddr;
use std::str::FromStr;
use std::time::Duration;

use chrono::Utc;

use crate::error::SecurityError;

use super::*;

#[test]
fn cloud_metadata_host_matches_go_cases() {
    let metadata_hosts = [
        "169.254.169.254",
        "metadata.google.internal",
        "metadata.internal",
        "100.100.100.200",
        "fd00:ec2::254",
        "[fd00:ec2::254]",
        "169.254.1.1",
        "169.254.254.254",
        "sub.metadata.google.internal",
        "metadata.azure.com",
        "sub.metadata.azure.com",
        "instance-data",
        "sub.instance-data",
        "169.254.169.254.nip.io",
        "169-254-169-254.sslip.io",
        "100.100.100.200.nip.io",
        "100-100-100-200.sslip.io",
        "::",
    ];
    for h in metadata_hosts {
        assert!(is_cloud_metadata_host(h), "expected metadata host: {h}");
    }

    let safe_hosts = [
        "jellyfin.local",
        "192.168.1.100",
        "10.0.0.1",
        "example.com",
        "google.com",
        "localhost",
        "127.0.0.1",
    ];
    for h in safe_hosts {
        assert!(!is_cloud_metadata_host(h), "expected safe host: {h}");
    }
}

#[test]
fn discord_webhook_validation_matches_go() {
    for u in [
        "https://discord.com/api/webhooks/123456789/abcdef",
        "https://discordapp.com/api/webhooks/123456789/abcdef",
        "https://canary.discord.com/api/webhooks/123/token",
        "https://ptb.discord.com/api/webhooks/123/token",
    ] {
        assert!(is_valid_discord_webhook(u), "expected valid webhook: {u}");
    }

    for u in [
        "http://discord.com/api/webhooks/123456789/abcdef",
        "https://evil.com/api/webhooks/123",
        "https://discord.com/something/else",
        "https://169.254.169.254/api/webhooks/123",
        "",
    ] {
        assert!(
            !is_valid_discord_webhook(u),
            "expected invalid webhook: {u}"
        );
    }
}

#[test]
fn validate_safe_server_url_matches_go() {
    assert!(validate_safe_server_url("http://192.168.1.50:8096").is_ok());
    assert!(validate_safe_server_url("https://jellyfin.example.com").is_ok());

    assert_eq!(
        validate_safe_server_url("http://169.254.169.254:8096"),
        Err(SecurityError::CloudMetadataTarget)
    );
    assert_eq!(
        validate_safe_server_url("ftp://server.example.com"),
        Err(SecurityError::InvalidUrlScheme)
    );
    assert_eq!(
        validate_safe_server_url("https://user:pass@jellyfin.example.com"),
        Err(SecurityError::CredentialsOrFragmentNotAllowed)
    );
    assert_eq!(
        validate_safe_server_url("https://jellyfin.example.com/#frag"),
        Err(SecurityError::CredentialsOrFragmentNotAllowed)
    );
    assert_eq!(validate_safe_server_url(""), Err(SecurityError::EmptyUrl));
}

#[test]
fn unsafe_server_ip_and_plaintext_policy_match_go() {
    for ip in [
        "169.254.169.254",
        "::ffff:169.254.169.254",
        "100.100.100.200",
        "fd00:ec2::254",
        "fe80::1",
        "0.0.0.0",
        "224.0.0.1",
    ] {
        assert!(
            is_unsafe_server_ip(IpAddr::from_str(ip).unwrap()),
            "prohibited IP accepted: {ip}"
        );
    }

    for ip in ["192.168.1.20", "10.0.0.1", "127.0.0.1", "::1", "fd12::1"] {
        assert!(
            !is_unsafe_server_ip(IpAddr::from_str(ip).unwrap()),
            "legitimate private server blocked: {ip}"
        );
    }

    let public_ip = IpAddr::from_str("203.0.113.10").unwrap();
    assert_eq!(
        validate_upstream_target("203.0.113.10", &[public_ip], true, true),
        Err(SecurityError::PlaintextUpstream)
    );
    assert!(validate_upstream_target("203.0.113.10", &[public_ip], true, false).is_ok());
    assert!(validate_upstream_target("203.0.113.10", &[public_ip], false, true).is_ok());

    let loopback = IpAddr::from_str("127.0.0.1").unwrap();
    assert!(validate_upstream_target("127.0.0.1", &[loopback], true, true).is_ok());

    assert!(require_tls_upstream_with(|_| None));
    assert!(require_tls_upstream_with(|_| Some("true".to_owned())));
    for off in ["false", "0", "no", "off", " FALSE "] {
        assert!(!require_tls_upstream_with(|_| Some(off.to_owned())));
    }
}

#[test]
fn plugin_timeout_and_online_status() {
    assert_eq!(
        plugin_timeout_from_env_or_interval(None, None),
        Duration::from_mins(25)
    );
    assert_eq!(
        plugin_timeout_from_env_or_interval(Some("300"), Some(600)),
        Duration::from_mins(5)
    );
    assert_eq!(
        plugin_timeout_from_env_or_interval(Some("invalid"), Some(120)),
        Duration::from_mins(5)
    );
    assert_eq!(
        plugin_timeout_from_env_or_interval(None, Some(999_999)),
        Duration::from_mins(25)
    );

    let now = Utc::now();
    assert!(plugin_online(
        now - chrono::Duration::seconds(60),
        now,
        Duration::from_mins(2)
    ));
    assert!(!plugin_online(
        now - chrono::Duration::seconds(121),
        now,
        Duration::from_mins(2)
    ));
    assert!(!plugin_online(
        now + chrono::Duration::seconds(10),
        now,
        Duration::from_mins(2)
    ));
}

#[test]
fn crypto_helpers_and_constant_time_eq() {
    assert!(constant_time_eq(b"secret-key", b"secret-key"));
    assert!(!constant_time_eq(b"secret-key", b"secret-keX"));
    assert!(!constant_time_eq(b"short", b"longer"));

    let id = generate_audit_id();
    assert_eq!(id.len(), 32);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));

    assert_eq!(
        sha256_hex(b"hello"),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    let mac = hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog").unwrap();
    assert_eq!(
        encode_hex(&mac),
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
    );
}

#[test]
fn security_overview_json_parity() {
    let overview = SecurityOverviewResult::default();
    let val = serde_json::to_value(&overview).unwrap();
    assert!(val.get("totalAudit24h").is_some());
    assert!(val.get("unauthorized24h").is_some());
    assert!(val.get("rateLimited24h").is_some());
    assert!(val.get("previousKeyUsed24h").is_some());
    assert!(val.get("keyActions30d").is_some());
    assert!(val.get("revocations30d").is_some());
    assert!(val.get("policyChanges30d").is_some());
    assert!(val.get("recentSecurityEvents").is_some());
    assert_eq!(val["plugin"]["connected"], false);
}
