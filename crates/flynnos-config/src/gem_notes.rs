//! Flynn's notes in the terminal (FT-717): the one read the manual makes of
//! the FlynnOS service, and only to show his marks.
//!
//! The pages themselves never wait for this. The reader opens them first and
//! asks here afterwards, once, for a page or for the front page.
//!
//! The door is ONE fixed read-only command, started by absolute path with the
//! arguments as a list, no shell, a cleaned environment and no typed word in
//! it:
//!
//! ```text
//! /usr/bin/sudo -n -u flynnos /usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --read-only true --allow-tools get --join
//! ```
//!
//! It is the same stdio client every agent door runs, narrowed to `get`, so it
//! can read and cannot write. `--join` makes it a client that only joins a
//! running service: it never starts one, waits a moment, and fails clearly
//! when there is none. A server older than `--join` refuses the flag, and the
//! page then shows with the one line. It is tried only where both programs are there,
//! belong to root and cannot be written by others, so on a Mac or any other
//! machine nothing is started. The person's own account must have the right to
//! run it without a password (`sudo -n` never asks and never prints); when it
//! does not, the page shows as usual and nothing is said.
//!
//! One total limit (a second) covers everything. Then the command is told to
//! stop (its input closes, then TERM, which `sudo` passes on) and given about
//! 200 ms; after that the reader goes on without it. Nothing here waits
//! without a limit. The page key goes only into the JSON
//! request, and only as the `kind/slug` of a page this program itself has.

use flynnos_mcp::gem_pages::Page;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The total time everything here may take.
pub const LIMIT: Duration = Duration::from_millis(1000);
/// How long a stopping command is given to go.
const STOP_WAIT: Duration = Duration::from_millis(200);
/// The most bytes of one answer line that are read.
const MAX_LINE: usize = 1 << 20;
/// The most notes that are shown for one page.
const MAX_NOTES: usize = 200;
/// The most favourites that are shown.
const MAX_FAVOURITES: usize = 50;

/// What a read came back with.
#[derive(Debug, PartialEq, Eq)]
pub enum Fetch<T> {
    /// The service answered.
    Got(T),
    /// Nothing to say: no door on this machine, no right to use it, or the
    /// service refused. The page shows as usual and nothing is added.
    Quiet,
    /// The door is there and there was no (usable) answer in time.
    Down,
}

/// One of Flynn's marks on a page, as the terminal shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// For example `highlighted yellow`, `underlined`, `note on these words`,
    /// `note on the whole page`.
    pub how: String,
    pub words: String,
    pub note: String,
    /// Set when the words are not in the page text.
    pub place: String,
}

/// His marks on one page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageNotes {
    pub favourite: bool,
    pub notes: Vec<Note>,
    pub left_out: u64,
}

/// Where the notes come from. The reader takes this so that tests can give it
/// notes without a service.
pub trait NotesSource {
    /// His marks on a page. Asked only once a page has been found.
    fn page(&self, page: &'static Page) -> Fetch<PageNotes>;
    /// The pages he starred, as the pages themselves (for the front page).
    fn favourites(&self) -> Fetch<Vec<&'static Page>>;
}

/// No notes at all (a list, a search, and the tests of the plain reader).
pub struct NoNotes;

impl NotesSource for NoNotes {
    fn page(&self, _: &'static Page) -> Fetch<PageNotes> {
        Fetch::Quiet
    }
    fn favourites(&self) -> Fetch<Vec<&'static Page>> {
        Fetch::Quiet
    }
}

/// The command, and the rules it is held to. [`Door::system`] is the only way
/// the program makes one; the fields are public for the tests, which point
/// them at fakes.
#[derive(Debug, Clone)]
pub struct Door {
    pub sudo: PathBuf,
    pub mcp: PathBuf,
    pub ledger: PathBuf,
    pub user: String,
    /// Run the program itself, with no sudo (already that user).
    pub direct: bool,
    /// `kill(1)`, to stop the whole group (no unsafe code here).
    pub kill: PathBuf,
    /// Programs must belong to root and not be writable by others. Always
    /// true in the real program; off only in the tests.
    pub root_only: bool,
    pub limit: Duration,
}

/// Whether `path` is a file the door may run: a real file (not a link), and
/// with `root_only`, owned by root, not writable by group or others, and so is
/// every folder above it up to `/` (none of them a link).
fn trusted(path: &Path, root_only: bool) -> bool {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !m.is_file() {
        return false;
    }
    if !root_only {
        return true;
    }
    let sound = |m: &std::fs::Metadata| m.uid() == 0 && m.mode() & 0o022 == 0;
    if !sound(&m) || !path.is_absolute() {
        return false;
    }
    path.ancestors()
        .skip(1)
        .all(|dir| std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && sound(&m)))
}

