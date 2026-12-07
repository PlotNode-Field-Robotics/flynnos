//! `flynnos-previewd`: the preview service (#223). See
//! `flynnos_preview::service`.
//!
//! ```text
//! flynnos-previewd [--socket PATH] [--worker PATH] [--pdfium LIB]
//! ```
//!
//! Under systemd it takes its socket from socket activation; otherwise it
//! binds `--socket`. `--worker` defaults to `flynnos-preview` beside this
//! program. `--pdfium` is used when the file is there (else PDFs come back
//! `deferred`). Linux only: elsewhere it exits 3.

use flynnos_preview::{Limits, Worker, service};
use std::path::PathBuf;
use std::sync::Arc;

fn die(code: i32, m: &str) -> ! {
    eprintln!("flynnos-previewd: {m}");
    std::process::exit(code)
}

fn main() {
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
    if !exe.is_file() {
        die(2, &format!("no worker at {}", exe.display()));
    }
    let mut w = Worker::new(exe, Limits::default());
    let pdfium = pdfium.filter(|p| p.is_file());
    let pdfium_id = pdfium.as_deref().and_then(service::pdfium_id_of);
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
