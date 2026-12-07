//! `flynnos-previewd`: the preview service (#223). See
//! `flynnos_preview::service`.
//!
//! ```text
//! flynnos-previewd [--socket PATH] [--worker PATH] [--pdfium LIB]
//! flynnos-previewd --ask SOCKET FILE MEDIA     (a client: one preview, printed)
//! ```
//!
//! Under systemd it takes its socket from socket activation; otherwise it
//! binds `--socket`. `--worker` defaults to `flynnos-preview` beside this
//! program. `--pdfium` must be a pinned, root-owned build (else the service refuses to
//! start); without one (or no file there) PDFs come back
//! `deferred`). Linux only: elsewhere it exits 3.

use flynnos_preview::{Limits, Worker, service};
use std::path::PathBuf;
use std::sync::Arc;

fn die(code: i32, m: &str) -> ! {
    eprintln!("flynnos-previewd: {m}");
    std::process::exit(code)
}

/// `--ask SOCKET FILE MEDIA`: ask a running service for one preview, the
/// way flynnosd does, and print the checked answer (the smoke test on
/// ARCADE). Exit 0 for a final answer, 1 for a failure.
fn ask(mut a: impl Iterator<Item = String>) -> ! {
    let (Some(sock), Some(file), Some(media)) = (a.next(), a.next(), a.next()) else {
        die(2, "--ask SOCKET FILE MEDIA")
    };
    let f = std::fs::File::open(&file).unwrap_or_else(|e| die(2, &format!("{file}: {e}")));
    let o = flynnos_preview::client::PreviewClient::new(sock).preview(&f, &media);
    let mut v = o.summary(false);
    if let flynnos_preview::Outcome::Done { result, jail } = &o {
        v["jail"] = jail.clone();
        if result["kind"] == "probe" {
            v["probe"] = result.clone();
        }
    }
    println!("{v}");
    std::process::exit(if o.kind() == "failed" { 1 } else { 0 })
}

fn main() {
    {
        let mut a = std::env::args().skip(1);
        if a.next().as_deref() == Some("--ask") {
            ask(a);
        }
    }
    if !cfg!(target_os = "linux") {
        die(3, "previews are made on Linux only for now");
    }
    let (mut socket, mut worker, mut pdfium) = (None, None, None);
    let mut a = std::env::args().skip(1);
    while let Some(f) = a.next() {
        let v = a
            .next()
            .unwrap_or_else(|| die(2, &format!("{f} needs a value")));
        match f.as_str() {
            "--socket" => socket = Some(PathBuf::from(v)),
            "--worker" => worker = Some(PathBuf::from(v)),
            "--pdfium" => pdfium = Some(PathBuf::from(v)),
            _ => die(2, &format!("unknown argument {f}")),
        }
    }
    let exe = worker.unwrap_or_else(|| {
        std::env::current_exe()
            .unwrap_or_else(|e| die(2, &format!("cannot find myself: {e}")))
            .with_file_name("flynnos-preview")
    });
    // absolute: workers start with / as their working directory
    let exe = std::fs::canonicalize(&exe)
        .ok()
        .filter(|p| p.is_file())
        .unwrap_or_else(|| die(2, &format!("no worker at {}", exe.display())));
    let mut w = Worker::new(exe, Limits::default());
    // a libpdfium must pass the pin and ownership checks, or the service
    // does not start (fail closed); none given: PDFs come back `deferred`
    let (pdfium, pdfium_id) = match pdfium {
        None => (None, None),
        // the unit always names the standard path; no library there is fine
        Some(p) if !p.exists() => (None, None),
        Some(p) => {
            let p = std::fs::canonicalize(&p)
                .unwrap_or_else(|e| die(2, &format!("--pdfium {}: {e}", p.display())));
            match service::check_pdfium(&p) {
                Ok(id) => (Some(p), Some(id)),
                Err(e) => die(2, &format!("--pdfium {}: {e}", p.display())),
            }
        }
    };
    w.pdfium = pdfium;
    w.pdfium_id = pdfium_id.clone();
    let l = service::listener(socket.as_deref()).unwrap_or_else(|e| die(2, &e.to_string()));
    eprintln!(
        "flynnos-previewd: serving; pdfium {}",
        pdfium_id.as_deref().unwrap_or("none")
    );
    let cfg = Arc::new(service::Config {
        worker: w,
        pdfium_id,
        max_connections: 8,
    });
    if let Err(e) = service::serve(l, cfg) {
        die(1, &e.to_string());
    }
}
