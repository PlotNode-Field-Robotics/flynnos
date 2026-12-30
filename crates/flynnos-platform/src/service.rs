//! Install, uninstall and status of the FlynnOS background service.
//!
//! - macOS: a launchd **user agent** (`~/Library/LaunchAgents/<label>.plist`),
//!   loaded into the user's `gui/<uid>` domain. No root needed.
//! - Linux (ARCADE): a hardened **systemd system unit**
//!   (`/etc/systemd/system/flynnosd.service`) running as a dedicated `flynnos`
//!   user. Needs root to install.
//!
//! The unit and plist *text* comes from pure functions ([`launchd_plist`],
//! [`systemd_unit`]) pinned by golden files; the install steps around them run
//! `launchctl` / `systemctl` and are thin.

use crate::paths;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The launchd label.
pub const LAUNCHD_LABEL: &str = "io.plotnode.flynnosd";
/// The systemd unit name.
pub const SYSTEMD_UNIT: &str = "flynnosd.service";
/// The journal namespace FlynnOS's units log into (`LogNamespace=`): read
/// with `journalctl --namespace=flynnos`. flynnosd's `arcade.logs.tail` may
/// read this namespace and nothing else of the journal (devices.md §6.4).
pub const LOG_NAMESPACE: &str = "flynnos";
/// Where the systemd unit is written.
pub const SYSTEMD_UNIT_PATH: &str = "/etc/systemd/system/flynnosd.service";
/// The default Linux service account.
pub const DEFAULT_SERVICE_USER: &str = "flynnos";
/// The preview service (#223): a socket unit and the service it starts.
pub const PREVIEW_SOCKET_UNIT: &str = "flynnos-preview.socket";
pub const PREVIEW_SERVICE_UNIT: &str = "flynnos-preview.service";
pub const PREVIEW_SOCKET_UNIT_PATH: &str = "/etc/systemd/system/flynnos-preview.socket";
pub const PREVIEW_SERVICE_UNIT_PATH: &str = "/etc/systemd/system/flynnos-preview.service";
/// Where the preview service listens (`flynnos_preview::client::DEFAULT_SOCKET`).
pub const PREVIEW_SOCKET: &str = "/run/flynnos-preview/preview.sock";
/// Where the preview service looks for libpdfium (used when present).
pub const PDFIUM_PATH: &str = "/usr/local/lib/flynnos/libpdfium.so";
/// The one libpdfium build ARCADE may run: bblanchon/pdfium-binaries
/// `chromium/8193`, `pdfium-linux-arm64.tgz`, its `lib/libpdfium.so`. The
/// same pin is in arcade-build.yml and scripts/arcade-update.sh.
pub const PDFIUM_BUILD: &str = "chromium/8193";
pub const PDFIUM_SHA256: &str = "4ced453aed02683e722630a75d1d71d8cf41da509b6bfbf4c328526132016e74";

/// Everything the unit/plist text depends on.
#[derive(Clone, Debug)]
pub struct ServiceSpec {
    /// The `flynnosd` binary the service runs.
    pub exe: PathBuf,
    /// The config file passed to `flynnosd run`.
    pub config_file: PathBuf,
    /// The data dir passed to `flynnosd run` (and made writable for the unit).
    pub data_dir: PathBuf,
    /// Where launchd sends stdout/stderr (macOS; systemd uses the journal).
    pub log_dir: PathBuf,
    /// Linux service account (created on install if missing).
    pub user: String,
    /// Addresses (IPs or CIDRs) the unit may reach besides localhost: the
    /// devices this box manages (`IPAddressAllow=`). Empty keeps the unit
    /// loopback-only.
    pub allow_addresses: Vec<String>,
}

/// An address or CIDR fit for `IPAddressAllow=`: hex digits and `. : /` only.
pub fn valid_allow_address(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '.' | ':' | '/'))
}

