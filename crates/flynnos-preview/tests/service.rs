//! The preview service as a real process (`flynnos-previewd` running real
//! `flynnos-preview` workers), reached through the client API that ingest
//! and the viewer use.
#![cfg(target_os = "linux")]

#[path = "../../flynnos-blobs/tests/common/mod.rs"]
mod common;

use common::{TempDir, Z, zip};
use flynnos_preview::JAIL_PROBE;
use flynnos_preview::client::{PreviewClient, Previews};
use flynnos_preview::{Cache, Outcome};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../flynnos-blobs/tests/data")
            .join(name),
    )
    .unwrap()
}

struct Service {
    child: Child,
    socket: PathBuf,
    _dir: TempDir,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start() -> Service {
    let dir = TempDir::new();
    let socket = dir.path().join("preview.sock");
    // a relative --worker path, as CI's packaging check passes one
    let worker = Path::new(env!("CARGO_BIN_EXE_flynnos-preview"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"));
    cmd.current_dir(worker.parent().unwrap())
        .arg("--socket")
        .arg(&socket)
        .arg("--worker")
        .arg(worker.file_name().unwrap());
    if let Some(p) = std::env::var_os("FLYNNOS_PDFIUM_LIB") {
        cmd.arg("--pdfium").arg(p);
    }
    let child = cmd.spawn().unwrap();
    let t = Instant::now();
    while UnixStream::connect(&socket).is_err() {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "the service never listened"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Service {
        child,
        socket,
        _dir: dir,
    }
}

fn file(d: &TempDir, name: &str, b: &[u8]) -> std::fs::File {
    let p = d.path().join(name);
    std::fs::write(&p, b).unwrap();
    std::fs::File::open(p).unwrap()
}

#[test]
fn hello_says_what_the_service_runs() {
    let s = start();
    let info = PreviewClient::new(&s.socket).hello().unwrap();
    assert_eq!(
        info.deriver_version,
        u64::from(flynnos_preview::DERIVER_VERSION)
    );
    assert_eq!(
        info.pdfium_id.is_some(),
        std::env::var_os("FLYNNOS_PDFIUM_LIB").is_some()
    );
}

#[test]
fn a_preview_goes_through_the_service_and_is_checked() {
    let s = start();
    let c = PreviewClient::new(&s.socket);
    let d = TempDir::new();
    let o = c.preview(&file(&d, "pic", &data("pic.png")), "image/png");
    assert_eq!(o.kind(), "image", "{o:?}");
    assert!(o.thumbnail_png().unwrap().starts_with(b"\x89PNG"));
    let Outcome::Done { jail, .. } = &o else {
        unreachable!()
    };
    assert_eq!(jail["seccomp"], "allowlist");
    // a hostile archive is refused inside, and says so
    let o = c.preview(
        &file(&d, "slip.zip", &zip(&[Z::file("../../evil", b"x")])),
        "application/zip",
    );
    assert_eq!(o.kind(), "archive_refused", "{o:?}");
    // a descriptor that is not a regular file is refused
    let o = c.preview(&std::fs::File::open("/dev/null").unwrap(), "image/png");
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("regular file")),
        "{o:?}"
    );
}

/// The jail probe, run by a worker the service started.
#[test]
fn the_jail_holds_inside_the_service() {
    let s = start();
    let d = TempDir::new();
    let o = PreviewClient::new(&s.socket).preview(&file(&d, "probe", b"x"), JAIL_PROBE);
    let Outcome::Done { result: r, jail } = &o else {
        panic!("{o:?}")
    };
    assert_eq!(jail["seccomp"], "allowlist");
    for k in [
        "open_file",
        "open_proc_mem",
        "list_dir",
        "stat_path",
        "write_file",
        "unlink",
        "rename",
        "tcp_socket",
        "udp_socket",
        "exec",
        "kill_parent",
        "kill_all",
        "pidfd_open",
        "fork",
        "setsid",
        "mmap_exec",
        "mprotect_exec",
        "ptrace",
        "process_vm_writev",
        "read_fd1",
        "write_fd0",
        "tgkill_other",
        "x32_syscall",
        "mmap_blob_shared",
        "mmap_blob_write",
    ] {
        assert_eq!(r[k], false, "{k}: {r}");
    }
}

#[test]
fn bad_requests_get_a_failed_answer() {
    let s = start();
    for req in [
        &b"not json\n"[..],
        b"{\"v\":9,\"op\":\"hello\"}\n",
        b"{\"v\":1,\"op\":\"format_disk\"}\n",
        b"{\"v\":1,\"op\":\"preview\",\"media\":\"image/png\"}\n",
        b"{\"v\":1,\"op\":\"preview\",\"media\":\"bad media\"}\n",
    ] {
        let mut c = UnixStream::connect(&s.socket).unwrap();
        c.write_all(req).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut b = String::new();
        c.read_to_string(&mut b).unwrap();
        let v: serde_json::Value = serde_json::from_str(b.trim()).unwrap();
        assert_eq!(v["result"]["kind"], "failed", "{req:?}: {b}");
    }
}

#[test]
fn previews_are_cached_by_the_caller_not_the_service() {
    let s = start();
    let d = TempDir::new();
    let store = flynnos_blobs::BlobStore::open(d.path().join("blobs"), 1 << 20, 1 << 30).unwrap();
    let id = store.put_bytes(&data("pic.png")).unwrap().id;
    drop(store);
    let p = Previews::connect(
        PreviewClient::new(&s.socket),
        Cache::new(d.path().join("cache")),
        d.path().join("blobs"),
    )
    .unwrap();
    assert!(p.cached(&id.hex(), "image/png").is_none());
    assert_eq!(p.get_or_make(&id.hex(), "image/png").kind(), "image");
    assert_eq!(p.cached(&id.hex(), "image/png").unwrap().kind(), "image");
    // not a stored blob
    assert_eq!(p.get_or_make(&"0".repeat(64), "image/png").kind(), "failed");
}

/// A service that answers with a weak jail, or a kind its media type
/// cannot make, is not believed.
#[test]
fn the_client_checks_the_service_answer() {
    let d = TempDir::new();
    let sock = d.path().join("fake.sock");
    let l = UnixListener::bind(&sock).unwrap();
    let answers = [
        r#"{"v":1,"jail":{"rlimits":true,"landlock":"full","seccomp":"none"},"result":{"kind":"none"}}"#,
        r#"{"v":1,"jail":{"rlimits":true,"landlock":"none","seccomp":"allowlist"},"result":{"kind":"pdf","pages":1}}"#,
        r#"{"v":2,"result":{"kind":"none"}}"#,
    ];
    let t = std::thread::spawn(move || {
        for a in answers {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 4096];
            let _ = c.read(&mut b);
            c.write_all(a.as_bytes()).unwrap();
        }
    });
    let c = PreviewClient::new(&sock);
    for _ in 0..3 {
        let o = c.preview(&file(&d, "x", b"x"), "image/png");
        assert_eq!(o.kind(), "failed", "{o:?}");
    }
    t.join().unwrap();
}

/// Send a raw request with these descriptors; the answer's result.
fn raw(sock: &Path, line: &str, fds: &[std::os::fd::RawFd]) -> serde_json::Value {
    let c = UnixStream::connect(sock).unwrap();
    flynnos_preview::wire::send(&c, format!("{line}\n").as_bytes(), fds).unwrap();
    c.shutdown(std::net::Shutdown::Write).unwrap();
    let mut b = String::new();
    (&c).read_to_string(&mut b).unwrap();
    serde_json::from_str::<serde_json::Value>(b.trim()).unwrap()["result"].clone()
}

#[test]
fn descriptors_must_be_one_read_only_regular_file() {
    use std::os::fd::AsRawFd;
    let s = start();
    let d = TempDir::new();
    let req = r#"{"v":1,"op":"preview","media":"image/png"}"#;
    let p = d.path().join("pic");
    std::fs::write(&p, data("pic.png")).unwrap();
    // the right one works
    let ro = std::fs::File::open(&p).unwrap();
    assert_eq!(raw(&s.socket, req, &[ro.as_raw_fd()])["kind"], "image");
    // open for writing too: refused
    let rw = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&p)
        .unwrap();
    let r = raw(&s.socket, req, &[rw.as_raw_fd()]);
    assert_eq!(r["kind"], "failed");
    assert!(r["reason"].as_str().unwrap().contains("read-only"), "{r}");
    // an O_PATH descriptor: refused
    {
        use std::os::unix::fs::OpenOptionsExt;
        let op = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(0o10000000) // O_PATH
            .open(&p)
            .unwrap();
        assert_eq!(raw(&s.socket, req, &[op.as_raw_fd()])["kind"], "failed");
    }
    // two descriptors: refused
    let r = raw(&s.socket, req, &[ro.as_raw_fd(), ro.as_raw_fd()]);
    assert!(
        r["reason"].as_str().unwrap().contains("one descriptor"),
        "{r}"
    );
    // more than the service reads at once (truncated control data): refused
    let many: Vec<_> = (0..8).map(|_| ro.as_raw_fd()).collect();
    assert_eq!(raw(&s.socket, req, &many)["kind"], "failed");
    // not a regular file
    let dir = std::fs::File::open(d.path()).unwrap();
    let r = raw(&s.socket, req, &[dir.as_raw_fd()]);
    assert!(
        r["reason"].as_str().unwrap().contains("regular file"),
        "{r}"
    );
    // the service is still fine
    assert_eq!(raw(&s.socket, req, &[ro.as_raw_fd()])["kind"], "image");
}

