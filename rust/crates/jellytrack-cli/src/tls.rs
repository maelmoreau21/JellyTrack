//! Native HTTPS TLS 1.3 serving using `jellytrack_core::pqtls` and `tokio-rustls`.

use std::fs::File;
use std::future::Future;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use hyper_util::service::TowerToHyperService;
use jellytrack_core::pqtls;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt;
use tracing::warn;

use crate::CliError;

/// Loads PEM certificates and private key from disk and constructs a `rustls::ServerConfig`
/// enforcing JellyTrack's TLS 1.3 and `PQ_STRICT` key-exchange policy.
pub fn build_tls_acceptor(
    cert_path: &Path,
    key_path: &Path,
    is_strict: bool,
) -> Result<TlsAcceptor, CliError> {
    let cert_file = File::open(cert_path)
        .map_err(|e| CliError::Config(format!("cannot open TLS_CERT_FILE: {e}")))?;
    let mut cert_reader = BufReader::new(cert_file);
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| CliError::Config(format!("invalid TLS_CERT_FILE PEM: {e}")))?;
    if certs.is_empty() {
        return Err(CliError::Config(
            "TLS_CERT_FILE contains no certificates".to_owned(),
        ));
    }

    let key_file = File::open(key_path)
        .map_err(|e| CliError::Config(format!("cannot open TLS_KEY_FILE: {e}")))?;
    let mut key_reader = BufReader::new(key_file);
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| CliError::Config(format!("invalid TLS_KEY_FILE PEM: {e}")))?
        .ok_or_else(|| CliError::Config("TLS_KEY_FILE contains no private key".to_owned()))?;

    let mut server_cfg = pqtls::server_config(certs, key, is_strict)
        .map_err(|e| CliError::Config(format!("TLS configuration failed: {e}")))?;
    server_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(server_cfg)))
}

/// Serves an Axum [`Router`] over native HTTPS TLS 1.3 until `shutdown` resolves.
pub async fn serve_tls_with_shutdown<F>(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    app: Router,
    shutdown: F,
) -> Result<(), CliError>
where
    F: Future<Output = ()> + Send + 'static,
{
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            () = &mut shutdown => {
                break;
            }
            accepted = listener.accept() => {
                let (stream, _peer) = match accepted {
                    Ok(pair) => pair,
                    Err(err) => {
                        warn!(error = %err, "TLS accept error");
                        continue;
                    }
                };
                let acceptor = acceptor.clone();
                let router = app.clone();
                tokio::spawn(async move {
                    let tls_stream = match acceptor.accept(stream).await {
                        Ok(s) => s,
                        Err(err) => {
                            warn!(error = %err, "TLS handshake failed");
                            return;
                        }
                    };
                    let io = TokioIo::new(tls_stream);
                    let service = TowerToHyperService::new(
                        router.map_request(|req: hyper::Request<Incoming>| req.map(axum::body::Body::new)),
                    );
                    if let Err(err) = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection_with_upgrades(io, service)
                        .await
                    {
                        warn!(error = %err, "HTTPS connection error");
                    }
                });
            }
        }
    }

    Ok(())
}
