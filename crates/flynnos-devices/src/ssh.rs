//! Running a command on a device over the system's own `ssh` (Q8), with a
//! short-lived certificate (devices.md §9.1).
//!
//! - **Connection reuse**: `ControlMaster=auto` and `ControlPersist`, with
//!   a `ControlPath` per device, principal **and cert serial** (a shell
//!   master must never be shared with an ops master, and a master opened
//!   with an old cert is never reused after renewal). `ControlPersist` is
//!   never longer than the cert's remaining life, and when a renewed cert
//!   takes over, the old master is told to stop (not exit: running sessions finish), because a busy master would
//!   otherwise outlive its cert.
//! - **Nothing from the user's own ssh setup**: `-F /dev/null`, no agent,
//!   `IdentitiesOnly`, only the cert's key, `BatchMode` (never a prompt),
//!   no forwarding, no tty, strict host keys from one known-hosts file.
//! - The remote command is joined by ssh with spaces and read by the device's
//!   forced command, which allows only its own verbs. The plugin passes only
//!   words of `[A-Za-z0-9._@:=/-]`.

use crate::ca::Cert;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The longest idle time a connection is kept for, in seconds.
pub const PERSIST_MAX_S: i64 = 600;
/// The most output kept from a command, per stream.
pub const MAX_OUTPUT: usize = 1 << 20;
/// A unix socket path must fit in 104 bytes (macOS); stay under it.
pub const MAX_CONTROL_PATH: usize = 100;

/// Where and as whom to connect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The one file of trusted host keys (`UserKnownHostsFile`).
    pub known_hosts: PathBuf,
    /// Where control sockets go.
    pub control_dir: PathBuf,
}

/// What a command printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecOut {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    /// Output went over [`MAX_OUTPUT`] and was cut: the end may be the
    /// start of something that is not all here.
    pub truncated: bool,
}

/// Runs one command on a device with a cert. Tests use a fake.
pub trait SshExec: Send + Sync {
    fn exec(
        &self,
        target: &SshTarget,
        cert: &Cert,
        now_ms: i64,
        command: &[String],
        timeout_s: u32,
    ) -> Result<ExecOut, String>;
}

/// The start of the message of a command that ran out of time. The command
/// may still be running on the device.
pub const TIMEOUT: &str = "timeout: ";

/// The control socket of (device, principal, cert serial): a short name from
/// a hash, so the path stays under the socket limit whatever the names are.
pub fn control_path(dir: &Path, device: &str, principal: &str, serial: u64) -> PathBuf {
    let h = disc_sha256::sha256(format!("{device}:{principal}:{serial}").as_bytes());
    let name: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    dir.join(format!("cm-{name}"))
}

/// Does a control path under `dir` fit a unix socket?
pub fn control_dir_fits(dir: &Path) -> bool {
    dir.as_os_str().len() + 1 + "cm-".len() + 16 <= MAX_CONTROL_PATH
}

/// `ControlPersist` seconds: at most [`PERSIST_MAX_S`], never more than the
/// cert has left, at least one.
pub fn control_persist_s(remaining_s: i64) -> i64 {
    remaining_s.clamp(1, PERSIST_MAX_S)
}

/// The `ssh` arguments for one command.
pub fn ssh_args(t: &SshTarget, cert: &Cert, now_ms: i64, command: &[String]) -> Vec<String> {
    let o = |k: &str, v: String| ["-o".to_owned(), format!("{k}={v}")];
    let mut a: Vec<String> = vec!["-F".into(), "/dev/null".into(), "-T".into(), "-q".into()];
    for (k, v) in [
        ("BatchMode", "yes".to_owned()),
        ("IdentitiesOnly", "yes".into()),
        ("IdentityAgent", "none".into()),
        ("StrictHostKeyChecking", "yes".into()),
        (
            "UserKnownHostsFile",
            t.known_hosts.to_string_lossy().into_owned(),
        ),
        ("GlobalKnownHostsFile", "/dev/null".into()),
        ("ConnectTimeout", "10".into()),
        ("ServerAliveInterval", "15".into()),
        ("ServerAliveCountMax", "3".into()),
        ("ForwardAgent", "no".into()),
        ("ForwardX11", "no".into()),
        ("ClearAllForwardings", "yes".into()),
        ("RequestTTY", "no".into()),
        ("ControlMaster", "auto".into()),
        (
            "ControlPath",
            control_path(&t.control_dir, &cert.device, &cert.principal, cert.serial)
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "ControlPersist",
            control_persist_s(cert.remaining_s(now_ms)).to_string(),
        ),
        (
            "CertificateFile",
            cert.cert_path.to_string_lossy().into_owned(),
        ),
    ] {
        a.extend(o(k, v));
    }
    a.extend([
        "-i".into(),
        cert.key_path.to_string_lossy().into_owned(),
        "-p".into(),
        t.port.to_string(),
        "-l".into(),
        t.user.clone(),
        "--".into(),
        t.host.clone(),
    ]);
    a.extend(command.iter().cloned());
    a
}

