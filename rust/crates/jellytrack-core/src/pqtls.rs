//! Post-quantum TLS 1.3 transport policy shared by all clients and servers.
//!
//! Mirrors Go's `internal/pqtls/pqtls.go` using `rustls` backed by the `aws-lc-rs`
//! cryptographic provider, which natively implements the three hybrid ML-KEM key
//! exchange groups used by JellyTrack:
//!
//! - [`rustls::NamedGroup::X25519MLKEM768`] (`aws_lc_rs::kx_group::X25519MLKEM768`)
//! - [`rustls::NamedGroup::secp256r1MLKEM768`] (`aws_lc_rs::kx_group::SECP256R1MLKEM768`)
//! - [`rustls::NamedGroup::secp384r1MLKEM1024`] (`aws_lc_rs::kx_group::SECP384R1MLKEM1024`)
//!
//! # Provider & Strict Mode Details
//!
//! Every `ClientConfig` and `ServerConfig` constructed by this module pins the
//! protocol version strictly to TLS 1.3 (`&[&rustls::version::TLS13]`).
//!
//! - When `strict == true` (the default unless `PQ_STRICT` is `false`/`0`/`no`/`off`),
//!   the `rustls::crypto::CryptoProvider` advertises **only** the three hybrid
//!   ML-KEM groups, causing handshakes with classical-only peers to fail rather
//!   than silently downgrading.
//! - When `strict == false`, the provider advertises the three hybrid ML-KEM groups
//!   first, followed by the classical groups (`X25519`, `SECP256R1`, `SECP384R1`),
//!   so post-quantum capable peers still negotiate ML-KEM while legacy peers can
//!   fall back.

use std::sync::Arc;

use rustls::crypto::aws_lc_rs::kx_group;
use rustls::crypto::{CryptoProvider, SupportedKxGroup};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, NamedGroup, RootCertStore, ServerConfig};
use serde::{Deserialize, Serialize};

use crate::error::TlsError;

/// Hybrid ML-KEM post-quantum key exchange groups supported by JellyTrack.
pub const POST_QUANTUM_GROUPS: &[NamedGroup] = &[
    NamedGroup::X25519MLKEM768,
    NamedGroup::secp256r1MLKEM768,
    NamedGroup::secp384r1MLKEM1024,
];

/// Classical TLS 1.3 key exchange groups permitted only when `PQ_STRICT=false`.
pub const CLASSICAL_GROUPS: &[NamedGroup] = &[
    NamedGroup::X25519,
    NamedGroup::secp256r1,
    NamedGroup::secp384r1,
];

/// Reports whether classical-only TLS key exchange is refused (`PQ_STRICT`).
///
/// Strict mode is enabled by default; setting `PQ_STRICT` to `false`, `0`, `no`,
/// or `off` (case-insensitive) enables classical fallback.
pub fn strict() -> bool {
    strict_with(|key| std::env::var(key).ok())
}

/// Custom-env variant of [`strict`] for deterministic testing.
pub fn strict_with<F>(get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    let raw = get("PQ_STRICT").map_or_default(|s| s.trim().to_ascii_lowercase());
    !matches!(raw.as_str(), "false" | "0" | "no" | "off")
}

/// Reports whether `group` is one of JellyTrack's hybrid ML-KEM key exchange groups.
pub fn is_post_quantum_group(group: NamedGroup) -> bool {
    POST_QUANTUM_GROUPS.contains(&group)
}

/// Validates a negotiated TLS key exchange group against the active strictness policy.
pub fn verify_post_quantum(group: Option<NamedGroup>, is_strict: bool) -> Result<(), TlsError> {
    if is_strict && !group.is_some_and(is_post_quantum_group) {
        return Err(TlsError::ClassicalKeyExchange);
    }
    Ok(())
}

/// Returns the ordered list of `aws-lc-rs` key exchange groups for `strict` or fallback mode.
pub fn supported_kx_groups(is_strict: bool) -> Vec<&'static dyn SupportedKxGroup> {
    let mut groups: Vec<&'static dyn SupportedKxGroup> = vec![
        kx_group::X25519MLKEM768,
        kx_group::SECP256R1MLKEM768,
        kx_group::SECP384R1MLKEM1024,
    ];
    if !is_strict {
        groups.extend_from_slice(&[kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1]);
    }
    groups
}

/// Builds a `rustls` [`CryptoProvider`] backed by `aws-lc-rs` configured with
/// JellyTrack's post-quantum key exchange policy.
pub fn crypto_provider(is_strict: bool) -> Arc<CryptoProvider> {
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    provider.kx_groups = supported_kx_groups(is_strict);
    Arc::new(provider)
}

/// Builds a TLS 1.3 [`ClientConfig`] using `root_store` and JellyTrack's PQ policy.
pub fn client_config(root_store: RootCertStore, is_strict: bool) -> Result<ClientConfig, TlsError> {
    let provider = crypto_provider(is_strict);
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(config)
}

/// Builds a TLS 1.3 [`ServerConfig`] for JellyTrack's native HTTPS listener.
pub fn server_config(
    cert_chain: Vec<CertificateDer<'static>>,
    private_key: PrivateKeyDer<'static>,
    is_strict: bool,
) -> Result<ServerConfig, TlsError> {
    let provider = crypto_provider(is_strict);
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(cert_chain, private_key)?;
    Ok(config)
}

