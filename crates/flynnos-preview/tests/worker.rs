//! The preview worker as a real process: the built `flynnos-preview` binary,
//! real files, the real jail.
#![cfg(unix)]
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

#[path = "../../flynnos-blobs/tests/common/mod.rs"]
mod common;

use common::{TempDir, Z, tar_end, tar_entry, zip};

/// The image fixtures of flynnos-blobs.
fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../flynnos-blobs/tests/data")
            .join(name),
    )
    .unwrap()
}
use flynnos_preview::{Cache, JAIL_PROBE, Limits, Outcome, Worker};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn worker() -> Worker {
    let mut w = Worker::new(
        PathBuf::from(env!("CARGO_BIN_EXE_flynnos-preview")),
        Limits::default(),
    );
    w.pdfium = std::env::var_os("FLYNNOS_PDFIUM_LIB").map(PathBuf::from);
    w.pdfium_id = w.pdfium.as_ref().map(|_| "test-pdfium".to_owned());
    w
}

/// A real worker with no pdfium (its cache key has no pdfium id).
fn worker_without_pdfium() -> Worker {
    let mut w = worker();
    w.pdfium = None;
    w.pdfium_id = None;
    w
}

fn fake(exe: PathBuf, limits: Limits) -> Worker {
    Worker::new(exe, limits)
}

/// Write `bytes` to a file in `d` and open it read-only, as a stored blob is.
fn blob(d: &TempDir, name: &str, bytes: &[u8]) -> std::fs::File {
    let p = d.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    std::fs::File::open(&p).unwrap()
}

fn run(name: &str, bytes: &[u8], media: &str) -> (Outcome, Duration) {
    let d = TempDir::new();
    let t = Instant::now();
    let o = worker().run(blob(&d, name, bytes), media);
    (o, t.elapsed())
}

fn result(o: &Outcome) -> &serde_json::Value {
    match o {
        Outcome::Done { result, .. } => result,
        Outcome::Failed { reason } => panic!("worker failed: {reason}"),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn image_thumbnail_comes_back_from_the_worker() {
    let (o, _) = run("pic", &data("pic.png"), "image/png");
    let r = result(&o);
    assert_eq!(r["kind"], "image", "{r}");
    assert!(r["width"].as_u64().unwrap() <= 256);
    let png = o.thumbnail_png().unwrap();
    assert!(png.starts_with(b"\x89PNG"));
}

#[cfg(target_os = "linux")]
#[test]
fn jpeg_gps_is_reported_not_kept_in_the_thumbnail() {
    let (o, _) = run("photo", &data("photo-gps.jpg"), "image/jpeg");
    let r = result(&o);
    assert_eq!(r["kind"], "image");
    assert!(r["gps"].is_array(), "{r}");
    // the thumbnail is a fresh PNG: no EXIF block
    let png = o.thumbnail_png().unwrap();
    assert!(!png.windows(4).any(|w| w == b"Exif"));
}

/// The first-page thumbnail job turns a photo marked "turn 90 degrees"
/// upright too (FT-450), as the image page job does: a synthetic 40x20 JPEG
/// with orientation 6 comes back 20 wide and 40 tall.
#[cfg(target_os = "linux")]
#[test]
fn the_thumbnail_job_turns_an_exif_rotated_photo_upright() {
    let mut raw = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 20, image::Rgb([9, 99, 9])))
        .write_to(&mut raw, image::ImageFormat::Jpeg)
        .unwrap();
    let raw = raw.into_inner();
    // big-endian TIFF with one SHORT entry: orientation 6
    let mut seg =
        b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
    let mut jpg = raw[..2].to_vec();
    jpg.extend_from_slice(&[0xff, 0xe1]);
    jpg.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    jpg.append(&mut seg);
    jpg.extend_from_slice(&raw[2..]);
    let (o, _) = run("turned.jpg", &jpg, "image/jpeg");
    let r = result(&o);
    assert_eq!(r["kind"], "image", "{r}");
    assert_eq!(
        (r["width"].as_u64(), r["height"].as_u64()),
        (Some(20), Some(40)),
        "{r}"
    );
    // the original's size is the stored image's own
    assert_eq!(
        (r["orig_width"].as_u64(), r["orig_height"].as_u64()),
        (Some(40), Some(20))
    );
    assert!(o.thumbnail_png().unwrap().starts_with(b"\x89PNG"));
}

