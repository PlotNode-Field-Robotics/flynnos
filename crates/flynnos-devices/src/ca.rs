//! The SSH certificate authority (devices.md §9.1, §9.2), on the system's own
//! `ssh-keygen` (Q8: no Rust SSH library).
//!
//! - **15-minute certificates**: `-V -5m:+15m` (valid from five minutes ago
//!   for clock skew, for fifteen minutes). Expiry is only checked at login,
//!   so a session that is running is not cut when its cert ends.
//! - **One principal per job**: `<device>-ops`, `<device>-logs`,
//!   `<device>-shell`. Every cert starts from `-O clear` (no pty, no
//!   forwarding, no user rc) and carries `source-address=<ARCADE>`; ops and
//!   logs certs also carry a `force-command`.
//! - **A fresh key pair per cert**, kept in a private run dir and deleted
//!   after an hour. The CA key never leaves its own directory.
//! - **Cache and renewal**: [`CertCache`] hands out the cert it holds for a
//!   (device, kind) until fewer than two minutes remain, then signs a new one
//!   before any new connection.
//!
//! The CA key is a file here (0600). A hardware key (non-exportable, used as
//! a signing oracle, §9.2) is the next step: [`CaKey`] is where it plugs in.

use crate::config::valid_id;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

/// `ssh-keygen -V`: from five minutes ago (clock skew) to fifteen minutes on.
pub const VALIDITY: &str = "-5m:+15m";
/// How long a cert is good for after it is issued, in seconds.
pub const LIFE_S: i64 = 15 * 60;
/// A cached cert with fewer seconds left than this is replaced.
pub const RENEW_BEFORE_S: i64 = 120;
/// Issued key pairs are deleted after this many seconds.
const KEEP_FILES_S: u64 = 3600;

/// The jobs a principal does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Typed ops: the forced command is the runner.
    Ops,
    /// Log pulls: the forced command is the log exporter.
    Logs,
    /// Any command (the `shell` tool, a later step): no forced command.
    Shell,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Ops => "ops",
            Kind::Logs => "logs",
            Kind::Shell => "shell",
        }
    }
}

/// The principal named in the cert: `<device>-<kind>`.
pub fn principal(device: &str, kind: Kind) -> String {
    format!("{device}-{}", kind.as_str())
}

#[derive(Debug, PartialEq, Eq)]
pub enum CaError {
    /// An argument that could not be used safely.
    Bad(String),
    /// `ssh-keygen` is not installed, or failed.
    Tool(String),
    Io(String),
}

impl std::fmt::Display for CaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CaError::Bad(m) | CaError::Tool(m) | CaError::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for CaError {}

fn io(e: std::io::Error) -> CaError {
    CaError::Io(e.to_string())
}

/// What a program printed and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOut {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a program (so tests can see the command line, and so the system
/// tools are the only thing that touches keys).
pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> Result<RunOut, CaError>;
}

/// Where the OpenSSH tools may be. A fixed list, never `PATH`: the service
/// must not run an `ssh` or `ssh-keygen` that something else put first.
const TOOL_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/local/bin", "/opt/homebrew/bin"];

/// The absolute path of an OpenSSH tool, or why there is none.
pub fn tool_path(name: &str) -> Result<PathBuf, CaError> {
    if !matches!(name, "ssh" | "ssh-keygen") {
        return Err(CaError::Bad(format!("{name} is not a tool this runs")));
    }
    TOOL_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            CaError::Tool(format!(
                "{name} was not found in {} (install the OpenSSH client)",
                TOOL_DIRS.join(", ")
            ))
        })
}

/// Check at start that both tools are there.
pub fn check_tools() -> Result<(), CaError> {
    tool_path("ssh")?;
    tool_path("ssh-keygen")?;
    Ok(())
}

