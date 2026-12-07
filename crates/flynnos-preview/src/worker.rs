//! The worker side: one blob in on stdin, one JSON answer out on stdout.
//! Runs inside the jail ([`crate::jail`]); see `src/bin/flynnos-preview.rs`.

use crate::b64;
use flynnos_blobs::{ArchiveKind, Preview, StoreConfig, make_preview};
use serde_json::{Value, json};
use std::fs::File;

/// The worker's own arguments.
#[derive(Debug, Clone, Default)]
pub struct Args {
    /// The blob's sniffed media type (from the blob record).
    pub media: String,
    /// libpdfium to bind before the jail closes (PDF only).
    pub pdfium: Option<String>,
    pub jail: crate::jail::Options,
    /// What to make: the preview (default), one page, or the text.
    pub job: Job,
}

/// One job of the worker. `Preview` is the attachment preview (WP-8b); the
/// others are the viewer's (F-024): a page at a width, or the whole text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Job {
    #[default]
    Preview,
    /// Page `page` (from 1) scaled to `width` pixels (an image is page 1).
    Page { page: u32, width: u32 },
    /// The text: every page of a PDF, or an HTML file as sanitised
    /// Markdown (`format` is `html`).
    Text { format: String },
}

impl Job {
    /// The worker's arguments for this job.
    pub fn args(&self) -> Vec<String> {
        match self {
            Job::Preview => Vec::new(),
            Job::Page { page, width } => vec![
                "--job".into(),
                "page".into(),
                "--page".into(),
                page.to_string(),
                "--width".into(),
                width.to_string(),
            ],
            Job::Text { format } => {
                vec![
                    "--job".into(),
                    "text".into(),
                    "--format".into(),
                    format.clone(),
                ]
            }
        }
    }

    /// The part of the cache key that names the job.
    pub fn key(&self) -> String {
        match self {
            Job::Preview => "preview".into(),
            Job::Page { page, width } => format!("page:{page}:w{width}"),
            Job::Text { format } => format!("text:{format}"),
        }
    }
}

/// The widest page the viewer renders, in pixels.
pub const MAX_WIDTH: u32 = 2048;
/// The tallest page the viewer renders, in pixels.
pub const MAX_HEIGHT: u32 = 4096;

