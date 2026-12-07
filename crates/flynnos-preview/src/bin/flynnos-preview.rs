//! `flynnos-preview`: one preview job in a jailed process (WP-8b).
//!
//! stdin is the blob (an open file), stdout one JSON answer:
//! `{"v":1,"jail":{...},"result":{"kind":...}}`. The worker binds libpdfium
//! (when asked) and then jails itself before reading the input. Exit 0 with
//! an answer, 2 on bad arguments, 3 when the jail cannot be applied.

use flynnos_preview::{WIRE_VERSION, jail, pdf, worker};
use std::io::Write;

fn main() {
    let args = match worker::Args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("flynnos-preview: {e}");
            std::process::exit(2);
        }
    };
    let blob = match stdin_file() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("flynnos-preview: stdin is not a file: {e}");
            std::process::exit(2);
        }
    };
    // everything that needs a path or the loader happens before the jail
    let (bound, pdf_err) = match (&args.pdfium, args.media == "application/pdf") {
        (Some(p), true) => match pdf::bind(p) {
            Ok(b) => (Some(b), None),
            Err(e) => (None, Some(e)),
        },
        _ => (None, None),
    };
    let applied = match jail::apply(&args.limits) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("flynnos-preview: jail: {e}");
            std::process::exit(3);
        }
    };
    let result = match pdf_err {
        Some(e) => serde_json::json!({"kind": "deferred", "reason": e}),
        None => worker::run(blob, &args.media, bound.as_ref()),
    };
    let out = serde_json::json!({"v": WIRE_VERSION, "jail": applied.to_json(), "result": result});
    let mut so = std::io::stdout().lock();
    if so
        .write_all(out.to_string().as_bytes())
        .and_then(|_| so.flush())
        .is_err()
    {
        std::process::exit(4);
    }
}

#[cfg(unix)]
fn stdin_file() -> std::io::Result<std::fs::File> {
    use std::os::fd::AsFd;
    let fd = std::io::stdin().as_fd().try_clone_to_owned()?;
    let f = std::fs::File::from(fd);
    // must be a regular, seekable file (the caller passes the blob itself)
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(f)
}

#[cfg(not(unix))]
fn stdin_file() -> std::io::Result<std::fs::File> {
    Err(std::io::Error::other(
        "the preview worker runs on Unix only",
    ))
}