/// The real thing: `std::process::Command`, no shell, absolute tool paths.
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<RunOut, CaError> {
        let o = Command::new(tool_path(program)?)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    CaError::Tool(format!(
                        "{program} is not installed (OpenSSH client tools are needed)"
                    ))
                } else {
                    io(e)
                }
            })?;
        Ok(RunOut {
            status: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        })
    }
}

/// Where the CA's private key lives.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CaKey {
    /// A key file, 0600 (ssh-keygen refuses a looser one). Used in tests and
    /// until the hardware key is in place.
    File(PathBuf),
}

/// What goes into every cert besides the principal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertPolicy {
    /// ARCADE's address(es): `source-address=`, comma separated, so a stolen
    /// cert is useless from anywhere else.
    pub source_address: String,
    /// The forced command of `-ops` certs (the runner on the device).
    pub ops_command: String,
    /// The forced command of `-logs` certs (the log exporter).
    pub logs_command: String,
}

impl CertPolicy {
    fn check(&self) -> Result<(), CaError> {
        let addr_ok = !self.source_address.is_empty()
            && self
                .source_address
                .chars()
                .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':' | '/' | ','));
        if !addr_ok {
            return Err(CaError::Bad(
                "source_address is addresses or CIDRs (digits, hex, . : / ,), comma separated"
                    .into(),
            ));
        }
        for c in [&self.ops_command, &self.logs_command] {
            if c.is_empty() || c.chars().any(char::is_control) || c.contains(',') {
                return Err(CaError::Bad(
                    "a forced command is text with no commas or control characters".into(),
                ));
            }
        }
        Ok(())
    }
}

/// An issued cert and the key it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cert {
    pub device: String,
    pub kind: Kind,
    pub principal: String,
    pub key_id: String,
    pub serial: u64,
    /// the private key file of this cert (0600)
    pub key_path: PathBuf,
    pub cert_path: PathBuf,
    pub issued_ms: i64,
    /// when it stops being accepted at login
    pub expires_ms: i64,
}

impl Cert {
    /// Seconds of life left at `now_ms`.
    pub fn remaining_s(&self, now_ms: i64) -> i64 {
        (self.expires_ms - now_ms) / 1000
    }
}

/// The signer.
pub struct Ca {
    key: CaKey,
    /// the CA's own directory (key, serial counter)
    dir: PathBuf,
    /// issued key pairs
    run: PathBuf,
    policy: CertPolicy,
    runner: Arc<dyn Runner>,
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    serial_lock: Mutex<()>,
}

fn private_dir(p: &Path) -> Result<(), CaError> {
    match fs::metadata(p) {
        Ok(m) if m.is_dir() => {
            if m.mode() & 0o077 != 0 {
                return Err(CaError::Bad(format!(
                    "{} must be mode 0700 (it is {:o})",
                    p.display(),
                    m.mode() & 0o777
                )));
            }
            Ok(())
        }
        Ok(_) => Err(CaError::Bad(format!("{} is not a directory", p.display()))),
        Err(_) => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)
            .map_err(io),
    }
}

fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Ca {
    /// Create a new CA key (ed25519, no passphrase) in `dir`. Refuses to
    /// replace one.
    pub fn init(dir: &Path, runner: &dyn Runner) -> Result<CaKey, CaError> {
        private_dir(dir)?;
        let key = dir.join("ca");
        if key.exists() {
            return Err(CaError::Bad(format!(
                "{} already holds a CA key",
                dir.display()
            )));
        }
        let out = runner.run(
            "ssh-keygen",
            &[
                "-q".into(),
                "-t".into(),
                "ed25519".into(),
                "-N".into(),
                String::new(),
                "-C".into(),
                "flynnos-user-ca".into(),
                "-f".into(),
                arg(&key),
            ],
        )?;
        if out.status != 0 {
            return Err(CaError::Tool(format!(
                "ssh-keygen failed: {}",
                out.stderr.trim()
            )));
        }
        Ok(CaKey::File(key))
    }

    /// Open the signer. `dir` holds the CA's serial counter; `run` is where
    /// issued key pairs go (both private directories).
    pub fn open(
        key: CaKey,
        dir: &Path,
        run: &Path,
        policy: CertPolicy,
        runner: Arc<dyn Runner>,
        now: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    ) -> Result<Ca, CaError> {
        policy.check()?;
        private_dir(dir)?;
        private_dir(run)?;
        let CaKey::File(p) = &key;
        let m = fs::metadata(p).map_err(|e| CaError::Io(format!("CA key {}: {e}", p.display())))?;
        if m.mode() & 0o077 != 0 {
            return Err(CaError::Bad(format!(
                "CA key {} must be mode 0600",
                p.display()
            )));
        }
        Ok(Ca {
            key,
            dir: dir.to_owned(),
            run: run.to_owned(),
            policy,
            runner,
            now: now.unwrap_or_else(|| Arc::new(system_now)),
            serial_lock: Mutex::new(()),
        })
    }

    /// The CA's public key line, for `TrustedUserCAKeys` on a device.
    pub fn public_key(&self) -> Result<String, CaError> {
        let CaKey::File(p) = &self.key;
        let mut pubp = p.clone().into_os_string();
        pubp.push(".pub");
        fs::read_to_string(&pubp)
            .map(|s| s.trim().to_owned())
            .map_err(io)
    }

    /// The CA key's fingerprint (`SHA256:...`).
    pub fn fingerprint(&self) -> Result<String, CaError> {
        let CaKey::File(p) = &self.key;
        let mut pubp = p.clone().into_os_string();
        pubp.push(".pub");
        let o = self.runner.run(
            "ssh-keygen",
            &["-l".into(), "-f".into(), arg(Path::new(&pubp))],
        )?;
        if o.status != 0 {
            return Err(CaError::Tool(o.stderr.trim().to_owned()));
        }
        o.stdout
            .split_whitespace()
            .nth(1)
            .map(str::to_owned)
            .ok_or_else(|| CaError::Tool("unexpected ssh-keygen output".into()))
    }

    /// The next serial: a counter in the CA's directory, never reused. A
    /// counter file that is there but unreadable is an error, not a restart
    /// at 1 (a serial must never repeat). Two processes take turns through a
    /// lock file made with O_EXCL.
    fn next_serial(&self) -> Result<u64, CaError> {
        let _g = self.serial_lock.lock().unwrap_or_else(|e| e.into_inner());
        let lock = self.dir.join("serial.lock");
        let started = std::time::Instant::now();
        let _file_lock = loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&lock)
            {
                Ok(_) => break SerialLock(lock.clone()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // a lock left by a crash is old: take it over
                    let stale = fs::metadata(&lock)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|d| d.as_secs() > 30);
                    if stale {
                        let _ = fs::remove_file(&lock);
                    } else if started.elapsed().as_secs() > 10 {
                        return Err(CaError::Io("the serial counter is locked".into()));
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
                Err(e) => return Err(io(e)),
            }
        };
        let p = self.dir.join("serial");
        let last: u64 = match fs::read_to_string(&p) {
            Ok(t) => t.trim().parse().map_err(|_| {
                CaError::Bad(format!(
                    "{} is not a number; refusing to guess the next serial",
                    p.display()
                ))
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(io(e)),
        };
        let next = last + 1;
        let tmp = self.dir.join("serial.tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(io)?;
        f.write_all(next.to_string().as_bytes()).map_err(io)?;
        f.sync_all().map_err(io)?;
        fs::rename(&tmp, &p).map_err(io)?;
        Ok(next)
    }

    /// The `ssh-keygen -s` command line for a cert (public so a test can see
    /// exactly what is asked of the tool).
    pub fn sign_args(&self, device: &str, kind: Kind, serial: u64, pubkey: &Path) -> Vec<String> {
        let CaKey::File(ca) = &self.key;
        let mut a: Vec<String> = vec![
            "-q".into(),
            "-s".into(),
            arg(ca),
            "-I".into(),
            format!("flynnos:{device}:{}:{serial}", kind.as_str()),
            "-n".into(),
            principal(device, kind),
            "-V".into(),
            VALIDITY.into(),
            "-z".into(),
            serial.to_string(),
            // no pty, no forwarding, no user rc: only what is added below
            "-O".into(),
            "clear".into(),
            "-O".into(),
            format!("source-address={}", self.policy.source_address),
        ];
        let forced = match kind {
            Kind::Ops => Some(&self.policy.ops_command),
            Kind::Logs => Some(&self.policy.logs_command),
            Kind::Shell => None,
        };
        if let Some(c) = forced {
            a.push("-O".into());
            a.push(format!("force-command={c}"));
        }
        a.push(arg(pubkey));
        a
    }

    /// Sign a new cert for (`device`, `kind`) with a fresh key pair.
    pub fn issue(&self, device: &str, kind: Kind) -> Result<Cert, CaError> {
        if !valid_id(device) {
            return Err(CaError::Bad(format!("{device:?} is not a device id")));
        }
        let serial = self.next_serial()?;
        let now = (self.now)();
        self.purge_old();
        let base = self.run.join(format!("s{serial}"));
        let keygen = self.runner.run(
            "ssh-keygen",
            &[
                "-q".into(),
                "-t".into(),
                "ed25519".into(),
                "-N".into(),
                String::new(),
                "-C".into(),
                format!("flynnos-{device}-{}", kind.as_str()),
                "-f".into(),
                arg(&base),
            ],
        )?;
        if keygen.status != 0 {
            return Err(CaError::Tool(format!(
                "ssh-keygen (new key) failed: {}",
                keygen.stderr.trim()
            )));
        }
        let mut pubp = base.clone().into_os_string();
        pubp.push(".pub");
        let sign = self.runner.run(
            "ssh-keygen",
            &self.sign_args(device, kind, serial, Path::new(&pubp)),
        );
        let sign = match sign {
            Ok(o) if o.status == 0 => o,
            Ok(o) => {
                self.remove_pair(&base);
                return Err(CaError::Tool(format!(
                    "signing failed: {}",
                    o.stderr.trim()
                )));
            }
            Err(e) => {
                self.remove_pair(&base);
                return Err(e);
            }
        };
        let _ = sign;
        let mut cert = base.clone().into_os_string();
        cert.push("-cert.pub");
        Ok(Cert {
            device: device.to_owned(),
            kind,
            principal: principal(device, kind),
            key_id: format!("flynnos:{device}:{}:{serial}", kind.as_str()),
            serial,
            key_path: base,
            cert_path: PathBuf::from(cert),
            issued_ms: now,
            expires_ms: now + LIFE_S * 1000,
        })
    }

    fn remove_pair(&self, base: &Path) {
        for suffix in ["", ".pub", "-cert.pub"] {
            let mut p = base.to_path_buf().into_os_string();
            p.push(suffix);
            let _ = fs::remove_file(PathBuf::from(p));
        }
    }

    /// Delete issued key pairs older than an hour (by file time).
    fn purge_old(&self) {
        let Ok(rd) = fs::read_dir(&self.run) else {
            return;
        };
        let now = std::time::SystemTime::now();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let issued =
                name.starts_with('s') && name[1..].starts_with(|c: char| c.is_ascii_digit());
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|d| d.as_secs() > KEEP_FILES_S);
            if issued && old {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// The serial counter's lock file, removed when it drops.
struct SerialLock(PathBuf);

impl Drop for SerialLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Hands out certs, renewing before they run low.
pub struct CertCache {
    ca: Ca,
    held: Mutex<BTreeMap<(String, Kind), Cert>>,
}

impl CertCache {
    pub fn new(ca: Ca) -> CertCache {
        CertCache {
            ca,
            held: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn ca(&self) -> &Ca {
        &self.ca
    }

    /// The cert for (`device`, `kind`): the one held, if it has at least
    /// [`RENEW_BEFORE_S`] left, else a new one. Called before every new
    /// connection.
    pub fn get(&self, device: &str, kind: Kind) -> Result<Cert, CaError> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let now = (self.ca.now)();
        let key = (device.to_owned(), kind);
        if let Some(c) = held.get(&key)
            && c.remaining_s(now) >= RENEW_BEFORE_S
        {
            return Ok(c.clone());
        }
        let c = self.ca.issue(device, kind)?;
        // The old cert's files stay: a connection that began a moment ago may
        // still be reading them. They are purged by age, with the others.
        held.insert(key, c.clone());
        Ok(c)
    }
}

/// What `ssh-keygen -L` says about a cert, for tests and `ca status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertInfo {
    pub key_id: String,
    pub serial: u64,
    pub principals: Vec<String>,
    /// seconds between "Valid: from" and "to"
    pub valid_span_s: i64,
    pub critical_options: Vec<String>,
    pub extensions: Vec<String>,
    pub signing_ca: String,
}

/// Seconds since 1970 of `YYYY-MM-DDTHH:MM:SS` (read as UTC: only used for
/// the difference of two such times).
fn civil_s(t: &str) -> Option<i64> {
    let (d, h) = t.split_once('T')?;
    let mut dp = d.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, day) = (dp.next()??, dp.next()??, dp.next()??);
    let mut hp = h.split(':').map(|x| x.parse::<i64>().ok());
    let (hh, mm, ss) = (hp.next()??, hp.next()??, hp.next()??);
    // days from civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Read the output of `ssh-keygen -L -f <cert>`.
pub fn parse_cert_info(text: &str) -> Option<CertInfo> {
    let mut info = CertInfo {
        key_id: String::new(),
        serial: 0,
        principals: vec![],
        valid_span_s: 0,
        critical_options: vec![],
        extensions: vec![],
        signing_ca: String::new(),
    };
    #[derive(PartialEq)]
    enum Sec {
        None,
        Principals,
        Critical,
        Ext,
    }
    let mut sec = Sec::None;
    for line in text.lines() {
        let t = line.trim();
        // header lines are indented 8 spaces, the items under them 16
        let indented = line.starts_with("                ");
        if indented {
            match sec {
                Sec::Principals => info.principals.push(t.to_owned()),
                Sec::Critical => info.critical_options.push(t.to_owned()),
                Sec::Ext => info.extensions.push(t.to_owned()),
                Sec::None => {}
            }
            continue;
        }
        sec = Sec::None;
        if let Some(r) = t.strip_prefix("Key ID: ") {
            info.key_id = r.trim_matches('"').to_owned();
        } else if let Some(r) = t.strip_prefix("Serial: ") {
            info.serial = r.trim().parse().ok()?;
        } else if let Some(r) = t.strip_prefix("Signing CA: ") {
            info.signing_ca = r.split_whitespace().nth(1).unwrap_or("").to_owned();
        } else if let Some(r) = t.strip_prefix("Valid: from ") {
            let (a, b) = r.split_once(" to ")?;
            info.valid_span_s = civil_s(b.trim())? - civil_s(a.trim())?;
        } else if t == "Principals:" {
            sec = Sec::Principals;
        } else if t == "Critical Options:" {
            sec = Sec::Critical;
        } else if t == "Extensions:" {
            sec = Sec::Ext;
        }
        // "Extensions: (none)" and "Critical Options: (none)" list nothing
    }
    (!info.key_id.is_empty()).then_some(info)
}

/// `ssh-keygen -L` on a cert file.
pub fn describe(runner: &dyn Runner, cert: &Path) -> Result<CertInfo, CaError> {
    let o = runner.run("ssh-keygen", &["-L".into(), "-f".into(), arg(cert)])?;
    if o.status != 0 {
        return Err(CaError::Tool(o.stderr.trim().to_owned()));
    }
    parse_cert_info(&o.stdout).ok_or_else(|| CaError::Tool("could not read the certificate".into()))
}
