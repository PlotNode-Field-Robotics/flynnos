//! ARCADE's files folder (FT-790): the one place `device_copy` puts files on
//! ARCADE, and the one place `upload {"path": ...}` may read from on ARCADE.
//!
//! The folder is [`FILES_DIR`] in the home folder of ARCADE's login (the
//! login on ARCADE's own device record). `device_copy` writes there as that
//! login; `files.py` reads from there as root, sent with every call through
//! [`crate::reach::Reach::ask`]. The service itself never reads the folder
//! (its unit hides /home), and nothing else on ARCADE can be read this way.

use serde_json::{Value, json};

/// The files folder, inside the home folder of ARCADE's login.
pub const FILES_DIR: &str = "files";
/// What runs on ARCADE.
pub const PROGRAM: &str = include_str!("files.py");
/// The largest file read this way: what fits in one answer from ARCADE,
/// with room for the line before it.
pub const MAX_BYTES: u64 = (crate::reach::ANSWER_MAX - 64 * 1024) as u64;

/// The files folder of `login`, as it usually is (for messages; `files.py`
/// asks the system for the real home folder).
pub fn root_shown(login: &str) -> String {
    if login == "root" {
        format!("/root/{FILES_DIR}")
    } else {
        format!("/home/{login}/{FILES_DIR}")
    }
}

/// The request for `files.py`: read `path` for `login`, at most `max` bytes.
pub fn request(login: &str, path: &str, max: u64) -> Vec<u8> {
    json!({"login": login, "dir": FILES_DIR, "path": path, "max": max.min(MAX_BYTES)})
        .to_string()
        .into_bytes()
}

/// What kind of no `files.py` gave (FT-804).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No such file (or folder on the way) under the files folder.
    Missing,
    /// There, but not a regular file: a folder, a FIFO, a device.
    NotFile,
    /// The file is over the limit.
    TooLarge,
    /// Anything else: outside the folder, a link, a second hard link. The
    /// answer for a path outside the folder never depends on what is there.
    Refused,
}

/// Why `files.py` read nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    pub kind: Kind,
}

