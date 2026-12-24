//! The real transport against a local server whose TLS is wrong (FT-1376):
//! each is a refusal that is said at once, never an outage. The certificates
//! are made here, by `openssl`, for names that do not exist.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::{Event, Severity, Source};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tentacle::keys::DeviceKey;
use tentacle::push::{self, Https, Transport};
use tentacle::spool::{Kind, Spool};

fn openssl(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "openssl {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A test CA (`ca.pem`) and one certificate of it for `san`.
fn certs(name: &str, san: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tentacle-tls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    openssl(
        &d,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-keyout",
            "ca.key",
            "-out",
            "ca.pem",
            "-subj",
            "/CN=Synthetic Test CA",
        ],
    );
    openssl(
        &d,
        &[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "leaf.key",
            "-out",
            "leaf.csr",
            "-subj",
            "/CN=kora.example.test",
        ],
    );
    std::fs::write(
        d.join("ext"),
        format!("subjectAltName={san}\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n"),
    )
    .unwrap();
    openssl(
        &d,
        &[
            "x509",
            "-req",
            "-in",
            "leaf.csr",
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "2",
            "-extfile",
            "ext",
            "-out",
            "leaf.pem",
        ],
    );
    d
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
fn tls_server(d: &Path) -> String {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(d.join("leaf.pem"))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(d.join("leaf.key")).unwrap();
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

fn post(base: &str, ca: Option<&Path>) -> Result<u16, String> {
    let pem = ca.map(|p| std::fs::read(p).unwrap());
    Https::new(base, Duration::from_secs(10), pem.as_deref())?
        .post("/kora/v1/ingest", b"{}", &[])
        .map(|r| r.status)
}

/// What the pusher makes of it: a try that is not an outage.
fn not_away(base: &str, ca: Option<&Path>) {
    let (away, line) = tried(base, ca);
    assert!(!away);
    assert!(line.is_some());
}

/// One try of the pusher: whether it found Kora away, and the line it would
/// write at once.
fn tried(base: &str, ca: Option<&Path>) -> (bool, Option<String>) {
    let pem = ca.map(|p| std::fs::read(p).unwrap());
    let https = Https::new(base, Duration::from_secs(10), pem.as_deref()).unwrap();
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
    let d = certs("untrusted", "IP:127.0.0.1");
    let base = tls_server(&d);
    // the control: with its CA pinned the same server is fine
    assert_eq!(post(&base, Some(&d.join("ca.pem"))), Ok(200));
    let why = post(&base, None).unwrap_err();
    assert_eq!(why, "TLS error: the certificate's issuer is not trusted");
    not_away(&base, None);
}

#[test]
fn a_certificate_for_another_name_is_a_tls_error_and_no_outage() {
    let d = certs("name", "DNS:other.example.test");
    let base = tls_server(&d);
    let ca = d.join("ca.pem");
    let why = post(&base, Some(&ca)).unwrap_err();
    assert_eq!(why, "TLS error: the certificate is for another name");
    not_away(&base, Some(&ca));
}

#[test]
fn an_expired_certificate_is_said_at_once() {
    let d = certs("expired", "IP:127.0.0.1");
    // the same key and request, signed again for days long past
    std::fs::write(d.join("index.txt"), "").unwrap();
    std::fs::write(d.join("serial"), "1000\n").unwrap();
    std::fs::write(
        d.join("ca.cnf"),
        "[ca]\ndefault_ca = t\n[t]\ndatabase = index.txt\nserial = serial\n\
         new_certs_dir = .\ndefault_md = sha256\npolicy = p\n[p]\ncommonName = supplied\n",
    )
    .unwrap();
    openssl(
        &d,
        &[
            "ca",
            "-batch",
            "-notext",
            "-config",
            "ca.cnf",
            "-cert",
            "ca.pem",
            "-keyfile",
            "ca.key",
            "-in",
            "leaf.csr",
            "-out",
            "leaf.pem",
            "-extfile",
            "ext",
            "-startdate",
            "20200101000000Z",
            "-enddate",
            "20200102000000Z",
        ],
    );
    let base = tls_server(&d);
    let ca = d.join("ca.pem");
    let why = post(&base, Some(&ca)).unwrap_err();
    assert_eq!(why, "TLS error: the certificate has expired");
    not_away(&base, Some(&ca));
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
