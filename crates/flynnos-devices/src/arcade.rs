//! The `arcade` plugin: narrow, named tools for the box FlynnOS runs on
//! (FT-190, F-059.2). They sit **beside** the full shell, not instead of it:
//! once they are proven to meet Flynn's needs, the shell is made harder to
//! reach.
//!
//! ```toml
//! [[device]]
//! id = "arcade"
//! plugin = "arcade"
//! [device.arcade]                 # every key is optional
//! units = ["flynnosd.service", "sea-backup.service"]   # the allowlist
//! max_lines = 200                 # the most log lines one call returns
//! backup_unit = "sea-backup.service"
//! ```
//!
//! Four ops, all through `plan`/`apply` like every device op:
//!
//! | op | class | what |
//! |---|---|---|
//! | `arcade.logs.tail` | R0, recorded, local callers only | the last lines of one allowlisted unit, from FlynnOS's own journal namespace |
//! | `arcade.service.status` | R0 | state, since, restarts and memory of allowlisted units |
//! | `arcade.deploy.status` | R0 | the running version and health, the installed build, `.prev`, the last deploy |
//! | `arcade.backup.now` | R2 | start the nightly backup unit now (no arguments) |
//!
//! Reads apply without a plan. Status reads leave no record; a log read
//! leaves one (who, when, why, the unit and the line count asked; never the
//! text), and only local callers (the SSH bridge, PORTAL) may make one, not
//! the remote connector. `backup.now` changes the world, so it needs a
//! plan, and apply writes the intent and outcome records (who, when, why)
//! like any write.
//!
//! Nothing here builds a shell string. Each op runs one fixed program
//! (`/usr/bin/journalctl` or `/usr/bin/systemctl`) with a fixed argument
//! list; the only words that come from a caller are unit names, and those
//! must be on the allowlist in the config (and match the unit-name pattern)
//! before anything runs. Log text passes the masker (secret values, token
//! shapes) and a `key=value` redactor before any cut to size.
//!
//! flynnosd runs as the `flynnos` user with no sudo. What that user can do
//! decides what works: `systemctl show` needs nothing; logs come only from
//! the `flynnos` journal namespace (the FlynnOS units set
//! `LogNamespace=flynnos`), which `flynnos` reads through an ACL on that
//! namespace's directory alone, never the system journal or a group;
//! starting the backup unit needs a polkit rule for exactly that unit.
//! Without them the op fails with `not_permitted` and a fix that names the
//! ops step.

use crate::config::DeviceConfig;
use crate::mask::{MASK, Masker};
use crate::plugin::{Ctx, DevicePlugin, Door, DoorSpec, OpSpec, Outcome, Preview, Problem, Risk};
use kora_core::scrub::{cut_secret_values, mask_behind_names, value_is_a_name};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `plugin = "arcade"`.
pub const KIND: &str = "arcade";

/// A unit name: letters, digits and `@ . _ -`, starting with a letter or
/// digit, at most 64 characters.
fn valid_unit(s: &str) -> bool {
    let mut c = s.chars();
    s.len() <= 64
        && c.next().is_some_and(|x| x.is_ascii_alphanumeric())
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '@' | '.' | '_' | '-'))
}

/// A `.service` unit and nothing else (no targets, sockets, timers or
/// mounts: starting `reboot.target` is not starting a service).
fn valid_service(s: &str) -> bool {
    valid_unit(s) && s.len() > ".service".len() && s.ends_with(".service")
}

const DOORS: &[DoorSpec] = &[DoorSpec {
    door: Door::Local,
    via: "local",
}];

/// The units the tools may read when the config names none: FlynnOS's own.
pub const DEFAULT_UNITS: &[&str] = &[
    "flynnosd.service",
    "flynnos-preview.service",
    "flynnos-preview.socket",
    "flynnos-periscope.service",
    "sea-backup.service",
    "sea-backup.timer",
];
/// The unit `arcade.backup.now` starts (docs/design/backups.md).
pub const DEFAULT_BACKUP_UNIT: &str = "sea-backup.service";
/// Where the nightly backups land (as RECOGNIZER reads them).
pub const DEFAULT_BACKUP_DIR: &str = "/var/backups/flynnos";
/// Where `scripts/arcade-update.sh` installs the binaries and their `.prev`.
pub const DEFAULT_BIN_DIR: &str = "/usr/local/bin";
/// The file `arcade-update.sh` writes after a deploy: `<sha> <epoch>`.
pub const DEFAULT_DEPLOY_STATE: &str = "/usr/local/share/flynnos/arcade-build";
/// The binaries `arcade-update.sh` installs (and keeps a `.prev` of).
pub const DEPLOYED_BINS: &[&str] = &[
    "flynnosd",
    "flynnos-mcp",
    "flynnos-preview",
    "flynnos-previewd",
    "flynnos-periscope",
    "flynnos-resolver",
    "flynnos",
    "tentacle-fleet",
];

/// The most units the allowlist holds.
pub const MAX_UNITS: usize = 32;
/// The hard ceiling of `max_lines` (and of `lines`).
pub const LINES_CEILING: u64 = 500;
/// `max_lines` when the config does not set it.
pub const DEFAULT_MAX_LINES: u64 = 200;
/// `lines` when the call does not set it.
pub const DEFAULT_LINES: u64 = 50;
/// One log line is cut to this many characters.
pub const MAX_LINE_CHARS: usize = 400;
/// All log text of one call is cut to this many characters (oldest lines go
/// first), under the hub's untrusted-text block size.
pub const MAX_LOG_CHARS: usize = 7000;
/// The most bytes read from a program's stdout or stderr.
pub const MAX_OUTPUT: usize = 1 << 20;
/// `backup.now` runs at most once per this many ms.
pub const BACKUP_INTERVAL_MS: u64 = 600_000;

/// The ops step that lets `flynnos` read the journal.
pub const JOURNAL_FIX: &str = "ops step on the box (once): put `[Journal]` / `Storage=persistent` in /etc/systemd/journald@flynnos.conf, restart the FlynnOS units (they log with LogNamespace=flynnos), then give flynnos read access to that namespace only: `sudo setfacl -R -m u:flynnos:rX -m d:u:flynnos:rX /var/log/journal/$(cat /etc/machine-id).flynnos` (no group, not the system journal)";

/// The journal namespace the FlynnOS units log into (`LogNamespace=`), the
/// only part of the journal `arcade.logs.tail` reads. The same name as
/// `flynnos_platform::service::LOG_NAMESPACE` (a flynnosd test checks it).
pub const JOURNAL_NAMESPACE: &str = "flynnos";