/// Why a service operation failed.
#[derive(Debug)]
pub enum ServiceError {
    Io(io::Error),
    /// An external command (`launchctl`, `systemctl`, ...) failed.
    Command {
        cmd: String,
        detail: String,
    },
    /// Needs root (Linux install/uninstall).
    NeedsRoot,
    /// The binary is somewhere the hardened unit cannot reach.
    ExeNotReachable(PathBuf),
    /// A configured path the unit's ProtectHome would hide.
    PathHidden(PathBuf),
    /// The libpdfium at [`PDFIUM_PATH`] is not the pinned build, or anyone
    /// but root could change it.
    BadPdfium(String),
    UnsupportedOs,
    NoHome,
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServiceError::Io(e) => write!(f, "{e}"),
            ServiceError::Command { cmd, detail } => write!(f, "`{cmd}` failed: {detail}"),
            ServiceError::NeedsRoot => {
                write!(f, "installing the system service needs root (try sudo)")
            }
            ServiceError::ExeNotReachable(p) => write!(
                f,
                "{} is under /home or /root, which the hardened unit hides; copy the binary to /usr/local/bin and run install from there",
                p.display()
            ),
            ServiceError::BadPdfium(m) => write!(
                f,
                "{PDFIUM_PATH}: {m}; install the pinned build ({PDFIUM_BUILD}) with mode 0644, owned by root"
            ),
            ServiceError::PathHidden(p) => write!(
                f,
                "{} is under /home or /root, which the hardened unit hides; use a path such as /etc/flynnos or /var/lib/flynnos",
                p.display()
            ),
            ServiceError::UnsupportedOs => write!(f, "this operating system is not supported"),
            ServiceError::NoHome => write!(f, "cannot find the home directory"),
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<io::Error> for ServiceError {
    fn from(e: io::Error) -> Self {
        ServiceError::Io(e)
    }
}

/// What the service manager says about the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceState {
    /// The unit/plist file is in place.
    pub installed: bool,
    /// The service manager knows it (launchd: loaded; systemd: enabled at boot).
    pub enabled: bool,
    pub running: bool,
    pub pid: Option<u32>,
    /// Which manager answered.
    pub manager: &'static str,
}

// ---------------------------------------------------------------- text

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The launchd plist for the user agent. Pure.
pub fn launchd_plist(spec: &ServiceSpec) -> String {
    let args = [
        spec.exe.display().to_string(),
        "run".to_string(),
        "--config".to_string(),
        spec.config_file.display().to_string(),
        "--data-dir".to_string(),
        spec.data_dir.display().to_string(),
    ];
    let args: String = args
        .iter()
        .map(|a| format!("        <string>{}</string>\n", xml_escape(a)))
        .collect();
    let log = xml_escape(&spec.log_dir.join("flynnosd.log").display().to_string());
    let wd = xml_escape(&spec.data_dir.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>WorkingDirectory</key>
    <string>{wd}</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>ExitTimeOut</key>
    <integer>30</integer>
    <key>Umask</key>
    <integer>63</integer>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#
    )
}

/// Quote one word for a systemd `ExecStart=` line when it needs it.
fn systemd_word(s: &str) -> String {
    if s.chars()
        .any(|c| c.is_whitespace() || "\"'\\%$;".contains(c))
    {
        let e = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$");
        format!("\"{e}\"")
    } else {
        s.to_string()
    }
}

/// The systemd system unit, hardened and sized for ARCADE (a 2 GB Raspberry Pi
/// CM4 shared with Home Assistant). Pure.
pub fn systemd_unit(spec: &ServiceSpec) -> String {
    // one line per device address (devices.md: ssh to the managed hosts)
    let allow: String = spec
        .allow_addresses
        .iter()
        .filter(|a| valid_allow_address(a))
        .map(|a| format!("IPAddressAllow={a}\n"))
        .collect();
    let exe = systemd_word(&spec.exe.display().to_string());
    let cfg = systemd_word(&spec.config_file.display().to_string());
    let data = systemd_word(&spec.data_dir.display().to_string());
    let user = &spec.user;
    format!(
        "\
[Unit]
Description=FlynnOS service (flynnosd)
Documentation=https://github.com/PlotNode-Field-Robotics/flynnos
After=local-fs.target network.target flynnos-preview.socket
# Previews (thumbnails, listings, PDF) are made by the preview service, as
# its own user; flynnosd only talks to its socket. Absent: no previews.
Wants=flynnos-preview.socket

[Service]
Type=notify
NotifyAccess=main
User={user}
Group={user}
ExecStart={exe} run --config {cfg} --data-dir {data}
WorkingDirectory={data}
Restart=on-failure
RestartSec=2s
# Start-up replays the whole hash chain, which grows with the history.
TimeoutStartSec=infinity
TimeoutStopSec=30s
UMask=0077
# A private /run/flynnos. Nothing uses it since the certificate path was removed (FT-1723).
RuntimeDirectory=flynnos
RuntimeDirectoryMode=0700
# Logs go to FlynnOS's own journal namespace (journalctl --namespace=flynnos);
# the narrow log tool reads that namespace only, never the system journal.
LogNamespace={LOG_NAMESPACE}

# Hardening: the service can write its data dir and nothing else.
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths={data}
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6
SystemCallArchitectures=native
CapabilityBoundingSet=
AmbientCapabilities=
# Loopback, plus the managed devices' addresses (written from the config at
# install). Widen this when the phone/MCP listener arrives and is meant to
# be reached from the LAN.
IPAddressDeny=any
IPAddressAllow=localhost
{allow}
# Memory: throttle at 640 MB, hard stop at 768 MB.
MemoryHigh=640M
MemoryMax=768M
# Threads and child processes together. One device call takes about five (its
# request thread, ssh and three pipe threads), eight run at once, and the
# service's own threads and a burst of requests come on top (FT-2016).
TasksMax=512
LimitNOFILE=4096

[Install]
WantedBy=multi-user.target
"
    )
}

