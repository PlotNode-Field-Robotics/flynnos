//! `flynnos bridge doctor`: is each Claude app's FlynnOS door set up right?
//!
//! Orientation Stage 6 (FT-189). It reads the FlynnOS entry of every Claude
//! client on this Mac (the two desktop apps, Claude Code), and checks what
//! breaks the SSH bridge in practice:
//!
//! - the command is `ssh` with `BatchMode=yes` and `IdentitiesOnly=yes` (a
//!   prompt hangs the app), and a keep-alive (a sleeping Mac is noticed);
//! - the key file exists, is a regular file, and nobody else can read it;
//! - its `.pub` sits beside it, and its fingerprint is printed (for
//!   `[sextant.ssh_keys]` on ARCADE);
//! - the target user is `flynnos` (a wrong Unix user gave the 12-06
//!   "Connection closed");
//! - the host key is already known (else the first start hangs or fails);
//! - no two apps share one key (one key per surface).
//!
//! Where it runs as the service user (on ARCADE) it also reads that user's
//! `authorized_keys`: a narrow door (a forced command with `--allow-tools`
//! or `--shortcut`)
//! whose options lack `restrict` is a warning, since without `restrict` the
//! key could forward to the ledger socket and leave its list out.
//!
//! `crate::keys` adds the key limits to that read (FT-191): a managed line
//! without `from=`, with a `from=` outside `[ssh] allowed_from`, or a worker
//! key past or near its end date is a warning.
//!
//! `--live` also starts each entry's exact command and does the MCP
//! handshake, and says in plain words why it failed when it does.
//!
//! The doctor never prints a key, only paths and public fingerprints.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The service user the forced command runs as.
pub const SERVICE_USER: &str = "flynnos";
/// How long a live probe waits for the server's answer.
const LIVE_TIMEOUT: Duration = Duration::from_secs(20);

/// One Claude client's FlynnOS entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Which app: `desktop (Claude)`, `code`, …
    pub surface: String,
    pub command: String,
    pub args: Vec<String>,
}

/// How bad one finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub surface: String,
    pub check: &'static str,
    pub detail: String,
}

/// The FlynnOS entries in one Claude config file's JSON: `mcpServers.flynnos`
/// at the top, and (Claude Code) in each project's `mcpServers`.
pub fn entries_in(surface: &str, json: &Value) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut take = |label: String, servers: &Value| {
        if let Some(v) = servers.get("flynnos")
            && let Some(cmd) = v.get("command").and_then(Value::as_str)
        {
            let args: Vec<String> = v
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            // the same line twice in one file (top level and a project) is
            // one app, not two sharing a key
            if !out
                .iter()
                .any(|e: &Entry| e.command == cmd && e.args == args)
            {
                out.push(Entry {
                    surface: label,
                    command: cmd.to_string(),
                    args,
                });
            }
        }
    };
    if let Some(s) = json.get("mcpServers") {
        take(surface.to_string(), s);
    }
    if let Some(p) = json.get("projects").and_then(Value::as_object) {
        for (dir, v) in p {
            if let Some(s) = v.get("mcpServers") {
                take(format!("{surface} ({dir})"), s);
            }
        }
    }
    out
}

/// The command an entry really runs: `flynnos-bridge [--] ssh …` is looked
/// through to its ssh line. Returns (command, args, wrapped).
pub fn unwrap_bridge(e: &Entry) -> (String, Vec<String>, bool) {
    let is_bridge = Path::new(&e.command)
        .file_name()
        .is_some_and(|n| n == "flynnos-bridge");
    if !is_bridge {
        return (e.command.clone(), e.args.clone(), false);
    }
    // the ssh line starts after `--`, or at the first non-flag argument
    let rest = match e.args.iter().position(|a| a == "--") {
        Some(i) => &e.args[i + 1..],
        None => {
            let i = e
                .args
                .iter()
                .position(|a| !a.starts_with('-'))
                .unwrap_or(e.args.len());
            &e.args[i..]
        }
    };
    match rest.split_first() {
        Some((cmd, args)) => (cmd.clone(), args.to_vec(), true),
        None => (String::new(), Vec::new(), true),
    }
}

/// What an ssh command line says, as far as the doctor cares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshLine {
    /// The last `-i` (kept for callers that want one).
    pub key: Option<String>,
    /// Every key ssh may offer: each `-i`, then each `-o IdentityFile`.
    pub keys: Vec<String>,
    /// `-l USER`.
    pub login: Option<String>,
    /// `-p PORT`.
    pub port: Option<String>,
    pub options: Vec<(String, String)>,
    /// `user@host` (or a bare host).
    pub target: Option<String>,
}