/// The real `ssh`.
#[derive(Default)]
pub struct SystemSsh {
    /// (device, principal) -> the serial its live master was opened with.
    masters: std::sync::Mutex<std::collections::BTreeMap<(String, String), u64>>,
}

impl SystemSsh {
    /// Refuses to start without an OpenSSH client at a fixed path.
    pub fn new() -> Result<SystemSsh, String> {
        crate::ca::tool_path("ssh").map_err(|e| e.to_string())?;
        Ok(SystemSsh::default())
    }

    /// Tell the master of (device, principal, serial) to go, best effort.
    fn close_master(t: &SshTarget, device: &str, principal: &str, serial: u64, how: Close) {
        let Ok(ssh) = crate::ca::tool_path("ssh") else {
            return;
        };
        let _ = Command::new(ssh)
            .args(close_args(t, device, principal, serial, how))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// How to end a master.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    /// A renewed cert took over: refuse new sessions and let the running
    /// ones finish (`-O stop`). A busy op, say a 15-minute package upgrade,
    /// must never be cut by an unrelated read that happened to renew.
    Renewal,
    /// The command timed out: end the master and its sessions (`-O exit`).
    Timeout,
}

/// The `ssh` arguments that end a master.
pub fn close_args(
    t: &SshTarget,
    device: &str,
    principal: &str,
    serial: u64,
    how: Close,
) -> Vec<String> {
    let op = match how {
        Close::Renewal => "stop",
        Close::Timeout => "exit",
    };
    let cp = control_path(&t.control_dir, device, principal, serial);
    vec![
        "-F".into(),
        "/dev/null".into(),
        "-q".into(),
        "-O".into(),
        op.into(),
        "-o".into(),
        format!("ControlPath={}", cp.display()),
        "-p".into(),
        t.port.to_string(),
        "-l".into(),
        t.user.clone(),
        "--".into(),
        t.host.clone(),
    ]
}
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

impl SshExec for SystemSsh {
    fn exec(
        &self,
        target: &SshTarget,
        cert: &Cert,
        now_ms: i64,
        command: &[String],
        timeout_s: u32,
    ) -> Result<ExecOut, String> {
        // a renewed cert starts a new master; end the one the old cert opened
        let old = {
            let mut m = self.masters.lock().unwrap_or_else(|e| e.into_inner());
            m.insert((cert.device.clone(), cert.principal.clone()), cert.serial)
                .filter(|s| *s != cert.serial)
        };
        if let Some(old) = old {
            SystemSsh::close_master(target, &cert.device, &cert.principal, old, Close::Renewal);
        }
        let ssh = crate::ca::tool_path("ssh").map_err(|e| e.to_string())?;
        let mut child = Command::new(ssh)
            .args(ssh_args(target, cert, now_ms, command))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run ssh: {e}"))?;
        let out = drain(child.stdout.take().ok_or("no stdout")?);
        let err = drain(child.stderr.take().ok_or("no stderr")?);
        let deadline = Instant::now() + Duration::from_secs(u64::from(timeout_s));
        let status = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(s) => break s,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    // closing the master ends the remote session too, which
                    // is the best this side can do to stop the job
                    SystemSsh::close_master(
                        target,
                        &cert.device,
                        &cert.principal,
                        cert.serial,
                        Close::Timeout,
                    );
                    return Err(format!(
                        "{TIMEOUT}the command did not finish in {timeout_s} s; ssh was stopped, but the job may still be running on the device"
                    ));
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let text = |h: std::thread::JoinHandle<(Vec<u8>, bool)>| {
            let (b, cut) = h.join().unwrap_or_default();
            (String::from_utf8_lossy(&b).into_owned(), cut)
        };
        let (stdout, c1) = text(out);
        let (stderr, c2) = text(err);
        Ok(ExecOut {
            status: status.code().unwrap_or(-1),
            stdout,
            stderr,
            truncated: c1 || c2,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ca::Kind;

    fn cert(expires_ms: i64) -> Cert {
        Cert {
            device: "nuc".into(),
            kind: Kind::Ops,
            principal: "nuc-ops".into(),
            key_id: "k".into(),
            serial: 4,
            key_path: "/run/s4".into(),
            cert_path: "/run/s4-cert.pub".into(),
            issued_ms: 0,
            expires_ms,
        }
    }

    fn target() -> SshTarget {
        SshTarget {
            host: "nuc.example".into(),
            port: 2222,
            user: "flynnos".into(),
            known_hosts: "/data/known_hosts".into(),
            control_dir: "/data/run".into(),
        }
    }

    #[test]
    fn persist_never_outlives_the_cert() {
        assert_eq!(control_persist_s(900), 600);
        assert_eq!(control_persist_s(130), 130);
        assert_eq!(control_persist_s(0), 1);
        assert_eq!(control_persist_s(-50), 1);
    }

    #[test]
    fn renewal_stops_the_old_master_it_never_exits_it() {
        let t = SshTarget {
            host: "h".into(),
            port: 22,
            user: "flynnos".into(),
            known_hosts: "/k".into(),
            control_dir: "/d".into(),
        };
        let r = close_args(&t, "nuc", "nuc-ops", 3, Close::Renewal);
        let o = r.iter().position(|a| a == "-O").unwrap();
        assert_eq!(r[o + 1], "stop");
        assert!(!r.iter().any(|a| a == "exit"));
        // only a timeout ends the sessions too
        let x = close_args(&t, "nuc", "nuc-ops", 3, Close::Timeout);
        assert_eq!(x[x.iter().position(|a| a == "-O").unwrap() + 1], "exit");
        // both name the old serial's socket
        assert!(r.contains(&format!(
            "ControlPath={}",
            control_path(Path::new("/d"), "nuc", "nuc-ops", 3).display()
        )));
    }

    #[test]
    fn each_principal_has_its_own_short_control_path() {
        let d = Path::new("/data/run");
        let a = control_path(d, "nuc", "nuc-ops", 1);
        assert_eq!(a, control_path(d, "nuc", "nuc-ops", 1));
        assert_ne!(a, control_path(d, "nuc", "nuc-shell", 1));
        assert_ne!(a, control_path(d, "two", "two-ops", 1));
        // a renewed cert never lands on the old master's socket
        assert_ne!(a, control_path(d, "nuc", "nuc-ops", 2));
        assert!(a.as_os_str().len() <= MAX_CONTROL_PATH);
        assert!(control_dir_fits(d));
        assert!(!control_dir_fits(Path::new(&format!(
            "/{}",
            "x".repeat(90)
        ))));
    }

    #[test]
    fn the_command_line_closes_every_door_but_the_one_command() {
        let a = ssh_args(&target(), &cert(600_000), 0, &["disk.usage".into()]);
        let s = a.join(" ");
        for want in [
            "-F /dev/null",
            "-T",
            "BatchMode=yes",
            "IdentitiesOnly=yes",
            "IdentityAgent=none",
            "StrictHostKeyChecking=yes",
            "UserKnownHostsFile=/data/known_hosts",
            "GlobalKnownHostsFile=/dev/null",
            "ForwardAgent=no",
            "ClearAllForwardings=yes",
            "RequestTTY=no",
            "ControlMaster=auto",
            "ControlPersist=600",
            "CertificateFile=/run/s4-cert.pub",
            "-i /run/s4",
            "-p 2222",
            "-l flynnos",
            "-- nuc.example disk.usage",
        ] {
            assert!(s.contains(want), "missing {want}: {s}");
        }
        assert!(s.contains(&format!(
            "ControlPath={}",
            control_path(Path::new("/data/run"), "nuc", "nuc-ops", 4).display()
        )));
        // a cert with 90 seconds left: the master lives no longer than that
        let a = ssh_args(&target(), &cert(90_000), 0, &["x".into()]);
        assert!(a.join(" ").contains("ControlPersist=90"));
        // the host is after `--`, so a host can never be read as an option
        let i = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[i + 1], "nuc.example");
    }
}
