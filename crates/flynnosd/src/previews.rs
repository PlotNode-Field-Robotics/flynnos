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
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

/// Jobs waiting at most; more requests are dropped (asked again on the
/// next read of the row).
pub const QUEUE: usize = 256;

pub struct PreviewJobs {
    previews: Arc<Previews>,
    tx: SyncSender<(String, String)>,
    pending: Arc<Mutex<BTreeSet<String>>>,
}

impl PreviewJobs {
    /// Connect to the preview service and start the background job thread.
    /// `None` (with the reason) when there is no service here.
    pub fn start(data_dir: &Path, client: PreviewClient) -> Result<Arc<PreviewJobs>, String> {
        if !cfg!(target_os = "linux") {
            return Err("previews are made on Linux only for now".into());
        }
        let previews = Arc::new(Previews::connect(
            client,
            flynnos_preview::Cache::new(data_dir.join("previews")),
            data_dir.join("blobs"),
        )?);
        let (tx, rx) = sync_channel::<(String, String)>(QUEUE);
        let pending: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let (p, pend) = (previews.clone(), pending.clone());
        std::thread::Builder::new()
            .name("previews".into())
            .spawn(move || {
                for (hash, mime) in rx {
                    let o = p.get_or_make(&hash, &mime);
                    if let flynnos_preview::Outcome::Failed { reason } = &o {
                        crate::logging::warn(
                            "preview failed",
                            &[("blob", &hash[..16.min(hash.len())]), ("reason", reason)],
                        );
                    }
                    pend.lock().unwrap_or_else(|e| e.into_inner()).remove(&hash);
                }
            })
            .map_err(|e| format!("cannot start the preview thread: {e}"))?;
        Ok(Arc::new(PreviewJobs {
            previews,
            tx,
            pending,
        }))
    }
}

impl PreviewSource for PreviewJobs {
    fn cached(&self, hash: &str, mime: &str, full: bool) -> Option<Value> {
        self.previews.cached(hash, mime).map(|o| o.summary(full))
    }

    fn request(&self, hash: &str, mime: &str) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if p.contains(hash) || self.previews.cached(hash, mime).is_some() {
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

    /// A stand-in preview service: answers hello, and every preview with a
    /// jailed `none` (what a text file gets), counting the jobs.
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
                    r#"{"v":1,"pdfium_id":null,"deriver_version":2}"#
                } else {
                    j.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    r#"{"v":1,"jail":{"rlimits":true,"landlock":"none","seccomp":"allowlist"},"result":{"kind":"none"}}"#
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
        let p = PreviewJobs::start(&d, PreviewClient::new(&sock)).unwrap();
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
        let _ = std::fs::remove_dir_all(&d);
    }
}