/// Read an ssh argument list: `-i FILE`, `-o K=V` (or `-oK=V`), the first
/// operand as the target. Flags that take a value are skipped with it.
pub fn parse_ssh(args: &[String]) -> SshLine {
    const WITH_VALUE: &[&str] = &[
        "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-J", "-L", "-m", "-O", "-Q", "-R", "-S", "-W",
        "-w", "-B",
    ];
    let mut s = SshLine::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-i" {
            if let Some(k) = it.next() {
                s.key = Some(k.clone());
                s.keys.push(k.clone());
            }
        } else if let Some(k) = a.strip_prefix("-i").filter(|k| !k.is_empty()) {
            s.key = Some(k.to_string());
            s.keys.push(k.to_string());
        } else if a == "-l" {
            let v = it.next().cloned();
            s.login = s.login.take().or(v);
        } else if let Some(u) = a.strip_prefix("-l").filter(|u| !u.is_empty()) {
            s.login = s.login.take().or_else(|| Some(u.to_string()));
        } else if a == "-p" {
            let v = it.next().cloned();
            s.port = s.port.take().or(v);
        } else if let Some(n) = a.strip_prefix("-p").filter(|n| !n.is_empty()) {
            s.port = s.port.take().or_else(|| Some(n.to_string()));
        } else if a == "-o" {
            if let Some(o) = it.next() {
                push_opt(&mut s, o);
            }
        } else if let Some(o) = a.strip_prefix("-o").filter(|o| !o.is_empty()) {
            push_opt(&mut s, o);
        } else if WITH_VALUE.contains(&a.as_str()) {
            let _ = it.next();
        } else if a.starts_with('-') {
            // a bare flag such as -T
        } else if s.target.is_none() {
            s.target = Some(a.clone());
        } else {
            // a remote command after the target: the forced command wins anyway
            break;
        }
    }
    let extra: Vec<String> = s
        .options
        .iter()
        .filter(|(k, _)| k == "identityfile")
        .map(|(_, v)| v.clone())
        .collect();
    for k in extra {
        if !s.keys.contains(&k) {
            s.keys.push(k);
        }
    }
    s
}

fn push_opt(s: &mut SshLine, o: &str) {
    let (k, v) = o
        .split_once('=')
        .or_else(|| o.split_once(' '))
        .unwrap_or((o, ""));
    let v = v.trim();
    let v = v
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(v);
    s.options
        .push((k.trim().to_ascii_lowercase(), v.to_string()));
}

/// An ssh yes/no option value that means yes.
fn yes(v: &str) -> bool {
    v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true")
}

impl SshLine {
    fn opt(&self, k: &str) -> Option<&str> {
        self.options
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }

    /// `(user, host)`: the target's `user@` first, then `-l`, then
    /// `-o User=`, as ssh decides.
    pub fn user_host(&self) -> (Option<String>, Option<String>) {
        let fallback = || {
            self.login
                .clone()
                .or_else(|| self.opt("user").map(str::to_string))
        };
        let Some(t) = &self.target else {
            return (fallback(), None);
        };
        match t.rsplit_once('@') {
            Some((u, h)) => (Some(u.to_string()), Some(h.to_string())),
            None => (fallback(), Some(t.clone())),
        }
    }

    /// The name known_hosts files it under: `host`, or `[host]:port` off 22.
    pub fn known_hosts_name(&self, host: &str) -> String {
        let host = self.opt("hostkeyalias").unwrap_or(host);
        match self.port.as_deref().or_else(|| self.opt("port")) {
            Some(p) if p != "22" => format!("[{host}]:{p}"),
            _ => host.to_string(),
        }
    }
}

/// What the doctor needs from the machine; tests give a fake.
pub trait Probe {
    /// `(is a regular file, mode bits)`, or `None` when it does not exist.
    fn file(&self, p: &Path) -> Option<(bool, u32)>;
    fn read(&self, p: &Path) -> Option<String>;
    /// Whether `name` (`host` or `[host]:port`) is in the known hosts
    /// (`file` when ssh is told to use another one).
    fn host_known(&self, name: &str, file: Option<&str>) -> bool;
    /// The home directory, for `~/` in key paths.
    fn home(&self) -> Option<PathBuf>;
}

/// A key path as ssh reads it: `~/` is the home directory.
fn expand(key: &str, home: Option<&Path>) -> PathBuf {
    match (key.strip_prefix("~/"), home) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(key),
    }
}

/// The SHA256 fingerprint of a `.pub` file's text (`type base64 [comment]`).
pub fn pub_fingerprint(text: &str) -> Option<String> {
    let blob = text.split_ascii_whitespace().nth(1)?;
    flynnos_mcp::keyid::fingerprint_of_blob(blob)
}

