//! HTTP/HTTPS accept loop shared by the plain and native TLS listeners.
//!
//! Every request carries a [`PeerInfo`] extension, which login throttling, audit
//! entries, trusted-proxy checks and `Secure` cookies rely on.

use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::{GracefulShutdown, Watcher};
use hyper_util::service::TowerToHyperService;
use jellytrack_core::requestip::PeerInfo;
use socket2::{Domain, Socket, Type};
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
/// Silence after which an HTTP/2 client is asked whether it is still there. HTTP/1
/// connections are covered by [`HEADER_READ_TIMEOUT`].
const HTTP2_PING_INTERVAL: Duration = Duration::from_secs(30);
const LISTEN_BACKLOG: i32 = 1024;

/// Listens on every IPv6 and IPv4 address, or on IPv4 alone where IPv6 is disabled.
pub fn listen(port: u16) -> io::Result<TcpListener> {
    let open = |address: SocketAddr| {
        let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
        if address.is_ipv6() {
            socket.set_only_v6(false)?;
        }
        // On Windows this option would let two servers share the port.
        #[cfg(unix)]
        socket.set_reuse_address(true)?;
        socket.set_nonblocking(true)?;
        socket.bind(&address.into())?;
        socket.listen(LISTEN_BACKLOG)?;
        TcpListener::from_std(socket.into())
    };
    match open((Ipv6Addr::UNSPECIFIED, port).into()) {
        Err(err) if err.kind() != io::ErrorKind::AddrInUse => {
            open((Ipv4Addr::UNSPECIFIED, port).into())
        }
        opened => opened,
    }
}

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
            // The client left before being accepted: nothing is wrong here.
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset
                ) =>
            {
                continue;
            }
            Err(err) => {
                warn!(error = %err, "accept failed");
                tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                continue;
            }
        };
        // Small answers and live events must not wait for the previous acknowledgement.
        let _ = stream.set_nodelay(true);
        let peer = PeerInfo {
            // IPv4 clients of the IPv6 socket appear as `::ffff:192.0.2.1`.
            remote_addr: SocketAddr::new(address.ip().to_canonical(), address.port()).to_string(),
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
    builder
        .http2()
        .timer(TokioTimer::new())
        .keep_alive_interval(HTTP2_PING_INTERVAL);
    let connection = builder
        .serve_connection_with_upgrades(TokioIo::new(stream), TowerToHyperService::new(service))
        .into_owned();
    if let Err(err) = watcher.watch(connection).await {
        debug!(error = %err, "connection closed with an error");
    }
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    /// Paused time jumps to the next timer whenever every task is waiting.
    #[tokio::test(start_paused = true)]
    async fn stalled_connections_are_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().route("/", get(|| async { "ok" }));
        tokio::spawn(serve(listener, None, app, std::future::pending()));

        for partial in ["", "P", "GET / HTTP/1.1\r\nHost: x\r\n"] {
            let mut client = TcpStream::connect(address).await.unwrap();
            client.write_all(partial.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            let closed = client.read_to_end(&mut answer);
            assert!(
                tokio::time::timeout(HEADER_READ_TIMEOUT * 3, closed)
                    .await
                    .is_ok(),
                "{partial:?}"
            );
        }
    }

    #[tokio::test]
    async fn peers_of_the_dual_stack_listener_are_plain_ipv4() {
        let listener = listen(0).unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new().route(
            "/",
            get(|axum::Extension(peer): axum::Extension<PeerInfo>| async { peer.remote_addr }),
        );
        tokio::spawn(serve(listener, None, app, std::future::pending()));
        let peer = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://127.0.0.1:{port}/"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(peer.starts_with("127.0.0.1:"), "{peer}");
    }
}