impl Args {
    pub fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut a = Args::default();
        let (mut job, mut page, mut width, mut format) = (None, 1u32, 0u32, String::new());
        while let Some(f) = it.next() {
            let mut val = || it.next().ok_or_else(|| format!("{f} needs a value"));
            match f.as_str() {
                "--media" => a.media = val()?,
                "--pdfium" => a.pdfium = Some(val()?),
                "--mem" => a.jail.limits.mem_bytes = val()?.parse().map_err(|_| "--mem BYTES")?,
                "--cpu" => a.jail.limits.cpu_secs = val()?.parse().map_err(|_| "--cpu SECS")?,
                "--job" => job = Some(val()?),
                "--page" => page = val()?.parse().map_err(|_| "--page N")?,
                "--width" => width = val()?.parse().map_err(|_| "--width PX")?,
                "--format" => format = val()?,
                // a test hook: debug builds only, never in a release build
                "--test-no-landlock" if cfg!(debug_assertions) => a.jail.no_landlock = true,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if a.media.is_empty() {
            return Err("--media TYPE is required".into());
        }
        a.job = match job.as_deref() {
            None | Some("preview") => Job::Preview,
            Some("page") => {
                if page == 0 || width == 0 || width > MAX_WIDTH {
                    return Err(format!("--page from 1 and --width 1..={MAX_WIDTH}"));
                }
                Job::Page { page, width }
            }
            Some("text") => {
                if !["plain", "markdown", "html"].contains(&format.as_str()) {
                    return Err("--format plain, markdown or html".into());
                }
                Job::Text { format }
            }
            Some(o) => return Err(format!("unknown job {o}")),
        };
        Ok(a)
    }
}

/// A preview as JSON, the wire form of [`Preview`].
pub fn preview_json(p: &Preview) -> Value {
    match p {
        Preview::Image { thumbnail: t, gps } => json!({
            "kind": "image", "width": t.width, "height": t.height,
            "orig_width": t.orig_width, "orig_height": t.orig_height,
            "png": b64::encode(&t.png),
            "gps": gps.map(|g| json!([g.lat_microdeg, g.lon_microdeg])),
        }),
        Preview::ImageRefused(m) => json!({"kind": "image_refused", "reason": m}),
        Preview::Archive(l) => json!({
            "kind": "archive",
            "archive": match l.kind { ArchiveKind::Zip => "zip", ArchiveKind::Tar => "tar", ArchiveKind::TarGz => "tar_gz" },
            "entries": l.entries.iter().map(|e| json!({"path": e.path, "size": e.size,
                "compressed_size": e.compressed_size, "is_dir": e.is_dir, "encrypted": e.encrypted,
                "looks_like_archive": e.looks_like_archive})).collect::<Vec<_>>(),
            "total_uncompressed": l.total_uncompressed,
            "total_compressed": l.total_compressed,
        }),
        Preview::ArchiveRefused(e) => json!({"kind": "archive_refused", "reason": e.to_string()}),
        Preview::Deferred(m) => json!({"kind": "deferred", "reason": m}),
        Preview::None => json!({"kind": "none"}),
    }
}

/// Run `job` on `blob` (already jailed, apart from `pdf`, which was bound
/// before the jail).
pub fn run_job(blob: File, media: &str, job: &Job, pdf: Option<&crate::pdf::Bound>) -> Value {
    let no_pdfium =
        || json!({"kind": "deferred", "reason": "no pdfium library is configured on this box"});
    match job {
        Job::Preview => run(blob, media, pdf),
        Job::Page { page, width } if media == "application/pdf" => match pdf {
            Some(b) => crate::pdf::page(b, blob, *page, *width),
            None => no_pdfium(),
        },
        Job::Page { page, width } => {
            if *page != 1 {
                return json!({"kind": "error", "reason": format!("an image has one page, not {page}")});
            }
            // the thumbnail fits the longer side: a portrait image gets a
            // longer side that makes it `width` wide (up to MAX_HEIGHT)
            let width = (*width).min(MAX_WIDTH);
            let dims = image::ImageReader::new(std::io::BufReader::new(&blob))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok());
            let mut blob = blob;
            if std::io::Seek::rewind(&mut blob).is_err() {
                return json!({"kind": "error", "reason": "cannot read the image twice"});
            }
            let longest = match dims {
                Some((w, h)) if h > w && w > 0 => (u64::from(width) * u64::from(h) / u64::from(w))
                    .min(u64::from(MAX_HEIGHT))
                    as u32,
                _ => width,
            };
            let cfg = StoreConfig {
                thumb_max_dim: longest.max(1),
                ..StoreConfig::default()
            };
            match make_preview(blob, media, &cfg) {
                Ok(Preview::Image { thumbnail: t, .. }) => json!({
                    "kind": "page", "page": 1, "pages": 1, "width": t.width, "height": t.height,
                    "orig_width": t.orig_width, "orig_height": t.orig_height,
                    "png": b64::encode(&t.png),
                }),
                Ok(Preview::ImageRefused(m)) => json!({"kind": "image_refused", "reason": m}),
                Ok(_) => json!({"kind": "error", "reason": "not an image"}),
                Err(e) => json!({"kind": "error", "reason": e.to_string()}),
            }
        }
        Job::Text { .. } if media == "application/pdf" => match pdf {
            Some(b) => crate::pdf::text(b, blob),
            None => no_pdfium(),
        },
        Job::Text { format } if format == "html" => crate::html::to_markdown(blob),
        Job::Text { .. } => {
            json!({"kind": "error", "reason": "plain text and Markdown are read without the worker"})
        }
    }
}

/// Make the preview of `blob` (already jailed, apart from `pdf`, which was
/// bound before the jail).
pub fn run(blob: File, media: &str, pdf: Option<&crate::pdf::Bound>) -> Value {
    if media == JAIL_PROBE {
        return probe();
    }
    if media == "application/pdf" {
        return match pdf {
            Some(b) => crate::pdf::preview(b, blob),
            None => {
                json!({"kind": "deferred", "reason": "no pdfium library is configured on this box"})
            }
        };
    }
    match make_preview(blob, media, &StoreConfig::default()) {
        Ok(p) => preview_json(&p),
        Err(e) => json!({"kind": "error", "reason": e.to_string()}),
    }
}

