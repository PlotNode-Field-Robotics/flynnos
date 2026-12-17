//! A Kora for the Tentacle app testbench (FT-821 H4): the **real** Kora
//! ingest (`kora::Kora`, its signature check and `Batch::check`) behind a
//! TLS listener, the way Caddy fronts it on ARCADE.
//!
//! The certificate is made on the runner for `kora.example.test` and
//! signed by a per-run test CA, which the app gets as `kora_ca_cert`.
//!
//! The one thing it does that Kora does not do by itself is Flynn's part:
//! the first time a signed batch is refused because its key is waiting,
//! it accepts that key for the expected device (as
//! `flynnosd owner kora accept` would) and runs the request again. Only
//! the first key is ever accepted, so a second key would stay refused.
//!
//! Every request is logged as one JSON line: method, path, status, the key
//! fingerprint, the accept (once), and the batch when Kora took it.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora::{DeviceDirectory, DeviceInfo, Kora, KoraConfig, Level};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// The fake's settings.
pub struct Opts {
    pub listen: String,
    pub cert: PathBuf,
    pub key: PathBuf,
    pub dir: PathBuf,
    pub device: String,
    pub log: PathBuf,
    pub pub_out: PathBuf,
}

struct OneDevice(String);

impl DeviceDirectory for OneDevice {
    fn device(&self, id: &str) -> Option<DeviceInfo> {
        (id == self.0).then(|| DeviceInfo {
            id: id.to_string(),
            name: "Testbench HA".into(),
            ready: true,
        })
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

// rustls marks the ring provider deprecated only because it has no
// post-quantum key exchange; ring is the provider this workspace chose.
#[allow(deprecated)]
fn tls(cert: &Path, key: &Path) -> Result<Arc<rustls::ServerConfig>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| format!("{}: {e}", cert.display()))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e}", cert.display()))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{}: {e}", key.display()))?;
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_no_client_auth()
    .with_single_cert(certs, key)
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

struct State {
    kora: Kora,
    device: String,
    accepted: Mutex<Option<String>>,
    log: Mutex<std::fs::File>,
}

impl State {
    fn line(&self, v: serde_json::Value) {
        if let Ok(mut f) = self.log.lock() {
            let _ = writeln!(f, "{v}");
        }
    }
}

fn handle(st: &State, cfg: Arc<rustls::ServerConfig>, tcp: TcpStream) {
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let conn = match rustls::ServerConnection::new(cfg) {
        Ok(c) => c,
        Err(e) => {
            st.line(serde_json::json!({"time_ms": now_ms(), "error": format!("tls: {e}")}));
            return;
        }
    };
    let mut s = rustls::StreamOwned::new(conn, tcp);
    let Some(req) = kora::http::read_request(&mut s, kora::batch::MAX_BODY) else {
        st.line(serde_json::json!({"time_ms": now_ms(), "error": "unreadable request or TLS handshake failed"}));
        return;
    };
    let key = req.one("kora-key").and_then(kora::batch::parse_key);
    let fp = key.as_ref().map(kora::batch::key_fingerprint);
    let mut reply = kora::http::route(&st.kora, &req, now_ms());
    let mut accepted_now = None;
    if reply.status == 403
        && let Some(fp) = &fp
        && let Ok(mut acc) = st.accepted.lock()
        && acc.is_none()
    {
        // Flynn's part: accept the waiting key, once.
        match st.kora.accept(&st.device, fp, now_ms()) {
            Ok(done) => {
                *acc = Some(done.clone());
                accepted_now = Some(done);
                reply = kora::http::route(&st.kora, &req, now_ms());
            }
            Err(e) => st.line(serde_json::json!({"time_ms": now_ms(), "accept_error": e})),
        }
    }
    let took = reply.status == 200 && reply.body.get("duplicate").is_none();
    let batch: serde_json::Value = if took {
        serde_json::from_slice(&req.body).unwrap_or(serde_json::Value::Null)
    } else {
        serde_json::Value::Null
    };
    st.line(serde_json::json!({
        "time_ms": now_ms(),
        "method": req.method,
        "path": req.target,
        "status": reply.status,
        "key_fp": fp,
        "accepted_key": accepted_now,
        "reply": reply.body,
        "batch": batch,
    }));
    let _ = kora::http::write_reply(&mut s, &reply);
    let _ = s.flush();
    s.conn.send_close_notify();
    let _ = s.flush();
}

/// Open Kora under `dir`, write its public key to `pub_out`, and serve
/// forever.
pub fn run(o: Opts) -> Result<(), String> {
    let cfg = tls(&o.cert, &o.key)?;
    let log: kora::Log = Arc::new(|l: Level, m: &str| eprintln!("kora {l:?}: {m}"));
    let kcfg = KoraConfig {
        enabled: true,
        batches_per_min: 600,
        events_per_min: 100_000,
        alerts: false,
        tickets: false,
        ..KoraConfig::default()
    };
    let kora = Kora::open(
        kcfg,
        &o.dir.join("kora"),
        Arc::new(OneDevice(o.device.clone())),
        Arc::new(kora::store::utc_day),
        log,
        now_ms(),
    )?;
    std::fs::write(&o.pub_out, format!("{}\n", kora.public_key()))
        .map_err(|e| format!("{}: {e}", o.pub_out.display()))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&o.log)
        .map_err(|e| format!("{}: {e}", o.log.display()))?;
    let st = Arc::new(State {
        kora,
        device: o.device,
        accepted: Mutex::new(None),
        log: Mutex::new(file),
    });
    let l = TcpListener::bind(&o.listen).map_err(|e| format!("{}: {e}", o.listen))?;
    println!(
        "ready {}",
        l.local_addr().map(|a| a.to_string()).unwrap_or_default()
    );
    for conn in l.incoming().flatten() {
        let (st, cfg) = (Arc::clone(&st), Arc::clone(&cfg));
        std::thread::spawn(move || handle(&st, cfg, conn));
    }
    Ok(())
}
