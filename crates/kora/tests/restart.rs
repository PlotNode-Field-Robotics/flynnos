//! A batch and a stop of the service (FT-1376): a stop before it is read,
//! after it is read and before it is saved, and after it is saved and before
//! it is answered. In each the sender ends up with it taken exactly once.
//! Synthetic data only.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use kora::batch::{self, Batch};
use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use kora_core::Event;
use kora_core::wire::{Severity, Source};
use ring::signature::{Ed25519KeyPair, KeyPair};

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("kora-restart-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// While shut, a batch that was read waits here, before anything of it is
/// saved.
#[derive(Default)]
struct Gate {
    /// (shut, someone is waiting)
    state: Mutex<(bool, bool)>,
    moved: Condvar,
}

impl Gate {
    fn set(&self, shut: bool) {
        self.state.lock().unwrap().0 = shut;
        self.moved.notify_all();
    }

    fn pass(&self) {
        let mut s = self.state.lock().unwrap();
        while s.0 {
            s.1 = true;
            self.moved.notify_all();
            s = self.moved.wait(s).unwrap();
        }
    }

    fn wait_for_one(&self) {
        let s = self.state.lock().unwrap();
        let (s, t) = self
            .moved
            .wait_timeout_while(s, Duration::from_secs(20), |s| !s.1)
            .unwrap();
        assert!(!t.timed_out() && s.1, "no batch arrived");
    }
}

struct Dir(Arc<Gate>);

impl DeviceDirectory for Dir {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        self.0.pass();
        (id == "DV-13").then(|| DeviceInfo {
            id: id.into(),
            name: "media box".into(),
            ready: true,
        })
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn open(dir: &Path, gate: &Arc<Gate>) -> Arc<Kora> {
    let log: kora::Log = Arc::new(|_: Level, _: &str| {});
    let cfg = KoraConfig {
        enabled: true,
        ..KoraConfig::default()
    };
    let dir = dir.join("kora");
    let devices = Arc::new(Dir(gate.clone()));
    Arc::new(
        Kora::open(
            cfg,
            &dir,
            devices,
            Arc::new(kora::store::utc_day),
            log,
            now_ms(),
        )
        .unwrap(),
    )
}

/// The signed request, as it goes over the wire.
fn request(k: &Ed25519KeyPair, id: &str, events: Vec<Event>) -> Vec<u8> {
    let b = Batch {
        v: batch::BATCH_V,
        device: "DV-13".into(),
        batch_id: id.into(),
        sent_ms: now_ms(),
        events,
        heartbeats: Vec::new(),
        would_haves: Vec::new(),
    };
    let body = serde_json::to_vec(&b).unwrap();
    let mut r = format!(
        "POST /kora/v1/ingest HTTP/1.1\r\nKora-Key: {}\r\nKora-Signature: {}\r\nContent-Length: {}\r\n\r\n",
        batch::hex(k.public_key().as_ref()),
        batch::sign(k, &body),
        body.len()
    )
    .into_bytes();
    r.extend(body);
    r
}

fn enrolled(kora: &Kora) -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let k = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
    let hello = request(&k, "b-hello", Vec::new());
    let req = kora::http::read_request(&mut hello.as_slice(), batch::MAX_BODY).unwrap();
    assert_eq!(kora::http::route(kora, &req, now_ms()).status, 403);
    let print = batch::key_fingerprint(&k.public_key().as_ref().try_into().unwrap());
    kora.accept("DV-13", &print[..8], now_ms()).unwrap();
    k
}

struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

fn serve(kora: &Arc<Kora>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (k, s) = (kora.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        kora::http::serve(listener, k, move |d| {
            std::thread::sleep(d);
            s.load(Ordering::SeqCst)
        });
    });
    Server { addr, stop, thread }
}

fn connect(addr: SocketAddr, bytes: &[u8]) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(bytes).unwrap();
    s
}

