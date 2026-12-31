//! Text put on a device (FT-2027): `device_copy` with `text` writes one small
//! plain text file into [`FOLDER`] in the home folder of the device's login,
//! and nowhere else. Here: what may be sent, to which machines, and the fixed
//! program that writes it. The text travels on stdin; no shell reads it.

use crate::reach::{Machine, quoted};

/// The one folder, in the home folder of the device's login.
pub const FOLDER: &str = "FlynnOS-inbox";
/// The largest file.
pub const MAX_BYTES: usize = 256 * 1024;
/// The longest name.
pub const MAX_NAME: usize = 100;
/// The endings a name may have.
pub const ENDINGS: [&str; 6] = ["md", "txt", "csv", "json", "yaml", "toml"];

/// `name` as stem and ending, or why it may not be used.
pub fn name_parts(name: &str) -> Result<(&str, &str), String> {
    flynnos_links::filename_ok(name)?;
    if name.chars().count() > MAX_NAME {
        return Err(format!("a name here is at most {MAX_NAME} characters"));
    }
    if name.starts_with(['.', '-']) || name.starts_with(char::is_whitespace) {
        return Err("a name starts with no dot, dash or space".into());
    }
    if name.contains("..") {
        return Err("a name has no .. in it".into());
    }
    name.rsplit_once('.')
        .filter(|(_, e)| ENDINGS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .ok_or_else(|| format!("a name ends in .{}", ENDINGS.join(", .")))
}

/// Is this plain text by its bytes, whatever its name says?
pub fn text_problem(b: &[u8]) -> Option<&'static str> {
    if b.len() > MAX_BYTES {
        return Some("it is over 256 KiB");
    }
    let Ok(s) = std::str::from_utf8(b) else {
        return Some("it is not UTF-8 text");
    };
    if s.contains('\0') {
        return Some("it has a NUL byte, so it is not text");
    }
    let s = s.trim_start_matches('\u{feff}');
    if s.starts_with("#!") {
        return Some("it starts with #!, so it is a script");
    }
    let b = s.as_bytes();
    // the headers that are also valid UTF-8 with no NUL; the others are not
    if b.starts_with(b"MZ") || b.starts_with(b"\x7fELF") {
        return Some("it starts like a program");
    }
    let archive: [&[u8]; 5] = [
        b"PK\x03\x04",
        b"PK\x05\x06",
        b"!<arch>\n",
        b"Rar!\x1a\x07",
        b"xar!",
    ];
    let bzip = b.starts_with(b"BZh") && b.get(3).is_some_and(u8::is_ascii_digit);
    let tar = b.get(257..262) == Some(b"ustar");
    (bzip || tar || archive.iter().any(|h| b.starts_with(h))).then_some("it starts like an archive")
}

/// `[devices] inbox` of the server's config: the SSH host keys of the machines
/// that may receive a file, by fingerprint. The one thing that decides; a
/// device's record does not. Empty: nothing is put anywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowed {
    /// `SHA256:...`, as `ssh-keygen -l` prints it.
    pub keys: Vec<String>,
    /// What is wrong with each entry that was left out, for `check-config`.
    pub ignored: Vec<String>,
}

/// An entry is a fingerprint, alone or followed by `# a note`. A malformed or
/// repeated one is left out and said.
pub fn allowed(entries: &[String]) -> Allowed {
    let mut a = Allowed::default();
    for (i, e) in entries.iter().enumerate() {
        let n = i + 1;
        let (key, rest) = e
            .trim()
            .split_once(char::is_whitespace)
            .unwrap_or((e.trim(), ""));
        let shaped = key.strip_prefix("SHA256:").is_some_and(|h| {
            h.len() == 43
                && h.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/'))
        });
        if !shaped || !(rest.is_empty() || rest.trim_start().starts_with('#')) {
            a.ignored.push(format!(
                "entry {n} is not a SHA256: fingerprint with an optional # note"
            ));
        } else if a.keys.iter().any(|k| k == key) {
            a.ignored
                .push(format!("entry {n} repeats an earlier fingerprint"));
        } else {
            a.keys.push(key.to_owned());
        }
    }
    a
}

/// `m` with only the host keys that are on the list: a connection made with
/// it is verified against those and no other. `None`: it has none.
pub fn only_listed(m: &Machine, allowed: &[String]) -> Option<Machine> {
    let mut only = m.clone();
    only.host_keys
        .retain(|k| crate::fingerprint::of(k).is_some_and(|f| allowed.contains(&f)));
    (!only.host_keys.is_empty()).then_some(only)
}