/// The nightly custody check (FT-202): a oneshot service and the timer that
/// starts it. Templates only: `flynnosd install` does not write them yet, so
/// turning them on is an ops step (copy, `systemctl enable --now
/// flynnos-verify.timer`). They are not pinned by golden files.
pub const VERIFY_SERVICE_UNIT: &str = "flynnos-verify.service";
pub const VERIFY_TIMER_UNIT: &str = "flynnos-verify.timer";

/// `flynnosd verify` as a oneshot: read-only (nothing writable, no network),
/// as the service's own user so it can read the data dir. A failed check
/// makes the unit fail, which systemd and `health` can see. Pure.
pub fn verify_service_unit(spec: &ServiceSpec) -> String {
    let exe = systemd_word(&spec.exe.display().to_string());
    let cfg = systemd_word(&spec.config_file.display().to_string());
    let data = systemd_word(&spec.data_dir.display().to_string());
    let user = &spec.user;
    format!(
        "\
[Unit]
Description=FlynnOS nightly custody check (flynnosd verify)
Documentation=https://github.com/PlotNode-Field-Robotics/flynnos
After=local-fs.target

[Service]
Type=oneshot
User={user}
Group={user}
ExecStart={exe} verify --config {cfg} --data-dir {data}
UMask=0077
LogNamespace={LOG_NAMESPACE}
# Re-hashing the chain and every blob takes as long as the history is big.
TimeoutStartSec=infinity
Nice=10
IOSchedulingClass=idle

# Hardening: it only reads.
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateNetwork=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
RestrictAddressFamilies=AF_UNIX
SystemCallArchitectures=native
CapabilityBoundingSet=
AmbientCapabilities=
# The whole chain is replayed in memory, as at service start-up: give it the
# room the service has (768M), no more.
MemoryHigh=640M
MemoryMax=768M
TasksMax=16
"
    )
}

/// The timer for [`verify_service_unit`]: every night, a little after the
/// small hours, with a random delay so it does not line up with other jobs;
/// `Persistent` runs a missed night when the box comes back. Pure.
pub fn verify_timer_unit() -> String {
    format!(
        "\
[Unit]
Description=FlynnOS nightly custody check (timer)
Documentation=https://github.com/PlotNode-Field-Robotics/flynnos

[Timer]
OnCalendar=*-*-* 03:30:00
RandomizedDelaySec=20m
Persistent=true
Unit={VERIFY_SERVICE_UNIT}

[Install]
WantedBy=timers.target
"
    )
}

/// Check a libpdfium before the preview service may load it: absent is fine
/// (`Ok(false)`: PDFs are `deferred`); present, its directory must be owned
/// by `owner_uid` and not group/other writable, and the file, opened once
/// without following a link and checked through that descriptor, must be a
/// regular file owned by `owner_uid`, mode exactly 0644, with SHA-256
/// [`PDFIUM_SHA256`].
#[cfg(unix)]
pub fn check_pdfium(path: &Path, owner_uid: u32) -> Result<bool, String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let mut f = match f {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err("not a regular file (a link)".into());
        }
        Err(e) => return Err(e.to_string()),
    };
    if let Some(dir) = path.parent() {
        let d = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
        if !d.is_dir() || d.uid() != owner_uid || d.mode() & 0o022 != 0 {
            return Err(format!(
                "its directory {} must be owned by uid {owner_uid} and not group/other writable",
                dir.display()
            ));
        }
    }
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.file_type().is_file() {
        return Err("not a regular file".into());
    }
    if m.mode() & 0o7777 != 0o644 {
        return Err(format!("mode is {:o}, not 644", m.mode() & 0o7777));
    }
    if m.uid() != owner_uid {
        return Err(format!("owned by uid {}, not {owner_uid}", m.uid()));
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let hex: String = disc_sha256::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hex != PDFIUM_SHA256 {
        return Err(format!("sha256 is {hex}, not the pinned {PDFIUM_SHA256}"));
    }
    Ok(true)
}

