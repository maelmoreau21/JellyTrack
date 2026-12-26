//! HTTP/HTTPS accept loop shared by the plain and native TLS listeners.
//!
//! Every request carries a [`PeerInfo`] extension, which login throttling, audit
//! entries, trusted-proxy checks and `Secure` cookies rely on.

use std::future::Future;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::{GracefulShutdown, Watcher};
use hyper_util::service::TowerToHyperService;
use jellytrack_core::requestip::PeerInfo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;
use tracing::{debug, warn};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Time allowed to receive request headers, including keep-alive idle time.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause after a failed `accept`, so exhausted file descriptors do not spin the loop.
const ACCEPT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Serves `app` until `shutdown` resolves, then drains requests for up to 10 seconds.
pub async fn serve<F>(listener: TcpListener, tls: Option<TlsAcceptor>, app: Router, shutdown: F)
where
    F: Future<Output = ()>,
{
    let graceful = GracefulShutdown::new();
    tokio::pin!(shutdown);

    loop {
        let accepted = tokio::select! {
            () = &mut shutdown => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, address) = match accepted {
            Ok(connection) => connection,
            Err(err) => {
                warn!(error = %err, "accept failed");
                tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                continue;
            }
        };
        let peer = PeerInfo {
            remote_addr: address.to_string(),
            ..PeerInfo::default()
        };
        tokio::spawn(accept_connection(
            stream,
            tls.clone(),
            app.clone(),
            peer,
            graceful.watcher(),
        ));
    }

    drop(listener);
    if tokio::time::timeout(SHUTDOWN_TIMEOUT, graceful.shutdown())
        .await
        .is_err()
    {
        warn!("some requests were still running at shutdown");
    }
}

async fn accept_connection(
    stream: TcpStream,
    tls: Option<TlsAcceptor>,
    app: Router,
    mut peer: PeerInfo,
    watcher: Watcher,
) {
    let Some(acceptor) = tls else {
        serve_connection(stream, app, peer, watcher).await;
        return;
    };
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
        Ok(Ok(stream)) => {
            peer.is_tls = true;
            peer.tls_group = stream
                .get_ref()
                .1
                .negotiated_key_exchange_group()
                .map(rustls::crypto::SupportedKxGroup::name);
            serve_connection(stream, app, peer, watcher).await;
        }
        Ok(Err(err)) => warn!(peer = %peer.remote_addr, error = %err, "TLS handshake failed"),
        Err(_) => debug!(peer = %peer.remote_addr, "TLS handshake timed out"),
    }
}

async fn serve_connection<S>(stream: S, app: Router, peer: PeerInfo, watcher: Watcher)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = app.map_request(move |mut request: hyper::Request<hyper::body::Incoming>| {
        request.extensions_mut().insert(peer.clone());
        let request: Request = request.map(axum::body::Body::new);
        request
    });
    let mut builder = Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);
    let connection = builder
        .serve_connection_with_upgrades(TokioIo::new(stream), TowerToHyperService::new(service))
        .into_owned();
    if let Err(err) = watcher.watch(connection).await {
        debug!(error = %err, "connection closed with an error");
    }
}