/// `flynnos-previewd --ask`: the smoke-test client ARCADE runs against the
/// real unit.
#[test]
fn ask_mode_prints_the_checked_answer() {
    let s = start();
    let d = TempDir::new();
    let p = d.path().join("pic.png");
    std::fs::write(&p, data("pic.png")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"))
        .arg("--ask")
        .arg(&s.socket)
        .arg(&p)
        .arg("image/png")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["kind"], "image");
    assert_eq!(v["jail"]["seccomp"], "allowlist");
    let out = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"))
        .arg("--ask")
        .arg(&s.socket)
        .arg(&p)
        .arg(JAIL_PROBE)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["probe"]["open_file"], false, "{v}");
    // no service: exit 1
    let out = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"))
        .arg("--ask")
        .arg(d.path().join("none.sock"))
        .arg(&p)
        .arg("image/png")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// The service checks its libpdfium itself at start: pinned hash, no link,
/// not group/other writable; otherwise it does not start.
#[test]
fn the_service_refuses_an_unpinned_or_loose_libpdfium() {
    use flynnos_preview::service::check_pdfium;
    use std::os::unix::fs::PermissionsExt;
    let d = TempDir::new();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let lib = d.path().join("libpdfium.so");
    std::fs::write(&lib, b"not pdfium").unwrap();
    std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(check_pdfium(&lib).unwrap_err().contains("sha256"));
    std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o664)).unwrap();
    assert!(check_pdfium(&lib).unwrap_err().contains("writable"));
    let link = d.path().join("link.so");
    std::os::unix::fs::symlink(&lib, &link).unwrap();
    assert!(check_pdfium(&link).unwrap_err().contains("link"));
    // the real pinned build passes (when CI provides one)
    if let Some(p) = std::env::var_os("FLYNNOS_PDFIUM_LIB") {
        assert!(
            check_pdfium(Path::new(&p))
                .unwrap()
                .starts_with("pdfium-sha256:")
        );
    }
    // and the service will not start with a bad one
    std::fs::set_permissions(&lib, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"))
        .arg("--socket")
        .arg(d.path().join("s.sock"))
        .arg("--worker")
        .arg(env!("CARGO_BIN_EXE_flynnos-preview"))
        .arg("--pdfium")
        .arg(&lib)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

/// A one-page PDF saying "Hello FlynnOS" (as in tests/worker.rs).
fn tiny_pdf() -> Vec<u8> {
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
        "<< /Length 44 >>\nstream\nBT /F1 18 Tf 10 40 Td (Hello FlynnOS) Tj ET\nendstream",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// The viewer (PORTAL's pages and text) goes through the service when it is
/// told to, as `Viewer::discover` does on a box with the socket (ARCADE,
/// #255): pages and text come from the service's workers and pdfium, and
/// the viewer's own (absent) worker is never needed.
#[test]
fn the_viewer_renders_through_the_service() {
    use flynnos_preview::viewer::{Format, Viewer, outcome_json};
    let s = start();
    let d = TempDir::new();
    let mut v = Viewer::new(None, d.path().join("cache"));
    assert!(!v.can_run());
    v.use_service(PreviewClient::new(&s.socket)).unwrap();
    assert!(v.can_run() && v.no_worker.is_empty());
    let open = |name: &str, b: &[u8]| {
        let p = d.path().join(name);
        std::fs::write(&p, b).unwrap();
        move || std::fs::File::open(&p)
    };
    let png = data("pic.png");
    let id = flynnos_blobs::BlobId::of(&png);
    let o = v.page(&open("i.png", &png), &id, "image/png", 1, 40);
    let r = outcome_json(&o);
    assert_eq!(r["kind"], "page", "{r}");
    assert!(o.thumbnail_png().unwrap().starts_with(b"\x89PNG"));
    let html = b"<h1>Pump</h1><p>Turn the <b>valve</b>.</p>";
    let o = v.text(
        &open("p.html", html),
        &flynnos_blobs::BlobId::of(html),
        "text/plain",
        Format::Html,
    );
    assert_eq!(outcome_json(&o)["text"], "# Pump\n\nTurn the **valve**.");
    let pdf = tiny_pdf();
    let pid = flynnos_blobs::BlobId::of(&pdf);
    let o = v.page(&open("d.pdf", &pdf), &pid, "application/pdf", 1, 300);
    let r = outcome_json(&o);
    if std::env::var_os("FLYNNOS_PDFIUM_LIB").is_none() {
        assert_eq!(r["kind"], "deferred", "{r}");
        return;
    }
    assert_eq!(r["kind"], "page", "{r}");
    assert!(r["text"].as_str().unwrap().contains("Hello FlynnOS"), "{r}");
    let o = v.text(&open("d.pdf", &pdf), &pid, "application/pdf", Format::Pdf);
    let r = outcome_json(&o);
    assert_eq!(r["kind"], "pdf_text", "{r}");
    assert!(
        r["texts"][0].as_str().unwrap().contains("Hello FlynnOS"),
        "{r}"
    );
    // page 2 of 1 is refused before anything renders
    let o = v.page(&open("d.pdf", &pdf), &pid, "application/pdf", 2, 300);
    assert_eq!(outcome_json(&o)["kind"], "error");
}

/// The service refuses a job it does not know.
#[test]
fn the_service_refuses_a_bad_job() {
    use std::os::fd::AsRawFd;
    let s = start();
    let d = TempDir::new();
    let f = file(&d, "x", b"x");
    for job in [
        r#"{"kind":"page","page":0,"width":100}"#,
        r#"{"kind":"page","page":1,"width":99999}"#,
        r#"{"kind":"text","format":"rtf"}"#,
        r#"{"kind":"format_disk"}"#,
    ] {
        let line = format!(r#"{{"v":1,"op":"job","media":"image/png","job":{job}}}"#);
        let r = raw(&s.socket, &line, &[f.as_raw_fd()]);
        assert_eq!(r["kind"], "failed", "{job}: {r}");
    }
}

/// A box with the service's socket never falls back to a local worker:
/// when the service does not answer, the viewer refuses, saying why (#261).
#[test]
fn the_viewer_fails_closed_when_the_service_is_down() {
    use flynnos_preview::viewer::Viewer;
    let d = TempDir::new();
    let mut v = Viewer::new(
        Some(flynnos_preview::Worker::new(
            PathBuf::from(env!("CARGO_BIN_EXE_flynnos-preview")),
            flynnos_preview::Limits::default(),
        )),
        d.path().join("cache"),
    );
    v.service_or_closed(PreviewClient::new(d.path().join("gone.sock")));
    assert!(v.worker.is_none());
    assert!(v.no_worker.contains("not answering"), "{}", v.no_worker);
    let png = data("pic.png");
    let p = d.path().join("i.png");
    std::fs::write(&p, &png).unwrap();
    let o = v.page(
        &|| std::fs::File::open(&p),
        &flynnos_blobs::BlobId::of(&png),
        "image/png",
        1,
        40,
    );
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("not reachable")),
        "{o:?}"
    );
}

/// A stand-in service whose pdfium build changes between hellos, and which
/// answers every job with an image page; how many hellos it got.
fn fake_service(sock: &Path) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    use std::sync::atomic::Ordering::SeqCst;
    let l = UnixListener::bind(sock).unwrap();
    let hellos = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let h = hellos.clone();
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(40, 20)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let b64 = flynnos_preview::b64::encode(&png);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut b = [0u8; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            let a = if String::from_utf8_lossy(&b[..n]).contains("hello") {
                let k = h.fetch_add(1, SeqCst);
                format!(r#"{{"v":1,"pdfium_id":"pdfium-{k}","deriver_version":2}}"#)
            } else {
                format!(
                    r#"{{"v":1,"jail":{{"rlimits":true,"landlock":"none","seccomp":"allowlist"}},"result":{{"kind":"page","page":1,"pages":1,"width":40,"height":20,"png":"{b64}"}}}}"#
                )
            };
            let _ = c.write_all(a.as_bytes());
        }
    });
    hellos
}

