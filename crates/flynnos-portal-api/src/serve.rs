//! The accept loop, with the Portal listener's own limits. Modeled on the
//! remote MCP listener's loop but with its own numbers: a stream lives longer
//! than a remote call, and the peer is always the local reverse proxy.

use axum::body::Body;
use axum::response::{IntoResponse, Response};
use http::StatusCode;
use std::sync::Arc;
use std::time::Duration;

/// The listener's limits.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The time a client has to send a request's headers.
    pub header_read: Duration,
    /// The time a request has to get its response started (a stream's
    /// response starts at once, then runs on).
    pub request: Duration,
    /// The same for `POST /api/v1/upload`, whose body is a whole file: a phone
    /// on a slow link needs longer. The route itself cuts off a body that
    /// stalls.
    pub upload: Duration,
    /// The longest a connection lives; then it is closed gracefully. Longer
    /// than an event stream's own lifetime.
    pub connection_max: Duration,
    /// At most this many connections at once; more wait in the backlog.
    pub max_connections: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            header_read: Duration::from_secs(10),
            request: Duration::from_secs(30),
            upload: Duration::from_secs(10 * 60),
            connection_max: Duration::from_secs(40 * 60),
            max_connections: 128,
        }
    }
}

/// Serve `app` on `listener` until `stop` is cancelled. HTTP/1.1 only (the
/// proxy in front speaks h2 to browsers). The caller binds the listener and
/// is responsible for it being on loopback.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    stop: tokio_util::sync::CancellationToken,
    limits: Limits,
) -> std::io::Result<()> {
    use hyper::server::conn::http1;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower::ServiceExt;
    // no listener beyond loopback without sign-in (RL-57): refused here too,
    // whatever the caller bound
    if !listener.local_addr()?.ip().is_loopback() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the portal listener must be bound to a loopback address",
        ));
    }
    let slots = Arc::new(tokio::sync::Semaphore::new(limits.max_connections));
    let mut conns = tokio::task::JoinSet::new();
    loop {
        let permit = tokio::select! {
            _ = stop.cancelled() => break,
            p = slots.clone().acquire_owned() => p.expect("never closed"),
        };
        let (stream, peer) = tokio::select! {
            _ = stop.cancelled() => break,
            r = listener.accept() => match r {
                Ok(x) => x,
                // out of file descriptors and the like: back off, keep going
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        let app = app.clone();
        let stop = stop.clone();
        let peer = crate::routes::PeerAddr(peer.ip());
        conns.spawn(async move {
            let _permit = permit;
            let svc =
                hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let app = app.clone();
                    async move {
                        let mut req = req.map(Body::new);
                        // the typed peer, set here and nowhere else: a
                        // request cannot bring its own
                        req.extensions_mut().insert(peer);
                        let limit = if req.uri().path() == crate::upload::UPLOAD_PATH {
                            limits.upload
                        } else {
                            limits.request
                        };
                        let resp = match tokio::time::timeout(limit, app.oneshot(req)).await {
                            Ok(r) => r.unwrap_or_else(|never| match never {}),
                            Err(_) => timeout_response(),
                        };
                        Ok::<_, std::convert::Infallible>(resp)
                    }
                });
            let conn = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header_read)
                .serve_connection(TokioIo::new(stream), svc);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => {}
                _ = stop.cancelled() => {
                    conn.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(5), conn.as_mut()).await;
                }
                _ = tokio::time::sleep(limits.connection_max) => {
                    conn.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(5), conn.as_mut()).await;
                }
            }
        });
        // reap finished connections so the set stays small
        while conns.try_join_next().is_some() {}
    }
    // let open connections finish (each has its own 5 s cap)
    let _ = tokio::time::timeout(Duration::from_secs(6), async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    Ok(())
}

fn timeout_response() -> Response {
    (StatusCode::REQUEST_TIMEOUT, "the request took too long").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApiState, BuildInfo, DenyAll, Hub, router};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn serves_over_a_real_socket_and_stops() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        let app = router(ApiState::new(
            Arc::new(DenyAll),
            Arc::new(Hub::new(0)),
            BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            stop.clone(),
        ));
        let task = tokio::spawn(serve(listener, app, stop.clone(), Limits::default()));
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /api/v1/items HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 401"), "{out}");
        stop.cancel();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_listener_beyond_loopback_is_refused() {
        // the unspecified address is not loopback
        let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
        let app = router(ApiState::new(
            Arc::new(DenyAll),
            Arc::new(Hub::new(0)),
            BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            tokio_util::sync::CancellationToken::new(),
        ));
        let r = serve(
            listener,
            app,
            tokio_util::sync::CancellationToken::new(),
            Limits::default(),
        )
        .await;
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn a_slow_header_is_cut_off() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        let app = router(ApiState::new(
            Arc::new(DenyAll),
            Arc::new(Hub::new(0)),
            BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            stop.clone(),
        ));
        let limits = Limits {
            header_read: Duration::from_millis(200),
            ..Limits::default()
        };
        let task = tokio::spawn(serve(listener, app, stop.clone(), limits));
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET /api/v1/health HTTP/1.1\r\nHost: localhost\r\n")
            .await
            .unwrap();
        // never finishes the headers: the server closes the connection
        let mut buf = Vec::new();
        let r = tokio::time::timeout(Duration::from_secs(5), c.read_to_end(&mut buf)).await;
        assert!(r.is_ok(), "the server kept a half-open request");
        stop.cancel();
        task.await.unwrap().unwrap();
    }
}