/// The properties `service.status` reads.
const SHOW_PROPS: &str = "Id,LoadState,ActiveState,SubState,Result,NRestarts,MemoryCurrent,ActiveEnterTimestamp,StateChangeTimestamp";

/// What a program printed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunOut {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    /// Output went over [`MAX_OUTPUT`] and was cut.
    pub truncated: bool,
}

/// Runs one of the two programs the tools use. The real one is
/// [`SystemLocal`]; tests use a fake that records the argument lists.
pub trait LocalRunner: Send + Sync {
    /// `program` is `journalctl` or `systemctl`, never a path or anything
    /// else; `args` are passed as they are, with no shell.
    fn run(&self, program: &str, args: &[String], timeout_s: u32) -> Result<RunOut, Problem>;
}

/// Where the programs may be: a fixed list, never `PATH`.
const PROGRAM_DIRS: &[&str] = &["/usr/bin", "/bin"];

/// The absolute path of `journalctl` or `systemctl`.
pub fn program_path(name: &str) -> Result<PathBuf, Problem> {
    if !matches!(name, "journalctl" | "systemctl") {
        return Err(Problem::new(
            "internal_error",
            format!("{name} is not a program the arcade tools run"),
        ));
    }
    PROGRAM_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            Problem::new(
                "not_supported",
                format!("{name} is not on this machine: the arcade tools need systemd (Linux)"),
            )
        })
}

/// The real runner: `std::process::Command`, no shell, a clean environment,
/// absolute program paths, a timeout and an output cap.
pub struct SystemLocal;

fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut cut = false;
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let take = n.min(MAX_OUTPUT - out.len());
                    out.extend_from_slice(&buf[..take]);
                    cut |= take < n;
                }
            }
        }
        (out, cut)
    })
}

impl LocalRunner for SystemLocal {
    fn run(&self, program: &str, args: &[String], timeout_s: u32) -> Result<RunOut, Problem> {
        let path = program_path(program)?;
        let mut child = Command::new(path)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("SYSTEMD_PAGER", "")
            .env("SYSTEMD_COLORS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Problem::new("unavailable", format!("cannot run {program}: {e}")))?;
        let out =
            drain(child.stdout.take().ok_or_else(|| {
                Problem::new("internal_error", format!("{program}: no stdout pipe"))
            })?);
        let err =
            drain(child.stderr.take().ok_or_else(|| {
                Problem::new("internal_error", format!("{program}: no stderr pipe"))
            })?);
        let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_s));
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Problem::new(
                        "timeout",
                        format!("{program} did not finish in {timeout_s} s and was stopped"),
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    return Err(Problem::new(
                        "unavailable",
                        format!("waiting for {program}: {e}"),
                    ));
                }
            }
        };
        let text = |h: std::thread::JoinHandle<(Vec<u8>, bool)>| {
            let (b, cut) = h.join().unwrap_or_default();
            (String::from_utf8_lossy(&b).into_owned(), cut)
        };
        let (stdout, c1) = text(out);
        let (stderr, c2) = text(err);
        Ok(RunOut {
            status: status.code().unwrap_or(-1),
            stdout,
            stderr,
            truncated: c1 || c2,
        })
    }
}

/// The running service's own health (the `/health` body), as JSON.
pub type HealthFn = Arc<dyn Fn() -> Value + Send + Sync>;

/// `[device.arcade]`, checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The allowlist: the only units logs and status may name.
    pub units: Vec<String>,
    pub max_lines: u64,
    pub backup_unit: String,
    pub backup_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub deploy_state: PathBuf,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            units: DEFAULT_UNITS.iter().map(|s| (*s).to_owned()).collect(),
            max_lines: DEFAULT_MAX_LINES,
            backup_unit: DEFAULT_BACKUP_UNIT.into(),
            backup_dir: DEFAULT_BACKUP_DIR.into(),
            bin_dir: DEFAULT_BIN_DIR.into(),
            deploy_state: DEFAULT_DEPLOY_STATE.into(),
        }
    }
}

/// The keys `[device.arcade]` reads.
pub const SETTINGS_KEYS: &[&str] = &[
    "units",
    "max_lines",
    "backup_unit",
    "backup_dir",
    "bin_dir",
    "deploy_state",
];

fn abs_path(key: &str, v: &Value) -> Result<PathBuf, String> {
    match v.as_str() {
        Some(s) if s.starts_with('/') && !s.chars().any(char::is_control) && s.len() <= 200 => {
            Ok(PathBuf::from(s))
        }
        _ => Err(format!(
            "[device.arcade].{key} must be an absolute path (up to 200 characters)"
        )),
    }
}

impl Settings {
    /// Read the device's settings: only the `arcade` table, only known keys.
    pub fn parse(cfg: &DeviceConfig) -> Result<Settings, String> {
        let mut s = Settings::default();
        for k in cfg.settings.keys() {
            if k != KIND {
                return Err(format!(
                    "the arcade plugin has no [device.{k}] section (its own is [device.arcade])"
                ));
            }
        }
        let Some(t) = cfg.settings.get(KIND) else {
            return Ok(s);
        };
        let t = t
            .as_object()
            .ok_or("[device.arcade] must be a table".to_owned())?;
        for (k, v) in t {
            match k.as_str() {
                "units" => {
                    let list = v
                        .as_array()
                        .ok_or("[device.arcade].units must be a list of unit names".to_owned())?;
                    if list.len() > MAX_UNITS {
                        return Err(format!(
                            "[device.arcade].units holds at most {MAX_UNITS} units"
                        ));
                    }
                    let mut units: Vec<String> = Vec::new();
                    for u in list {
                        let u = u.as_str().filter(|u| valid_unit(u)).ok_or(
                            "[device.arcade].units: each is a systemd unit name, like flynnosd.service"
                                .to_owned(),
                        )?;
                        if !u.contains('.') {
                            return Err(format!(
                                "[device.arcade].units: {u:?} needs its type, like {u}.service"
                            ));
                        }
                        if units.iter().any(|x| x == u) {
                            return Err(format!("[device.arcade].units: {u} is listed twice"));
                        }
                        units.push(u.to_owned());
                    }
                    s.units = units;
                }
                "max_lines" => {
                    s.max_lines = v
                        .as_u64()
                        .filter(|n| (1..=LINES_CEILING).contains(n))
                        .ok_or(format!(
                            "[device.arcade].max_lines must be 1 to {LINES_CEILING}"
                        ))?;
                }
                "backup_unit" => {
                    s.backup_unit = v
                        .as_str()
                        .filter(|u| valid_service(u))
                        .ok_or(
                            "[device.arcade].backup_unit must be a .service unit, like sea-backup.service"
                                .to_owned(),
                        )?
                        .to_owned();
                }
                "backup_dir" => s.backup_dir = abs_path(k, v)?,
                "bin_dir" => s.bin_dir = abs_path(k, v)?,
                "deploy_state" => s.deploy_state = abs_path(k, v)?,
                other => {
                    return Err(format!(
                        "[device.arcade].{other} is not a key (known: {})",
                        SETTINGS_KEYS.join(", ")
                    ));
                }
            }
        }
        Ok(s)
    }