/// The preview service's socket unit: root-owned, group `spec.user`, so
/// only flynnosd's user (and root) can ask for previews. Pure.
pub fn preview_socket_unit(spec: &ServiceSpec) -> String {
    let user = &spec.user;
    format!(
        "\
[Unit]
Description=FlynnOS preview service socket
Documentation=https://github.com/PlotNode-Field-Robotics/flynnos

[Socket]
ListenStream={PREVIEW_SOCKET}
SocketUser=root
SocketGroup={user}
SocketMode=0660
DirectoryMode=0755
Accept=no

[Install]
WantedBy=sockets.target
"
    )
}

/// The preview service (#223): a fresh transient user (`DynamicUser=yes`),
/// no network at all, nothing writable, no home, a private /tmp, no new
/// privileges, no namespaces, small memory and task limits. Each job is a
/// jailed `flynnos-preview` worker it starts; flynnosd keeps the cache. The
/// binaries sit beside flynnosd. Pure.
pub fn preview_service_unit(spec: &ServiceSpec) -> String {
    let dir = spec.exe.parent().unwrap_or(Path::new("/usr/local/bin"));
    let daemon = systemd_word(&dir.join("flynnos-previewd").display().to_string());
    let worker = systemd_word(&dir.join("flynnos-preview").display().to_string());
    format!(
        "\
[Unit]
Description=FlynnOS preview service (flynnos-previewd)
Documentation=https://github.com/PlotNode-Field-Robotics/flynnos
Requires={PREVIEW_SOCKET_UNIT}
After={PREVIEW_SOCKET_UNIT}

[Service]
ExecStart={daemon} --worker {worker} --pdfium {PDFIUM_PATH}
Restart=on-failure
RestartSec=2s
UMask=0077
# Logs in FlynnOS's own journal namespace, like flynnosd.
LogNamespace={LOG_NAMESPACE}

# Its own user, made up at start and gone at stop.
DynamicUser=yes
# No network: not even loopback.
PrivateNetwork=yes
RestrictAddressFamilies=AF_UNIX
IPAddressDeny=any
# Nothing to write, nothing of anyone's to read.
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
PrivateIPC=yes
PrivateUsers=yes
ProtectProc=invisible
ProcSubset=pid
NoNewPrivileges=yes
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
SystemCallArchitectures=native
# The service's own filter; each worker then installs its much narrower
# allow list (it needs seccomp, landlock and close_range for that).
SystemCallFilter=@system-service seccomp landlock_create_ruleset landlock_add_rule landlock_restrict_self close_range
SystemCallErrorNumber=EPERM
CapabilityBoundingSet=
AmbientCapabilities=

# One worker at a time on a 2 GB box: throttle at 512 MB, stop at 640 MB.
MemoryHigh=512M
MemoryMax=640M
TasksMax=32
LimitNOFILE=256
"
    )
}

// ------------------------------------------------------------ parsing

/// Parse `launchctl print gui/<uid>/<label>`: `(running, pid)`.
pub fn parse_launchctl_print(text: &str) -> (bool, Option<u32>) {
    let mut running = false;
    let mut pid = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("state = ") {
            running = v.trim() == "running";
        } else if let Some(v) = line.strip_prefix("pid = ") {
            pid = v.trim().parse().ok();
        }
    }
    (running, pid)
}

