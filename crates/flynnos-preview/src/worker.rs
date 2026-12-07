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
    pub limits: crate::jail::Limits,
}

impl Args {
    pub fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
        let mut a = Args::default();
        while let Some(f) = it.next() {
            let mut val = || it.next().ok_or_else(|| format!("{f} needs a value"));
            match f.as_str() {
                "--media" => a.media = val()?,
                "--pdfium" => a.pdfium = Some(val()?),
                "--mem" => a.limits.mem_bytes = val()?.parse().map_err(|_| "--mem BYTES")?,
                "--cpu" => a.limits.cpu_secs = val()?.parse().map_err(|_| "--cpu SECS")?,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if a.media.is_empty() {
            return Err("--media TYPE is required".into());
        }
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
/// then tries what the jail must stop and reports each attempt. Tests use
/// it to prove the jail is in force on this kernel.
pub const JAIL_PROBE: &str = "application/x-flynnos-jail-probe";

fn probe() -> Value {
    let file = std::fs::File::open("/etc/hosts").is_ok() || std::fs::File::open("/").is_ok();
    let listdir = std::fs::read_dir("/").is_ok();
    let write = std::fs::write("flynnos-preview-probe", b"x").is_ok();
    let tcp = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], 9)),
        std::time::Duration::from_millis(200),
    );
    // refused or timed out means a socket was made; EPERM means it was not
    let socket = match &tcp {
        Ok(_) => true,
        Err(e) => e.raw_os_error() != Some(1) && e.kind() != std::io::ErrorKind::PermissionDenied,
    };
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").is_ok();
    let exec = std::process::Command::new("/bin/true").status().is_ok();
    json!({"kind": "probe", "open_file": file, "list_dir": listdir, "write_file": write,
        "tcp_socket": socket, "udp_socket": udp, "exec": exec})
}
