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
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_flynnos-previewd"));
    cmd.arg("--socket")
        .arg(&socket)
        .arg("--worker")
        .arg(env!("CARGO_BIN_EXE_flynnos-preview"));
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
