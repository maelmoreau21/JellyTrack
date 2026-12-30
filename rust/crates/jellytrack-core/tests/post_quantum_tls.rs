#![allow(clippy::unwrap_used)]

//! Real TLS handshakes under the post-quantum policy: what strict mode refuses, and
//! which group is preferred when classical peers are tolerated.

use std::sync::Arc;

use jellytrack_core::pqtls::{client_config, is_post_quantum_group, server_config};
use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
use rustls::version::{TLS12, TLS13};
use rustls::{
    ClientConfig, ClientConnection, Error, NamedGroup, RootCertStore, ServerConfig,
    ServerConnection, SupportedProtocolVersion,
};

/// Self-signed certificate for `localhost`, used by this file only.
const CERTIFICATE: &[u8] = include_bytes!("fixtures/localhost.cert.der");
const KEY: &[u8] = include_bytes!("fixtures/localhost.key.der");

fn certificate() -> CertificateDer<'static> {
    CertificateDer::from(CERTIFICATE)
}

fn trust() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.add(certificate()).unwrap();
    roots
}

fn server(strict: bool) -> ServerConfig {
    let key = PrivatePkcs8KeyDer::from(KEY).into();
    server_config(vec![certificate()], key, strict).unwrap()
}

fn classical_provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: vec![kx_group::X25519, kx_group::SECP256R1],
        ..default_provider()
    })
}

fn classical_client(version: &'static SupportedProtocolVersion) -> ClientConfig {
    ClientConfig::builder_with_provider(classical_provider())
        .with_protocol_versions(&[version])
        .unwrap()
        .with_root_certificates(trust())
        .with_no_client_auth()
}

fn classical_server() -> ServerConfig {
    ServerConfig::builder_with_provider(classical_provider())
        .with_protocol_versions(&[&TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate()], PrivatePkcs8KeyDer::from(KEY).into())
        .unwrap()
}

/// Exchanges the handshake messages in memory and returns the negotiated group.
fn handshake(client: ClientConfig, server: ServerConfig) -> Result<NamedGroup, Error> {
    let name = ServerName::try_from("localhost").unwrap();
    let mut client = ClientConnection::new(Arc::new(client), name).unwrap();
    let mut server = ServerConnection::new(Arc::new(server)).unwrap();
    while client.is_handshaking() || server.is_handshaking() {
        let mut sent = Vec::new();
        while client.wants_write() {
            client.write_tls(&mut sent).unwrap();
        }
        let mut sent = sent.as_slice();
        while !sent.is_empty() {
            server.read_tls(&mut sent).unwrap();
            server.process_new_packets()?;
        }
        let mut answer = Vec::new();
        while server.wants_write() {
            server.write_tls(&mut answer).unwrap();
        }
        let mut answer = answer.as_slice();
        while !answer.is_empty() {
            client.read_tls(&mut answer).unwrap();
            client.process_new_packets()?;
        }
    }
    Ok(client.negotiated_key_exchange_group().unwrap().name())
}

#[test]
fn strict_peers_negotiate_ml_kem() {
    let group = handshake(client_config(trust(), true).unwrap(), server(true)).unwrap();
    assert!(is_post_quantum_group(group), "{group:?}");
}

#[test]
fn strict_mode_refuses_classical_peers_and_tls_12() {
    assert!(handshake(classical_client(&TLS13), server(true)).is_err());
    assert!(handshake(classical_client(&TLS12), server(true)).is_err());
    assert!(handshake(client_config(trust(), true).unwrap(), classical_server()).is_err());
}

#[test]
fn tolerant_mode_falls_back_but_still_prefers_ml_kem() {
    let tolerant = || client_config(trust(), false).unwrap();
    let classical = handshake(classical_client(&TLS13), server(false)).unwrap();
    assert!(!is_post_quantum_group(classical), "{classical:?}");
    let classical = handshake(tolerant(), classical_server()).unwrap();
    assert!(!is_post_quantum_group(classical), "{classical:?}");

    let group = handshake(tolerant(), server(false)).unwrap();
    assert!(is_post_quantum_group(group), "{group:?}");
    // TLS 1.2 stays refused: only the key exchange is negotiable.
    assert!(handshake(classical_client(&TLS12), server(false)).is_err());
}
