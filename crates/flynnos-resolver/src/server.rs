//! The UDP and TCP listeners. Plain threads and blocking sockets: the load is
//! a handful of queries a day, so there is no runtime and no dependency.

use crate::dns::{MAX_PACKET, Reply, Zone, answer};
use crate::limit::RateLimiter;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// TCP connections served at once; more are closed at once.
pub const MAX_TCP_CONNS: usize = 16;
/// Queries taken on one TCP connection.
const TCP_QUERIES: usize = 16;
/// The whole life of a TCP connection.
const TCP_LIFETIME: Duration = Duration::from_secs(10);
/// How often a loop looks at the stop flag.
const POLL: Duration = Duration::from_millis(200);

/// The state the listeners share.
#[derive(Clone)]
pub struct Shared {
    pub zone: Arc<Zone>,
    pub limiter: Arc<Mutex<RateLimiter>>,
    pub stop: Arc<AtomicBool>,
}

impl Shared {
    pub fn new(zone: Zone, limiter: RateLimiter) -> Shared {
        Shared {
            zone: Arc::new(zone),
            limiter: Arc::new(Mutex::new(limiter)),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    fn allow(&self, ip: std::net::IpAddr) -> bool {
        match self.limiter.lock() {
            Ok(mut l) => l.allow(ip, Instant::now()),
            Err(_) => false,
        }
    }
}

/// Serves UDP on `sock` until `shared.stop` is set.
pub fn serve_udp(sock: UdpSocket, shared: Shared) {
    if sock.set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    // one byte over the cap, so an oversized datagram is seen as oversized
    let mut buf = [0u8; MAX_PACKET + 1];
    while !shared.stop.load(Ordering::Relaxed) {
        let (n, from) = match sock.recv_from(&mut buf) {
            Ok(x) => x,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if n > MAX_PACKET || !shared.allow(from.ip()) {
            continue;
        }
        if let Reply::Send(r) = answer(&shared.zone, &buf[..n]) {
            let _ = sock.send_to(&r, from);
        }
    }
}

/// Serves TCP on `l` until `shared.stop` is set.
pub fn serve_tcp(l: TcpListener, shared: Shared) {
    if l.set_nonblocking(true).is_err() {
        return;
    }
    let live = Arc::new(AtomicUsize::new(0));
    while !shared.stop.load(Ordering::Relaxed) {
        match l.accept() {
            Ok((conn, from)) => {
                if live.fetch_add(1, Ordering::SeqCst) >= MAX_TCP_CONNS || !shared.allow(from.ip())
                {
                    live.fetch_sub(1, Ordering::SeqCst);
                    continue; // dropped: closed with no answer
                }
                let (shared, live2) = (shared.clone(), live.clone());
                let spawned = thread::Builder::new()
                    .name("resolver-tcp".into())
                    .stack_size(256 * 1024)
                    .spawn(move || {
                        let _ = tcp_conn(conn, &shared);
                        live2.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    // the closure (and its counter decrement) never ran
                    live.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(20)),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Fill `buf` or fail, never running past `deadline`: each read waits at most
/// 3 seconds and never longer than what is left of the connection's life, so
/// a client sending one byte at a time cannot hold a slot past it.
fn read_by(c: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> std::io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        c.set_read_timeout(Some(left.min(Duration::from_secs(3))))?;
        match c.read(&mut buf[got..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn tcp_conn(mut c: TcpStream, shared: &Shared) -> std::io::Result<()> {
    c.set_nonblocking(false)?;
    c.set_write_timeout(Some(Duration::from_secs(3)))?;
    let ip = c.peer_addr()?.ip();
    let born = Instant::now();
    let deadline = born + TCP_LIFETIME;
    for i in 0..TCP_QUERIES {
        if born.elapsed() > TCP_LIFETIME || shared.stop.load(Ordering::Relaxed) {
            break;
        }
        // the first query was counted when the connection was accepted
        if i > 0 && !shared.allow(ip) {
            break;
        }
        let mut len = [0u8; 2];
        if read_by(&mut c, &mut len, deadline).is_err() {
            break; // closed, timed out or cut off
        }
        let n = u16::from_be_bytes(len) as usize;
        if n == 0 || n > MAX_PACKET {
            break;
        }
        let mut buf = [0u8; MAX_PACKET];
        read_by(&mut c, &mut buf[..n], deadline)?;
        if let Reply::Send(r) = answer(&shared.zone, &buf[..n]) {
            let mut out = Vec::with_capacity(r.len() + 2);
            out.extend_from_slice(&(r.len() as u16).to_be_bytes());
            out.extend_from_slice(&r);
            c.write_all(&out)?;
        }
    }
    Ok(())
}