/// Check every entry without connecting.
pub fn check(entries: &[Entry], p: &dyn Probe) -> Vec<Finding> {
    let mut f = Vec::new();
    let mut seen_keys: Vec<(String, String)> = Vec::new();
    if entries.is_empty() {
        f.push(Finding {
            level: Level::Fail,
            surface: "-".into(),
            check: "entries",
            detail: "no Claude app on this Mac has a flynnos server entry".into(),
        });
    }
    for e in entries {
        let mut add = |level, check, detail: String| {
            f.push(Finding {
                level,
                surface: e.surface.clone(),
                check,
                detail,
            })
        };
        let (command, args, wrapped) = unwrap_bridge(e);
        let is_ssh = Path::new(&command).file_name().is_some_and(|n| n == "ssh");
        if wrapped {
            add(
                Level::Ok,
                "bridge",
                "wrapped by flynnos-bridge (reconnects after sleep)".into(),
            );
        } else if is_ssh {
            add(
                Level::Warn,
                "bridge",
                "not wrapped by flynnos-bridge: after sleep or a network change the app needs a restart".into(),
            );
        }
        if !is_ssh {
            add(
                Level::Warn,
                "command",
                format!(
                    "{} is not ssh: a local door, the checks below are skipped",
                    command
                ),
            );
            continue;
        }
        let s = parse_ssh(&args);
        for (opt, why) in [
            (
                "batchmode",
                "a password or passphrase prompt would hang the app",
            ),
            (
                "identitiesonly",
                "ssh may offer another key first and sign in as the wrong surface",
            ),
        ] {
            if s.opt(opt).is_some_and(yes) {
                add(Level::Ok, "options", format!("{opt}=yes"));
            } else {
                add(
                    Level::Fail,
                    "options",
                    format!("{opt}=yes is missing: {why}"),
                );
            }
        }
        if s.opt("serveraliveinterval").is_none() {
            add(
                Level::Warn,
                "options",
                "no ServerAliveInterval: a dead connection after sleep is noticed late".into(),
            );
        }
        let (user, host) = s.user_host();
        match user.as_deref() {
            Some(SERVICE_USER) => add(Level::Ok, "user", SERVICE_USER.into()),
            Some(u) => add(
                Level::Fail,
                "user",
                format!(
                    "signs in as {u}; the forced command lives on {SERVICE_USER} (a wrong user gives \"Connection closed\")"
                ),
            ),
            None => add(Level::Fail, "user", "no user@ in the target".into()),
        }
        let lax = s
            .opt("stricthostkeychecking")
            .is_some_and(|v| v.eq_ignore_ascii_case("no") || v.eq_ignore_ascii_case("accept-new"));
        match &host {
            Some(h) => {
                let name = s.known_hosts_name(h);
                let file = s.opt("userknownhostsfile");
                if p.host_known(&name, file) {
                    add(Level::Ok, "host key", format!("{name} is known"));
                } else {
                    add(
                        if lax { Level::Warn } else { Level::Fail },
                        "host key",
                        format!(
                            "{name} is not in known_hosts (a Host alias in ~/.ssh/config is not resolved here): connect once by hand (ssh {SERVICE_USER}@{h}) and check the key"
                        ),
                    );
                }
            }
            None => add(Level::Fail, "host key", "no host in the command".into()),
        }
        if s.keys.is_empty() {
            add(
                Level::Fail,
                "key",
                "no -i KEY: one key per surface is how ARCADE tells the apps apart".into(),
            );
            continue;
        }
        let home = p.home();
        for key in &s.keys {
            let kp = expand(key, home.as_deref());
            match p.file(&kp) {
                None => add(Level::Fail, "key", format!("{key} does not exist")),
                Some((false, _)) => add(Level::Fail, "key", format!("{key} is not a regular file")),
                Some((true, mode)) if mode & 0o077 != 0 => add(
                    Level::Fail,
                    "key",
                    format!(
                        "{key} is mode {:o}; ssh refuses a key others can read: chmod 600",
                        mode & 0o777
                    ),
                ),
                Some((true, mode)) if mode & 0o400 == 0 => add(
                    Level::Fail,
                    "key",
                    format!(
                        "{key} is mode {:o}; you cannot read it yourself: chmod 600",
                        mode & 0o777
                    ),
                ),
                Some((true, _)) => add(Level::Ok, "key", key.clone()),
            }
            let pubp = PathBuf::from(format!("{}.pub", kp.display()));
            match p.read(&pubp).as_deref().and_then(pub_fingerprint) {
                Some(fp) => {
                    if let Some((other, _)) = seen_keys
                        .iter()
                        .find(|(sf, k)| *k == fp && *sf != e.surface)
                    {
                        add(
                            Level::Fail,
                            "one key each",
                            format!("same key as {other}: give this app its own key"),
                        );
                    }
                    seen_keys.push((e.surface.clone(), fp.clone()));
                    add(Level::Ok, "fingerprint", fp);
                }
                None => add(
                    Level::Warn,
                    "fingerprint",
                    format!(
                        "{} is missing or unreadable: the fingerprint for [sextant.ssh_keys] is unknown",
                        pubp.display()
                    ),
                ),
            }
        }
    }
    f
}

/// Why a live probe failed, in plain words, from ssh's last stderr line.
pub fn explain_failure(stderr: &str) -> String {
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let why = if stderr.contains("Permission denied (publickey") {
        "ARCADE did not accept this key: is its line in authorized_keys?"
    } else if stderr.contains("Host key verification failed") {
        "the host key is unknown or changed"
    } else if stderr.contains("Could not resolve hostname") {
        "the host name does not resolve here (at home? Tailscale?)"
    } else if stderr.contains("Connection refused") || stderr.contains("timed out") {
        "ARCADE is not answering on SSH (asleep, off, or another network)"
    } else if stderr.contains("refused this client") {
        "the service refused this client (see the reason)"
    } else {
        "the forced command did not speak MCP: wrong Unix user, a broken forced command, or the service is down"
    };
    if last.is_empty() {
        why.to_string()
    } else {
        format!("{why} [{last}]")
    }
}

/// The handshake a live probe sends.
fn initialize_line() -> String {
    serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "flynnos-bridge-doctor", "version": env!("CARGO_PKG_VERSION")}}
    })
    .to_string()
}

/// Read the server's answer to `initialize`: `Ok("name version")`.
pub fn read_initialize(answer: &str) -> Result<String, String> {
    let v: Value =
        serde_json::from_str(answer).map_err(|_| "the answer is not JSON".to_string())?;
    if let Some(e) = v.get("error") {
        return Err(format!("the server answered with an error: {e}"));
    }
    let info = &v["result"]["serverInfo"];
    let name = info["name"].as_str().ok_or("no serverInfo in the answer")?;
    Ok(format!(
        "{name} {}",
        info["version"].as_str().unwrap_or("?")
    ))
}