#[cfg(target_os = "linux")]
#[test]
fn zip_and_tar_are_listed() {
    let z = zip(&[
        Z::file("docs/manual.txt", b"hello"),
        Z::file("fw.bin", &[1, 2, 3]),
    ]);
    let (o, _) = run("a.zip", &z, "application/zip");
    let r = result(&o);
    assert_eq!(r["kind"], "archive", "{r}");
    assert_eq!(r["archive"], "zip");
    assert_eq!(r["entries"][0]["path"], "docs/manual.txt");
    let mut t = Vec::new();
    tar_entry(&mut t, "a/b.txt", b"abc", b'0', "");
    tar_end(&mut t);
    let (o, _) = run("a.tar", &t, "application/x-tar");
    assert_eq!(result(&o)["entries"][0]["size"], 3);
}

/// The WP-8b acceptance: zip-slip, symlink, overlapping-entry and
/// ratio-bomb fixtures are refused within the time limit.
#[cfg(target_os = "linux")]
#[test]
fn hostile_archives_are_refused_within_the_time_limit() {
    let limit = Limits::default().timeout;
    let mut link = Z::file("link", b"/etc/passwd");
    link.ext_attr = 0o120777 << 16;
    let a = Z::file("a", &[7u8; 200]);
    let mut b = Z::file("b", &[7u8; 200]);
    b.lho_override = Some(40);
    let mut bomb = Z::file("zeros", &[0u8; 20]);
    bomb.claim_usize = Some(100 * 1024 * 1024);
    let mut tar_slip = Vec::new();
    tar_entry(&mut tar_slip, "../../etc/cron.d/x", b"x", b'0', "");
    tar_end(&mut tar_slip);
    let mut tar_link = Vec::new();
    tar_entry(&mut tar_link, "l", b"", b'2', "/etc/shadow");
    tar_end(&mut tar_link);
    let cases: Vec<(&str, Vec<u8>, &str, &str)> = vec![
        (
            "zip-slip",
            zip(&[Z::file("../../evil.sh", b"x")]),
            "application/zip",
            "unsafe",
        ),
        (
            "zip-abs",
            zip(&[Z::file("/etc/passwd", b"x")]),
            "application/zip",
            "unsafe",
        ),
        ("zip-symlink", zip(&[link]), "application/zip", "link"),
        ("zip-overlap", zip(&[a, b]), "application/zip", "overlap"),
        ("zip-ratio-bomb", zip(&[bomb]), "application/zip", "ratio"),
        ("tar-slip", tar_slip, "application/x-tar", "unsafe"),
        ("tar-symlink", tar_link, "application/x-tar", "link"),
    ];
    for (name, bytes, media, word) in cases {
        let (o, took) = run(name, &bytes, media);
        let r = result(&o);
        assert_eq!(r["kind"], "archive_refused", "{name}: {r}");
        assert!(
            r["reason"].as_str().unwrap().to_lowercase().contains(word),
            "{name}: {r}"
        );
        assert!(took < limit, "{name} took {took:?}");
    }
}

/// What the jail must stop, checked with landlock and, through the
/// debug-build hook, without it (as on ARCADE, whose kernel has none): the
/// seccomp allow list alone must hold.
#[cfg(target_os = "linux")]
#[test]
fn the_jail_holds_with_and_without_landlock() {
    // the no-landlock hook exists in debug builds only (the twins run release)
    let modes: &[bool] = if cfg!(debug_assertions) {
        &[false, true]
    } else {
        &[false]
    };
    for &no_landlock in modes {
        let d = TempDir::new();
        let mut w = worker();
        w.test_no_landlock = no_landlock;
        let o = w.run(blob(&d, "probe", b"x"), JAIL_PROBE);
        let Outcome::Done { result: r, jail } = &o else {
            panic!("{o:?}")
        };
        assert_eq!(jail["seccomp"], "allowlist");
        assert_eq!(jail["rlimits"], true);
        if no_landlock {
            assert_eq!(jail["landlock"], "off");
        }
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
            assert_eq!(r[k], false, "{k} (landlock off: {no_landlock}): {r}");
        }
        assert_eq!(r["stdin_fd"], 0);
        eprintln!("landlock: {}", jail["landlock"]);
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn the_worker_refuses_to_run_without_a_sandbox() {
    let d = TempDir::new();
    let o = worker().run(blob(&d, "pic", b"x"), "image/png");
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("exited with 3")),
        "{o:?}"
    );
}

