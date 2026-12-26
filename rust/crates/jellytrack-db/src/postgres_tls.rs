//! Post-quantum preflight for TLS-protected PostgreSQL servers.
//!
//! `sqlx` offers `X25519MLKEM768` first but also accepts classical groups and
//! exposes no hook to inspect the negotiated one. In strict mode, JellyTrack
//! therefore first performs a handshake that offers *only* hybrid ML-KEM groups
//! and refuses to open the pool when the server cannot complete it.

use std::sync::Arc;
use std::time::Duration;

use jellytrack_core::pqtls;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sqlx::postgres::PgConnectOptions;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::error::{DbError, DbResult};

/// PostgreSQL `SSLRequest` startup packet (length 8, code 80877103).
const SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(10);

/// Fails unless the PostgreSQL server completes a hybrid ML-KEM TLS 1.3 handshake.
pub(crate) async fn require_post_quantum(options: &PgConnectOptions) -> DbResult<()> {
    if options.get_socket().is_some() || options.get_host().starts_with('/') {
        return Ok(()); // Unix sockets never leave the host.
    }
    tokio::time::timeout(PREFLIGHT_TIMEOUT, handshake(options))
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
        .map_err(|err| {
            DbError::Config(format!(
                "PostgreSQL did not complete a post-quantum TLS handshake ({err}); \
                 set ssl_groups = 'X25519MLKEM768:X25519' on the server (PostgreSQL 18, OpenSSL 3.5+) \
                 or PQ_STRICT=false"
            ))
        })
}

async fn handshake(options: &PgConnectOptions) -> std::io::Result<()> {
    let host = options.get_host();
    let mut stream = TcpStream::connect((host, options.get_port())).await?;
    stream.write_all(&SSL_REQUEST).await?;
    if stream.read_u8().await? != b'S' {
        return Err(std::io::Error::other("the server does not offer TLS"));
    }

    let provider = pqtls::crypto_provider(true);
    let config = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(std::io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(KeyExchangeOnly(provider)))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_owned()).map_err(std::io::Error::other)?;
    TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await?;
    Ok(())
}

/// Skips certificate identity checks: the preflight sends no credentials and
/// only tests key exchange. `sqlx` applies `sslmode` to the real connections.
#[derive(Debug)]
struct KeyExchangeOnly(Arc<CryptoProvider>);

impl ServerCertVerifier for KeyExchangeOnly {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let schemes = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, schemes)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let schemes = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, schemes)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use super::*;

    /// Needs the two TLS servers started by the CI `postgres-post-quantum-tls` job.
    #[tokio::test]
    async fn preflight_accepts_ml_kem_and_refuses_classical_servers() {
        let (Ok(hybrid), Ok(classical)) = (
            std::env::var("JELLYTRACK_TEST_POSTGRES_PQ_URL"),
            std::env::var("JELLYTRACK_TEST_POSTGRES_CLASSICAL_URL"),
        ) else {
            eprintln!("skipped: PostgreSQL TLS servers are not configured");
            return;
        };
        let hybrid = PgConnectOptions::from_str(&hybrid).unwrap();
        require_post_quantum(&hybrid).await.unwrap();

        let classical = PgConnectOptions::from_str(&classical).unwrap();
        let err = require_post_quantum(&classical).await.unwrap_err();
        assert!(err.to_string().contains("post-quantum"), "{err}");
    }

    #[tokio::test]
    async fn preflight_refuses_servers_without_tls() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 8];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(request, SSL_REQUEST);
            stream.write_all(b"N").await.unwrap();
        });
        let options = PgConnectOptions::new_without_pgpass()
            .host("127.0.0.1")
            .port(port);
        let err = require_post_quantum(&options).await.unwrap_err();
        assert!(err.to_string().contains("does not offer TLS"), "{err}");
    }
}
