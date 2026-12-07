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