/// A worker that answers but whose jail report falls short is refused.
#[test]
fn an_answer_from_an_unjailed_worker_is_refused() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    let w = fake(
        script(
            &d,
            r#"echo '{"v":1,"jail":{"rlimits":true,"landlock":"full","seccomp":"none"},"result":{"kind":"none"}}'"#,
        ),
        Limits::default(),
    );
    let o = run_fake(&w, &d);
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("policy")),
        "{o:?}"
    );
    // and a jailed one with a kind its media type cannot make
    let w = fake(
        script(
            &d,
            r#"echo '{"v":1,"jail":{"rlimits":true,"landlock":"none","seccomp":"allowlist"},"result":{"kind":"pdf","pages":1}}'"#,
        ),
        Limits::default(),
    );
    let o = run_fake(&w, &d);
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("not valid")),
        "{o:?}"
    );
}

/// A worker whose child keeps the pipe open is killed with its group, after
/// a normal exit too, and the call returns at the deadline at the latest.
#[test]
fn a_worker_that_leaves_a_child_behind_does_not_hang_the_caller() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    let w = fake(
        script(&d, "(sleep 30) & echo done"),
        Limits {
            timeout: Duration::from_secs(2),
            ..Limits::default()
        },
    );
    let t = Instant::now();
    let o = run_fake(&w, &d);
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert_eq!(o.kind(), "failed");
}

fn walk_files(p: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p).unwrap() {
        let e = e.unwrap().path();
        if e.is_dir() {
            out.extend(walk_files(&e));
        } else {
            out.push(e);
        }
    }
    out
}

/// Can a script in the temp dir run? Not where /tmp is mounted noexec (the
/// virtual-arcade twins): only then (EACCES on a noexec mount) do the
/// fake-worker tests skip, saying so; anything else fails. With
/// FLYNNOS_REQUIRE_EXEC set (CI), they never skip.
fn exec_ok(d: &TempDir) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let p = d.path().join("exec-check.sh");
    std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..100 {
        match std::process::Command::new(&p).status() {
            Ok(s) => return s.success(),
            Err(e) if e.raw_os_error() == Some(26) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) if e.raw_os_error() == Some(libc::EACCES) && noexec(d.path()) => {
                assert!(
                    std::env::var_os("FLYNNOS_REQUIRE_EXEC").is_none(),
                    "FLYNNOS_REQUIRE_EXEC is set but the temp dir is noexec"
                );
                eprintln!("skipped: the temp dir is on a noexec mount");
                return false;
            }
            Err(e) => panic!("cannot run a script in the temp dir: {e}"),
        }
    }
    panic!("the exec check script stayed busy")
}

/// Is `p` on a file system mounted noexec?
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn noexec(p: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: statvfs writes one struct into a zeroed local.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0) && (st.f_flag & libc::ST_NOEXEC) != 0
}

#[cfg(not(target_os = "linux"))]
fn noexec(_: &std::path::Path) -> bool {
    false
}

fn script(d: &TempDir, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = d.path().join(format!("fake-worker-{n}.sh"));
    // Write under a temp name, set the mode, close, then rename into place, so
    // no write handle to the final path exists when anything execs it.
    let tmp = d.path().join(format!(".fake-worker-{n}.tmp"));
    let mut f = std::fs::File::create(&tmp).unwrap();
    writeln!(f, "#!/bin/sh\n{body}").unwrap();
    f.set_permissions(std::fs::Permissions::from_mode(0o755))
        .unwrap();
    f.sync_all().unwrap();
    drop(f);
    std::fs::rename(&tmp, &p).unwrap();
    p
}