/// Describes how an incoming request reached JellyTrack, for the admin security view.
///
/// Mirrors Go's `pqtls.Transport`: behind a reverse proxy the negotiated TLS group
/// is not visible to JellyTrack, so `mode` is `"proxy"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transport {
    /// One of `"post-quantum"`, `"classical"`, `"proxy"`, or `"plaintext"`.
    pub mode: String,
    /// Negotiated TLS key exchange group name when TLS terminated directly here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// Classifies an incoming request's transport security posture.
///
/// - When `negotiated_group` is `Some(group)`, TLS terminated directly at JellyTrack
///   and the mode is `"post-quantum"` or `"classical"`.
/// - When `negotiated_group` is `None` and `forwarded_https` is `true`, mode is `"proxy"`.
/// - Otherwise mode is `"plaintext"`.
pub fn transport_of(negotiated_group: Option<NamedGroup>, forwarded_https: bool) -> Transport {
    match negotiated_group {
        Some(group) if is_post_quantum_group(group) => Transport {
            mode: "post-quantum".to_owned(),
            group: Some(group_name(group)),
        },
        Some(group) => Transport {
            mode: "classical".to_owned(),
            group: Some(group_name(group)),
        },
        None if forwarded_https => Transport {
            mode: "proxy".to_owned(),
            group: None,
        },
        None => Transport {
            mode: "plaintext".to_owned(),
            group: None,
        },
    }
}

/// Returns the canonical display name for a TLS key exchange group matching Go's `CurveID.String()`.
pub fn group_name(group: NamedGroup) -> String {
    match group {
        NamedGroup::X25519MLKEM768 => "X25519MLKEM768".to_owned(),
        NamedGroup::secp256r1MLKEM768 => "SecP256r1MLKEM768".to_owned(),
        NamedGroup::secp384r1MLKEM1024 => "SecP384r1MLKEM1024".to_owned(),
        NamedGroup::X25519 => "X25519".to_owned(),
        NamedGroup::secp256r1 => "CurveP256".to_owned(),
        NamedGroup::secp384r1 => "CurveP384".to_owned(),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_is_default() {
        assert!(strict_with(|_| None));
        assert!(strict_with(|_| Some(String::new())));
        assert!(strict_with(|_| Some("true".to_owned())));
        for off in ["false", "0", "no", "off", " FALSE "] {
            assert!(!strict_with(|_| Some(off.to_owned())), "off value: {off}");
        }
    }

    #[test]
    fn provider_kx_groups_match_strictness_policy() {
        let strict_provider = crypto_provider(true);
        let strict_names: Vec<NamedGroup> =
            strict_provider.kx_groups.iter().map(|g| g.name()).collect();
        assert_eq!(strict_names, POST_QUANTUM_GROUPS);

        let fallback_provider = crypto_provider(false);
        let fallback_names: Vec<NamedGroup> = fallback_provider
            .kx_groups
            .iter()
            .map(|g| g.name())
            .collect();
        assert_eq!(
            fallback_names,
            vec![
                NamedGroup::X25519MLKEM768,
                NamedGroup::secp256r1MLKEM768,
                NamedGroup::secp384r1MLKEM1024,
                NamedGroup::X25519,
                NamedGroup::secp256r1,
                NamedGroup::secp384r1,
            ]
        );
    }

    #[test]
    fn verify_post_quantum_enforces_strict_mode() {
        assert!(verify_post_quantum(Some(NamedGroup::X25519MLKEM768), true).is_ok());
        assert!(verify_post_quantum(Some(NamedGroup::secp256r1MLKEM768), true).is_ok());
        assert!(verify_post_quantum(Some(NamedGroup::secp384r1MLKEM1024), true).is_ok());

        assert!(matches!(
            verify_post_quantum(Some(NamedGroup::X25519), true),
            Err(TlsError::ClassicalKeyExchange)
        ));
        assert!(matches!(
            verify_post_quantum(None, true),
            Err(TlsError::ClassicalKeyExchange)
        ));
        assert!(verify_post_quantum(Some(NamedGroup::X25519), false).is_ok());
    }

    #[test]
    fn builds_tls13_client_configs() {
        let strict_cfg = client_config(RootCertStore::empty(), true).unwrap();
        assert_eq!(
            strict_cfg
                .crypto_provider()
                .kx_groups
                .iter()
                .map(|g| g.name())
                .collect::<Vec<_>>(),
            POST_QUANTUM_GROUPS
        );

        let fallback_cfg = client_config(RootCertStore::empty(), false).unwrap();
        assert_eq!(fallback_cfg.crypto_provider().kx_groups.len(), 6);
    }

    #[test]
    fn transport_of_matches_go_cases_and_json_shape() {
        let pq = transport_of(Some(NamedGroup::X25519MLKEM768), false);
        assert_eq!(pq.mode, "post-quantum");
        assert_eq!(pq.group.as_deref(), Some("X25519MLKEM768"));

        let classical = transport_of(Some(NamedGroup::X25519), true);
        assert_eq!(classical.mode, "classical");
        assert_eq!(classical.group.as_deref(), Some("X25519"));

        let proxy = transport_of(None, true);
        assert_eq!(proxy.mode, "proxy");
        assert_eq!(proxy.group, None);
        assert!(serde_json::to_value(&proxy).unwrap().get("group").is_none());

        let plaintext = transport_of(None, false);
        assert_eq!(plaintext.mode, "plaintext");
        assert_eq!(plaintext.group, None);
    }
}