    fn allowed(&self, unit: &str) -> Result<(), Problem> {
        if !valid_unit(unit) {
            return Err(Problem::new(
                "invalid_argument",
                "unit is a systemd unit name, like flynnosd.service",
            ));
        }
        if self.units.iter().any(|u| u == unit) {
            Ok(())
        } else {
            Err(Problem::new(
                "not_permitted",
                format!(
                    "{unit} is not on this box's allowlist; nothing was run (allowed: {})",
                    self.units.join(", ")
                ),
            )
            .fix("add it to [device.arcade].units in flynnos.toml with `flynnos apply` (Flynn's call)"))
        }
    }
}

// ------------------------------------------------------------- redaction

/// Keys whose value runs to the end of the line: an HTTP auth header is a
/// scheme and then the credential (`Basic x`, `Digest k="v", ...`,
/// `token x`), and a cookie header is many pairs. Longest first.
const LINE_KEYS: &[&str] = &[
    "proxy-authorization",
    "authorization",
    "set-cookie",
    "cookie",
];

/// Keys masked wherever they stand in a word (`token_value`), with a value
/// that holds spaces. The device's list is applied as well
/// ([`cut_secret_values`]).
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "private_key",
];

fn key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
}

/// Does a `name=` or `name:` (the next pair) start at `b[i]`?
fn pair_starts(b: &[u8], i: usize) -> bool {
    let mut j = i;
    while j < b.len() && (key_char(b[j]) || b[j] == b'.') {
        j += 1;
    }
    j > i && j < b.len() && matches!(b[j], b'=' | b':')
}

/// The end of an unquoted value that starts at `k`: the next `,` `;` `&`
/// `}` or quote, a space before the next `name=` pair, or the line's end.
/// A value with spaces in it is masked whole.
fn unquoted_end(b: &[u8], k: usize) -> usize {
    let mut e = k;
    while e < b.len() {
        match b[e] {
            b',' | b';' | b'&' | b'}' | b'"' | b'\'' => break,
            b' ' | b'\t' => {
                let mut n = e;
                while n < b.len() && matches!(b[n], b' ' | b'\t') {
                    n += 1;
                }
                if n >= b.len() || pair_starts(b, n) {
                    break;
                }
                e = n;
            }
            _ => e += 1,
        }
    }
    e
}

/// The end of a quoted value that starts after the opening quote at `k`:
/// the closing quote (a backslash escapes one), or the line's end.
fn quoted_end(b: &[u8], k: usize, q: u8) -> usize {
    let mut e = k;
    while e < b.len() && b[e] != q {
        e += if b[e] == b'\\' { 2 } else { 1 };
    }
    e.min(b.len())
}

/// Mask secret values in one line of log text; the keys stay, so a reader
/// can tell what was there:
/// - `Authorization:`, `Proxy-Authorization:`, `Cookie:`, `Set-Cookie:`:
///   everything after the key, to the end of the line;
/// - `password=x`, `"token": "x y"`, `client_secret: x`: a quoted value
///   whole, an unquoted one to the next delimiter or the next `name=` pair;
/// - the password of a URL's user info (`https://user:x@host`);
/// - then the device scrubber's key list, password, secret flag and cookie
///   rules ([`cut_secret_values`]): `auth`, `credentials`, `session_id`,
///   `pass`, `psk`, a password with `,;&}` in it whole and the rest
///   (FT-1806).
pub fn redact_pairs(line: &str) -> String {
    let own = own_pairs(line);
    let cut = cut_secret_values(&own.replace(MASK, "<secret>")).replace("<secret>", MASK);
    // Only a change that hides more; not one that drops brackets.
    let visible = |s: &str| {
        s.replace(MASK, "")
            .chars()
            .filter(|c| !"[]{}<>|".contains(*c))
            .collect::<String>()
    };
    let out = if visible(&cut) == visible(&own) {
        own
    } else {
        cut
    };
    let out = mask_behind_names(line, Cow::Owned(out), MASK, |_| false).into_owned();
    if value_is_a_name(line) {
        mask_escaped_behind_mask(&out)
    } else {
        out
    }
}

/// `secret: \"pw\": \"x\"`: the rules above take the inner name with its
/// colon in one piece, and nothing then says that a value follows
/// (FT-1943). On such a line the escaped quoted text right behind a mask
/// goes as well. Only hides more.
fn mask_escaped_behind_mask(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(MASK) {
        let (head, tail) = rest.split_at(at + MASK.len());
        out.push_str(head);
        rest = tail;
        let value = tail.trim_start_matches([' ', '\t']);
        let quote = value.trim_start_matches('\\');
        // No blank: that is the closing quote of the masked value itself.
        if value.len() == tail.len()
            || value.len() == quote.len()
            || !quote.starts_with(['"', '\''])
        {
            continue;
        }
        let open = tail.len() - quote.len() + 1;
        let end = tail[open..]
            .find(&tail[tail.len() - value.len()..open])
            .map_or(tail.len(), |e| open + e);
        if end > open && !tail[open..].starts_with(MASK) {
            out.push_str(&tail[..open]);
            out.push_str(MASK);
            rest = &tail[end..];
        }
    }
    out.push_str(rest);
    out
}

