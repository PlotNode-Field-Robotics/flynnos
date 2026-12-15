//! Path uploads through the bridge (FT-485).
//!
//! The server on ARCADE cannot read the Mac's files, and sending a file as
//! base64 makes the whole file pass through the model. With
//! `--upload-root DIR`, the bridge turns each `{"path": "/abs/file"}` of an
//! app's `upload` call into `{"base64": ..., "filename": ...}` itself, so
//! the bytes go from disk straight to the connection.
//!
//! Only regular files whose real path is under a root are read, at most
//! [`MAX_INLINE`] bytes each (the server's inline limit). Without a root
//! nothing is touched: the server answers path uploads as before.

use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The server's largest inline file (`flynnos_mcp::blobs::MAX_INLINE`).
pub const MAX_INLINE: u64 = 1024 * 1024;

/// What to do with one line from the app.
#[derive(Debug, PartialEq)]
pub enum Inline {
    /// Send the line as it is.
    Pass,
    /// Send this line instead (the paths read and inlined).
    Line(String),
    /// Do not send it: answer the app with this line.
    Answer(String),
}

/// The upload roots, canonical. A root must be an absolute directory, not `/`.
pub fn roots(given: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for r in given {
        let p = Path::new(r);
        if !p.is_absolute() {
            return Err(format!("--upload-root {r} must be absolute"));
        }
        let c = std::fs::canonicalize(p).map_err(|e| format!("--upload-root {r}: {e}"))?;
        if !c.is_dir() {
            return Err(format!("--upload-root {r} is not a directory"));
        }
        if c.parent().is_none() {
            return Err("an upload root cannot be /".into());
        }
        out.push(c);
    }
    Ok(out)
}

/// One answer for any path that may not be read: it says nothing about
/// what is at the path.
const NOT_READABLE: &str =
    "that path is not a regular file under one of the bridge's --upload-root directories";

/// Read one local file for upload: (its own name, its bytes).
fn read_local(p: &str, roots: &[PathBuf]) -> Result<(String, Vec<u8>), String> {
    let path = Path::new(p);
    if !path.is_absolute() {
        return Err("path must be absolute".into());
    }
    let real = std::fs::canonicalize(path).map_err(|_| NOT_READABLE.to_owned())?;
    if !roots.iter().any(|r| real.starts_with(r)) {
        return Err(NOT_READABLE.into());
    }
    // checked before opening, so a FIFO or device never blocks the bridge
    if !std::fs::metadata(&real).is_ok_and(|m| m.is_file()) {
        return Err(NOT_READABLE.into());
    }
    let f = std::fs::File::open(&real).map_err(|_| NOT_READABLE.to_owned())?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(NOT_READABLE.into());
    }
    let mut bytes = Vec::new();
    f.take(MAX_INLINE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("the file could not be read: {e}"))?;
    if bytes.len() as u64 > MAX_INLINE {
        return Err(format!(
            "the file is over {MAX_INLINE} bytes, the most the bridge sends in one upload"
        ));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok((name, bytes))
}

/// A tool-call answer with an error, for the app.
fn refused(id: &Value, msg: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": {
        "content": [{"type": "text", "text": format!("Not applied (invalid_argument); nothing was sent to FlynnOS.\n{msg}")}],
        "structuredContent": {"error": {"code": "invalid_argument", "message": msg}},
        "isError": true}})
    .to_string()
}

/// Inline the local paths of an `upload` call, if this line is one.
pub fn inline_paths(line: &str, roots: &[PathBuf]) -> Inline {
    if roots.is_empty() || !line.contains("\"upload\"") {
        return Inline::Pass;
    }
    let Ok(mut msg) = serde_json::from_str::<Value>(line) else {
        return Inline::Pass;
    };
    if msg["method"] != "tools/call" || msg["params"]["name"] != "upload" {
        return Inline::Pass;
    }
    let id = msg["id"].clone();
    let Some(files) = msg["params"]["arguments"]["files"].as_array_mut() else {
        return Inline::Pass;
    };
    let mut changed = false;
    for (i, f) in files.iter_mut().enumerate() {
        let Some(o) = f.as_object_mut() else { continue };
        let Some(Value::String(p)) = o.get("path") else {
            continue;
        };
        if o.contains_key("base64") {
            continue;
        }
        match read_local(p, roots) {
            Ok((name, bytes)) => {
                o.remove("path");
                o.insert("base64".into(), json!(base64(&bytes)));
                o.entry("filename").or_insert(json!(name));
                changed = true;
            }
            Err(m) => return Inline::Answer(refused(&id, &format!("/files/{i}/path: {m}"))),
        }
    }
    if changed {
        Inline::Line(msg.to_string())
    } else {
        Inline::Pass
    }
}