/// Parse `systemctl show --property=...` output into `(enabled, running, pid)`.
pub fn parse_systemctl_show(text: &str) -> (bool, bool, Option<u32>) {
    let (mut enabled, mut active, mut sub, mut pid) = (false, false, false, None);
    for line in text.lines() {
        match line.split_once('=') {
            Some(("UnitFileState", v)) => enabled = v == "enabled",
            Some(("ActiveState", v)) => active = v == "active",
            Some(("SubState", v)) => sub = v == "running",
            Some(("MainPID", v)) => pid = v.parse().ok().filter(|p| *p != 0),
            _ => {}
        }
    }
    (enabled, active && sub, pid)
}

// ------------------------------------------------------------ commands

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn run(cmd: &str, args: &[&str]) -> Result<Out, ServiceError> {
    let o = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| ServiceError::Command {
            cmd: format!("{cmd} {}", args.join(" ")),
            detail: e.to_string(),
        })?;
    Ok(Out {
        ok: o.status.success(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    })
}

fn run_ok(cmd: &str, args: &[&str]) -> Result<Out, ServiceError> {
    let o = run(cmd, args)?;
    if o.ok {
        Ok(o)
    } else {
        Err(ServiceError::Command {
            cmd: format!("{cmd} {}", args.join(" ")),
            detail: o.stderr.trim().to_string(),
        })
    }
}

fn mac_uid() -> Result<String, ServiceError> {
    Ok(run_ok("id", &["-u"])?.stdout.trim().to_string())
}

/// `~/Library/LaunchAgents/<label>.plist`.
pub fn plist_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{LAUNCHD_LABEL}.plist"))
}

fn home() -> Result<PathBuf, ServiceError> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or(ServiceError::NoHome)
}

// ------------------------------------------------------------- install

/// Install the service for this OS, and start it when `start` is true.
/// Returns a one-line description of what was done.
pub fn install(spec: &ServiceSpec, start: bool) -> Result<String, ServiceError> {
    match paths::Os::current().map_err(|_| ServiceError::UnsupportedOs)? {
        paths::Os::MacOs => install_launchd(spec, start),
        paths::Os::Linux => install_systemd(spec, start),
    }
}

/// Stop and remove the service. Data, config and the service account stay.
pub fn uninstall() -> Result<String, ServiceError> {
    match paths::Os::current().map_err(|_| ServiceError::UnsupportedOs)? {
        paths::Os::MacOs => uninstall_launchd(),
        paths::Os::Linux => uninstall_systemd(),
    }
}

/// The data dir of the installed system unit (its `ReadWritePaths=`), if a
/// unit is installed.
///
/// Only the unit `flynnosd install` writes is read: a `ReadWritePaths=` set
/// in a drop-in (`flynnosd.service.d/`) is not seen.
pub fn installed_data_dir() -> Option<PathBuf> {
    let text = fs::read_to_string(SYSTEMD_UNIT_PATH).ok()?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("ReadWritePaths="))
        .map(|v| PathBuf::from(systemd_unword(v.trim())))
        .filter(|p| !p.as_os_str().is_empty())
}