/// The rules of [`redact_pairs`] that are this plugin's own.
fn own_pairs(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < b.len() {
        let rest = &lower[i..];
        let (klen, to_eol) = match LINE_KEYS.iter().find(|k| rest.starts_with(*k)) {
            Some(k) => (k.len(), true),
            None => match SECRET_KEYS.iter().find(|k| rest.starts_with(*k)) {
                Some(k) => (k.len(), false),
                None => (0, false),
            },
        };
        if klen == 0 {
            // URL user info: `://user:pass@`
            if rest.starts_with("://") {
                let r = &line[i + 3..];
                let auth_end = r.find(['/', ' ', '"', '\'']).unwrap_or(r.len());
                if let Some(at) = r[..auth_end].rfind('@')
                    && let Some(colon) = r[..at].find(':')
                    && colon + 1 < at
                {
                    out.push_str(&line[i..i + 3 + colon + 1]);
                    out.push_str(MASK);
                    i += 3 + at;
                    continue;
                }
            }
            let c = line[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        // the rest of the key word (`token_value`, `secret-key`)
        let mut j = i + klen;
        while j < b.len() && key_char(b[j]) {
            j += 1;
        }
        // then optional quote and spaces, `=` or `:`, then spaces
        let mut k = j;
        while k < b.len() && matches!(b[k], b'"' | b'\'' | b' ') {
            k += 1;
        }
        if k >= b.len() || !matches!(b[k], b'=' | b':') {
            out.push_str(&line[i..j]);
            i = j;
            continue;
        }
        k += 1;
        while k < b.len() && matches!(b[k], b' ' | b'\t') {
            k += 1;
        }
        if k >= b.len() {
            out.push_str(&line[i..]);
            break;
        }
        if to_eol {
            out.push_str(&line[i..k]);
            out.push_str(MASK);
            break;
        }
        if matches!(b[k], b'"' | b'\'') {
            let q = b[k];
            let e = quoted_end(b, k + 1, q);
            out.push_str(&line[i..=k]);
            if e > k + 1 {
                out.push_str(MASK);
            }
            i = e;
            continue;
        }
        let e = unquoted_end(b, k);
        out.push_str(&line[i..k]);
        if e > k {
            out.push_str(MASK);
        }
        i = e;
    }
    out
}

/// Cut a line to [`MAX_LINE_CHARS`].
fn cut_line(l: &str) -> String {
    if l.chars().count() <= MAX_LINE_CHARS {
        l.to_owned()
    } else {
        let mut s: String = l.chars().take(MAX_LINE_CHARS).collect();
        s.push_str(" [cut]");
        s
    }
}

/// Journal text as the tool returns it: masked and redacted whole, then each
/// line cut, then the oldest lines dropped until the text fits
/// [`MAX_LOG_CHARS`]. Returns the lines kept and whether any were dropped.
pub fn clean_log(m: &Masker, raw: &str, cut_short: bool) -> (Vec<String>, bool) {
    let masked = m.text(raw);
    let masked = if cut_short {
        m.trim_partial_tail(&masked)
    } else {
        masked
    };
    let mut lines: Vec<&str> = masked.lines().collect();
    if cut_short {
        // the last line is a piece of a line
        lines.pop();
    }
    let mut lines: Vec<String> = lines
        .into_iter()
        .filter(|l| l.trim() != "-- No entries --")
        .map(|l| cut_line(&redact_pairs(l)))
        .collect();
    let mut dropped = cut_short;
    let mut total: usize = lines.iter().map(|l| l.chars().count() + 1).sum();
    while total > MAX_LOG_CHARS && !lines.is_empty() {
        total -= lines[0].chars().count() + 1;
        lines.remove(0);
        dropped = true;
    }
    (lines, dropped)
}

// --------------------------------------------------------------- parsing

/// `@1733700000` (systemd's `--timestamp=unix`) to ms; anything else `None`.
fn unix_ms(v: &str) -> Option<i64> {
    v.strip_prefix('@')?
        .parse::<i64>()
        .ok()
        .filter(|s| *s > 0)
        .map(|s| s * 1000)
}

/// `systemctl show` output (blocks of `Key=value`, one per unit) to rows.
pub fn parse_show(out: &str) -> Vec<Value> {
    let mut rows = Vec::new();
    for block in out.split("\n\n") {
        let mut m = std::collections::BTreeMap::new();
        for l in block.lines() {
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.trim(), v.trim());
            }
        }
        let Some(id) = m.get("Id").filter(|s| !s.is_empty()) else {
            continue;
        };
        let get = |k: &str| m.get(k).copied().filter(|s| !s.is_empty());
        let num = |k: &str| {
            get(k)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| *n != u64::MAX)
        };
        let ts = |k: &str| get(k).and_then(unix_ms);
        rows.push(json!({
            "unit": id,
            "load": get("LoadState"),
            "active": get("ActiveState"),
            "sub": get("SubState"),
            "result": get("Result"),
            "restarts": num("NRestarts"),
            "memory_bytes": num("MemoryCurrent"),
            "since_ms": ts("ActiveEnterTimestamp"),
            "changed_ms": ts("StateChangeTimestamp"),
        }));
    }
    rows
}

/// The newest `sea-YYYY-MM-DD.flynnosx` in `dir`: its name and modified time.
pub fn newest_backup(dir: &Path) -> Option<(String, i64)> {
    let mut best: Option<(String, i64)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(date) = name
            .strip_prefix("sea-")
            .and_then(|r| r.strip_suffix(".flynnosx"))
        else {
            continue;
        };
        let ok = date.len() == 10
            && date.chars().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    c == '-'
                } else {
                    c.is_ascii_digit()
                }
            });
        let Ok(md) = e.metadata() else { continue };
        if !ok || !md.is_file() {
            continue;
        }
        let ms = mtime_ms(&md).unwrap_or(0);
        if best.as_ref().is_none_or(|(n, _)| name > *n) {
            best = Some((name, ms));
        }
    }
    best
}

fn mtime_ms(md: &std::fs::Metadata) -> Option<i64> {
    md.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

/// `<sha> <epoch>` from the deploy state file.
pub fn parse_build(text: &str) -> Option<(String, i64)> {
    let mut w = text.split_whitespace();
    let sha = w.next()?;
    let epoch = w.next()?.parse::<i64>().ok()?;
    let ok = (7..=64).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| (sha.to_ascii_lowercase(), epoch))
}

// ---------------------------------------------------------------- plugin

/// The plugin.
pub struct Arcade {
    runner: Arc<dyn LocalRunner>,
    health: HealthFn,
    /// The running binary (`current_exe`), for "is the installed file the
    /// one running?".
    exe: Option<PathBuf>,
    ops: Vec<OpSpec>,
}