/// Standard base64 with padding.
fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("fbridge-up-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("root")).unwrap();
        std::fs::create_dir_all(d.join("outside")).unwrap();
        Dir(d)
    }

    fn call(files: Value) -> String {
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "upload", "arguments": {"files": files, "idempotency_key": "key-up-1"}}})
        .to_string()
    }

    #[test]
    fn base64_is_standard() {
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"hi!"), "aGkh");
        assert_eq!(base64(b""), "");
    }

    #[test]
    fn a_path_under_a_root_is_sent_inline_and_nothing_else_changes() {
        let d = dir("inline");
        let f = d.0.join("root").join("report.md");
        std::fs::write(&f, b"hello").unwrap();
        let roots = roots(&[d.0.join("root").to_string_lossy().into_owned()]).unwrap();
        let Inline::Line(l) = inline_paths(&call(json!([{"path": f}])), &roots) else {
            panic!("not inlined");
        };
        let v: Value = serde_json::from_str(&l).unwrap();
        let file = &v["params"]["arguments"]["files"][0];
        assert_eq!(
            *file,
            json!({"base64": "aGVsbG8=", "filename": "report.md"})
        );
        assert_eq!(v["id"], 7);
        assert_eq!(v["params"]["arguments"]["idempotency_key"], "key-up-1");
        // base64 files, other tools and no roots pass as they are
        let b64 = call(json!([{"base64": "aGk=", "filename": "a.txt"}]));
        assert_eq!(inline_paths(&b64, &roots), Inline::Pass);
        let other = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "get", "arguments": {"ids": ["upload"]}}})
        .to_string();
        assert_eq!(inline_paths(&other, &roots), Inline::Pass);
        assert_eq!(inline_paths(&call(json!([{"path": f}])), &[]), Inline::Pass);
    }

    #[test]
    fn paths_outside_the_roots_are_answered_here_and_never_read() {
        let d = dir("outside");
        let secret = d.0.join("outside").join("secret.txt");
        std::fs::write(&secret, b"no").unwrap();
        let roots = roots(&[d.0.join("root").to_string_lossy().into_owned()]).unwrap();
        let walk =
            d.0.join("root")
                .join("..")
                .join("outside")
                .join("secret.txt");
        let mut bad = vec![secret.clone(), walk, d.0.join("root").join("gone.txt")];
        #[cfg(unix)]
        {
            let link = d.0.join("root").join("sneaky.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            bad.push(link);
            let fifo = d.0.join("root").join("pipe");
            let ok = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                bad.push(fifo);
            }
        }
        let mut answers = Vec::new();
        for p in bad {
            let Inline::Answer(a) = inline_paths(&call(json!([{"path": p}])), &roots) else {
                panic!("{p:?} was not refused");
            };
            let v: Value = serde_json::from_str(&a).unwrap();
            assert_eq!(v["id"], 7);
            assert_eq!(v["result"]["isError"], true);
            assert!(!a.contains("secret"), "{a}");
            answers.push(v["result"]["structuredContent"].clone());
        }
        assert!(answers.windows(2).all(|w| w[0] == w[1]), "{answers:?}");
        let Inline::Answer(a) = inline_paths(&call(json!([{"path": "rel.txt"}])), &roots) else {
            panic!("relative path not refused");
        };
        assert!(a.contains("absolute"), "{a}");
    }

    #[test]
    fn a_file_over_the_inline_limit_is_refused() {
        let d = dir("big");
        let f = d.0.join("root").join("big.bin");
        std::fs::write(&f, vec![0u8; MAX_INLINE as usize + 1]).unwrap();
        let roots = roots(&[d.0.join("root").to_string_lossy().into_owned()]).unwrap();
        let Inline::Answer(a) = inline_paths(&call(json!([{"path": f}])), &roots) else {
            panic!("big file not refused");
        };
        assert!(a.contains("over 1048576 bytes"), "{a}");
    }

    #[test]
    fn roots_must_be_absolute_directories_and_not_slash() {
        assert!(roots(&["rel".into()]).is_err());
        assert!(roots(&["/".into()]).is_err());
        assert!(roots(&["/no/such/dir/anywhere-x".into()]).is_err());
    }
}
