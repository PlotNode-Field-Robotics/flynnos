//! Attachment previews on this box (#223). flynnosd never decodes a file:
//! it asks the preview service (`flynnos-previewd`, its own user, socket
//! `/run/flynnos-preview/preview.sock`) through `flynnos_preview::client`,
//! one job at a time in the background, and keeps the cache
//! (`<data>/previews`). The MCP server sees it as a
//! [`flynnos_mcp::blobs::PreviewSource`]: upload asks for a preview, and an
//! attachment row shows the cached one or `pending`.
//!
//! Only on Linux, and only when the service's socket is there (the units
//! are installed beside flynnosd's). On a Mac there are no previews.

use flynnos_mcp::blobs::PreviewSource;
use flynnos_preview::client::{PreviewClient, Previews};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Jobs waiting at most; more requests are dropped (asked again on the
/// next read of the row).
pub const QUEUE: usize = 256;
/// A blob whose preview failed is not asked for again before this, doubling
/// per failure up to [`MAX_BACKOFF`].
pub const FIRST_BACKOFF: Duration = Duration::from_secs(60);
pub const MAX_BACKOFF: Duration = Duration::from_secs(3600);
/// How often the service is asked again what it runs (its pdfium build can
/// change when it is restarted with another library).
pub const HELLO_EVERY: Duration = Duration::from_secs(300);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Shared {
    previews: RwLock<Previews>,
    pending: Mutex<BTreeSet<String>>,
    /// hash -> (not before, failures so far)
    backoff: Mutex<BTreeMap<String, (Instant, u32)>>,
    hello_every: Duration,
    last_hello: Mutex<Instant>,
}

impl Shared {
    fn previews(&self) -> std::sync::RwLockReadGuard<'_, Previews> {
        self.previews.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Learn the service's pdfium build again when it is due, or after a
    /// failure (the service may have restarted).
    fn refresh(&self, force: bool) {
        let mut last = lock(&self.last_hello);
        if !force && last.elapsed() < self.hello_every {
            return;
        }
        let client = self.previews().client.clone();
        if let Ok(info) = client.hello() {
            self.previews
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .pdfium_id = info.pdfium_id;
            *last = Instant::now();
        }
    }

    fn job(&self, hash: &str, mime: &str) {
        let o = self.previews().get_or_make(hash, mime);
        let bad = matches!(o, flynnos_preview::Outcome::Failed { .. }) || o.kind() == "error";
        if bad {
            let mut b = lock(&self.backoff);
            let tries = b.get(hash).map_or(0, |x| x.1) + 1;
            let wait = FIRST_BACKOFF
                .saturating_mul(1 << (tries - 1).min(10))
                .min(MAX_BACKOFF);
            b.insert(hash.to_owned(), (Instant::now() + wait, tries));
            let reason = match &o {
                flynnos_preview::Outcome::Failed { reason } => reason.clone(),
                _ => "the decoder reported an error".into(),
            };
            crate::logging::warn(
                "preview failed",
                &[("blob", &hash[..16.min(hash.len())]), ("reason", &reason)],
            );
        } else {
            lock(&self.backoff).remove(hash);
        }
        lock(&self.pending).remove(hash);
        if bad {
            self.refresh(true);
        }
    }
}

pub struct PreviewJobs {
    shared: Arc<Shared>,
    tx: SyncSender<(String, String)>,
}

impl PreviewJobs {
    /// Connect to the preview service and start the background job thread.
    pub fn start(data_dir: &Path, client: PreviewClient) -> Result<Arc<PreviewJobs>, String> {
        Self::start_with(data_dir, client, HELLO_EVERY)
    }

    pub fn start_with(
        data_dir: &Path,
        client: PreviewClient,
        hello_every: Duration,
    ) -> Result<Arc<PreviewJobs>, String> {
        if !cfg!(target_os = "linux") {
            return Err("previews are made on Linux only for now".into());
        }
        let previews = Previews::connect(
            client,
            flynnos_preview::Cache::new(data_dir.join("previews")),
            data_dir.join("blobs"),
        )?;
        let shared = Arc::new(Shared {
            previews: RwLock::new(previews),
            pending: Mutex::default(),
            backoff: Mutex::default(),
            hello_every,
            last_hello: Mutex::new(Instant::now()),
        });
        let (tx, rx) = sync_channel::<(String, String)>(QUEUE);
        let sh = shared.clone();
        std::thread::Builder::new()
            .name("previews".into())
            .spawn(move || {
                for (hash, mime) in rx {
                    sh.refresh(false);
                    sh.job(&hash, &mime);
                }
            })
            .map_err(|e| format!("cannot start the preview thread: {e}"))?;
        Ok(Arc::new(PreviewJobs { shared, tx }))
    }

    /// The pdfium build the cache is keyed with now.
    pub fn pdfium_id(&self) -> Option<String> {
        self.shared.previews().pdfium_id.clone()
    }
}

impl PreviewSource for PreviewJobs {
    fn cached(&self, hash: &str, mime: &str, full: bool) -> Option<Value> {
        self.shared
            .previews()
            .cached(hash, mime)
            .map(|o| o.summary(full))
    }

    fn request(&self, hash: &str, mime: &str) {
        if lock(&self.shared.backoff)
            .get(hash)
            .is_some_and(|(until, _)| Instant::now() < *until)
        {
            return;
        }
        let mut p = lock(&self.shared.pending);
        if p.contains(hash) || self.shared.previews().cached(hash, mime).is_some() {
            return;
        }
        if self.tx.try_send((hash.to_owned(), mime.to_owned())).is_ok() {
            p.insert(hash.to_owned());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    static HELLOS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// A stand-in preview service: answers hello (with a pdfium id that
    /// changes on every hello), and every preview with a jailed `none`
    /// (what a text file gets), or a failure for `application/x-fail`,
    /// counting the jobs.
    fn fake_service(sock: &Path) -> Arc<std::sync::atomic::AtomicUsize> {
        let l = UnixListener::bind(sock).unwrap();
        let jobs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let j = jobs.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let mut b = [0u8; 4096];
                let n = c.read(&mut b).unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]).to_string();
                let a = if req.contains("hello") {
                    let n = HELLOS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    format!(r#"{{"v":1,"pdfium_id":"pdfium-test-{n}","deriver_version":2}}"#)
                } else if req.contains("x-fail") {
                    j.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    r#"{"v":1,"result":{"kind":"failed","reason":"boom"}}"#.to_owned()
                } else {
                    j.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    r#"{"v":1,"jail":{"rlimits":true,"landlock":"none","seccomp":"allowlist"},"result":{"kind":"none"}}"#.to_owned()
                };
                let _ = c.write_all(a.as_bytes());
            }
        });
        jobs
    }

    #[test]
    fn requests_become_cached_previews_once() {
        let d = std::env::temp_dir().join(format!("fdprev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let store = flynnos_blobs::BlobStore::open(d.join("blobs"), 1 << 20, 1 << 30).unwrap();
        let h = store.put_bytes(b"plain text\n").unwrap().id.hex();
        drop(store);
        let sock = d.join("p.sock");
        let jobs = fake_service(&sock);
        let p = PreviewJobs::start_with(&d, PreviewClient::new(&sock), Duration::ZERO).unwrap();
        assert!(p.cached(&h, "text/plain", false).is_none());
        p.request(&h, "text/plain");
        p.request(&h, "text/plain");
        let t = std::time::Instant::now();
        while p.cached(&h, "text/plain", false).is_none() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(p.cached(&h, "text/plain", false).unwrap()["kind"], "none");
        // asked twice, made once; asking again after it is cached does nothing
        p.request(&h, "text/plain");
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(jobs.load(std::sync::atomic::Ordering::SeqCst), 1);
        // a failure is not cached, and is not asked for again before its
        // backoff ends
        let h2 = {
            let store = flynnos_blobs::BlobStore::open(d.join("blobs"), 1 << 20, 1 << 30).unwrap();
            store.put_bytes(b"will fail\n").unwrap().id.hex()
        };
        p.request(&h2, "application/x-fail");
        let t = std::time::Instant::now();
        while jobs.load(std::sync::atomic::Ordering::SeqCst) < 2 {
            assert!(t.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(p.cached(&h2, "application/x-fail", false).is_none());
        p.request(&h2, "application/x-fail");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(
            jobs.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "backed off"
        );
        // the pdfium build is learned again (here before every job, and
        // after the failure)
        assert_ne!(p.pdfium_id().as_deref(), Some("pdfium-test-0"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