impl Arcade {
    pub fn new(runner: Arc<dyn LocalRunner>, health: HealthFn, exe: Option<PathBuf>) -> Arcade {
        let ops = vec![
            OpSpec::new(
                "arcade.logs.tail",
                Door::Local,
                Risk::R0Read,
                "Last journal lines of one allowlisted unit (secrets masked; recorded; local callers only)",
            )
            .audited()
            .local_only()
            .args(
                json!({"type":"object","additionalProperties":false,"required":["unit"],
                "properties":{"unit":{"type":"string","maxLength":64},
                              "lines":{"type":"integer","minimum":1,"maximum":LINES_CEILING}}}),
            ),
            OpSpec::new(
                "arcade.service.status",
                Door::Local,
                Risk::R0Read,
                "State, since, restarts and memory of one or all allowlisted units",
            )
            .args(json!({"type":"object","additionalProperties":false,
                "properties":{"unit":{"type":"string","maxLength":64}}})),
            OpSpec::new(
                "arcade.deploy.status",
                Door::Local,
                Risk::R0Read,
                "Running version and health, installed build, .prev, last deploy",
            ),
            OpSpec::new(
                "arcade.backup.now",
                Door::Local,
                Risk::R2Service,
                "Start the nightly backup now (stops flynnosd for seconds; once per 10 min)",
            )
            .min_interval_ms(BACKUP_INTERVAL_MS)
            .timeout_ms(30_000),
        ];
        Arcade {
            runner,
            health,
            exe,
            ops,
        }
    }

    fn settings(cx: &Ctx<'_>) -> Result<Settings, Problem> {
        Settings::parse(cx.device).map_err(|e| Problem::new("invalid_argument", e))
    }

    /// The journalctl arguments for `logs.tail`: fixed words, the unit and
    /// the count. The unit is checked against the allowlist first.
    pub fn logs_args(
        s: &Settings,
        args: &Value,
    ) -> Result<(String, u64, bool, Vec<String>), Problem> {
        let unit = args["unit"].as_str().unwrap_or("");
        s.allowed(unit)?;
        let asked = args["lines"].as_u64().unwrap_or(DEFAULT_LINES);
        let n = asked.min(s.max_lines);
        let argv = vec![
            "--no-pager".to_owned(),
            format!("--namespace={JOURNAL_NAMESPACE}"),
            "--no-hostname".to_owned(),
            "--output=short-iso".to_owned(),
            format!("--lines={n}"),
            format!("--unit={unit}"),
        ];
        Ok((unit.to_owned(), n, n < asked, argv))
    }

    /// The units `service.status` reads: the one asked (allowlisted) or all.
    pub fn status_units(s: &Settings, args: &Value) -> Result<Vec<String>, Problem> {
        match args.get("unit") {
            None => Ok(s.units.clone()),
            Some(u) => {
                let u = u.as_str().unwrap_or("");
                s.allowed(u)?;
                Ok(vec![u.to_owned()])
            }
        }
    }

    fn show(&self, units: &[String]) -> Result<Vec<Value>, Problem> {
        if units.is_empty() {
            return Ok(Vec::new());
        }
        let mut argv = vec![
            "show".to_owned(),
            "--no-pager".to_owned(),
            "--timestamp=unix".to_owned(),
            format!("--property={SHOW_PROPS}"),
            "--".to_owned(),
        ];
        argv.extend(units.iter().cloned());
        let out = self.runner.run("systemctl", &argv, 15)?;
        if out.status != 0 {
            return Err(Problem::new(
                "unavailable",
                format!(
                    "systemctl show exited {}; it said (untrusted text): {}",
                    out.status,
                    serde_json::to_string(&last_words(&out.stderr)).unwrap_or_default()
                ),
            ));
        }
        Ok(parse_show(&out.stdout))
    }

    fn backup_state(&self, s: &Settings) -> Result<Value, Problem> {
        let rows = self.show(std::slice::from_ref(&s.backup_unit))?;
        let row = rows.into_iter().next().unwrap_or(Value::Null);
        if row["load"] == "not-found" || row.is_null() {
            return Err(Problem::new(
                "not_found",
                format!("{} is not installed on this box; nothing was started", s.backup_unit),
            )
            .fix("install the nightly backup unit (docs/design/backups.md), or set [device.arcade].backup_unit"));
        }
        if matches!(
            row["active"].as_str(),
            Some("activating" | "deactivating" | "reloading")
        ) {
            return Err(Problem::new(
                "illegal_state",
                format!("{} is running now; nothing was started", s.backup_unit),
            )
            .fix("wait for it to finish; arcade.service.status shows its state"));
        }
        Ok(row)
    }

    fn deploy(&self, s: &Settings) -> Value {
        let health = (self.health)();
        let state = std::fs::metadata(&s.deploy_state).ok();
        let build = std::fs::read_to_string(&s.deploy_state)
            .ok()
            .and_then(|t| parse_build(&t));
        let deploy = match (build, state) {
            (Some((sha, epoch)), md) => json!({
                "build_sha": sha,
                "build_time_ms": epoch.saturating_mul(1000),
                "deployed_ms": md.as_ref().and_then(mtime_ms),
            }),
            (None, Some(_)) => json!({"note": "the deploy state file is not `<sha> <epoch>`"}),
            (None, None) => {
                json!({"note": "no deploy recorded on this box (scripts/arcade-update.sh writes it)"})
            }
        };
        let mut prev = Vec::new();
        let mut prev_ms: Option<i64> = None;
        for b in DEPLOYED_BINS {
            if let Ok(md) = std::fs::metadata(s.bin_dir.join(format!("{b}.prev")))
                && md.is_file()
            {
                prev.push(json!(format!("{b}.prev")));
                prev_ms = prev_ms.max(mtime_ms(&md));
            }
        }
        let rollback_ready = ["flynnosd.prev", "flynnos-mcp.prev"]
            .iter()
            .all(|f| prev.contains(&json!(f)));
        let installed = s.bin_dir.join("flynnosd");
        let running = match &self.exe {
            None => "unknown",
            Some(p) if p.to_string_lossy().ends_with(" (deleted)") => "replaced_since_start",
            Some(p) => match (p.canonicalize(), installed.canonicalize()) {
                (Ok(a), Ok(b)) if a == b => "installed",
                (_, Err(_)) => "not_installed",
                _ => "other",
            },
        };
        json!({
            "health": health,
            "deploy": deploy,
            "prev": {
                "present": !prev.is_empty(),
                "files": prev,
                "modified_ms": prev_ms,
                "rollback_ready": rollback_ready,
            },
            "running_binary": running,
        })
    }
}

/// The last 300 characters of a program's text.
fn last_words(s: &str) -> String {
    let t = s.trim();
    let n = t.chars().count();
    t.chars().skip(n.saturating_sub(300)).collect()
}

/// Does journalctl say it could not see the system journal?
pub fn journal_denied(stderr: &str) -> bool {
    stderr.contains("not seeing messages from other users")
        || stderr.contains("insufficient permissions")
        || stderr.contains("No journal files were opened")
}

/// Does systemctl say the caller may not start the unit?
pub fn start_denied(stderr: &str) -> bool {
    let l = stderr.to_ascii_lowercase();
    l.contains("access denied")
        || l.contains("authentication required")
        || l.contains("not authorized")
        || l.contains("permission denied")
}