fn answer(mut s: TcpStream) -> String {
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn line() -> Vec<Event> {
    vec![Event::new(
        "DV-13",
        Source::Journal,
        now_ms(),
        Severity::Info,
        "a synthetic line",
    )]
}

/// Events stored raw, over today's and yesterday's files.
fn stored(kora: &Kora) -> usize {
    let now = now_ms();
    [now - kora::store::DAY_MS, now]
        .into_iter()
        .map(|at| {
            kora.with_real(|e| e.store.raw_day(&kora::store::utc_day(at)))
                .iter()
                .filter(|l| matches!(l, kora::store::RawLine::Event { .. }))
                .count()
        })
        .sum()
}

#[test]
fn stopped_before_the_batch_is_read() {
    let (tmp, gate) = (Tmp::new("before"), Arc::new(Gate::default()));
    let kora = open(&tmp.0, &gate);
    let k = enrolled(&kora);
    let req = request(&k, "b-1", line());
    let server = serve(&kora);
    // half of it has arrived
    let (head, tail) = req.split_at(req.len() - 20);
    let mut half = connect(server.addr, head);
    // connections are taken in turn: an answer to a later one says the
    // first is taken
    assert!(answer(connect(server.addr, b"GET / HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 404"));
    server.stop.store(true, Ordering::SeqCst);
    // the stop does not wait for a batch that has not arrived
    server.thread.join().unwrap();
    half.write_all(tail).unwrap();
    let got = answer(half);
    assert!(got.starts_with("HTTP/1.1 503"), "{got}");
    assert!(got.contains("\r\nRetry-After: 5\r\n"), "{got}");
    assert_eq!(stored(&kora), 0, "nothing of it is taken");
    drop(kora);

    let kora = open(&tmp.0, &gate);
    let server = serve(&kora);
    let got = answer(connect(server.addr, &req));
    assert!(
        got.starts_with("HTTP/1.1 200") && got.contains("accepted"),
        "{got}"
    );
    assert_eq!(stored(&kora), 1);
}

#[test]
fn stopped_after_the_batch_is_read_and_before_it_is_saved() {
    let (tmp, gate) = (Tmp::new("during"), Arc::new(Gate::default()));
    let kora = open(&tmp.0, &gate);
    let k = enrolled(&kora);
    let req = request(&k, "b-1", line());
    let server = serve(&kora);
    gate.set(true);
    let sent = connect(server.addr, &req);
    gate.wait_for_one();
    assert_eq!(stored(&kora), 0);
    server.stop.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!server.thread.is_finished(), "the stop waits for it");
    gate.set(false);
    server.thread.join().unwrap();
    // saved and answered before the stop was done
    assert_eq!(stored(&kora), 1);
    let got = answer(sent);
    assert!(
        got.starts_with("HTTP/1.1 200") && got.contains("accepted"),
        "{got}"
    );
    drop(kora);

    let kora = open(&tmp.0, &gate);
    let server = serve(&kora);
    let again = answer(connect(server.addr, &req));
    assert!(again.contains("\"duplicate\":true"), "{again}");
    assert_eq!(stored(&kora), 1);
}

#[test]
fn stopped_after_the_batch_is_saved_and_before_it_is_answered() {
    let (tmp, gate) = (Tmp::new("after"), Arc::new(Gate::default()));
    let kora = open(&tmp.0, &gate);
    let k = enrolled(&kora);
    let req = request(&k, "b-1", line());
    let parsed = kora::http::read_request(&mut req.as_slice(), batch::MAX_BODY).unwrap();
    // taken, and the answer goes nowhere
    assert_eq!(kora::http::route(&kora, &parsed, now_ms()).status, 200);
    drop(kora);

    let kora = open(&tmp.0, &gate);
    let again = kora::http::route(&kora, &parsed, now_ms());
    assert_eq!(again.status, 200);
    assert_eq!(again.body["duplicate"], true, "{again:?}");
    assert_eq!(stored(&kora), 1);
}