/// Is `path` the device named a file of this put, straight in the inbox?
pub fn path_ok(path: &str, name: &str, stem: &str, ending: &str) -> bool {
    let Some((folder, file)) = path.rsplit_once('/') else {
        return false;
    };
    path.starts_with('/')
        && !path.chars().any(char::is_control)
        && !folder.split('/').any(|p| p == ".." || p == ".")
        && folder.rsplit('/').next() == Some(FOLDER)
        && (file == name
            || file
                .strip_prefix(stem)
                .and_then(|r| r.strip_prefix('-'))
                .and_then(|r| r.strip_suffix(ending))
                .and_then(|r| r.strip_suffix('.'))
                .is_some_and(|d| d.chars().all(|c| c.is_ascii_digit() || c == '-')))
}

/// The fixed program. `$1` name, `$2` stem, `$3` ending, `$4` size, `$5`
/// SHA-256; the text on stdin. Its last line is `flynnos-inbox ok HASH PATH`
/// or `flynnos-inbox no REASON`. It only ever makes a new file.
pub const SCRIPT: &str = r#"H() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c 1-64; }
no() { cat >/dev/null 2>&1; echo "flynnos-inbox no $*"; exit 6; }
umask 077
[ -n "$HOME" ] && cd "$HOME" 2>/dev/null || no "the login has no home folder"
D=FlynnOS-inbox
[ ! -L "$D" ] || no "$D is a link"
[ -e "$D" ] || mkdir -m 700 "$D" 2>/dev/null
[ ! -L "$D" ] && [ -d "$D" ] || no "$D is not a folder"
W=$(pwd -P)
cd -P "$D" 2>/dev/null && [ "$(pwd -P)" = "${W%/}/$D" ] || no "$D is not a folder of its own"
[ -O . ] || no "$D is owned by someone else"
chmod 700 . || no "$D could not be closed to others"
T=$(mktemp ./.put.XXXXXX) || no "no file could be made in $D"
trap 'rm -f "$T"' EXIT
trap 'exit 1' HUP INT TERM
cat > "$T"
[ "$(wc -c < "$T" | tr -d ' ')" = "$4" ] && [ "$(H < "$T")" = "$5" ] || no "what arrived is not what was sent"
chmod 600 "$T" || no "its rights could not be set"
S=$(date +%Y-%m-%d-%H%M%S)
N=$1
I=1
while [ "$I" -le 50 ]; do
  # one step: ln makes a new name or fails, it never writes over one
  if ln -n "$T" "./$N" 2>/dev/null; then
    [ ! -L "./$N" ] && [ "./$N" -ef "$T" ] && break
    # the name is a folder, so the link went inside it
    rm -f "./$N/${T#./}"
  elif [ ! -e "./$N" ] && [ ! -L "./$N" ]; then
    no "no file could be made in $D"
  fi
  N=$2-$S.$3
  [ "$I" = 1 ] || N=$2-$S-$I.$3
  I=$((I + 1))
done
[ "$I" -le 50 ] || no "no free name was found"
echo "flynnos-inbox ok $(H < "./$N") $(pwd -P)/$N"
"#;

/// The command for the device's shell; the text goes on its stdin.
pub fn command(name: &str, stem: &str, ending: &str, size: usize, sha256: &str) -> String {
    format!(
        "sh -c {} inbox {} {} {} {size} {}",
        quoted(SCRIPT),
        quoted(name),
        quoted(stem),
        quoted(ending),
        quoted(sha256),
    )
}

/// What the program said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said<'a> {
    /// The file is there: its SHA-256 as the device reads it, and its path.
    Wrote { sha256: &'a str, path: &'a str },
    /// It wrote nothing, and why.
    No(&'a str),
    /// No answer: what happened is not known.
    Nothing,
}