/// The answer of `files.py`: the bytes, or why not. `None`: no answer that
/// could be read.
pub fn read(raw: &[u8]) -> Option<Result<Vec<u8>, Refused>> {
    let nl = raw.iter().position(|b| *b == b'\n')?;
    let head: Value = serde_json::from_slice(&raw[..nl]).ok()?;
    let body = &raw[nl + 1..];
    if head["ok"] == true {
        (head["size"].as_u64()? == body.len() as u64).then(|| Ok(body.to_vec()))
    } else {
        let kind = match head["kind"].as_str() {
            Some("missing") => Kind::Missing,
            Some("not_file") => Kind::NotFile,
            Some("big") => Kind::TooLarge,
            _ => Kind::Refused,
        };
        Some(Err(Refused {
            why: head["why"].as_str()?.to_owned(),
            kind,
        }))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[test]
    fn the_answer_is_taken_apart() {
        assert_eq!(
            read(b"{\"ok\": true, \"size\": 3}\nabc"),
            Some(Ok(b"abc".to_vec()))
        );
        for (k, want) in [
            ("big", Kind::TooLarge),
            ("missing", Kind::Missing),
            ("not_file", Kind::NotFile),
            ("refused", Kind::Refused),
            ("new-one", Kind::Refused),
        ] {
            let raw = format!("{{\"ok\": false, \"why\": \"no\", \"kind\": \"{k}\"}}\n");
            assert_eq!(
                read(raw.as_bytes()),
                Some(Err(Refused {
                    why: "no".into(),
                    kind: want
                }))
            );
        }
        // a short answer is no answer
        assert_eq!(read(b"{\"ok\": true, \"size\": 4}\nabc"), None);
        assert_eq!(read(b"nothing"), None);
        assert_eq!(root_shown("claude"), "/home/claude/files");
        assert_eq!(root_shown("root"), "/root/files");
    }

    /// Runs the program's own functions over a made-up home folder.
    fn python(test: &str) {
        let mut c = Command::new("python3")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // loaded under a name of its own, so main() does not run
        let text = format!(
            "g = {{'__name__': 'files'}}\nexec({}, g)\nglobals().update(g)\n{test}\nprint('fine')\n",
            json!(PROGRAM)
        );
        c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(
            o.stdout.ends_with(b"fine\n"),
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }

    fn fresh(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // the real path: macOS's temp folder is behind a link
        std::fs::canonicalize(&d).unwrap()
    }

    /// Synthetic files only: a files folder, a secret beside it, and every
    /// way out of the folder that a path could try.
    #[test]
    fn only_regular_files_under_the_folder_are_read() {
        let d = fresh("only");
        let root = d.join("home/files");
        std::fs::create_dir_all(root.join("DV-3")).unwrap();
        std::fs::write(root.join("DV-3/notes.md"), "# synthetic notes\n").unwrap();
        std::fs::write(d.join("secret"), "synthetic secret").unwrap();
        std::os::unix::fs::symlink(d.join("secret"), root.join("out")).unwrap();
        std::os::unix::fs::symlink(&d, root.join("up")).unwrap();
        std::fs::hard_link(d.join("secret"), root.join("hard")).unwrap();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        let r = root.display().to_string();
        python(&format!(
            r##"
import os
R = {r:?}
def ok(p, want):
    assert read_under(R, parts(R, p), 1000) == want, p
def no(p, cap=1000):
    ps = parts(R, p)
    if ps is None:
        return
    try:
        read_under(R, ps, cap)
    except No:
        return
    raise AssertionError("read: " + p)
ok(R + "/DV-3/notes.md", b"# synthetic notes\n")
for p in [R + "/../secret", R + "/DV-3/../../secret", R + "/./DV-3/notes.md",
          R + "//DV-3/notes.md", R + "/out", R + "/up/secret", R + "/hard",
          R + "/dir", R + "/DV-3", R + "/nothing", R, R + "/", "/etc/passwd",
          R + "x/DV-3/notes.md", R + "/DV-3/notes.md\0"]:
    no(p)
try:
    read_under(R, parts(R, R + "/DV-3/notes.md"), 5)
    raise AssertionError("over the cap")
except Big:
    pass
assert parts(R, R + "/a/b") == ["a", "b"]
def kind(p):
    try:
        read_under(R, parts(R, p), 1000)
    except No as e:
        return e.kind
    raise AssertionError("read: " + p)
assert kind(R + "/nothing") == "missing"
assert kind(R + "/DV-9/nothing") == "missing"
assert kind(R + "/dir") == "not_file"
assert kind(R + "/DV-3") == "not_file"
assert kind(R + "/out") == "refused"
assert kind(R + "/up/secret") == "refused"
assert kind(R + "/hard") == "refused"
"##
        ));
        let _ = std::fs::remove_dir_all(d);
    }

    /// A files folder that is itself a link is not followed (FT-804).
    #[test]
    fn a_linked_files_folder_is_refused() {
        let d = fresh("linked");
        std::fs::create_dir_all(d.join("elsewhere/DV-3")).unwrap();
        std::fs::write(d.join("elsewhere/DV-3/notes.md"), "synthetic").unwrap();
        std::fs::create_dir_all(d.join("home")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("home/files")).unwrap();
        let r = d.join("home/files").display().to_string();
        python(&format!(
            r##"
R = {r:?}
try:
    read_under(R, parts(R, R + "/DV-3/notes.md"), 1000)
    raise AssertionError("read through a linked files folder")
except No as e:
    assert e.kind == "refused" and "is a link" in str(e), e
"##
        ));
        let _ = std::fs::remove_dir_all(d);
    }

    /// The whole program, over stdin and stdout, for a login with no such
    /// name: the answer is a refusal line, never a trace.
    #[test]
    fn a_refusal_is_one_line() {
        let mut c = Command::new("python3")
            .args(["-I", "-c", PROGRAM])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(&request("no-such-login-x", "/home/x/files/a", 10))
            .unwrap();
        let o = c.wait_with_output().unwrap();
        let got = read(&o.stdout).unwrap().unwrap_err().why;
        assert!(got.contains("no login no-such-login-x"), "{got}");
    }
}