/// The polkit rule that lets `flynnos` start exactly the backup unit, and
/// only from flynnosd's own process. `subject.system_unit` exists from
/// polkit 121 (Debian trixie ships 126); on an older polkit leave that
/// clause out.
pub fn polkit_fix(unit: &str) -> String {
    format!(
        "ops step on the box: a polkit rule in /etc/polkit-1/rules.d/50-flynnos-backup.rules that returns polkit.Result.YES when action.id == \"org.freedesktop.systemd1.manage-units\" && action.lookup(\"unit\") == \"{unit}\" && action.lookup(\"verb\") == \"start\" && subject.user == \"flynnos\" && subject.system_unit == \"flynnosd.service\" (polkit 121 or later; nothing else)"
    )
}

impl DevicePlugin for Arcade {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn doors(&self) -> &[DoorSpec] {
        DOORS
    }

    fn ops(&self) -> &[OpSpec] {
        &self.ops
    }

    fn one_per_box(&self) -> bool {
        true
    }

    fn check_settings(&self, cfg: &DeviceConfig) -> Result<(), String> {
        if cfg.native.is_some() || cfg.ssh.is_some() {
            return Err(
                "the arcade plugin runs on this box only; remove [device.native] and [device.ssh]"
                    .into(),
            );
        }
        Settings::parse(cfg).map(|_| ())
    }

