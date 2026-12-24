//! The real transport against a local server whose TLS is wrong (FT-1376):
//! each is a refusal that is said at once, never an outage. The certificates
//! and their keys are made here at run time with `ring`, for names that do not
//! exist. No outside program: the virtual ARCADE twins have no `openssl`
//! (FT-46).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tentacle::keys::DeviceKey;
use tentacle::push::{self, Https, Transport};
use tentacle::spool::{Kind, Spool};

/// One DER value: a tag, the length, the content.
fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let n = body.len();
    let mut out = vec![tag];
    match n {
        0..=127 => out.push(n as u8),
        128..=255 => out.extend([0x81, n as u8]),
        _ => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(body);
    out
}

fn seq(parts: &[&[u8]]) -> Vec<u8> {
    der(0x30, parts)
}

/// The algorithm identifier of Ed25519 (1.3.101.112).
fn ed25519() -> Vec<u8> {
    seq(&[&der(0x06, &[&[0x2b, 0x65, 0x70]])])
}

/// A distinguished name of one common name.
fn dn(cn: &str) -> Vec<u8> {
    let attr = seq(&[&der(0x06, &[&[0x55, 4, 3]]), &der(0x0c, &[cn.as_bytes()])]);
    seq(&[&der(0x31, &[&attr])])
}

/// One extension of the 2.5.29 family.
fn extension(id: u8, value: &[u8]) -> Vec<u8> {
    seq(&[&der(0x06, &[&[0x55, 0x1d, id]]), &der(0x04, &[value])])
}

fn new_key() -> (Vec<u8>, Ed25519KeyPair) {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    (pkcs8.as_ref().to_vec(), pair)
}

/// A version 3 certificate for `key`, signed by the CA's key.
fn certificate(
    subject: &str,
    key: &Ed25519KeyPair,
    ca: &Ed25519KeyPair,
    (from, to): (&str, &str),
    extensions: &[Vec<u8>],
) -> Vec<u8> {
    let tbs = seq(&[
        &der(0xa0, &[&der(0x02, &[&[2]])]),
        &der(0x02, &[&[1 + u8::from(subject != CA_NAME)]]),
        &ed25519(),
        &dn(CA_NAME),
        &seq(&[&der(0x18, &[from.as_bytes()]), &der(0x18, &[to.as_bytes()])]),
        &dn(subject),
        &seq(&[&ed25519(), &der(0x03, &[&[0], key.public_key().as_ref()])]),
        &der(0xa3, &[&seq(&[&extensions.concat()])]),
    ]);
    let signature = der(0x03, &[&[0], ca.sign(&tbs).as_ref()]);
    seq(&[&tbs, &ed25519(), &signature])
}