/// Undo [`systemd_word`]: strip the quotes and the escapes it added.
fn systemd_unword(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return s.to_string();
    };
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some(&n)) if n == '\\' || n == '"' => {
                out.push(n);
                chars.next();
            }
            ('%', Some('%')) | ('$', Some('$')) => {
                out.push(c);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// Ask the service manager how the service is doing.
pub fn status() -> Result<ServiceState, ServiceError> {
    match paths::Os::current().map_err(|_| ServiceError::UnsupportedOs)? {
        paths::Os::MacOs => status_launchd(),
        paths::Os::Linux => status_systemd(),
    }
}

fn install_launchd(spec: &ServiceSpec, start: bool) -> Result<String, ServiceError> {
    let plist = plist_path(&home()?);
    fs::create_dir_all(plist.parent().expect("plist has a parent"))?;
    crate::lock::create_private_dir(&spec.log_dir)?;
    fs::write(&plist, launchd_plist(spec))?;
    if !start {
        return Ok(format!(
            "installed {} (not started; an already loaded copy keeps the old settings until it is reloaded)",
            plist.display()
        ));
    }
    let domain = format!("gui/{}", mac_uid()?);
    let target = format!("{domain}/{LAUNCHD_LABEL}");
    // Reinstalling: unload any loaded copy and wait until launchd has really
    // dropped it, or the bootstrap below fails with an I/O error.
    if run("launchctl", &["print", &target])?.ok {
        let _ = run("launchctl", &["bootout", &target]);
        for _ in 0..100 {
            if !run("launchctl", &["print", &target])?.ok {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    run_ok(
        "launchctl",
        &["bootstrap", &domain, &plist.display().to_string()],
    )?;
    Ok(format!(
        "installed and started {} ({LAUNCHD_LABEL})",
        plist.display()
    ))
}

fn uninstall_launchd() -> Result<String, ServiceError> {
    let plist = plist_path(&home()?);
    let domain = format!("gui/{}", mac_uid()?);
    let _ = run(
        "launchctl",
        &["bootout", &format!("{domain}/{LAUNCHD_LABEL}")],
    );
    match fs::remove_file(&plist) {
        Ok(()) => Ok(format!("stopped and removed {}", plist.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("was not installed".to_string()),
        Err(e) => Err(e.into()),
    }
}

fn status_launchd() -> Result<ServiceState, ServiceError> {
    let installed = plist_path(&home()?).exists();
    let target = format!("gui/{}/{LAUNCHD_LABEL}", mac_uid()?);
    let out = run("launchctl", &["print", &target])?;
    let (running, pid) = if out.ok {
        parse_launchctl_print(&out.stdout)
    } else {
        (false, None)
    };
    Ok(ServiceState {
        installed,
        enabled: out.ok,
        running,
        pid,
        manager: "launchd",
    })
}

fn install_systemd(spec: &ServiceSpec, start: bool) -> Result<String, ServiceError> {
    if !paths::running_as_root() {
        return Err(ServiceError::NeedsRoot);
    }
    let hidden = |p: &Path| p.starts_with("/home") || p.starts_with("/root");
    if hidden(&spec.exe) {
        return Err(ServiceError::ExeNotReachable(spec.exe.clone()));
    }
    for p in [&spec.config_file, &spec.data_dir] {
        if hidden(p) {
            return Err(ServiceError::PathHidden(p.clone()));
        }
    }
    if !run("id", &["-u", &spec.user])?.ok {
        run_ok(
            "useradd",
            &[
                "--system",
                "--user-group",
                "--no-create-home",
                "--shell",
                "/usr/sbin/nologin",
                &spec.user,
            ],
        )?;
    }
    crate::lock::create_private_dir(&spec.data_dir)?;
    let owner = format!("{0}:{0}", spec.user);
    run_ok(
        "chown",
        &["-R", &owner, &spec.data_dir.display().to_string()],
    )?;
    fs::write(SYSTEMD_UNIT_PATH, systemd_unit(spec))?;
    // the preview service, when its binaries are beside flynnosd
    let dir = spec.exe.parent().unwrap_or(Path::new("/usr/local/bin"));
    let previews = dir.join("flynnos-previewd").is_file() && dir.join("flynnos-preview").is_file();
    if previews {
        check_pdfium(Path::new(PDFIUM_PATH), 0).map_err(ServiceError::BadPdfium)?;
        fs::write(PREVIEW_SOCKET_UNIT_PATH, preview_socket_unit(spec))?;
        fs::write(PREVIEW_SERVICE_UNIT_PATH, preview_service_unit(spec))?;
    }
    run_ok("systemctl", &["daemon-reload"])?;
    if previews {
        run_ok("systemctl", &["enable", "--now", PREVIEW_SOCKET_UNIT])?;
    }
    if start {
        run_ok("systemctl", &["enable", "--now", SYSTEMD_UNIT])?;
        Ok(format!("installed, enabled and started {SYSTEMD_UNIT}"))
    } else {
        run_ok("systemctl", &["enable", SYSTEMD_UNIT])?;
        Ok(format!(
            "installed and enabled {SYSTEMD_UNIT} (not started)"
        ))
    }
}

fn uninstall_systemd() -> Result<String, ServiceError> {
    if !paths::running_as_root() {
        return Err(ServiceError::NeedsRoot);
    }
    let _ = run("systemctl", &["disable", "--now", SYSTEMD_UNIT]);
    let _ = run(
        "systemctl",
        &[
            "disable",
            "--now",
            PREVIEW_SOCKET_UNIT,
            PREVIEW_SERVICE_UNIT,
        ],
    );
    for p in [PREVIEW_SOCKET_UNIT_PATH, PREVIEW_SERVICE_UNIT_PATH] {
        let _ = fs::remove_file(p);
    }
    match fs::remove_file(SYSTEMD_UNIT_PATH) {
        Ok(()) => {
            run_ok("systemctl", &["daemon-reload"])?;
            Ok(format!("stopped, disabled and removed {SYSTEMD_UNIT}"))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("was not installed".to_string()),
        Err(e) => Err(e.into()),
    }
}

fn status_systemd() -> Result<ServiceState, ServiceError> {
    let installed = Path::new(SYSTEMD_UNIT_PATH).exists();
    let out = run(
        "systemctl",
        &[
            "show",
            SYSTEMD_UNIT,
            "--property=UnitFileState,ActiveState,SubState,MainPID",
        ],
    )?;
    let (enabled, running, pid) = if out.ok {
        parse_systemctl_show(&out.stdout)
    } else {
        (false, false, None)
    };
    Ok(ServiceState {
        installed,
        enabled,
        running,
        pid: if running { pid } else { None },
        manager: "systemd",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> ServiceSpec {
        ServiceSpec {
            exe: PathBuf::from("/usr/local/bin/flynnosd"),
            config_file: PathBuf::from("/etc/flynnos/flynnosd.toml"),
            data_dir: PathBuf::from("/var/lib/flynnos"),
            log_dir: PathBuf::from("/var/log/flynnos"),
            user: "flynnos".into(),
            allow_addresses: Vec::new(),
        }
    }

    #[test]
    fn verify_units_are_a_read_only_oneshot_and_a_nightly_timer() {
        let s = verify_service_unit(&spec());
        assert!(s.contains("Type=oneshot"));
        assert!(s.contains(
            "ExecStart=/usr/local/bin/flynnosd verify --config /etc/flynnos/flynnosd.toml --data-dir /var/lib/flynnos\n"
        ));
        assert!(s.contains("ProtectSystem=strict"));
        assert!(s.contains("PrivateNetwork=yes"));
        assert!(!s.contains("ReadWritePaths"));
        assert!(!s.contains("[Install]"));
        let t = verify_timer_unit();
        assert!(t.contains("OnCalendar=*-*-* 03:30:00"));
        assert!(t.contains("Persistent=true"));
        assert!(t.contains(&format!("Unit={VERIFY_SERVICE_UNIT}")));
        assert!(t.contains("WantedBy=timers.target"));
    }

    fn mac_spec() -> ServiceSpec {
        ServiceSpec {
            exe: PathBuf::from("/usr/local/bin/flynnosd"),
            config_file: PathBuf::from(
                "/Users/test/Library/Application Support/FlynnOS/flynnosd.toml",
            ),
            data_dir: PathBuf::from("/Users/test/Library/Application Support/FlynnOS/data"),
            log_dir: PathBuf::from("/Users/test/Library/Logs/FlynnOS"),
            user: "flynnos".into(),
            allow_addresses: Vec::new(),
        }
    }

    /// Compare with a golden file; `UPDATE_GOLDEN=1 cargo test` rewrites them.
    fn golden(name: &str, actual: &str) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name);
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, actual).unwrap();
        }
        let want = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("missing golden file {}: {e}", path.display()));
        assert_eq!(
            actual, want,
            "golden file {name} differs (UPDATE_GOLDEN=1 to rewrite)"
        );
    }

    #[test]
    fn systemd_unit_matches_golden() {
        golden("flynnosd.service", &systemd_unit(&spec()));
    }

    #[test]
    fn preview_units_match_golden() {
        golden("flynnos-preview.socket", &preview_socket_unit(&spec()));
        golden("flynnos-preview.service", &preview_service_unit(&spec()));
    }

    #[test]
    fn the_preview_service_is_its_own_user_with_no_network() {
        let u = preview_service_unit(&spec());
        for line in [
            "DynamicUser=yes",
            "PrivateNetwork=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "PrivateTmp=yes",
            "NoNewPrivileges=yes",
            "RestrictNamespaces=yes",
            "MemoryMax=640M",
            "TasksMax=32",
            "PrivateIPC=yes",
            "PrivateUsers=yes",
            "SystemCallErrorNumber=EPERM",
            "LogNamespace=flynnos",
        ] {
            assert!(u.lines().any(|l| l == line), "{line}");
        }
        assert!(!u.contains("User=flynnos"));
        assert!(!u.contains("ReadWritePaths"));
        let s = preview_socket_unit(&spec());
        assert!(s.contains("SocketGroup=flynnos") && s.contains("SocketMode=0660"));
    }

    #[cfg(unix)]
    #[test]
    fn pdfium_is_checked_for_mode_owner_and_hash() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = std::env::temp_dir().join(format!("fpdfium-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        let p = d.join("libpdfium.so");
        assert_eq!(check_pdfium(&p, 0), Ok(false), "absent is fine");
        fs::write(&p, b"not the pinned build").unwrap();
        let me = fs::metadata(&p).unwrap().uid();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(check_pdfium(&p, me).unwrap_err().contains("mode"));
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            check_pdfium(&p, me.wrapping_add(1))
                .unwrap_err()
                .contains("owned")
        );
        assert!(check_pdfium(&p, me).unwrap_err().contains("sha256"));
        let l = d.join("link.so");
        std::os::unix::fs::symlink(&p, &l).unwrap();
        assert!(check_pdfium(&l, me).unwrap_err().contains("regular"));
        // a group-writable directory is refused before the hash is read
        fs::set_permissions(&d, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(check_pdfium(&p, me).unwrap_err().contains("directory"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn launchd_plist_matches_golden() {
        golden("io.plotnode.flynnosd.plist", &launchd_plist(&mac_spec()));
    }

    #[test]
    fn device_addresses_are_allowed_and_nothing_else_gets_in() {
        let mut sp = spec();
        sp.allow_addresses = vec![
            "192.168.1.20".into(),
            "fd00::/8".into(),
            "evil\nExecStartPre=/bin/x".into(),
        ];
        let u = systemd_unit(&sp);
        let lines: Vec<&str> = u.lines().collect();
        let i = lines
            .iter()
            .position(|l| *l == "IPAddressAllow=localhost")
            .unwrap();
        assert_eq!(lines[i + 1], "IPAddressAllow=192.168.1.20");
        assert_eq!(lines[i + 2], "IPAddressAllow=fd00::/8");
        assert!(!u.contains("ExecStartPre"));
        assert!(valid_allow_address("10.0.0.0/24") && !valid_allow_address("host name"));
    }

    #[test]
    fn systemd_unit_has_the_required_hardening() {
        let u = systemd_unit(&spec());
        for line in [
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ReadWritePaths=/var/lib/flynnos",
            "TimeoutStartSec=infinity",
            "IPAddressDeny=any",
            "MemoryMax=768M",
            "User=flynnos",
            "RuntimeDirectory=flynnos",
            "LogNamespace=flynnos",
        ] {
            assert!(u.lines().any(|l| l == line), "missing {line}");
        }
    }

    #[test]
    fn systemd_quotes_paths_with_spaces_and_specials() {
        assert_eq!(systemd_word("/a/b"), "/a/b");
        assert_eq!(systemd_word("/a b/c"), "\"/a b/c\"");
        assert_eq!(systemd_word("/a%b"), "\"/a%%b\"");
    }

    #[test]
    fn systemd_words_round_trip() {
        for w in ["/a/b", "/a b/c", "/a%b", "/a\\b c", "/q\"x y", "/d$e f"] {
            assert_eq!(systemd_unword(&systemd_word(w)), w, "{w}");
        }
    }

    #[test]
    fn plist_escapes_xml() {
        let mut s = mac_spec();
        s.exe = PathBuf::from("/opt/a&b/flynnosd");
        assert!(launchd_plist(&s).contains("<string>/opt/a&amp;b/flynnosd</string>"));
    }

    #[test]
    fn parses_launchctl_print() {
        let text = "gui/501/io.plotnode.flynnosd = {\n\tactive count = 1\n\tstate = running\n\tpid = 4242\n}\n";
        assert_eq!(parse_launchctl_print(text), (true, Some(4242)));
        assert_eq!(parse_launchctl_print("\tstate = waiting\n"), (false, None));
    }

    #[test]
    fn parses_systemctl_show() {
        let text = "MainPID=77\nActiveState=active\nSubState=running\nUnitFileState=enabled\n";
        assert_eq!(parse_systemctl_show(text), (true, true, Some(77)));
        let text = "MainPID=0\nActiveState=inactive\nSubState=dead\nUnitFileState=disabled\n";
        assert_eq!(parse_systemctl_show(text), (false, false, None));
    }

    #[test]
    fn plist_path_is_under_launch_agents() {
        assert_eq!(
            plist_path(Path::new("/Users/test")),
            PathBuf::from("/Users/test/Library/LaunchAgents/io.plotnode.flynnosd.plist")
        );
    }
}