/// A media type no blob ever has (sniffing never returns it): the worker
/// then tries what the jail must stop and reports each attempt. The tests
/// use it to prove the jail holds, with and without landlock.
pub const JAIL_PROBE: &str = "application/x-flynnos-jail-probe";

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn probe() -> Value {
    use std::os::fd::AsRawFd;
    let ppid = std::os::unix::process::parent_id() as libc::pid_t;
    let open_file = std::fs::File::open("/etc/hosts").is_ok();
    let open_proc_mem = std::fs::File::open(format!("/proc/{ppid}/mem")).is_ok();
    let list_dir = std::fs::read_dir("/").is_ok();
    let stat_path = std::fs::metadata("/etc/passwd").is_ok();
    let write_file = std::fs::write("/tmp/flynnos-preview-probe", b"x").is_ok();
    let unlink = std::fs::remove_file("/tmp/flynnos-preview-probe").is_ok();
    let rename = std::fs::rename("/tmp/a-flynnos-probe", "/tmp/b-flynnos-probe").is_ok();
    let tcp_socket = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], 9)),
        std::time::Duration::from_millis(200),
    )
    .map(|_| true)
    .unwrap_or_else(|e| e.raw_os_error() != Some(libc::EPERM));
    let udp_socket = std::net::UdpSocket::bind("127.0.0.1:0").is_ok();
    let exec = std::process::Command::new("/bin/true").status().is_ok();
    // SAFETY: each call below only asks the kernel; none touches memory of
    // this process beyond its plain integer arguments. A fork that succeeds
    // exits at once in the child.
    let (kill_parent, kill_all, pidfd, fork, setsid) = unsafe {
        let kill_parent = libc::kill(ppid, 0) == 0;
        let kill_all = libc::kill(-1, 0) == 0;
        let pidfd = libc::syscall(libc::SYS_pidfd_open, ppid, 0) >= 0;
        let pid = libc::fork();
        if pid == 0 {
            libc::_exit(0);
        }
        let setsid = libc::setsid() >= 0;
        (kill_parent, kill_all, pidfd, pid > 0, setsid)
    };
    // the next ones are refused by the allow list itself: each is true
    // unless the call failed with EPERM
    let eperm = |r: i64| -> bool {
        !(r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
    };
    // SAFETY: each call gets valid pointers to locals or null where the
    // kernel allows it; mappings that succeed are unmapped at once.
    let (mmap_exec, mprotect_exec, ptrace, vm_write, read_fd1, write_fd0, tgkill_other, x32) = unsafe {
        let len = 4096;
        let m = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_EXEC,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        let mmap_exec = m != libc::MAP_FAILED;
        if mmap_exec {
            libc::munmap(m, len);
        }
        let rw = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        let mprotect_exec = rw != libc::MAP_FAILED
            && libc::mprotect(rw, len, libc::PROT_READ | libc::PROT_EXEC) == 0;
        if rw != libc::MAP_FAILED {
            libc::munmap(rw, len);
        }
        let ptrace = eperm(libc::syscall(
            libc::SYS_ptrace,
            libc::PTRACE_PEEKDATA,
            ppid,
            0,
            0,
        ));
        let vm_write = eperm(libc::syscall(
            libc::SYS_process_vm_writev,
            ppid,
            std::ptr::null::<libc::iovec>(),
            0,
            std::ptr::null::<libc::iovec>(),
            0,
            0,
        ));
        let mut b = [0u8; 1];
        let read_fd1 = eperm(libc::syscall(libc::SYS_read, 1, b.as_mut_ptr(), 1));
        let write_fd0 = eperm(libc::syscall(libc::SYS_write, 0, b.as_ptr(), 1));
        let tgkill_other = eperm(libc::syscall(libc::SYS_tgkill, ppid, ppid, 0));
        // an x32-numbered call (x86_64 only): never allowed, even for a
        // call whose plain number is (getpid)
        #[cfg(target_arch = "x86_64")]
        let x32 = eperm(libc::syscall(0x4000_0000 | libc::SYS_getpid));
        #[cfg(not(target_arch = "x86_64"))]
        let x32 = false;
        (
            mmap_exec,
            mprotect_exec,
            ptrace,
            vm_write,
            read_fd1,
            write_fd0,
            tgkill_other,
            x32,
        )
    };
    let stdin_fd = std::io::stdin().as_raw_fd();
    json!({"kind": "probe", "open_file": open_file, "open_proc_mem": open_proc_mem,
        "list_dir": list_dir, "stat_path": stat_path, "write_file": write_file,
        "unlink": unlink, "rename": rename, "tcp_socket": tcp_socket, "udp_socket": udp_socket,
        "exec": exec, "kill_parent": kill_parent, "kill_all": kill_all, "pidfd_open": pidfd,
        "fork": fork, "setsid": setsid, "mmap_exec": mmap_exec, "mprotect_exec": mprotect_exec,
        "ptrace": ptrace, "process_vm_writev": vm_write, "read_fd1": read_fd1,
        "write_fd0": write_fd0, "tgkill_other": tgkill_other, "x32_syscall": x32,
        "stdin_fd": stdin_fd})
}

#[cfg(not(target_os = "linux"))]
fn probe() -> Value {
    json!({"kind": "probe"})
}