/// Run an entry's exact command and do the MCP handshake.
pub fn live(e: &Entry) -> Finding {
    let fin = |level, detail| Finding {
        level,
        surface: e.surface.clone(),
        check: "live",
        detail,
    };
    use std::os::unix::process::CommandExt;
    // its own process group, so a wrapper's ssh (or a ControlPersist
    // master) dies with it
    let child = Command::new(&e.command)
        .args(&e.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(err) => return fin(Level::Fail, format!("cannot start {}: {err}", e.command)),
    };
    let kill_group = |child: &mut std::process::Child| {
        // the whole group (no unsafe here: kill(1) does it)
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = child.kill();
        let _ = child.wait();
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        // the first line that is a JSON answer to our id; banners are skipped
        let mut found = String::new();
        if let Some(o) = stdout {
            for line in BufReader::new(o).lines().map_while(Result::ok).take(50) {
                if serde_json::from_str::<Value>(&line).is_ok_and(|v| v["id"] == 1) {
                    found = line;
                    break;
                }
            }
        }
        let _ = tx.send(found);
    });
    let (etx, erx) = std::sync::mpsc::channel();
    let stderr_pipe = child.stderr.take();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(e) = stderr_pipe {
            use std::io::Read;
            let _ = e.take(64 * 1024).read_to_end(&mut buf);
        }
        let _ = etx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    if let Some(mut i) = child.stdin.take() {
        let _ = writeln!(i, "{}", initialize_line());
        let _ = i.flush();
        // keep stdin open until the answer arrives; dropped below
        let answer = rx.recv_timeout(LIVE_TIMEOUT);
        drop(i);
        kill_group(&mut child);
        let stderr = erx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or_default();
        return match answer {
            Ok(a) if !a.trim().is_empty() => match read_initialize(&a) {
                Ok(who) => fin(Level::Ok, format!("handshake ok: {who}")),
                Err(why) => fin(Level::Fail, why),
            },
            Ok(_) => fin(Level::Fail, explain_failure(&stderr)),
            Err(_) => fin(
                Level::Fail,
                format!(
                    "no answer in {} s: {}",
                    LIVE_TIMEOUT.as_secs(),
                    explain_failure(&stderr)
                ),
            ),
        };
    }
    kill_group(&mut child);
    fin(Level::Fail, "cannot write to the command".into())
}

/// The real machine.
pub struct System;