fn pem(cert: &[u8]) -> Vec<u8> {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in cert.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            text.push(if i <= chunk.len() {
                char::from(ABC[(n >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n").into_bytes()
}

const CA_NAME: &str = "Synthetic Test CA";
/// Good for as long as these tests will be.
const CURRENT: (&str, &str) = ("20200101000000Z", "29990101000000Z");
/// Long past.
const EXPIRED: (&str, &str) = ("20200101000000Z", "20200102000000Z");

/// The one address a server here answers on, and a name it does not have.
const THIS_HOST: (u8, &[u8]) = (0x87, &[127, 0, 0, 1]);
const OTHER_NAME: (u8, &[u8]) = (0x82, b"other.example.test");

/// A test CA and one server certificate of it.
struct Certs {
    ca: Vec<u8>,
    leaf: Vec<u8>,
    key: Vec<u8>,
}

fn certs((kind, san): (u8, &[u8]), valid: (&str, &str)) -> Certs {
    let (_, ca_key) = new_key();
    let (key, leaf_key) = new_key();
    // basicConstraints CA:TRUE, keyUsage keyCertSign
    let ca_extensions = [
        extension(0x13, &seq(&[&der(0x01, &[&[0xff]])])),
        extension(0x0f, &der(0x03, &[&[2, 0x04]])),
    ];
    // subjectAltName, extendedKeyUsage serverAuth
    let server_auth = der(0x06, &[&[0x2b, 6, 1, 5, 5, 7, 3, 1]]);
    let leaf_extensions = [
        extension(0x11, &seq(&[&der(kind, &[san])])),
        extension(0x25, &seq(&[&server_auth])),
    ];
    let ca = certificate(CA_NAME, &ca_key, &ca_key, CURRENT, &ca_extensions);
    let leaf = certificate(
        "kora.example.test",
        &leaf_key,
        &ca_key,
        valid,
        &leaf_extensions,
    );
    Certs {
        ca: pem(&ca),
        leaf,
        key,
    }
}

fn listen(serve: impl Fn(TcpStream) + Send + 'static) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("https://127.0.0.1:{}", l.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            serve(s);
        }
    });
    base
}

// rustls marks the ring provider deprecated only because it has no
// post-quantum key exchange; ring is the provider this workspace chose.
#[allow(deprecated)]
fn tls_server(c: &Certs) -> String {
    let certs = vec![CertificateDer::from(c.leaf.clone())];
    let key = PrivateKeyDer::Pkcs8(c.key.clone().into());
    let cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap(),
    );
    listen(move |mut sock| {
        let mut conn = rustls::ServerConnection::new(Arc::clone(&cfg)).unwrap();
        let mut tls = rustls::Stream::new(&mut conn, &mut sock);
        // the whole request: a close with any of it unread would be a reset
        let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
        while !got.ends_with(b"\r\n\r\n{}") {
            match tls.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        if !got.is_empty() {
            let _ = tls
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
            let _ = tls.flush();
        }
    })
}

fn post(base: &str, ca: Option<&[u8]>) -> Result<u16, String> {
    Https::new(base, Duration::from_secs(10), ca)?
        .post("/kora/v1/ingest", b"{}", &[])
        .map(|r| r.status)
}

/// What the pusher makes of it: a try that is not an outage.
fn not_away(base: &str, ca: Option<&[u8]>) {
    let (away, line) = tried(base, ca);
    assert!(!away);
    assert!(line.is_some());
}

/// One try of the pusher: whether it found Kora away, and the line it would
/// write at once.
fn tried(base: &str, ca: Option<&[u8]>) -> (bool, Option<String>) {
    let https = Https::new(base, Duration::from_secs(10), ca).unwrap();
    let mut p = push::Pusher::new(
        Box::new(https),
        DeviceKey::from_seed([3; 32]),
        "DV-13",
        200,
        Duration::from_secs(300),
    );
    let mut s = Spool::in_memory(1 << 20);
    let e = Event::new("DV-13", Source::Journal, 1, Severity::Info, "a line");
    s.push(
        Kind::Event,
        Severity::Info,
        serde_json::to_value(&e).unwrap(),
    )
    .unwrap();
    let step = p.step(&Mutex::new(s), 1_000, &mut Vec::new());
    let push::Step::Retry(why) = step else {
        panic!("{step:?}");
    };
    let mut log = push::PushLog::default();
    let line = if p.away() {
        log.failed_away(1_000, &why, p.asked_ms())
    } else {
        log.failed(1_000, &why)
    };
    (p.away(), line)
}

#[test]
fn an_untrusted_certificate_is_a_tls_error_and_no_outage() {
    let c = certs(THIS_HOST, CURRENT);
    let base = tls_server(&c);
    // the control: with its CA pinned the same server is fine
    assert_eq!(post(&base, Some(&c.ca)), Ok(200));
    let why = post(&base, None).unwrap_err();
    assert_eq!(why, "TLS error: the certificate's issuer is not trusted");
    not_away(&base, None);
}

#[test]
fn a_certificate_for_another_name_is_a_tls_error_and_no_outage() {
    let c = certs(OTHER_NAME, CURRENT);
    let base = tls_server(&c);
    let why = post(&base, Some(&c.ca)).unwrap_err();
    assert_eq!(why, "TLS error: the certificate is for another name");
    not_away(&base, Some(&c.ca));
}

#[test]
fn an_expired_certificate_is_said_at_once() {
    let c = certs(THIS_HOST, EXPIRED);
    let base = tls_server(&c);
    let why = post(&base, Some(&c.ca)).unwrap_err();
    assert_eq!(why, "TLS error: the certificate has expired");
    not_away(&base, Some(&c.ca));
}

#[test]
fn an_alert_from_the_server_is_said_at_once() {
    let base = listen(|mut s| {
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        // a fatal handshake_failure alert
        let _ = s.write_all(&[0x15, 3, 3, 0, 2, 2, 40]);
        let _ = s.shutdown(std::net::Shutdown::Write);
        while s.read(&mut buf).is_ok_and(|n| n > 0) {}
    });
    let why = post(&base, None).unwrap_err();
    assert_eq!(why, "TLS error");
    not_away(&base, None);
}

/// A server restarting in the middle of a handshake is away, not wrong.
#[test]
fn a_connection_dropped_mid_handshake_stays_a_quiet_outage() {
    let base = listen(|mut s| {
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        // the start of a handshake record of 100 bytes, and no more
        let _ = s.write_all(&[0x16, 3, 3, 0, 100, 2, 0, 0]);
        let _ = s.shutdown(std::net::Shutdown::Write);
        while s.read(&mut buf).is_ok_and(|n| n > 0) {}
    });
    let why = post(&base, None).unwrap_err();
    assert!(!why.starts_with("TLS error"), "{why}");
    let (away, line) = tried(&base, None);
    assert!(away, "{why}");
    assert_eq!(line, None);
}

#[test]
fn a_server_that_does_not_speak_tls_is_a_tls_error_and_no_outage() {
    let base = listen(|mut s| {
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        // read on, so that the close is not a reset before the answer is seen
        let _ = s.shutdown(std::net::Shutdown::Write);
        while s.read(&mut buf).is_ok_and(|n| n > 0) {}
    });
    let why = post(&base, None).unwrap_err();
    assert_eq!(why, "TLS error: the answer is not TLS");
    not_away(&base, None);
}