    fn preview(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Preview, Problem> {
        let s = Self::settings(cx)?;
        match op.name.as_str() {
            "arcade.logs.tail" => {
                let (unit, n, capped, argv) = Self::logs_args(&s, args)?;
                Ok(Preview {
                    summary: format!("read the last {n} journal line(s) of {unit}"),
                    details: json!({"program": "journalctl", "args": argv, "capped": capped,
                                    "max_lines": s.max_lines}),
                })
            }
            "arcade.service.status" => {
                let units = Self::status_units(&s, args)?;
                Ok(Preview {
                    summary: format!("read the state of {} unit(s)", units.len()),
                    details: json!({"program": "systemctl", "units": units}),
                })
            }
            "arcade.deploy.status" => Ok(Preview {
                summary: "read the running version, health and the last deploy".into(),
                details: json!({"reads": [s.deploy_state, s.bin_dir]}),
            }),
            "arcade.backup.now" => {
                let row = self.backup_state(&s)?;
                let newest = newest_backup(&s.backup_dir)
                    .map(|(f, ms)| json!({"file": f, "modified_ms": ms}));
                Ok(Preview {
                    summary: format!(
                        "start {} now: flynnosd stops for a few seconds while the ledger is exported and verified, then starts again (this connection may drop)",
                        s.backup_unit
                    ),
                    details: json!({
                        "program": "systemctl",
                        "args": ["start", "--no-block", "--no-ask-password", "--", s.backup_unit],
                        "unit": s.backup_unit,
                        "unit_state": {"active": row["active"], "last_result": row["result"]},
                        "newest_backup": newest,
                        "writes_to": s.backup_dir,
                        "rate_limit_s": BACKUP_INTERVAL_MS / 1000,
                    }),
                })
            }
            other => Err(Problem::new(
                "not_supported",
                format!("{other} is not an op of arcade"),
            )),
        }
    }

    fn run(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Outcome, Problem> {
        let s = Self::settings(cx)?;
        let (summary, data) = match op.name.as_str() {
            "arcade.logs.tail" => {
                let (unit, n, capped, argv) = Self::logs_args(&s, args)?;
                let out = self.runner.run("journalctl", &argv, 20)?;
                if journal_denied(&out.stderr) {
                    return Err(Problem::new(
                        "not_permitted",
                        "flynnosd's user cannot read the system journal; nothing was returned",
                    )
                    .fix(JOURNAL_FIX));
                }
                if out.status != 0 {
                    return Err(Problem::new(
                        "unavailable",
                        format!(
                            "journalctl exited {}; it said (untrusted text): {}",
                            out.status,
                            serde_json::to_string(&last_words(&out.stderr)).unwrap_or_default()
                        ),
                    ));
                }
                // everything is masked whole, before any cut
                let m = Masker::new(cx.creds.secret_values());
                let (lines, dropped) = clean_log(&m, &out.stdout, out.truncated);
                (
                    format!("{} log line(s) of {unit}", lines.len()),
                    json!({"unit": unit, "lines": lines.len(), "asked": n, "capped": capped,
                           "truncated": dropped, "text": lines.join("\n")}),
                )
            }
            "arcade.service.status" => {
                let units = Self::status_units(&s, args)?;
                let rows = self.show(&units)?;
                (
                    format!("{} unit(s) read", rows.len()),
                    json!({"units": rows}),
                )
            }
            "arcade.deploy.status" => ("deploy status read".to_owned(), self.deploy(&s)),
            "arcade.backup.now" => {
                // the same checks as the preview: the unit can have started since
                self.backup_state(&s)?;
                let argv: Vec<String> = ["start", "--no-block", "--no-ask-password", "--"]
                    .iter()
                    .map(|w| (*w).to_owned())
                    .chain(std::iter::once(s.backup_unit.clone()))
                    .collect();
                let out = self.runner.run("systemctl", &argv, 20)?;
                if out.status != 0 {
                    if start_denied(&out.stderr) {
                        return Err(Problem::new(
                            "not_permitted",
                            format!(
                                "flynnosd's user may not start {}; nothing was started",
                                s.backup_unit
                            ),
                        )
                        .fix(polkit_fix(&s.backup_unit)));
                    }
                    return Err(Problem::new(
                        "unavailable",
                        format!(
                            "systemctl start exited {}; it said (untrusted text): {}",
                            out.status,
                            serde_json::to_string(&last_words(&out.stderr)).unwrap_or_default()
                        ),
                    ));
                }
                (
                    format!(
                        "{} started; flynnosd stops for a few seconds while it exports",
                        s.backup_unit
                    ),
                    json!({"unit": s.backup_unit, "started": true,
                           "check": "arcade.service.status with this unit shows the result"}),
                )
            }
            other => {
                return Err(Problem::new(
                    "not_supported",
                    format!("{other} is not an op of arcade"),
                ));
            }
        };
        Ok(Outcome {
            summary,
            data,
            snapshot: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn cfg(settings: Value) -> DeviceConfig {
        let mut m = BTreeMap::new();
        if !settings.is_null() {
            m.insert("arcade".to_owned(), settings);
        }
        DeviceConfig {
            id: "arcade".into(),
            plugin: KIND.into(),
            native: None,
            ssh: None,
            settings: m,
        }
    }

    /// Every variant of a label in front of a key, as `kora-core` runs them.
    #[test]
    fn no_label_in_front_of_a_key_shows_its_value() {
        let v = ["plover", "Nqy5", "-juniper!"].concat();
        let words = [
            "token",
            "secret",
            "credentials",
            "password",
            "auth",
            "cookie",
            "api_key",
        ];
        let names = [
            "user_token",
            "x-api-key",
            "secret_key",
            "password",
            "clientSecret",
            "DBPASSWORD",
            "pw",
            "db_pass",
            "psk",
        ];
        let quotes = [("\"", "\""), ("'", "'"), ("\\\"", "\\\""), ("", "")];
        let mut shown = Vec::new();
        for word in words {
            for name in names {
                for (open, close) in quotes {
                    for sep in [": ", " = ", "=", ":"] {
                        for end in [close, ""] {
                            let line =
                                format!("bad {word}: {open}{name}{close}{sep}{open}{v}{end}");
                            if redact_pairs(&line).contains("Nqy5") {
                                shown.push(line);
                            }
                        }
                    }
                }
            }
        }
        assert!(
            shown.is_empty(),
            "{} shown, first: {:?}",
            shown.len(),
            &shown[..shown.len().min(12)]
        );
    }

    /// A label in front of a key: the value behind the key goes too
    /// (FT-1943).
    #[test]
    fn a_label_in_front_of_a_key_still_masks_the_keys_value() {
        let v = ["plover", "Nqy5", "-juniper!"].concat();
        for (line, want) in [
            (
                format!("invalid token: \"user_token\": \"{v}\""),
                format!("invalid token: \"{MASK}\": \"{MASK}\""),
            ),
            (
                format!("with secret: 'secret_key': '{v}"),
                format!("with secret: '{MASK}': '{MASK}"),
            ),
            // two escaped pairs: the text between them stays
            (
                format!(r#"\"api_key\": \"{v}\" secret: \"pw\": \"{v}\""#),
                format!(r#"\"api_key\": \"{MASK}\" secret: {MASK} \"{MASK}\""#),
            ),
        ] {
            assert_eq!(redact_pairs(&line), want, "{line}");
        }
        for line in [
            format!("unescaped secret: password = {v}"),
            format!("unescaped secret: password = \"{v}\""),
        ] {
            let out = redact_pairs(&line);
            assert!(!out.contains("Nqy5"), "{out} ({line})");
        }
    }

    #[test]
    fn settings_default_and_check_every_key() {
        let s = Settings::parse(&cfg(Value::Null)).unwrap();
        assert_eq!(s, Settings::default());
        assert!(s.units.iter().any(|u| u == "flynnosd.service"));
        let s = Settings::parse(&cfg(json!({"units": ["a.service"], "max_lines": 20,
            "backup_unit": "b.service", "bin_dir": "/opt/bin"})))
        .unwrap();
        assert_eq!(s.units, ["a.service"]);
        assert_eq!(s.max_lines, 20);
        for bad in [
            json!({"units": ["a;b.service"]}),
            json!({"units": ["noType"]}),
            json!({"units": ["a.service", "a.service"]}),
            json!({"units": "a.service"}),
            json!({"max_lines": 0}),
            json!({"max_lines": 501}),
            json!({"backup_unit": "reboot.target"}),
            json!({"backup_unit": "$(id).service"}),
            json!({"bin_dir": "relative/bin"}),
            json!({"typo": 1}),
        ] {
            assert!(Settings::parse(&cfg(bad.clone())).is_err(), "{bad}");
        }
        let mut c = cfg(Value::Null);
        c.settings.insert("eg4".into(), json!({}));
        assert!(Settings::parse(&c).is_err());
    }

    #[test]
    fn pairs_and_url_passwords_are_redacted_and_keys_stay() {
        for (input, want) in [
            ("login password=hunter2", "login password=[masked]"),
            (
                "{\"token\": \"abc123\", \"n\": 1}",
                "{\"token\": \"[masked]\", \"n\": 1}",
            ),
            ("client_secret: s3", "client_secret: [masked]"),
            ("API_KEY=xyz;next", "API_KEY=[masked];next"),
            (
                "db https://u:pw1@db.example/x",
                "db https://u:[masked]@db.example/x",
            ),
            ("no secrets here: just text", "no secrets here: just text"),
            ("the token was refreshed", "the token was refreshed"),
            ("password=", "password="),
            // values with spaces: quoted whole, unquoted up to the next pair
            (
                "password=\"my secret phrase\" next",
                "password=\"[masked]\" next",
            ),
            (
                "password=my secret phrase user=bob",
                "password=[masked] user=bob",
            ),
            ("password=my secret phrase", "password=[masked]"),
            (
                "{\"password\": \"a b\\\"c\", \"ok\": 1}",
                "{\"password\": \"[masked]\", \"ok\": 1}",
            ),
            ("'passwd': 'x y'", "'passwd': '[masked]'"),
        ] {
            assert_eq!(redact_pairs(input), want, "{input}");
        }
    }

    /// The shapes of kora-core's tests for FT-1560 and FT-1568; no half of
    /// the fake password may be left.
    #[test]
    fn shared_password_shapes_leave_nothing() {
        let (a, b) = ("Qm7x", "Lp2z");
        let v = [a, b].concat();
        let mut lines = Vec::new();
        for key in [
            "DB_PASS", "db_pass", "dbPass", "DBPASS", "pass", "PASS", "pw", "PW", "psk",
            "wifi_psk", "wifi-psk", "passcode", "PASSCODE",
        ] {
            lines.push(format!("{key}={v}"));
            lines.push(format!("start {key}: {v} done"));
            lines.push(format!("{{\"{key}\":\"{v}\",\"user\":\"bob\"}}"));
        }
        for flag in ["--pass", "--db-pass", "--psk", "--pw", "--passcode"] {
            lines.push(format!("tool {flag} {v} --verbose"));
        }
        for c in [",", ";", "&", "}", ",;&}"] {
            for key in [
                "password",
                "db_pass",
                "client_secret",
                "PGPASSWORD",
                "psk",
                "pwd",
            ] {
                lines.push(format!("{key}={a}{c}{b}"));
                lines.push(format!("{key}: {a}{c}{b}"));
                lines.push(format!("login {key}={a}{c}{b} failed"));
                lines.push(format!("{key}={c}{a}{b} next"));
            }
        }
        lines.push(format!("Password={a};{b};Database=app"));
        lines.push(format!("Cookie: theme={a}; sid={b}"));
        lines.push(format!("Set-Cookie: sid={a}; Path=/{b}; HttpOnly"));
        lines.push(format!("> cookie: a={a}, b={b}"));
        for line in lines {
            let out = redact_pairs(&line);
            assert!(!out.contains(a) && !out.contains(b), "{line} -> {out}");
        }
        for line in ["bypass: enabled", "first pass: ok", "pass=12 fail=0"] {
            assert_eq!(redact_pairs(line), line);
        }
    }

    /// The device's key list, and lines that stay.
    #[test]
    fn the_device_key_list_is_used() {
        let v = ["Qm7x", "Lp2z"].concat();
        for key in [
            "auth",
            "proxy_auth",
            "credential",
            "credentials",
            "session_id",
            "sessionid",
            "cookie",
            "access_key",
            "client-secret",
            "accessToken",
            "DBPASSWORD",
            "pwd",
        ] {
            for line in [format!("x {key}={v} y"), format!("{key}: {v}")] {
                let out = redact_pairs(&line);
                assert!(!out.contains(&v), "{line} -> {out}");
            }
        }
        for line in [
            "authorization denied",
            "author: someone",
            "auth failed for unit flynnosd.service",
        ] {
            assert_eq!(redact_pairs(line), line);
        }
    }

    #[test]
    fn auth_and_cookie_headers_are_masked_to_the_end_of_the_line() {
        for (input, want) in [
            (
                "Authorization: Basic dXNlcjpodW50ZXIy",
                "Authorization: [masked]",
            ),
            (
                "authorization: Digest username=\"u\", response=\"6629fae49393a053\"",
                "authorization: [masked]",
            ),
            (
                "Proxy-Authorization: Basic dXNlcjpodW50ZXIy",
                "Proxy-Authorization: [masked]",
            ),
            ("Authorization: token abc123", "Authorization: [masked]"),
            ("hdr authorization=Bearer x y", "hdr authorization=[masked]"),
            ("Cookie: a=b; session=SECRET", "Cookie: [masked]"),
            (
                "Set-Cookie: sid=abc; Path=/; HttpOnly",
                "Set-Cookie: [masked]",
            ),
            ("cookie jar is empty", "cookie jar is empty"),
        ] {
            assert_eq!(redact_pairs(input), want, "{input}");
        }
    }

    #[test]
    fn logs_are_masked_cut_and_capped() {
        let m = Masker::new(["swordfish-0123456789".to_owned()]);
        let raw = format!(
            "a swordfish-0123456789\nb Bearer abcDEF123456ghiJKL789\nc ghp_abcdefghijklmnopqrstuvwxyz0123456789\n-- No entries --\nd {}\n",
            "x".repeat(1000)
        );
        let (lines, dropped) = clean_log(&m, &raw, false);
        assert!(!dropped);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "a [masked]");
        assert_eq!(lines[1], "b Bearer [masked]");
        assert_eq!(lines[2], "c [masked]");
        assert!(lines[3].ends_with("[cut]") && lines[3].chars().count() < 420);
        // over the total: the oldest go first, the newest stay
        let many: String = (0..500)
            .map(|i| format!("line {i} {}\n", "y".repeat(40)))
            .collect();
        let (lines, dropped) = clean_log(&m, &many, false);
        assert!(dropped);
        assert!(lines.last().unwrap().starts_with("line 499"));
        assert!(lines.iter().map(|l| l.chars().count() + 1).sum::<usize>() <= MAX_LOG_CHARS);
        // output cut by the runner: the partial last line and a partial secret go
        let (lines, dropped) = clean_log(&m, "ok\nthen swordfish-01", true);
        assert!(dropped);
        assert_eq!(lines, ["ok"]);
    }

    #[test]
    fn show_output_becomes_rows() {
        let out = "Id=flynnosd.service\nLoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nNRestarts=2\nMemoryCurrent=52428800\nActiveEnterTimestamp=@1733700000\nStateChangeTimestamp=@1733700001\n\nId=nope.service\nLoadState=not-found\nActiveState=inactive\nSubState=dead\nResult=success\nNRestarts=0\nMemoryCurrent=[not set]\nActiveEnterTimestamp=\nStateChangeTimestamp=\n";
        let r = parse_show(out);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["unit"], "flynnosd.service");
        assert_eq!(r[0]["sub"], "running");
        assert_eq!(r[0]["restarts"], 2);
        assert_eq!(r[0]["memory_bytes"], 52_428_800);
        assert_eq!(r[0]["since_ms"], 1_733_700_000_000i64);
        assert_eq!(r[1]["load"], "not-found");
        assert!(r[1]["memory_bytes"].is_null() && r[1]["since_ms"].is_null());
        let max = format!("Id=x.service\nMemoryCurrent={}\n", u64::MAX);
        assert!(parse_show(&max)[0]["memory_bytes"].is_null());
    }

    #[test]
    fn build_file_and_denials_are_read() {
        assert_eq!(
            parse_build("3f786850e387550fdab836ed7e6dc881de23001b 1765000000\n"),
            Some((
                "3f786850e387550fdab836ed7e6dc881de23001b".into(),
                1_765_000_000
            ))
        );
        assert_eq!(parse_build("not-a-sha 1"), None);
        assert_eq!(parse_build("abcdef1"), None);
        assert!(journal_denied(
            "Hint: You are currently not seeing messages from other users and the system."
        ));
        assert!(!journal_denied(""));
        assert!(start_denied("Failed to start x.service: Access denied"));
        assert!(start_denied("Interactive authentication required."));
        assert!(!start_denied("Unit x.service not found."));
        assert!(polkit_fix("sea-backup.service").contains("\"sea-backup.service\""));
    }

    #[test]
    fn unit_names_are_plain_and_a_service_is_only_a_service() {
        for ok in ["ssh.service", "getty@tty1.service", "a", "x_y-z.1"] {
            assert!(valid_unit(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            ".x",
            "a b",
            "a;b",
            "a/b",
            "$(id)",
            &"x".repeat(65),
        ] {
            assert!(!valid_unit(bad), "{bad}");
        }
        assert!(valid_service("getty@tty1.service"));
        for bad in [
            "reboot.target",
            "ssh.socket",
            "ssh",
            "x.timer",
            ".service",
            "a b.service",
        ] {
            assert!(!valid_service(bad), "{bad}");
        }
    }

    #[test]
    fn programs_are_two_and_found_only_in_fixed_dirs() {
        assert_eq!(program_path("sh").unwrap_err().code, "internal_error");
        assert_eq!(
            program_path("/usr/bin/journalctl").unwrap_err().code,
            "internal_error"
        );
    }
}