impl Probe for System {
    fn file(&self, p: &Path) -> Option<(bool, u32)> {
        use std::os::unix::fs::PermissionsExt;
        // ssh follows a symlinked key, so the doctor does too
        let m = std::fs::metadata(p).ok()?;
        Some((m.file_type().is_file(), m.permissions().mode()))
    }
    fn read(&self, p: &Path) -> Option<String> {
        // never block on a FIFO or read a device
        if !std::fs::metadata(p).ok()?.is_file() {
            return None;
        }
        std::fs::read_to_string(p).ok()
    }
    fn host_known(&self, name: &str, file: Option<&str>) -> bool {
        let mut c = Command::new("ssh-keygen");
        c.args(["-F", name]);
        if let Some(f) = file.and_then(|f| f.split_whitespace().find(|f| *f != "none")) {
            c.arg("-f").arg(expand(f, self.home().as_deref()));
        }
        c.stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    fn home(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// The Claude config files on this Mac: `(surface, path)`.
pub fn config_files(home: &Path) -> Vec<(String, PathBuf)> {
    let support = home.join("Library/Application Support");
    let mut v: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&support) {
        let mut dirs: Vec<String> = rd
            .filter_map(|d| d.ok()?.file_name().into_string().ok())
            .filter(|n| n == "Claude" || n.starts_with("Claude-"))
            .collect();
        dirs.sort();
        for d in dirs {
            v.push((
                format!("desktop ({d})"),
                support.join(&d).join("claude_desktop_config.json"),
            ));
        }
    }
    v.push(("code".into(), home.join(".claude.json")));
    v
}

/// Render the findings, worst last per surface; the exit code is 1 on any FAIL.
pub fn render(f: &[Finding]) -> (String, u8) {
    let mut s = String::new();
    for x in f {
        s.push_str(&format!(
            "{:<5} {:<28} {:<13} {}\n",
            x.level.as_str(),
            x.surface,
            x.check,
            x.detail
        ));
    }
    let fails = f.iter().filter(|x| x.level == Level::Fail).count();
    let warns = f.iter().filter(|x| x.level == Level::Warn).count();
    s.push_str(&format!("{fails} problem(s), {warns} warning(s)\n"));
    (s, u8::from(fails > 0))
}

/// The options field of an `authorized_keys` line: everything before the
/// first space that is not inside quotes, or `None` when the line starts
/// with the key type (no options).
pub(crate) fn key_options(line: &str) -> Option<&str> {
    let mut quoted = false;
    let mut esc = false;
    let mut end = line.len();
    for (i, c) in line.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' if quoted => esc = true,
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    let first = &line[..end];
    let key_type =
        first.starts_with("ssh-") || first.starts_with("ecdsa-") || first.starts_with("sk-");
    (!key_type).then_some(first)
}

/// One option split at commas outside quotes: `(name lower-case, value)`.
pub(crate) fn split_options(opts: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut esc = false;
    let mut push = |cur: &mut String| {
        let (n, v) = cur.split_once('=').unwrap_or((cur.as_str(), ""));
        out.push((
            n.trim().to_ascii_lowercase(),
            v.trim_matches('"').to_string(),
        ));
        cur.clear();
    };
    for c in opts.chars() {
        match c {
            _ if esc => {
                esc = false;
                cur.push(c);
            }
            '\\' if quoted => {
                esc = true;
                cur.push(c);
            }
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ',' if !quoted => push(&mut cur),
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        push(&mut cur);
    }
    out
}

/// Warnings for an `authorized_keys` text: each narrow door (a forced
/// command with `--allow-tools`) whose options lack `restrict`. Comment and
/// blank lines are skipped; nothing here ever fails.
pub fn authorized_keys_findings(text: &str) -> Vec<Finding> {
    let mut f = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(opts) = key_options(line) else {
            continue;
        };
        let opts = split_options(opts);
        // a Shortcut door (`--shortcut`, FT-208) is narrow by its verb
        let flag = opts.iter().find_map(|(k, v)| {
            (k == "command").then(|| {
                if v.contains("--allow-tools") {
                    Some("--allow-tools")
                } else if v.contains("--shortcut") {
                    Some("--shortcut")
                } else {
                    None
                }
            })?
        });
        let narrow = flag.is_some();
        let flag = flag.unwrap_or("--allow-tools");
        // `port-forwarding` after the last `restrict` turns forwarding back
        // on (before it, `restrict` resets it; with no `restrict` at all the
        // warning below covers the line)
        let reopened = opts
            .iter()
            .rposition(|(k, _)| k == "restrict")
            .is_some_and(|r| opts[r + 1..].iter().any(|(k, _)| k == "port-forwarding"));
        if narrow && reopened {
            f.push(Finding {
                level: Level::Warn,
                surface: "authorized_keys".into(),
                check: "narrow door",
                detail: format!(
                    "line {}: a forced command with {} has port-forwarding after restrict: that turns forwarding back on, so the key could reach the ledger socket and skip its list; remove it",
                    n + 1,
                    flag
                ),
            });
        }
        if narrow && !opts.iter().any(|(k, _)| k == "restrict") {
            f.push(Finding {
                level: Level::Warn,
                surface: "authorized_keys".into(),
                check: "narrow door",
                detail: format!(
                    "line {}: a forced command with {} but no `restrict`: the key could forward to the ledger socket and skip its list; start the line with restrict,",
                    n + 1,
                    flag
                ),
            });
        }
    }
    f
}

/// `flynnos bridge doctor [--live]`.
pub fn doctor(home: &Path, run_live: bool) -> (String, u8) {
    doctor_with(home, run_live, None)
}

/// `doctor`, plus the key limits (`from=`, expiry; FT-191). `Some(Err)` is
/// the reason the service config could not be read: it becomes one warning.
pub fn doctor_with(
    home: &Path,
    run_live: bool,
    limits: Option<&Result<crate::keys::Policy, String>>,
) -> (String, u8) {
    let mut entries = Vec::new();
    let mut bad = Vec::new();
    for (surface, path) in config_files(home) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        match serde_json::from_str::<Value>(&text) {
            Ok(j) => entries.extend(entries_in(&surface, &j)),
            Err(e) => bad.push(Finding {
                level: Level::Fail,
                surface,
                check: "config",
                detail: format!(
                    "{} is not valid JSON ({e}): the app cannot read it either",
                    path.display()
                ),
            }),
        }
    }
    let mut f = bad;
    f.extend(check(&entries, &System));
    // on the service side: narrow doors without `restrict` (a warning only)
    if let Ok(text) = std::fs::read_to_string(home.join(".ssh/authorized_keys")) {
        f.extend(authorized_keys_findings(&text));
        match limits {
            Some(Ok(p)) => f.extend(crate::keys::policy_findings(
                &text,
                p,
                &crate::keys::Clock::system(),
            )),
            Some(Err(why)) => f.push(Finding {
                level: Level::Warn,
                surface: "authorized_keys".into(),
                check: "key limits",
                detail: format!("from= and expiry limits were NOT checked: {why}"),
            }),
            None => {}
        }
    }
    if run_live {
        for e in entries.iter().filter(|e| !e.command.is_empty()) {
            f.push(live(e));
        }
    }
    render(&f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    struct Fake {
        files: HashMap<PathBuf, (bool, u32)>,
        texts: HashMap<PathBuf, String>,
        known: Vec<String>,
    }

    impl Probe for Fake {
        fn file(&self, p: &Path) -> Option<(bool, u32)> {
            self.files.get(p).copied()
        }
        fn read(&self, p: &Path) -> Option<String> {
            self.texts.get(p).cloned()
        }
        fn host_known(&self, name: &str, _file: Option<&str>) -> bool {
            self.known.iter().any(|h| h == name)
        }
        fn home(&self) -> Option<PathBuf> {
            Some(PathBuf::from("/home/t"))
        }
    }

    fn blob(n: u8) -> String {
        let mut b = Vec::new();
        b.extend_from_slice(&11u32.to_be_bytes());
        b.extend_from_slice(b"ssh-ed25519");
        b.extend_from_slice(&32u32.to_be_bytes());
        b.extend_from_slice(&[n; 32]);
        flynnos_sextant::b64::encode(&b)
    }

    fn args(key: &str) -> Vec<String> {
        [
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "IdentitiesOnly=yes",
            "-i",
            key,
            "-o",
            "ServerAliveInterval=15",
            "flynnos@arcade.example",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
    }

    fn fake(keys: &[(&str, u8, u32)]) -> Fake {
        let mut f = Fake {
            files: HashMap::new(),
            texts: HashMap::new(),
            known: vec!["arcade.example".into()],
        };
        for (k, n, mode) in keys {
            f.files.insert(PathBuf::from(k), (true, 0o100000 | mode));
            f.texts.insert(
                PathBuf::from(format!("{k}.pub")),
                format!("ssh-ed25519 {} test\n", blob(*n)),
            );
        }
        f
    }

    fn entry(surface: &str, key: &str) -> Entry {
        Entry {
            surface: surface.into(),
            command: "/usr/bin/ssh".into(),
            args: args(key),
        }
    }

    fn fails(f: &[Finding]) -> Vec<String> {
        f.iter()
            .filter(|x| x.level == Level::Fail)
            .map(|x| format!("{} {}: {}", x.surface, x.check, x.detail))
            .collect()
    }

    #[test]
    fn entries_come_from_desktop_and_code_configs() {
        let desk = json!({"mcpServers": {"flynnos": {"command": "/usr/bin/ssh", "args": ["a"]},
                                          "other": {"command": "x"}}});
        let e = entries_in("desktop (Claude)", &desk);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].args, vec!["a".to_string()]);
        let code = json!({"mcpServers": {"flynnos": {"command": "/usr/bin/ssh"}},
                          "projects": {"/p": {"mcpServers": {"flynnos": {"command": "ssh"}}}}});
        let e = entries_in("code", &code);
        assert_eq!(e.len(), 2);
        assert_eq!(e[1].surface, "code (/p)");
        assert!(entries_in("x", &json!({})).is_empty());
    }

    #[test]
    fn ssh_line_parsing() {
        let s = parse_ssh(&args("/k"));
        assert_eq!(s.key.as_deref(), Some("/k"));
        assert_eq!(s.target.as_deref(), Some("flynnos@arcade.example"));
        assert_eq!(s.opt("batchmode"), Some("yes"));
        let t: Vec<String> = ["-p", "2222", "-oUser=flynnos", "-i/k2", "host", "cmd"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let s = parse_ssh(&t);
        assert_eq!(s.key.as_deref(), Some("/k2"));
        assert_eq!(s.user_host(), (Some("flynnos".into()), Some("host".into())));
    }

    #[test]
    fn a_good_setup_has_no_problems_and_prints_fingerprints() {
        let p = fake(&[("/ka", 1, 0o600), ("/kb", 2, 0o600)]);
        let f = check(&[entry("desk-a", "/ka"), entry("desk-b", "/kb")], &p);
        assert!(fails(&f).is_empty(), "{:?}", fails(&f));
        let fp = flynnos_mcp::keyid::fingerprint_of_blob(&blob(1)).unwrap();
        assert!(f.iter().any(|x| x.check == "fingerprint" && x.detail == fp));
        let (text, code) = render(&f);
        assert_eq!(code, 0);
        assert!(text.contains("0 problem(s)"));
    }

    #[test]
    fn each_known_mistake_is_a_problem() {
        // a shared key, an open key file, the wrong user, an unknown host,
        // missing options, no .pub
        let mut p = fake(&[("/ka", 1, 0o600), ("/open", 3, 0o644)]);
        let shared = check(&[entry("desk-a", "/ka"), entry("desk-b", "/ka")], &p);
        assert!(
            fails(&shared)
                .iter()
                .any(|s| s.contains("same key as desk-a"))
        );
        let open = check(&[entry("x", "/open")], &p);
        assert!(fails(&open).iter().any(|s| s.contains("chmod 600")));
        let mut e = entry("x", "/ka");
        *e.args.last_mut().unwrap() = "claude@arcade.example".into();
        assert!(
            fails(&check(&[e], &p))
                .iter()
                .any(|s| s.contains("Connection closed"))
        );
        p.known.clear();
        assert!(
            fails(&check(&[entry("x", "/ka")], &p))
                .iter()
                .any(|s| s.contains("known_hosts"))
        );
        let bare = Entry {
            surface: "x".into(),
            command: "ssh".into(),
            args: vec!["-i".into(), "/none".into(), "flynnos@h".into()],
        };
        let f = check(&[bare], &p);
        let fl = fails(&f);
        assert!(fl.iter().any(|s| s.contains("batchmode")), "{fl:?}");
        assert!(fl.iter().any(|s| s.contains("identitiesonly")));
        assert!(fl.iter().any(|s| s.contains("/none does not exist")));
        assert!(
            f.iter()
                .any(|x| x.level == Level::Warn && x.check == "fingerprint")
        );
        assert_eq!(render(&f).1, 1);
        assert!(!fails(&check(&[], &p)).is_empty());
    }

    #[test]
    fn a_bridge_wrapped_entry_is_checked_through_to_its_ssh_line() {
        let p = fake(&[("/ka", 1, 0o600)]);
        let plain = entry("x", "/ka");
        let mut args = vec!["--".to_string(), plain.command.clone()];
        args.extend(plain.args.clone());
        let wrapped = Entry {
            surface: "x".into(),
            command: "/usr/local/bin/flynnos-bridge".into(),
            args,
        };
        let f = check(std::slice::from_ref(&wrapped), &p);
        assert!(fails(&f).is_empty(), "{:?}", fails(&f));
        assert!(
            f.iter()
                .any(|x| x.check == "bridge" && x.level == Level::Ok)
        );
        assert!(f.iter().any(|x| x.check == "fingerprint"));
        // the same line unwrapped is fine but warned about
        let f = check(&[plain], &p);
        assert!(
            f.iter()
                .any(|x| x.check == "bridge" && x.level == Level::Warn)
        );
        // a wrapped bad line still fails
        let bad = Entry {
            surface: "x".into(),
            command: "flynnos-bridge".into(),
            args: vec!["ssh".into(), "-i".into(), "/ka".into(), "flynnos@h".into()],
        };
        assert!(
            fails(&check(&[bad], &p))
                .iter()
                .any(|s| s.contains("batchmode"))
        );
        assert!(
            unwrap_bridge(&Entry {
                surface: "x".into(),
                command: "flynnos-bridge".into(),
                args: vec![]
            })
            .2
        );
    }

    fn line(a: &[&str]) -> Entry {
        Entry {
            surface: "x".into(),
            command: "ssh".into(),
            args: a.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    #[test]
    fn working_lines_written_other_ways_are_not_failed() {
        let mut p = fake(&[("/home/t/.ssh/k", 1, 0o600), ("/k2", 2, 0o400)]);
        p.known.push("[arcade.example]:2222".into());
        // -l user, -p port, ~ key, BatchMode=true, quoted yes, IdentityFile
        let e = line(&[
            "-o",
            "BatchMode=true",
            "-o",
            "IdentitiesOnly=\"yes\"",
            "-p",
            "2222",
            "-l",
            "flynnos",
            "-i",
            "~/.ssh/k",
            "-o",
            "IdentityFile=/k2",
            "-o",
            "ServerAliveInterval=15",
            "arcade.example",
        ]);
        let f = check(&[e], &p);
        assert!(fails(&f).is_empty(), "{:?}", fails(&f));
        assert!(
            f.iter()
                .any(|x| x.check == "host key" && x.detail.starts_with("[arcade.example]:2222"))
        );
        // both keys are checked; the second has its own fingerprint
        assert_eq!(f.iter().filter(|x| x.check == "fingerprint").count(), 2);
        // user@ wins over -l, and -l over -o User
        let s = parse_ssh(&line(&["-l", "a", "-o", "User=b", "c@h"]).args);
        assert_eq!(s.user_host().0.as_deref(), Some("c"));
        let s = parse_ssh(&line(&["-o", "User=b", "-lflynnos", "h"]).args);
        assert_eq!(s.user_host().0.as_deref(), Some("flynnos"));
        assert_eq!(
            parse_ssh(&line(&["-p22", "h"]).args).known_hosts_name("h"),
            "h"
        );
        // a repeated -l / -p keeps the first and never eats the target
        let s = parse_ssh(&line(&["-l", "a", "-l", "b", "-p", "22", "-p", "2222", "a@h"]).args);
        assert_eq!(s.target.as_deref(), Some("a@h"));
        assert_eq!(
            (s.login.as_deref(), s.port.as_deref()),
            (Some("a"), Some("22"))
        );
        // one key named twice is one key, not a shared one
        let f = check(
            &[line(&[
                "-o",
                "BatchMode=yes",
                "-o",
                "IdentitiesOnly=yes",
                "-i",
                "/k2",
                "-i",
                "/k2",
                "-o",
                "IdentityFile=/k2",
                "flynnos@arcade.example",
            ])],
            &p,
        );
        assert!(fails(&f).is_empty(), "{:?}", fails(&f));
    }

    #[test]
    fn a_lax_host_check_warns_and_an_unreadable_key_fails() {
        let mut p = fake(&[("/k", 1, 0o200)]);
        p.known.clear();
        let mut e = entry("x", "/k");
        e.args.splice(
            0..0,
            [
                "-o".to_string(),
                "StrictHostKeyChecking=accept-new".to_string(),
            ],
        );
        let f = check(&[e], &p);
        assert!(
            f.iter()
                .any(|x| x.check == "host key" && x.level == Level::Warn)
        );
        assert!(
            fails(&f)
                .iter()
                .any(|s| s.contains("cannot read it yourself")),
            "{:?}",
            fails(&f)
        );
    }

    #[test]
    fn one_line_twice_in_a_file_is_one_app_and_bridge_flags_are_skipped() {
        let srv = json!({"flynnos": {"command": "ssh", "args": ["-i", "/k", "flynnos@h"]}});
        let j = json!({"mcpServers": srv, "projects": {"/a": {"mcpServers": srv}, "/b": {"mcpServers": srv}}});
        assert_eq!(entries_in("code", &j).len(), 1);
        let e = Entry {
            surface: "x".into(),
            command: "flynnos-bridge".into(),
            args: vec!["--quiet".into(), "--".into(), "ssh".into(), "h".into()],
        };
        let (cmd, args, wrapped) = unwrap_bridge(&e);
        assert!(wrapped);
        assert_eq!((cmd.as_str(), args), ("ssh", vec!["h".to_string()]));
        let e = Entry {
            surface: "x".into(),
            command: "flynnos-bridge".into(),
            args: vec!["--quiet".into(), "/usr/bin/ssh".into(), "h".into()],
        };
        assert_eq!(unwrap_bridge(&e).0, "/usr/bin/ssh");
    }

    #[test]
    fn a_local_door_is_skipped_not_failed() {
        let e = Entry {
            surface: "x".into(),
            command: "/usr/local/bin/flynnos-mcp".into(),
            args: vec![],
        };
        let f = check(&[e], &fake(&[]));
        assert!(fails(&f).is_empty());
        assert_eq!(f[0].level, Level::Warn);
    }

    #[test]
    fn a_narrow_door_without_restrict_is_a_warning() {
        // synthetic lines, no real keys
        let text = r#"
# command="flynnos-mcp --allow-tools get" ssh-ed25519 AAAA commented out
restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --agent p --allow-tools brief,comment" ssh-ed25519 AAAA ok
RESTRICT,command="/usr/local/bin/flynnos-mcp --agent q --allow-tools get" ssh-ed25519 AAAA upper-case ok
from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --agent r --allow-tools get" ssh-ed25519 AAAA no restrict
Command="/usr/local/bin/flynnos-mcp --agent s --allow-tools get",no-pty ssh-ed25519 AAAA mixed case
command="/usr/local/bin/flynnos-mcp --note \"a,restrict b\" --allow-tools get" ssh-ed25519 AAAA quoted
command="/usr/local/bin/flynnos-mcp --agent copy --read-only true" ssh-ed25519 AAAA wide door
ssh-ed25519 AAAA plain key
not a key line at all
command="unterminated --allow-tools
"#;
        let f = authorized_keys_findings(text);
        let lines: Vec<&str> = f
            .iter()
            .map(|x| x.detail.split(':').next().unwrap())
            .collect();
        assert_eq!(lines, ["line 5", "line 6", "line 7", "line 11"], "{f:?}");
        assert!(f.iter().all(|x| x.level == Level::Warn));
        assert!(authorized_keys_findings("").is_empty());
        // port-forwarding after the last restrict turns forwarding back on
        let reopen = r#"
restrict,port-forwarding,command="/usr/local/bin/flynnos-mcp --allow-tools get" ssh-ed25519 AAAA a
port-forwarding,restrict,command="/usr/local/bin/flynnos-mcp --allow-tools get" ssh-ed25519 AAAA reset
restrict,permitopen="127.0.0.1:22",permitlisten="9000",command="/usr/local/bin/flynnos-mcp --allow-tools get" ssh-ed25519 AAAA narrows
restrict,Port-Forwarding,port-forwarding,command="/usr/local/bin/flynnos-mcp --allow-tools get" ssh-ed25519 AAAA twice
restrict,port-forwarding,restrict,command="/usr/local/bin/flynnos-mcp --allow-tools get" ssh-ed25519 AAAA reset-again
restrict,port-forwarding,command="/usr/local/bin/flynnos-mcp --read-only true" ssh-ed25519 AAAA wide
"#;
        let f = authorized_keys_findings(reopen);
        let lines: Vec<&str> = f
            .iter()
            .map(|x| x.detail.split(':').next().unwrap())
            .collect();
        assert_eq!(lines, ["line 2", "line 5"], "{f:?}");
        assert!(
            f[0].detail.contains("port-forwarding after restrict"),
            "{f:?}"
        );
    }

    #[test]
    fn a_shortcut_door_without_restrict_is_a_warning() {
        // synthetic lines, no real keys
        let text = r#"
restrict,from="10.0.0.0/8",command="/usr/local/bin/flynnos-mcp --agent phone-card --shortcut card" ssh-ed25519 AAAA ok
from="10.0.0.0/8",command="/usr/local/bin/flynnos-mcp --agent phone-capture --shortcut capture" ssh-ed25519 AAAA no restrict
restrict,port-forwarding,command="/usr/local/bin/flynnos-mcp --agent phone-card --shortcut card" ssh-ed25519 AAAA reopened
"#;
        let f = authorized_keys_findings(text);
        let lines: Vec<&str> = f
            .iter()
            .map(|x| x.detail.split(':').next().unwrap())
            .collect();
        assert_eq!(lines, ["line 3", "line 4"], "{f:?}");
        assert!(
            f[0].detail.contains("--shortcut but no `restrict`"),
            "{f:?}"
        );
    }

    #[test]
    fn live_failures_read_in_plain_words() {
        assert!(
            explain_failure("flynnos@h: Permission denied (publickey).\n")
                .contains("authorized_keys")
        );
        assert!(
            explain_failure("Connection closed by 192.0.2.1 port 22\n").contains("wrong Unix user")
        );
        assert!(explain_failure("ssh: Could not resolve hostname h\n").contains("resolve"));
        assert!(
            explain_failure("flynnos-mcp: the ledger service refused this client: key x\n")
                .contains("refused")
        );
        let ok = r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"flynnos-mcp","version":"0.1.0"}}}"#;
        assert_eq!(read_initialize(ok).unwrap(), "flynnos-mcp 0.1.0");
        assert!(read_initialize("nope").is_err());
        assert!(read_initialize(r#"{"error":{"code":1}}"#).is_err());
    }

    #[test]
    fn live_probe_against_a_fake_server() {
        // `sh` answering one initialize line stands in for ssh + the service
        let ok = Entry {
            surface: "t".into(),
            command: "/bin/sh".into(),
            args: vec!["-c".into(), r#"read l; echo '{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"flynnos-mcp","version":"9"}}}'"#.into()],
        };
        let f = live(&ok);
        assert_eq!(f.level, Level::Ok, "{}", f.detail);
        let bad = Entry {
            surface: "t".into(),
            command: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "echo 'Permission denied (publickey).' >&2; exit 255".into(),
            ],
        };
        let f = live(&bad);
        assert_eq!(f.level, Level::Fail);
        assert!(f.detail.contains("authorized_keys"), "{}", f.detail);
    }
}