/// On a cache miss the viewer asks the service which pdfium it runs now.
#[test]
fn the_viewer_learns_the_services_pdfium_again_on_a_miss() {
    use flynnos_preview::viewer::Viewer;
    use std::sync::atomic::Ordering::SeqCst;
    let d = TempDir::new();
    let sock = d.path().join("fake.sock");
    let hellos = fake_service(&sock);
    let mut v = Viewer::new(None, d.path().join("cache"));
    v.use_service(PreviewClient::new(&sock)).unwrap();
    let png = data("pic.png");
    let p = d.path().join("i.png");
    std::fs::write(&p, &png).unwrap();
    let id = flynnos_blobs::BlobId::of(&png);
    let o = v.page(&|| std::fs::File::open(&p), &id, "image/png", 1, 40);
    assert_eq!(o.kind(), "page", "{o:?}");
    assert_eq!(
        hellos.load(SeqCst),
        2,
        "one at use_service, one on the miss"
    );
    let pid = v.service.as_ref().unwrap().1.lock().unwrap().clone();
    assert_eq!(pid.as_deref(), Some("pdfium-1"));
    // a hit asks nothing
    let o = v.page(&|| std::fs::File::open(&p), &id, "image/png", 1, 40);
    assert_eq!(o.kind(), "page");
    assert_eq!(hellos.load(SeqCst), 2);
}

/// One deadline for the whole answer: a service that dribbles bytes is cut
/// off at the client's timeout, not reset by every byte.
#[test]
fn a_dribbling_service_is_cut_off_at_the_deadline() {
    let d = TempDir::new();
    let sock = d.path().join("slow.sock");
    let l = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        if let Ok((mut c, _)) = l.accept() {
            let mut b = [0u8; 4096];
            let _ = c.read(&mut b);
            for _ in 0..100 {
                if c.write_all(b" ").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    let mut c = PreviewClient::new(&sock);
    c.timeout = Duration::from_millis(800);
    let t = Instant::now();
    let r = c.hello();
    assert!(r.is_err());
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}