/// The user id of the account called `name`, from the passwd file.
fn uid_of(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/passwd").ok()?;
    text.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next()? == name).then(|| f.nth(1)?.parse().ok())?
    })
}

impl Door {
    /// The real door, or `None` when this machine does not have it.
    pub fn system() -> Option<Door> {
        let user = "flynnos";
        let direct = uid_of(user)
            .zip(std::fs::metadata("/proc/self").ok().map(|m| m.uid()))
            .is_some_and(|(a, b)| a == b);
        let d = Door {
            sudo: "/usr/bin/sudo".into(),
            mcp: "/usr/local/bin/flynnos-mcp".into(),
            ledger: crate::keys::DEFAULT_DATA.into(),
            user: user.into(),
            direct,
            kill: "/bin/kill".into(),
            root_only: true,
            limit: LIMIT,
        };
        d.usable().then_some(d)
    }

    /// Both programs are there and are the right kind of file.
    pub fn usable(&self) -> bool {
        trusted(&self.mcp, self.root_only) && (self.direct || trusted(&self.sudo, self.root_only))
    }

    /// The command line, as a list. Nothing in it comes from the person.
    pub fn argv(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.direct {
            v.extend(["-n", "-u", self.user.as_str()].map(String::from));
        }
        for s in [
            self.mcp.to_string_lossy().as_ref(),
            "--data",
            self.ledger.to_string_lossy().as_ref(),
            "--read-only",
            "true",
            "--allow-tools",
            "get",
            "--join",
        ] {
            v.push(s.to_owned());
        }
        v
    }

    fn program(&self) -> &Path {
        if self.direct { &self.mcp } else { &self.sudo }
    }

    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LC_ALL", "C")
            .stderr(Stdio::null())
            .process_group(0);
        c
    }

    /// Tells the command to stop and gives it a moment; never waits without
    /// a limit. Its input closes (it ends by itself then), the group gets TERM
    /// (`sudo` passes it on to what it runs, and may refuse to be killed by
    /// us), and the exit is polled for about 200 ms. After that the reader goes
    /// on, and a thread of its own collects the exit whenever it comes.
    fn stop(&self, child: Child) {
        let mut child = child;
        drop(child.stdin.take());
        if child.try_wait().is_ok_and(|s| s.is_some()) {
            return;
        }
        let _ = self.signal("TERM", child.id());
        let until = Instant::now() + STOP_WAIT;
        while Instant::now() < until {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        // still there: one more push, then leave it to its own thread
        let _ = self.signal("KILL", child.id());
        let _ = child.kill();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }

    /// `kill -SIG -- -PGID`, started and not waited for beyond a moment.
    fn signal(&self, sig: &str, pgid: u32) -> bool {
        let Ok(mut k) = Command::new(&self.kill)
            .args([&format!("-{sig}"), "--", &format!("-{pgid}")])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let until = Instant::now() + Duration::from_millis(50);
        while Instant::now() < until {
            match k.try_wait() {
                Ok(Some(st)) => return st.success(),
                Ok(None) => std::thread::sleep(Duration::from_millis(1)),
                Err(_) => return false,
            }
        }
        let _ = k.kill();
        std::thread::spawn(move || {
            let _ = k.wait();
        });
        false
    }

    /// Sends `lines` to the command and returns the answer to request 2.
    fn ask(&self, lines: &[String]) -> Fetch<Value> {
        let until = Instant::now() + self.limit;
        let mut cmd = self.command(self.program());
        let mut child = match cmd
            .args(self.argv())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => return Fetch::Quiet,
        };
        let (tx, rx) = mpsc::channel::<Got>();
        if let Some(out) = child.stdout.take() {
            std::thread::spawn(move || read_answer(out, &tx));
        }
        if let Some(mut stdin) = child.stdin.take() {
            let mut text = lines.join("\n");
            text.push('\n');
            // a pipe has room for this; a stuck command is stopped below
            if stdin
                .write_all(text.as_bytes())
                .and_then(|()| stdin.flush())
                .is_err()
            {
                child.stdin = None;
            } else {
                child.stdin = Some(stdin);
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        let got = rx.recv_timeout(left);
        // after an end of output, the exit code tells a refused `sudo -n` (1)
        // from a service that did not answer
        let code = match &got {
            Ok(Got::End { .. }) => {
                let settle = Instant::now() + Duration::from_millis(100).min(left);
                loop {
                    match child.try_wait() {
                        Ok(Some(st)) => break st.code(),
                        Ok(None) if Instant::now() < settle => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        _ => break None,
                    }
                }
            }
            _ => None,
        };
        self.stop(child);
        match got {
            Ok(Got::Answer(v)) => Fetch::Got(v),
            Ok(Got::End { output: false }) if code == Some(1) => Fetch::Quiet,
            _ => Fetch::Down,
        }
    }

    fn call(&self, args: Value) -> Fetch<Value> {
        let lines = [
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "flynnos-gem", "version": env!("CARGO_PKG_VERSION")}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "get", "arguments": args}}),
        ]
        .map(|v| v.to_string());
        match self.ask(&lines) {
            Fetch::Got(v) => {
                // a refusal by the service is no answer worth a line
                if v["result"]["isError"] == true || v.get("error").is_some() {
                    return Fetch::Quiet;
                }
                match v["result"]["structuredContent"]["items"].get(0) {
                    Some(item) => Fetch::Got(item.clone()),
                    None => Fetch::Down,
                }
            }
            Fetch::Quiet => Fetch::Quiet,
            Fetch::Down => Fetch::Down,
        }
    }
}