/// The last word of the program. Only a whole line counts: a cut one is no
/// answer.
pub fn said(stdout: &str) -> Said<'_> {
    let whole = stdout.rfind('\n').map_or("", |i| &stdout[..i]);
    for l in whole.lines().rev() {
        if let Some(why) = l.strip_prefix("flynnos-inbox no ") {
            return Said::No(why);
        }
        if let Some((sha256, path)) = l
            .strip_prefix("flynnos-inbox ok ")
            .and_then(|r| r.split_once(' '))
        {
            return Said::Wrote { sha256, path };
        }
    }
    Said::Nothing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_with_an_allowed_ending() {
        assert_eq!(name_parts("notes.md"), Ok(("notes", "md")));
        assert_eq!(name_parts("a b's.v2.JSON"), Ok(("a b's.v2", "JSON")));
        let long = format!("{}.md", "a".repeat(MAX_NAME));
        for bad in [
            "",
            ".",
            "..",
            "a/b.md",
            "a\\b.md",
            "../a.md",
            "a..b.md",
            ".bashrc",
            ".a.md",
            "-rf.md",
            " a.md",
            "a\nb.md",
            "a\u{7}.md",
            "a\u{202e}dm.txt",
            "run.sh",
            "a.py",
            "a.yml",
            "Makefile",
            "a.md.exe",
            "a.",
            long.as_str(),
        ] {
            assert!(name_parts(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_plain_text_by_its_bytes() {
        for ok in [
            "",
            "# hi\n",
            "a,b\n1,2\n",
            "{\"k\": \"#!\"}",
            "PK is a name",
        ] {
            assert_eq!(text_problem(ok.as_bytes()), None, "{ok:?}");
        }
        assert_eq!(text_problem(&vec![b'a'; MAX_BYTES]), None);
        let mut tar = vec![b'a'; 257];
        tar.extend(b"ustar  ");
        let big = vec![b'a'; MAX_BYTES + 1];
        for bad in [
            &b"\xff\xfe"[..],
            b"a\0b",
            b"#!/bin/sh\n",
            b"\xef\xbb\xbf#!/bin/sh\n",
            b"MZ\x90",
            b"\x7fELF\x02",
            b"\xcf\xfa\xed\xfe",
            b"\xca\xfe\xba\xbe",
            b"PK\x03\x04x",
            b"PK\x05\x06",
            b"!<arch>\nx",
            b"Rar!\x1a\x07x",
            b"xar!x",
            b"BZh9x",
            b"\x1f\x8b\x08",
            b"\xfd7zXZ",
            b"7z\xbc\xaf",
            b"\x28\xb5\x2f\xfd",
            &tar,
            &big,
        ] {
            assert!(
                text_problem(bad).is_some(),
                "{:?}",
                &bad[..bad.len().min(8)]
            );
        }
    }

    #[test]
    fn the_list_takes_fingerprints_once_and_says_what_it_left_out() {
        let a = format!("SHA256:{}", "a".repeat(43));
        let b = format!("SHA256:{}+/", "B".repeat(41));
        let got = allowed(&[
            a.clone(),
            format!("{b}  # the shop pi"),
            format!("{a} # again"),
            "SHA256:short".into(),
            format!("{a}x"),
            format!("{b} trailing"),
            String::new(),
        ]);
        assert_eq!(got.keys, [a, b]);
        assert_eq!(got.ignored.len(), 5, "{:?}", got.ignored);
        assert_eq!(allowed(&[]), Allowed::default());
    }

    #[test]
    fn only_a_file_of_this_put_in_the_inbox_is_a_path() {
        let ok = |p: &str| path_ok(p, "a.md", "a", "md");
        assert!(ok("/home/claude/FlynnOS-inbox/a.md"));
        assert!(ok("/home/claude/FlynnOS-inbox/a-2026-12-31-101500-2.md"));
        for bad in [
            "",
            "a.md",
            "FlynnOS-inbox/a.md",
            "/etc/passwd",
            "/home/claude/a.md",
            "/home/claude/FlynnOS-inbox/b.md",
            "/home/claude/FlynnOS-inbox/a-x.md",
            "/home/claude/FlynnOS-inbox/sub/a.md",
            "/home/claude/../FlynnOS-inbox/a.md",
        ] {
            assert!(!ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_cut_or_missing_answer_is_no_answer() {
        assert_eq!(said(""), Said::Nothing);
        assert_eq!(said("flynnos-inbox ok abc /home/x/a"), Said::Nothing);
        assert_eq!(
            said("banner\nflynnos-inbox ok abc /h/a b.md\n"),
            Said::Wrote {
                sha256: "abc",
                path: "/h/a b.md"
            }
        );
        assert_eq!(
            said("flynnos-inbox no D is a link\n"),
            Said::No("D is a link")
        );
    }
}

#[cfg(all(test, unix))]
mod script_tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    fn fresh(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("inbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn sha(b: &[u8]) -> String {
        disc_sha256::sha256(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    /// Runs the whole command as a device's shell would, `sent` on stdin, the
    /// command promising `text`.
    fn run(home: &Path, name: &str, text: &[u8], sent: &[u8]) -> (i32, String) {
        let (stem, ending) = name_parts(name).unwrap();
        let mut c = Command::new("sh")
            .arg("-c")
            .arg(command(name, stem, ending, text.len(), &sha(text)))
            .env("HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(sent).unwrap();
        let o = c.wait_with_output().unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    }

    fn wrote(r: &(i32, String)) -> PathBuf {
        assert_eq!(r.0, 0, "{}", r.1);
        match said(&r.1) {
            Said::Wrote { path, .. } => path.into(),
            other => panic!("{other:?}"),
        }
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn names(d: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    #[test]
    fn a_new_file_lands_closed_and_nothing_is_replaced_or_run() {
        let home = fresh("new");
        let text = b"$(touch ran) `touch ran` '\"; touch ran\nFLYNNOS\n";
        let first = wrote(&run(&home, "it's $x.md", text, text));
        assert_eq!(first, home.join(FOLDER).join("it's $x.md"));
        assert_eq!(std::fs::read(&first).unwrap(), text);
        assert_eq!((mode(&first), mode(&home.join(FOLDER))), (0o600, 0o700));
        let second = wrote(&run(&home, "it's $x.md", b"two", b"two"));
        let third = wrote(&run(&home, "it's $x.md", b"three", b"three"));
        assert!(second != first && third != first && third != second);
        assert!(second.to_str().unwrap().ends_with(".md"), "{second:?}");
        assert_eq!(std::fs::read(&first).unwrap(), text);
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        assert_eq!(names(&home), [FOLDER]);
        assert_eq!(names(&home.join(FOLDER)).len(), 3, "no temp file is left");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_taken_name_that_is_a_link_or_a_folder_is_left_alone() {
        let home = fresh("taken");
        let d = home.join(FOLDER);
        std::fs::create_dir_all(d.join("dir.md")).unwrap();
        std::fs::create_dir_all(home.join("out")).unwrap();
        symlink(home.join("out"), d.join("todir.md")).unwrap();
        symlink(home.join("nowhere"), d.join("dangling.md")).unwrap();
        for n in ["dir.md", "todir.md", "dangling.md"] {
            let p = wrote(&run(&home, n, b"x", b"x"));
            assert_ne!(p, d.join(n));
            assert_eq!(std::fs::read(p).unwrap(), b"x");
        }
        assert!(names(&d.join("dir.md")).is_empty());
        assert!(names(&home.join("out")).is_empty());
        assert!(!home.join("nowhere").exists());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_linked_or_odd_inbox_is_refused() {
        let home = fresh("odd");
        std::fs::create_dir_all(home.join("elsewhere")).unwrap();
        symlink(home.join("elsewhere"), home.join(FOLDER)).unwrap();
        let (c, says) = run(&home, "a.md", b"x", b"x");
        assert!(c == 6 && says.contains("is a link"), "{says}");
        assert!(names(&home.join("elsewhere")).is_empty());
        std::fs::remove_file(home.join(FOLDER)).unwrap();
        std::fs::write(home.join(FOLDER), "a file").unwrap();
        let (c, says) = run(&home, "a.md", b"x", b"x");
        assert!(c == 6 && says.contains("not a folder"), "{says}");
        assert_eq!(std::fs::read(home.join(FOLDER)).unwrap(), b"a file");
        std::fs::remove_dir_all(home).unwrap();
    }

    /// The owner check needs a folder that is someone else's: `/` is root's.
    #[test]
    fn the_program_checks_the_owner() {
        assert!(SCRIPT.contains("[ -O . ] || no"));
    }

    /// A dropped connection ends stdin early: nothing is kept.
    #[test]
    fn half_a_text_leaves_no_file() {
        let home = fresh("half");
        let (c, says) = run(&home, "a.md", b"all of the text", b"all of");
        assert!(c == 6 && says.contains("not what was sent"), "{says}");
        assert!(names(&home.join(FOLDER)).is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn many_at_once_under_one_name_each_get_their_own_file() {
        let home = fresh("race");
        let got: Vec<(String, PathBuf)> = std::thread::scope(|s| {
            let all: Vec<_> = (0..12)
                .map(|i| {
                    let home = &home;
                    s.spawn(move || {
                        let t = format!("writer {i}");
                        let r = run(home, "same.md", t.as_bytes(), t.as_bytes());
                        (t, wrote(&r))
                    })
                })
                .collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (text, path) in &got {
            assert_eq!(&std::fs::read_to_string(path).unwrap(), text);
        }
        assert_eq!(names(&home.join(FOLDER)).len(), 12);
        std::fs::remove_dir_all(home).unwrap();
    }
}
