//! Native HTTPS TLS 1.3 serving using `jellytrack_core::pqtls` and `tokio-rustls`.

use std::path::Path;
use std::sync::Arc;

use jellytrack_core::pqtls;
use rustls::pki_types::pem::{self, PemObject as _};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

use crate::CliError;

/// Loads PEM certificates and private key from disk and constructs a `rustls::ServerConfig`
/// enforcing JellyTrack's TLS 1.3 and `PQ_STRICT` key-exchange policy.
pub fn build_tls_acceptor(
    cert_path: &Path,
    key_path: &Path,
    is_strict: bool,
) -> Result<TlsAcceptor, CliError> {
    let certs = CertificateDer::pem_file_iter(cert_path)
        .map_err(|e| CliError::Config(format!("cannot open TLS_CERT_FILE: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| CliError::Config(format!("invalid TLS_CERT_FILE PEM: {e}")))?;
    if certs.is_empty() {
        return Err(CliError::Config(
            "TLS_CERT_FILE contains no certificates".to_owned(),
        ));
    }

    let key = PrivateKeyDer::from_pem_file(key_path).map_err(|e| match e {
        pem::Error::NoItemsFound => {
            CliError::Config("TLS_KEY_FILE contains no private key".to_owned())
        }
        pem::Error::Io(e) => CliError::Config(format!("cannot open TLS_KEY_FILE: {e}")),
        e => CliError::Config(format!("invalid TLS_KEY_FILE PEM: {e}")),
    })?;

    let mut server_cfg = pqtls::server_config(certs, key, is_strict)
        .map_err(|e| CliError::Config(format!("TLS configuration failed: {e}")))?;
    server_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(server_cfg)))
}
