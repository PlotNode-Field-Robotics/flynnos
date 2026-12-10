//! The listeners end to end on loopback, with synthetic names and addresses.

use flynnos_resolver::dns::{MAX_PACKET, TYPE_A, Zone, build_query};
use flynnos_resolver::limit::RateLimiter;
use flynnos_resolver::server::{Shared, serve_tcp, serve_udp};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

fn zone() -> Zone {
    Zone::new(
        &["portal.example.test".into()],
        Ipv4Addr::new(192, 0, 2, 10),
        None,
        60,
    )
    .unwrap()
}

fn rcode(v: &[u8]) -> u8 {
    v[3] & 0xF
}

fn udp_server(rate: u32, burst: u32) -> (std::net::SocketAddr, Shared, thread::JoinHandle<()>) {
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap();
    let shared = Shared::new(zone(), RateLimiter::new(rate, burst));
    let s = shared.clone();
    (addr, shared, thread::spawn(move || serve_udp(sock, s)))
}

fn ask(server: std::net::SocketAddr, packet: &[u8]) -> Option<Vec<u8>> {
    let c = UdpSocket::bind("127.0.0.1:0").unwrap();
    c.set_read_timeout(Some(Duration::from_millis(600)))
        .unwrap();
    c.send_to(packet, server).unwrap();
    let mut buf = [0u8; 1024];
    c.recv_from(&mut buf).ok().map(|(n, _)| buf[..n].to_vec())
}

#[test]
fn udp_answers_ours_refuses_the_rest_and_drops_oversized() {
    let (addr, shared, h) = udp_server(1000, 1000);
    let r = ask(addr, &build_query(1, "portal.example.test", TYPE_A)).unwrap();
    assert_eq!((rcode(&r), r[7]), (0, 1));
    assert_eq!(&r[r.len() - 4..], &[192, 0, 2, 10]);
    let r = ask(addr, &build_query(2, "example.com", TYPE_A)).unwrap();
    assert_eq!(rcode(&r), 5);
    // a 513-byte datagram gets no answer; junk gets at most a small error
    let mut big = build_query(3, "portal.example.test", TYPE_A);
    big.resize(MAX_PACKET + 1, 0);
    assert_eq!(ask(addr, &big), None);
    // the server is still fine after the junk
    assert!(ask(addr, &build_query(4, "portal.example.test", TYPE_A)).is_some());
    shared.stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}

#[test]
fn a_source_over_its_rate_gets_silence() {
    let (addr, shared, h) = udp_server(1, 3);
    let c = UdpSocket::bind("127.0.0.1:0").unwrap();
    c.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let q = build_query(1, "portal.example.test", TYPE_A);
    let mut answered = 0;
    for _ in 0..10 {
        c.send_to(&q, addr).unwrap();
    }
    let mut buf = [0u8; 512];
    while c.recv_from(&mut buf).is_ok() {
        answered += 1;
    }
    assert!(
        (3..=4).contains(&answered),
        "burst of 3 (+ at most one refill), got {answered}"
    );
    shared.stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}

fn tcp_ask(c: &mut TcpStream, q: &[u8]) -> Vec<u8> {
    c.write_all(&(q.len() as u16).to_be_bytes()).unwrap();
    c.write_all(q).unwrap();
    let mut len = [0u8; 2];
    c.read_exact(&mut len).unwrap();
    let mut r = vec![0u8; u16::from_be_bytes(len) as usize];
    c.read_exact(&mut r).unwrap();
    r
}

#[test]
fn tcp_answers_several_queries_and_closes_on_a_bad_length() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let shared = Shared::new(zone(), RateLimiter::new(1000, 1000));
    let s = shared.clone();
    let h = thread::spawn(move || serve_tcp(l, s));

    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let r = tcp_ask(&mut c, &build_query(1, "portal.example.test", TYPE_A));
    assert_eq!((rcode(&r), r[7]), (0, 1));
    let r = tcp_ask(&mut c, &build_query(2, "example.com", TYPE_A));
    assert_eq!(rcode(&r), 5);

    // a length over the cap: closed with nothing sent back
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    c.write_all(&(MAX_PACKET as u16 + 1).to_be_bytes()).unwrap();
    let mut b = [0u8; 8];
    assert_eq!(c.read(&mut b).unwrap_or(0), 0);

    shared.stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}

#[test]
fn tcp_slow_drip_is_cut_at_the_lifetime() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let shared = Shared::new(zone(), RateLimiter::new(1000, 1000));
    let s = shared.clone();
    let h = thread::spawn(move || serve_tcp(l, s));

    // one byte every 2 seconds never finishes the length prefix and a query,
    // yet each read is well inside the per-read limit
    let mut c = TcpStream::connect(addr).unwrap();
    c.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let t = std::time::Instant::now();
    let mut closed = false;
    // a 200-byte query is announced (length 0x00c8); its bytes then come one
    // at a time
    let mut next = [0u8, 200].into_iter().chain(std::iter::repeat(0u8));
    while t.elapsed() < Duration::from_secs(16) {
        let _ = c.write_all(&[next.next().unwrap()]);
        let mut b = [0u8; 1];
        if let Ok(0) = c.read(&mut b) {
            closed = true;
            break;
        }
        thread::sleep(Duration::from_secs(2));
    }
    assert!(closed, "the server never closed the slow connection");
    assert!(
        t.elapsed() < Duration::from_secs(14),
        "closed late: {:?}",
        t.elapsed()
    );

    shared.stop.store(true, Ordering::Relaxed);
    h.join().unwrap();
}