/// Run a fake worker script. Another test thread may fork while the script
/// is still open for writing here (ETXTBSY); that is a test artefact, retried.
fn run_fake(w: &Worker, d: &TempDir) -> Outcome {
    for _ in 0..100 {
        let o = w.run(blob(d, "x", b"x"), "image/png");
        match &o {
            Outcome::Failed { reason } if reason.contains("os error 26") => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => return o,
        }
    }
    panic!("the fake worker stayed busy")
}

#[test]
fn a_hung_worker_is_killed_at_the_timeout() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    let w = fake(
        script(&d, "sleep 30"),
        Limits {
            timeout: Duration::from_millis(300),
            ..Limits::default()
        },
    );
    let t = Instant::now();
    let o = run_fake(&w, &d);
    assert!(t.elapsed() < Duration::from_secs(10));
    assert!(
        matches!(&o, Outcome::Failed { reason } if reason.contains("timed out")),
        "{o:?}"
    );
}

#[test]
fn garbage_crashes_and_floods_are_failures_not_results() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    for (body, word) in [
        ("echo not json", "not valid"),
        ("echo boom >&2; exit 7", "exited with 7"),
        ("kill -9 $$", "killed"),
        ("head -c 200000 /dev/zero", "over"),
    ] {
        let w = fake(
            script(&d, body),
            Limits {
                max_output: 100_000,
                ..Limits::default()
            },
        );
        let o = run_fake(&w, &d);
        assert!(
            matches!(&o, Outcome::Failed { reason } if reason.contains(word)),
            "{body}: {o:?}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_memory_cap_stops_the_worker_cleanly() {
    let d = TempDir::new();
    let mut w = worker();
    w.limits.jail.mem_bytes = 8 * 1024 * 1024;
    let o = w.run(blob(&d, "pic", &data("photo.webp")), "image/webp");
    // either the decoder's own cap refuses it or the kernel's; never a hang
    match &o {
        Outcome::Failed { .. } => {}
        Outcome::Done { result, .. } => assert_ne!(result["kind"], "image", "{result}"),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn final_results_are_cached_failures_are_not() {
    let d = TempDir::new();
    let store = flynnos_blobs::BlobStore::open(d.path().join("store"), 1 << 20, 1 << 30).unwrap();
    let png = data("pic.png");
    let id = store.put_bytes(&png).unwrap().id;
    let cache = Cache::new(d.path().join("cache"));
    assert!(cache.get(&id, "image/png", None).is_none());
    let o = cache.get_or_run(&worker_without_pdfium(), &store, &id, "image/png");
    assert_eq!(o.kind(), "image", "{o:?}");
    assert_eq!(cache.get(&id, "image/png", None), Some(o.clone()));
    // the key holds the media type and the pdfium build
    assert!(cache.get(&id, "image/jpeg", None).is_none());
    assert!(cache.get(&id, "image/png", Some("pdfium-8193")).is_none());
    // a hit runs nothing (this worker would fail)
    let broken = fake(d.path().join("no-such-worker"), Limits::default());
    assert_eq!(cache.get_or_run(&broken, &store, &id, "image/png"), o);
    // a failure is not cached: it may work next time
    let other = store.put_bytes(b"other bytes").unwrap().id;
    assert_eq!(
        cache
            .get_or_run(&broken, &store, &other, "image/png")
            .kind(),
        "failed"
    );
    assert!(cache.get(&other, "image/png", None).is_none());
    // a stored answer whose jail report falls short is ignored
    for e in walk_files(&d.path().join("cache").join("flynnos-preview-v3")) {
        let t = std::fs::read_to_string(&e)
            .unwrap()
            .replace("\"allowlist\"", "\"none\"");
        std::fs::write(&e, t).unwrap();
    }
    assert!(cache.get(&id, "image/png", None).is_none());
    // a worker with pdfium must name its build to use the cache
    let mut w = worker();
    w.pdfium = Some(PathBuf::from("/nonexistent/libpdfium.so"));
    w.pdfium_id = None;
    assert!(matches!(
        cache.get_or_run(&w, &store, &id, "image/png"),
        Outcome::Failed { reason } if reason.contains("pdfium_id")
    ));
    // `deferred` is not cached (a later box may have pdfium)
    let pdf = store.put_bytes(b"%PDF-1.4\n").unwrap().id;
    let nopdf = worker_without_pdfium();
    assert_eq!(
        cache
            .get_or_run(&nopdf, &store, &pdf, "application/pdf")
            .kind(),
        "deferred"
    );
    assert!(cache.get(&pdf, "application/pdf", None).is_none());
    // the cache directories are private
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(d.path().join("cache").join("flynnos-preview-v3"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o700);
    }
}

#[test]
fn the_concurrency_gate_runs_one_at_a_time() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    // each fake job sleeps 0.3 s then answers garbage; two in parallel on a
    // gate of one take at least 0.6 s
    let w = fake(
        script(&d, "sleep 0.3; echo x"),
        Limits {
            max_concurrent: 1,
            ..Limits::default()
        },
    );
    let t = Instant::now();
    let hs: Vec<_> = (0..2)
        .map(|i| {
            let w = w.clone();
            let p = d.path().join(format!("in{i}"));
            std::fs::write(&p, b"x").unwrap();
            std::thread::spawn(move || w.run(std::fs::File::open(p).unwrap(), "image/png"))
        })
        .collect();
    for h in hs {
        let _ = h.join();
    }
    assert!(
        t.elapsed() >= Duration::from_millis(600),
        "{:?}",
        t.elapsed()
    );
}

/// A job that cannot get a slot before its own timeout is refused as busy,
/// so callers (get @view, resources/read) never queue without end.
#[test]
fn a_job_waits_for_a_slot_no_longer_than_its_timeout() {
    let d = TempDir::new();
    let w = fake(
        script(&d, "sleep 5"),
        Limits {
            max_concurrent: 1,
            timeout: Duration::from_millis(300),
            ..Limits::default()
        },
    );
    let t = Instant::now();
    let hs: Vec<_> = (0..4)
        .map(|i| {
            let w = w.clone();
            let p = d.path().join(format!("busy{i}"));
            std::fs::write(&p, b"x").unwrap();
            std::thread::spawn(move || w.run(std::fs::File::open(p).unwrap(), "image/png"))
        })
        .collect();
    let out: Vec<Outcome> = hs.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(
        out.iter()
            .any(|o| matches!(o, Outcome::Failed { reason } if reason == flynnos_preview::BUSY)),
        "{out:?}"
    );
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}

/// R7 (FT-390): spawning a freshly written script from many threads never lets
/// ETXTBSY reach the caller, even while another thread keeps writing files.
#[cfg(target_os = "linux")]
#[test]
fn spawning_a_fresh_script_from_many_threads_never_fails_text_busy() {
    let d = TempDir::new();
    if !exec_ok(&d) {
        return;
    }
    let w = fake(
        script(&d, "echo '{}'"),
        Limits {
            max_concurrent: 8,
            ..Limits::default()
        },
    );
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let noise = {
        let (stop, dir) = (stop.clone(), d.path().to_path_buf());
        std::thread::spawn(move || {
            let mut i = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let mut f = std::fs::File::create(dir.join(format!("noise{}", i % 8))).unwrap();
                let _ = f.write_all(b"x");
                i += 1;
            }
        })
    };
    let hs: Vec<_> = (0..4)
        .map(|t| {
            let (w, dir) = (w.clone(), d.path().to_path_buf());
            std::thread::spawn(move || {
                let mut out = Vec::new();
                for i in 0..13 {
                    let p = dir.join(format!("in{t}-{i}"));
                    std::fs::write(&p, b"x").unwrap();
                    out.push(w.run(std::fs::File::open(p).unwrap(), "image/png"));
                }
                out
            })
        })
        .collect();
    let all: Vec<Outcome> = hs.into_iter().flat_map(|h| h.join().unwrap()).collect();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    noise.join().unwrap();
    assert_eq!(all.len(), 52);
    for o in &all {
        if let Outcome::Failed { reason } = o {
            assert!(!reason.contains("os error 26"), "{reason}");
        }
    }
}

/// A one-page PDF with the text "Hello FlynnOS", xref offsets exact.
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

#[cfg(target_os = "linux")]
#[test]
fn pdf_is_deferred_without_pdfium_and_previewed_with_it() {
    let (o, _) = run("doc.pdf", &tiny_pdf(), "application/pdf");
    let r = result(&o);
    if std::env::var_os("FLYNNOS_PDFIUM_LIB").is_none() {
        assert!(
            std::env::var_os("FLYNNOS_REQUIRE_PDFIUM").is_none(),
            "FLYNNOS_REQUIRE_PDFIUM is set but FLYNNOS_PDFIUM_LIB is not"
        );
        assert_eq!(r["kind"], "deferred", "{r}");
        eprintln!("FLYNNOS_PDFIUM_LIB is not set: the pdfium half of this test did not run");
        return;
    }
    assert_eq!(r["kind"], "pdf", "{r}");
    assert_eq!(r["pages"], 1);
    assert!(r["text"].as_str().unwrap().contains("Hello FlynnOS"), "{r}");
    let png = o.thumbnail_png().expect("first-page thumbnail");
    assert!(png.starts_with(b"\x89PNG"));
    // a 200 x 100 pt page: the longer side is scaled to 256
    assert_eq!(r["width"], 256, "{r}");
    assert_eq!(r["height"], 128, "{r}");
    // a damaged PDF is refused, in the jail, without a crash
    let (o, _) = run("bad.pdf", b"%PDF-1.4\n garbage", "application/pdf");
    assert_eq!(result(&o)["kind"], "pdf_refused");
}

/// An opener for a stored blob, as the MCP server makes one.
fn opener(d: &TempDir, name: &str, bytes: &[u8]) -> impl Fn() -> std::io::Result<std::fs::File> {
    let p = d.path().join(name);
    std::fs::write(&p, bytes).unwrap();
    move || std::fs::File::open(&p)
}

/// The viewer's jobs (F-024 phase 1) through the real jailed worker: a PDF
/// page at a width with its text, every page's text, an image at a width,
/// HTML as sanitised Markdown; each final result is cached.
#[cfg(target_os = "linux")]
#[test]
fn the_viewer_renders_pages_and_text_in_the_jail() {
    use flynnos_preview::viewer::{Format, Viewer, outcome_json};
    let d = TempDir::new();
    let v = Viewer::new(Some(worker()), d.path().join("cache"));
    let id = |b: &[u8]| flynnos_blobs::BlobId::of(b);

    // an image at a width (a page of one)
    let png = data("pic.png");
    let o = v.page(&opener(&d, "i.png", &png), &id(&png), "image/png", 1, 40);
    let r = result(&o);
    assert_eq!(r["kind"], "page", "{r}");
    assert_eq!(r["pages"], 1);
    assert!(r["width"].as_u64().unwrap() <= 64, "{r}");
    assert!(o.thumbnail_png().unwrap().starts_with(b"\x89PNG"));
    // an image has no page 2
    let o = v.page(&opener(&d, "i.png", &png), &id(&png), "image/png", 2, 40);
    assert_eq!(result(&o)["kind"], "error");

    // HTML as Markdown, made in the jail
    let html = b"<h1>Pump</h1><script>alert(1)</script><p>Turn the <b>valve</b>.</p>";
    let o = v.text(
        &opener(&d, "p.html", html),
        &id(html),
        "text/plain",
        Format::Html,
    );
    let r = outcome_json(&o);
    assert_eq!(r["kind"], "text", "{r}");
    assert_eq!(r["text"], "# Pump\n\nTurn the **valve**.");

    // a PDF page, and the text of every page
    let pdf = tiny_pdf();
    let o = v.page(
        &opener(&d, "d.pdf", &pdf),
        &id(&pdf),
        "application/pdf",
        1,
        300,
    );
    let r = result(&o).clone();
    if std::env::var_os("FLYNNOS_PDFIUM_LIB").is_none() {
        assert_eq!(r["kind"], "deferred", "{r}");
        eprintln!("FLYNNOS_PDFIUM_LIB is not set: the pdfium half of this test did not run");
        return;
    }
    assert_eq!(r["kind"], "page", "{r}");
    // 300 is rounded up to 320; a 200 x 100 pt page
    assert_eq!(r["width"], 320, "{r}");
    assert_eq!(r["height"], 160, "{r}");
    assert!(r["text"].as_str().unwrap().contains("Hello FlynnOS"));
    // cached: the same answer without a worker
    let cached = Viewer::new(None, d.path().join("cache"));
    let again = cached.cache.get_job(
        &id(&pdf),
        "application/pdf",
        worker().pdfium_id.as_deref(),
        &flynnos_preview::Job::Page {
            page: 1,
            width: 320,
        },
    );
    assert_eq!(again.map(|o| result(&o).clone()), Some(r));
    let o = v.page(
        &opener(&d, "d.pdf", &pdf),
        &id(&pdf),
        "application/pdf",
        2,
        300,
    );
    // page 2 of 1: refused before any worker runs for it, and not cached
    assert_eq!(result(&o)["reason"], "page 2 of 1");
    assert!(
        v.cache
            .get_job(
                &id(&pdf),
                "application/pdf",
                worker().pdfium_id.as_deref(),
                &flynnos_preview::Job::Page {
                    page: 2,
                    width: 320
                },
            )
            .is_none()
    );
    let o = v.text(
        &opener(&d, "d.pdf", &pdf),
        &id(&pdf),
        "application/pdf",
        Format::Pdf,
    );
    let r = result(&o);
    assert_eq!(r["kind"], "pdf_text", "{r}");
    assert!(r["texts"][0].as_str().unwrap().contains("Hello FlynnOS"));
}

/// The viewer's cache keeps under its cap by dropping the least recently
/// used entries; previews are never dropped.
#[cfg(target_os = "linux")]
#[test]
fn the_view_cache_is_capped() {
    use flynnos_preview::viewer::Viewer;
    let d = TempDir::new();
    let mut v = Viewer::new(Some(worker()), d.path().join("cache"));
    v.cache.max_view_bytes = 1;
    let png = data("pic.png");
    let id = flynnos_blobs::BlobId::of(&png);
    for w in [64, 128, 192] {
        let o = v.page(&opener(&d, "i.png", &png), &id, "image/png", 1, w);
        assert_eq!(result(&o)["kind"], "page");
    }
    let n = std::fs::read_dir(d.path().join("cache").join(format!(
        "{}-v{}",
        flynnos_preview::VIEW_DERIVER,
        flynnos_preview::VIEW_DERIVER_VERSION
    )))
    .unwrap()
    .flatten()
    .map(|s| std::fs::read_dir(s.path()).unwrap().count())
    .sum::<usize>();
    assert_eq!(n, 0, "every entry over the cap was removed");
}

/// A photo marked "turn 90 degrees" is shown upright by the jailed worker's
/// image page job (FT-290): a 40x20 JPEG comes back 20 wide and 40 tall.
#[cfg(target_os = "linux")]
#[test]
fn the_worker_turns_an_exif_rotated_photo_upright() {
    use flynnos_preview::viewer::Viewer;
    let d = TempDir::new();
    let v = Viewer::new(Some(worker()), d.path().join("cache"));
    let mut raw = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 20, image::Rgb([9, 99, 9])))
        .write_to(&mut raw, image::ImageFormat::Jpeg)
        .unwrap();
    let raw = raw.into_inner();
    // big-endian TIFF with one SHORT entry: orientation 6
    let mut seg =
        b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0".to_vec();
    let mut jpg = raw[..2].to_vec();
    jpg.extend_from_slice(&[0xff, 0xe1]);
    jpg.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    jpg.append(&mut seg);
    jpg.extend_from_slice(&raw[2..]);
    let id = flynnos_blobs::BlobId::of(&jpg);
    let o = v.page(&opener(&d, "p.jpg", &jpg), &id, "image/jpeg", 1, 64);
    let r = result(&o);
    assert_eq!(r["kind"], "page", "{r}");
    assert_eq!(
        (r["width"].as_u64(), r["height"].as_u64()),
        (Some(20), Some(40)),
        "{r}"
    );
    assert_eq!(r["orig_width"], 40);
    assert!(o.thumbnail_png().unwrap().starts_with(b"\x89PNG"));
}