/// What the reading thread found.
enum Got {
    Answer(Value),
    /// The output ended (or was too big, or was not an answer).
    End {
        output: bool,
    },
}

/// Reads lines, up to [`MAX_LINE`] bytes each, until the answer to request 2.
fn read_answer(out: std::process::ChildStdout, tx: &mpsc::Sender<Got>) {
    let mut r = std::io::BufReader::new(out);
    let mut any = false;
    for _ in 0..50 {
        let mut line = Vec::new();
        loop {
            let (take, done) = match r.fill_buf() {
                Ok([]) | Err(_) => {
                    let _ = tx.send(Got::End { output: any });
                    return;
                }
                Ok(buf) => match buf.iter().position(|b| *b == b'\n') {
                    Some(i) => {
                        line.extend_from_slice(&buf[..i]);
                        (i + 1, true)
                    }
                    None => {
                        line.extend_from_slice(buf);
                        (buf.len(), false)
                    }
                },
            };
            r.consume(take);
            any = true;
            if line.len() > MAX_LINE {
                let _ = tx.send(Got::End { output: true });
                return;
            }
            if done {
                break;
            }
        }
        if let Ok(v) = serde_json::from_slice::<Value>(&line)
            && v["id"] == 2
        {
            let _ = tx.send(Got::Answer(v));
            return;
        }
    }
    let _ = tx.send(Got::End { output: any });
}

fn text(v: &Value, k: &str, cap: usize) -> String {
    v[k].as_str()
        .map(|s| s.chars().take(cap).collect())
        .unwrap_or_default()
}

/// The notes in one page's answer (`flynn_marks`).
pub fn parse_page(item: &Value) -> PageNotes {
    let m = &item["flynn_marks"];
    let notes = m["marks"]
        .as_array()
        .map(|l| {
            l.iter()
                .take(MAX_NOTES)
                .map(|e| Note {
                    how: text(e, "how", 80),
                    words: text(e, "words", 1000),
                    note: text(e, "note", 8000),
                    place: text(e, "place", 120),
                })
                .collect()
        })
        .unwrap_or_default();
    PageNotes {
        favourite: m["favourite"] == true,
        notes,
        left_out: m["left_out"].as_u64().unwrap_or(0),
    }
}

/// The pages named in the answer about favourites: only pages this program
/// has, as `kind/slug`.
pub fn parse_favourites(item: &Value) -> Vec<&'static Page> {
    let all = flynnos_mcp::gem_pages::all();
    item["fields"]["favourites"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(Value::as_str)
                .filter_map(|k| {
                    let (kind, slug) = k.split_once('/')?;
                    all.iter()
                        .find(|p| p.part_of.is_none() && p.kind == kind && p.slug == slug)
                })
                .take(MAX_FAVOURITES)
                .collect()
        })
        .unwrap_or_default()
}

impl NotesSource for Door {
    fn page(&self, page: &'static Page) -> Fetch<PageNotes> {
        // the key is this program's own page; `fields:["id"]` keeps the page
        // text out of the answer
        let id = format!("@gem/{}/{}", page.kind, page.slug);
        match self.call(json!({"ids": [id], "fields": ["id"], "max_bytes": 200_000})) {
            Fetch::Got(item) => Fetch::Got(parse_page(&item)),
            Fetch::Quiet => Fetch::Quiet,
            Fetch::Down => Fetch::Down,
        }
    }

    fn favourites(&self) -> Fetch<Vec<&'static Page>> {
        match self.call(json!({"ids": ["@gem"], "fields": ["favourites"]})) {
            Fetch::Got(item) => Fetch::Got(parse_favourites(&item)),
            Fetch::Quiet => Fetch::Quiet,
            Fetch::Down => Fetch::Down,
        }
    }
}
