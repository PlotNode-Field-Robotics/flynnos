//! `/etc/tentacle/tentacle.toml` (an example ships as
//! `crates/tentacle/dist/tentacle.example.toml`).
//!
//! The config names secrets only as file paths (for example the Jellyfin
//! API key under /etc/flynnos/secrets/); they are read at run time and
//! never logged. Unknown keys are refused, so a typo is caught.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Default config path.
pub const DEFAULT_PATH: &str = "/etc/tentacle/tentacle.toml";

/// What the Tentacle does with a plan. Only `observe` and `warn` exist in
/// this round: nothing on a device acts on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// Collect and push; make no plans.
    Observe,
    /// Collect, push, and record every "would have" (the default).
    Warn,
}

impl RunMode {
    /// Parse `observe` or `warn`.
    pub fn parse(s: &str) -> Option<RunMode> {
        match s {
            "observe" => Some(RunMode::Observe),
            "warn" => Some(RunMode::Warn),
            _ => None,
        }
    }

    /// The name.
    pub fn as_str(self) -> &'static str {
        match self {
            RunMode::Observe => "observe",
            RunMode::Warn => "warn",
        }
    }
}

/// Where the Tentacle runs. A profile only turns things off; it never
/// turns on a collector the config leaves off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    /// A normal systemd Linux box (the default): nothing changes.
    #[default]
    Linux,
    /// Inside a Home Assistant app (add-on) container (FT-821 H2). The
    /// collectors that cannot work in a container are off whatever the
    /// config says: the kernel log (kernel lines come through the host
    /// journal), udev, systemd, SMART, packages (the Supervisor collector
    /// replaces it) and Docker. The journal is read from the host journal
    /// mounted into the app (`collectors.journal.directory`).
    HaApp,
    /// A Mac (FT-821 M2). An allow-list: only the app checks (plain HTTP)
    /// and the Mac collectors ([`MAC_ONLY`]) can run; every other
    /// collector is off whatever the config says (they read /proc, /sys,
    /// the journal, udev, systemd, apt or pacman, none of which a Mac
    /// has). A collector added later is off on a Mac until it is listed
    /// here. `act = "enabled"` is refused here: macOS has no
    /// `tentacle-act`.
    Macos,
}

/// The collectors that read macOS sources; off on every other platform.
pub const MAC_ONLY: &[&str] = &["oslog", "mac_metrics", "mac_power", "mac_system"];

/// The collectors an HA app turns off (they cannot work in a container),
/// besides the Mac ones.
pub const HA_APP_OFF: &[&str] = &["kmsg", "udev", "systemd", "smart", "packages", "docker"];

/// The collectors a Mac runs (the allow-list): the app checks and the Mac
/// collectors.
pub const MAC_ALLOWED: &[&str] = &["apps", "oslog", "mac_metrics", "mac_power", "mac_system"];

impl Platform {
    /// May the collector `name` run on this platform? Linux runs every
    /// collector except the Mac ones; an HA app also turns off
    /// [`HA_APP_OFF`]; a Mac runs only [`MAC_ALLOWED`].
    pub fn allows(self, name: &str) -> bool {
        match self {
            Platform::Linux => !MAC_ONLY.contains(&name),
            Platform::HaApp => !MAC_ONLY.contains(&name) && !HA_APP_OFF.contains(&name),
            Platform::Macos => MAC_ALLOWED.contains(&name),
        }
    }

    /// The collectors this platform always turns off.
    pub fn off(self) -> Vec<&'static str> {
        Collectors::NAMES
            .iter()
            .copied()
            .filter(|n| !self.allows(n))
            .collect()
    }

    /// The platform of the system this binary was built for: `macos` on
    /// a Mac, otherwise `linux`. Used when there is no config (`--out`).
    pub fn native() -> Platform {
        if cfg!(target_os = "macos") {
            Platform::Macos
        } else {
            Platform::Linux
        }
    }

    /// Can this platform run on `os` (`std::env::consts::OS`)? `linux` and
    /// `ha_app` need Linux; `macos` needs macOS.
    pub fn runs_on(self, os: &str) -> bool {
        match self {
            Platform::Linux | Platform::HaApp => os == "linux",
            Platform::Macos => os == "macos",
        }
    }

    /// The name used in the config.
    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Linux => "linux",
            Platform::HaApp => "ha_app",
            Platform::Macos => "macos",
        }
    }
}

/// Whether orders from Kora may reach `tentacle-act`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Act {
    /// Never call the helper (the default).
    #[default]
    Disabled,
    /// Call it, but only for orders whose playbook is `enforce` here.
    Enabled,
}

fn yes() -> bool {
    true
}

/// Kora, the brain on ARCADE.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Kora {
    /// Base URL, `https://...` (plain `http://` only to a loopback address).
    pub url: String,
    /// Kora's ed25519 public key (64 hex characters), for orders.
    pub public_key_file: Option<PathBuf>,
    /// A PEM file of CA certificates to trust instead of the built-in roots.
    pub ca_file: Option<PathBuf>,
    /// Seconds between heartbeats.
    #[serde(default = "Kora::heartbeat_default")]
    pub heartbeat_s: u64,
    /// Most spooled items per batch.
    #[serde(default = "Kora::batch_default")]
    pub batch_max: usize,
    /// Request time limit, seconds.
    #[serde(default = "Kora::timeout_default")]
    pub timeout_s: u64,
    /// Longest wait between failed pushes, seconds.
    #[serde(default = "Kora::backoff_default")]
    pub max_backoff_s: u64,
}

impl Kora {
    fn heartbeat_default() -> u64 {
        60
    }
    fn batch_default() -> usize {
        200
    }
    fn timeout_default() -> u64 {
        15
    }
    fn backoff_default() -> u64 {
        300
    }
}

/// The offline queue.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct SpoolCfg {
    /// Size cap in bytes (critical items may exceed it; nothing else does).
    pub max_bytes: u64,
}

impl Default for SpoolCfg {
    fn default() -> Self {
        SpoolCfg {
            max_bytes: 8 * 1024 * 1024,
        }
    }
}

/// The pipeline.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct PipelineCfg {
    /// Identical events inside this window become one with a count.
    pub dedup_window_s: u64,
    /// No "new template" findings until this long after the first start
    /// (everything is new on day one).
    pub new_template_warmup_s: u64,
    /// Disk and memory trend threshold, percent.
    pub trend_threshold_pct: f64,
    /// Only report a trend that crosses within this many hours.
    pub trend_horizon_h: u64,
    /// Seconds from UTC for "hour of day" (the policy zone, for example
    /// -25200 for UTC-7 with no DST).
    pub utc_offset_s: i32,
}

impl Default for PipelineCfg {
    fn default() -> Self {
        PipelineCfg {
            dedup_window_s: 30,
            new_template_warmup_s: 24 * 3600,
            trend_threshold_pct: 95.0,
            trend_horizon_h: 7 * 24,
            utc_offset_s: 0,
        }
    }
}

/// The settings every collector shares.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Common {
    /// On or off.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Budget: most events per minute; the rest are counted and dropped.
    #[serde(default = "Common::budget_default")]
    pub max_events_per_min: u32,
    /// Seconds between polls (polled collectors only).
    pub interval_s: Option<u64>,
}

impl Common {
    fn budget_default() -> u32 {
        600
    }
}

impl Default for Common {
    fn default() -> Self {
        Common {
            enabled: true,
            max_events_per_min: Common::budget_default(),
            interval_s: None,
        }
    }
}

macro_rules! collector_cfg {
    ($(#[$m:meta])* $name:ident (on: $on:expr) { $($(#[$fm:meta])* $field:ident : $ty:ty = $def:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Deserialize, PartialEq)]
        #[serde(deny_unknown_fields, default)]
        pub struct $name {
            /// On or off.
            pub enabled: bool,
            /// Budget: most events per minute.
            pub max_events_per_min: u32,
            /// Seconds between polls (polled collectors).
            pub interval_s: Option<u64>,
            $($(#[$fm])* pub $field: $ty,)*
        }
        impl Default for $name {
            fn default() -> Self {
                $name {
                    enabled: $on,
                    max_events_per_min: 600,
                    interval_s: None,
                    $($field: $def,)*
                }
            }
        }
        impl $name {
            /// The shared settings.
            pub fn common(&self) -> Common {
                Common {
                    enabled: self.enabled,
                    max_events_per_min: self.max_events_per_min,
                    interval_s: self.interval_s,
                }
            }
        }
    };
}

collector_cfg!(
    /// The systemd journal through `journalctl -f -o json`.
    JournalCfg (on: true) {
        /// The journalctl program.
        journalctl: String = "journalctl".into(),
        /// Read the journal files in this directory (`journalctl
        /// --directory`) instead of the local system journal: the host
        /// journal mounted into an HA app (`/var/log/journal`). Absolute.
        directory: Option<PathBuf> = None,
        /// Units (globs) whose routine start and finish lines from systemd
        /// are dropped (`collectors::quiet`). Warnings, errors and
        /// failures are always kept. Set to `[]` to keep them all.
        quiet_units: Vec<String> = crate::collectors::quiet::default_units(),
        /// More units for this device, added to `quiet_units`.
        extra_quiet_units: Vec<String> = Vec::new(),
        /// Routine session lines dropped: `{ identifier, message }` globs.
        quiet_lines: Vec<crate::collectors::quiet::QuietLine> =
            crate::collectors::quiet::default_lines(),
        /// More lines for this device, added to `quiet_lines`.
        extra_quiet_lines: Vec<crate::collectors::quiet::QuietLine> = Vec::new(),
        /// Peer addresses (globs) whose SSH "Connection closed/reset by
        /// <addr> port N [preauth]" lines are dropped: this box's own
        /// health checks. Empty by default; set per device (FT-1134).
        quiet_ssh_sources: Vec<String> = Vec::new(),
        /// Apps (globs on the container name or syslog identifier) that
        /// forward only warnings and errors; their info and debug lines
        /// are dropped. Empty by default; set per device (FT-1119).
        warn_only_apps: Vec<String> = Vec::new(),
        /// Drop the routine lifecycle lines of per-user systemd managers
        /// (two dozen for every SSH login).
        quiet_user_managers: bool = true,
        /// Chatty lines counted into one summary event per
        /// `rollup_window_s` (`collectors::rollup`): `{ name, identifier,
        /// message, upto, level }`. Lines above `upto` (default notice),
        /// critical lines and lines that mention a failure are kept.
        rollup_lines: Vec<crate::collectors::rollup::RollupLine> = Vec::new(),
        /// Count the body lines of tracebacks a container prints one line
        /// at a time; the error line before and the exception after are
        /// kept.
        rollup_tracebacks: bool = false,
        /// The roll-up window, seconds.
        rollup_window_s: u64 = 300,
    }
);
collector_cfg!(
    /// The kernel log.
    KmsgCfg (on: true) {
        /// The kernel log device.
        path: String = "/dev/kmsg".into(),
        /// Roll firewall block lines (`[UFW BLOCK] IN=... SRC=...`, any
        /// netfilter prefix with BLOCK, DROP or REJECT) into one summary
        /// event per `firewall_window_s`, with counts per interface,
        /// protocol and port and no addresses. Every other kernel line is
        /// kept as it is. Set `false` to keep each block line.
        rollup_firewall: bool = true,
        /// The roll-up window, seconds.
        firewall_window_s: u64 = 300,
    }
);
collector_cfg!(
    /// udev, through the kernel's uevent netlink socket.
    UdevCfg (on: true) {
        /// Subsystems reported.
        subsystems: Vec<String> = vec!["block".into(), "usb".into(), "net".into(), "scsi".into()],
    }
);
collector_cfg!(
    /// systemd failed units and restart loops (`systemctl` polling).
    SystemdCfg (on: true) {
        /// The systemctl program.
        systemctl: String = "systemctl".into(),
        /// This many restarts within `restart_window_s` is a loop.
        restart_threshold: u32 = 3,
        /// The restart loop window.
        restart_window_s: u64 = 600,
    }
);
collector_cfg!(
    /// Docker events over the unix socket. Off by default: membership of
    /// the `docker` group is root-equivalent. To turn it on, point
    /// `socket` at a read-only Docker socket proxy that allows only
    /// `GET /events` and `GET /containers/json` (and give the Tentacle access to
    /// that socket only),
    /// rather than adding the Tentacle to the `docker` group.
    DockerCfg (on: false) {
        /// The socket.
        socket: String = "/var/run/docker.sock".into(),
    }
);
collector_cfg!(
    /// `smartctl -j` on a schedule.
    SmartCfg (on: true) {
        /// The smartctl program (the Tentacle's user needs access to the disks).
        smartctl: String = "smartctl".into(),
        /// Devices; empty means `smartctl --scan`.
        devices: Vec<String> = Vec::new(),
    }
);
collector_cfg!(
    /// /proc and /sys: PSI, memory, load, disk fill, hwmon temperatures.
    MetricsCfg (on: true) {
        /// Seconds between disk fill samples (FT-838: every disk every
        /// minute was most of a busy box's events). The fill warning is
        /// still checked on every poll.
        disk_sample_s: u64 = 300,
        /// Disk fill that is reported as a warning, percent.
        disk_warn_pct: f64 = 90.0,
        /// Temperature that is reported as a warning, Celsius.
        temp_warn_c: f64 = 85.0,
    }
);
collector_cfg!(
    /// Package manager simulations (apt, dnf, pacman).
    PackagesCfg (on: true) {}
);
collector_cfg!(
    /// The Raspberry Pi firmware's `get_throttled` word under `sys_root`
    /// (under-voltage and throttling, now and since boot). Read-only; idle
    /// on a box that is not a Pi.
    PiCfg (on: true) {}
);
collector_cfg!(
    /// Gateway and DNS probes, and the clock offset.
    NetworkCfg (on: true) {
        /// Names to resolve; empty means Kora's host name.
        dns_names: Vec<String> = Vec::new(),
        /// TCP ports tried on the gateway (a refusal still means it answered).
        gateway_ports: Vec<u16> = vec![53, 80, 443],
        /// A clock offset above this is reported, milliseconds.
        clock_max_offset_ms: u64 = 1000,
    }
);
collector_cfg!(
    /// Optional local app checks (off by default).
    AppsCfg (on: false) {
        /// Jellyfin's local URL (loopback), for "is someone watching".
        jellyfin_url: Option<String> = None,
        /// A file holding the Jellyfin API key (read at run time, never logged).
        jellyfin_api_key_file: Option<PathBuf> = None,
        /// Gluetun's control server (loopback).
        gluetun_url: Option<String> = None,
        /// A file holding Gluetun's control server API key, if it needs one.
        gluetun_api_key_file: Option<PathBuf> = None,
        /// qBittorrent's web UI (loopback), to know whether it runs.
        qbittorrent_url: Option<String> = None,
    }
);

collector_cfg!(
    /// The Home Assistant Supervisor, when the Tentacle runs as an HA app
    /// (off by default). Reads only the allowlisted `info` endpoints at
    /// `http://supervisor` (`collectors::supervisor`).
    SupervisorCfg (on: false) {
        /// The environment variable holding the app's token (its name,
        /// never the value; read at run time, never logged).
        token_env: String = crate::collectors::supervisor::DEFAULT_TOKEN_ENV.into(),
        /// A newest backup older than this many days is reported.
        backup_max_age_days: u64 = 7,
    }
);

collector_cfg!(
    /// The macOS unified log, tailed from the file the root `log` job
    /// writes (`collectors::oslog`). Runs only with `platform = "macos"`.
    OslogCfg (on: true) {
        /// The file the root job appends to, in a root-owned folder
        /// (root 0644; newsyslog rotates it to `<path>.0`). Absolute.
        path: PathBuf = PathBuf::from(crate::collectors::oslog::DEFAULT_PATH),
    }
);

collector_cfg!(
    /// Mac metrics (`collectors::mac_metrics`): sysctl, vm_stat, statvfs
    /// and `pmset -g therm`. Runs only with `platform = "macos"`.
    MacMetricsCfg (on: true) {
        /// Mounts whose fill is sampled.
        mounts: Vec<String> = vec!["/".into(), "/System/Volumes/Data".into()],
        /// Disk fill that is reported as a warning, percent.
        disk_warn_pct: f64 = 90.0,
    }
);
collector_cfg!(
    /// Mac battery and power (`collectors::mac_power`): `pmset -g batt`
    /// and `ioreg -rn AppleSmartBattery`. Runs only with
    /// `platform = "macos"`.
    MacPowerCfg (on: true) {
        /// A maximum capacity under this percent of design means the
        /// battery needs service.
        service_capacity_pct: f64 = 80.0,
    }
);
collector_cfg!(
    /// Mac updates, security posture, launchd jobs and the disk
    /// (`collectors::mac_system`). Runs only with `platform = "macos"`.
    MacSystemCfg (on: true) {
        /// launchd labels watched in the system domain (ours and
        /// third-party daemons; never Apple's own hundreds).
        launchd_labels: Vec<String> = vec!["org.flynnos.tentacle-oslog".into()],
        /// Restarts within the window that, with a failing last exit,
        /// make a crash loop.
        restart_threshold: u64 = 3,
        /// The crash-loop window, seconds.
        restart_window_s: u64 = 1800,
    }
);

/// Every collector.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Collectors {
    /// The journal.
    pub journal: JournalCfg,
    /// The kernel log.
    pub kmsg: KmsgCfg,
    /// udev.
    pub udev: UdevCfg,
    /// systemd.
    pub systemd: SystemdCfg,
    /// Docker.
    pub docker: DockerCfg,
    /// SMART.
    pub smart: SmartCfg,
    /// Metrics.
    pub metrics: MetricsCfg,
    /// Packages.
    pub packages: PackagesCfg,
    /// The Raspberry Pi firmware.
    pub pi: PiCfg,
    /// Network.
    pub network: NetworkCfg,
    /// Apps.
    pub apps: AppsCfg,
    /// The HA Supervisor.
    pub supervisor: SupervisorCfg,
    /// The macOS unified log.
    pub oslog: OslogCfg,
    /// Mac metrics.
    pub mac_metrics: MacMetricsCfg,
    /// Mac battery and power.
    pub mac_power: MacPowerCfg,
    /// Mac updates, posture, launchd and disk.
    pub mac_system: MacSystemCfg,
}

impl Collectors {
    /// Every collector's name, in the order of [`Collectors::switches`].
    pub const NAMES: [&'static str; 16] = [
        "journal",
        "kmsg",
        "udev",
        "systemd",
        "docker",
        "smart",
        "metrics",
        "packages",
        "pi",
        "network",
        "apps",
        "supervisor",
        "oslog",
        "mac_metrics",
        "mac_power",
        "mac_system",
    ];

    /// Every collector's name with its on/off switch. The destructuring
    /// has no `..`, so a new collector does not compile until it is named
    /// here, and then [`Platform::allows`] decides where it runs (on a Mac
    /// it is off until listed in [`MAC_ALLOWED`]).
    pub fn switches(&mut self) -> [(&'static str, &mut bool); 16] {
        let Collectors {
            journal,
            kmsg,
            udev,
            systemd,
            docker,
            smart,
            metrics,
            packages,
            pi,
            network,
            apps,
            supervisor,
            oslog,
            mac_metrics,
            mac_power,
            mac_system,
        } = self;
        let n = Collectors::NAMES;
        [
            (n[0], &mut journal.enabled),
            (n[1], &mut kmsg.enabled),
            (n[2], &mut udev.enabled),
            (n[3], &mut systemd.enabled),
            (n[4], &mut docker.enabled),
            (n[5], &mut smart.enabled),
            (n[6], &mut metrics.enabled),
            (n[7], &mut packages.enabled),
            (n[8], &mut pi.enabled),
            (n[9], &mut network.enabled),
            (n[10], &mut apps.enabled),
            (n[11], &mut supervisor.enabled),
            (n[12], &mut oslog.enabled),
            (n[13], &mut mac_metrics.enabled),
            (n[14], &mut mac_power.enabled),
            (n[15], &mut mac_system.enabled),
        ]
    }
}

/// The whole config.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The FlynnOS device id (`DV-13`).
    pub device: String,
    /// Where it runs: `linux` (the default), `ha_app` (inside a Home
    /// Assistant app; see [`Platform::HaApp`]) or `macos` (a Mac; see
    /// [`Platform::Macos`]).
    #[serde(default)]
    pub platform: Platform,
    /// `observe` or `warn` (the default).
    #[serde(default = "Config::mode_default")]
    pub mode: RunMode,
    /// Whether orders may reach `tentacle-act` (default `disabled`).
    #[serde(default)]
    pub act: Act,
    /// The device's roles (`media_server`, `media_drive`...), for playbook matches.
    #[serde(default)]
    pub roles: BTreeSet<String>,
    /// The dependency map file (TOML, kora-core's format), if any.
    pub dependency_map: Option<PathBuf>,
    /// Where state lives (key, spool, cursors, learned templates).
    #[serde(default = "Config::state_default")]
    pub state_dir: PathBuf,
    /// A fixed device key file, written once at install (`tentacle keygen
    /// --out PATH`), for a device whose root is read-only (the PiKVM).
    /// When set the Tentacle only reads it and never makes a key on its
    /// own; unset, the key is `<state_dir>/device.key`, made on first use.
    #[serde(default)]
    pub key_file: Option<PathBuf>,
    /// Where the local warn-mode log goes.
    #[serde(default = "Config::log_default")]
    pub log_dir: PathBuf,
    /// /proc (tests point this at a snapshot).
    #[serde(default = "Config::proc_default")]
    pub proc_root: PathBuf,
    /// /sys.
    #[serde(default = "Config::sys_default")]
    pub sys_root: PathBuf,
    /// Kora.
    pub kora: Option<Kora>,
    /// The spool.
    #[serde(default)]
    pub spool: SpoolCfg,
    /// The pipeline.
    #[serde(default)]
    pub pipeline: PipelineCfg,
    /// The collectors.
    #[serde(default)]
    pub collectors: Collectors,
    /// The helper's socket (`dist/tentacle-act.socket`), used only when
    /// `act = "enabled"` and a playbook is enforce here.
    #[serde(default = "default_act_socket")]
    pub act_socket: String,
    /// `tentacle-act`'s own settings; read by the helper, not here.
    #[serde(default)]
    pub act_helper: Option<toml::Value>,
}

/// Where `tentacle-act.socket` listens.
pub const DEFAULT_ACT_SOCKET: &str = "/run/tentacle-act.sock";

fn default_act_socket() -> String {
    DEFAULT_ACT_SOCKET.into()
}

impl Config {
    fn mode_default() -> RunMode {
        RunMode::Warn
    }
    fn state_default() -> PathBuf {
        PathBuf::from("/var/lib/tentacle")
    }
    fn log_default() -> PathBuf {
        PathBuf::from("/var/log/tentacle")
    }
    fn proc_default() -> PathBuf {
        PathBuf::from("/proc")
    }
    fn sys_default() -> PathBuf {
        PathBuf::from("/sys")
    }

    /// The config used when none exists (`--out` mode in the Proving
    /// Ground): every default for the system this runs on
    /// ([`Platform::native`]), no Kora.
    pub fn defaults(device: &str) -> Config {
        Config::defaults_for(device, Platform::native())
    }

    /// Every default for `platform`: the collectors start from their own
    /// defaults and the platform then turns off what it cannot run (so a
    /// Mac keeps the unified log on).
    pub fn defaults_for(device: &str, platform: Platform) -> Config {
        let mut c = Config {
            device: device.to_string(),
            platform,
            mode: RunMode::Warn,
            act: Act::Disabled,
            roles: BTreeSet::new(),
            dependency_map: None,
            state_dir: Config::state_default(),
            key_file: None,
            log_dir: Config::log_default(),
            proc_root: Config::proc_default(),
            sys_root: Config::sys_default(),
            kora: None,
            spool: SpoolCfg::default(),
            pipeline: PipelineCfg::default(),
            collectors: Collectors::default(),
            act_socket: default_act_socket(),
            act_helper: None,
        };
        c.apply_platform();
        c
    }

    /// Parse and check config text.
    pub fn parse(text: &str) -> Result<Config, String> {
        let mut c: Config = toml::from_str(text).map_err(|e| format!("config: {e}"))?;
        c.apply_platform();
        c.check()?;
        Ok(c)
    }

    /// Turn off the collectors the platform cannot run
    /// ([`Platform::allows`]).
    pub fn apply_platform(&mut self) {
        let p = self.platform;
        for (name, on) in self.collectors.switches() {
            if !p.allows(name) {
                *on = false;
            }
        }
    }

    /// Load and check a config file.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("config {}: {}", path.display(), e.kind()))?;
        Config::parse(&text)
    }

    /// The checks beyond the types.
    pub fn check(&self) -> Result<(), String> {
        if self.device.is_empty() || !kora_core::wire::safe_arg(&self.device) {
            return Err("config: device must be a plain id such as DV-13".into());
        }
        if let Some(k) = &self.kora {
            url_ok(&k.url, "kora.url")?;
            if k.heartbeat_s == 0 || k.batch_max == 0 || k.timeout_s == 0 {
                return Err(
                    "config: kora heartbeat_s, batch_max and timeout_s must be above 0".into(),
                );
            }
        }
        if self.spool.max_bytes < 64 * 1024 {
            return Err("config: spool.max_bytes must be at least 65536".into());
        }
        if self.key_file.as_ref().is_some_and(|p| !p.is_absolute()) {
            return Err("config: key_file must be an absolute path".into());
        }
        if !self.act_socket.starts_with('/') {
            return Err("config: act_socket must be an absolute path".into());
        }
        // No tentacle-act exists on macOS (FT-821): refused for a macos
        // config anywhere, and for any config on a Mac.
        if self.act == Act::Enabled
            && (self.platform == Platform::Macos || cfg!(target_os = "macos"))
        {
            return Err("config: act = \"enabled\" is refused on macOS".into());
        }
        if self
            .collectors
            .journal
            .directory
            .as_ref()
            .is_some_and(|d| !d.is_absolute())
        {
            return Err("config: journal.directory must be an absolute path".into());
        }
        let os = &self.collectors.oslog;
        if os.enabled && !os.path.is_absolute() {
            return Err("config: oslog.path must be absolute".into());
        }
        let mm = &self.collectors.mac_metrics;
        if mm.enabled
            && (mm.mounts.iter().any(|m| !m.starts_with('/'))
                || !(mm.disk_warn_pct > 0.0 && mm.disk_warn_pct <= 100.0))
        {
            return Err(
                "config: mac_metrics.mounts must be absolute and disk_warn_pct in 1..100".into(),
            );
        }
        let mp = &self.collectors.mac_power;
        if mp.enabled && !(mp.service_capacity_pct > 0.0 && mp.service_capacity_pct <= 100.0) {
            return Err("config: mac_power.service_capacity_pct must be in 1..100".into());
        }
        let ms = &self.collectors.mac_system;
        if ms.enabled
            && (ms.launchd_labels.len() > 64
                || ms.launchd_labels.iter().any(|l| !launchd_label_ok(l))
                || ms.restart_threshold == 0
                || ms.restart_window_s == 0)
        {
            return Err(
                "config: mac_system.launchd_labels must be at most 64 labels such as org.example.daemon, restart_threshold and restart_window_s above 0".into(),
            );
        }
        let sup = &self.collectors.supervisor;
        // Checked only when the collector is on: a Tentacle that never reads
        // the Supervisor (every one outside an HA app) never fails on it.
        if sup.enabled && !env_name_ok(&sup.token_env) {
            return Err(
                "config: supervisor.token_env must be a variable name such as SUPERVISOR_TOKEN"
                    .into(),
            );
        }
        // The poll deadline is the interval when shorter, so 0 would skip
        // every endpoint on every poll.
        if sup.enabled && sup.interval_s == Some(0) {
            return Err("config: supervisor.interval_s must be above 0".into());
        }
        let a = &self.collectors.apps;
        for (u, what) in [
            (&a.jellyfin_url, "jellyfin_url"),
            (&a.gluetun_url, "gluetun_url"),
            (&a.qbittorrent_url, "qbittorrent_url"),
        ] {
            if let Some(u) = u {
                url_ok(u, what)?;
            }
        }
        Ok(())
    }
}

/// A launchd label: letters, digits, `.`, `-` and `_`, at most 128, no
/// leading dot (it is passed to `launchctl print system/<label>`).
pub fn launchd_label_ok(l: &str) -> bool {
    !l.is_empty()
        && l.len() <= 128
        && !l.starts_with('.')
        && !l.starts_with('-')
        && l.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// An environment variable name: `A-Z`, `0-9` and `_`, not starting with
/// a digit.
pub fn env_name_ok(name: &str) -> bool {
    name.bytes().next().is_some_and(|b| !b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// `https://` anywhere, or plain `http://` to a loopback address only (so
/// no key or event crosses the network in clear text).
pub fn url_ok(url: &str, what: &str) -> Result<(), String> {
    if url.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let host = host_of(rest);
        let loopback_ip = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
        if host == "localhost" || loopback_ip {
            return Ok(());
        }
        return Err(format!(
            "config: {what}: plain http is allowed only to a loopback address"
        ));
    }
    Err(format!(
        "config: {what} must start with https:// (or http:// to loopback)"
    ))
}

fn host_of(rest: &str) -> &str {
    let hostport = rest.split('/').next().unwrap_or("");
    if hostport.starts_with('[') {
        return hostport
            .split(']')
            .next()
            .map_or(hostport, |h| &hostport[..h.len() + 1]);
    }
    hostport.split(':').next().unwrap_or(hostport)
}

/// The host part of a URL (`https://kora.example:8443/x` gives `kora.example`).
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let h = host_of(rest).trim_start_matches('[').trim_end_matches(']');
    if h.is_empty() {
        None
    } else {
        Some(h.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(url_ok("https://kora.example.test:8443", "x").is_ok());
        assert!(url_ok("http://127.0.0.1:8096", "x").is_ok());
        assert!(url_ok("http://[::1]:8096", "x").is_ok());
        assert!(url_ok("http://localhost/x", "x").is_ok());
        assert!(url_ok("http://192.0.2.10:8096", "x").is_err());
        assert!(url_ok("http://127.0.0.1.example.test/", "x").is_err());
        assert!(url_ok("ftp://x", "x").is_err());
        assert_eq!(
            url_host("https://kora.example.test:8443/v1").as_deref(),
            Some("kora.example.test")
        );
        assert_eq!(url_host("http://[::1]:80").as_deref(), Some("::1"));
    }

    #[test]
    fn the_example_parses() {
        let c = Config::parse(include_str!("../dist/tentacle.example.toml")).unwrap();
        assert_eq!(c.mode, RunMode::Warn);
        assert_eq!(c.act, Act::Disabled);
        assert!(!c.collectors.apps.enabled);
    }

    #[test]
    fn typos_and_bad_values_are_refused() {
        assert!(Config::parse("device = \"DV-1\"\nmdoe = \"warn\"").is_err());
        assert!(Config::parse("device = \"DV-1\"\nmode = \"enforce\"").is_err());
        assert!(Config::parse("device = \"bad id\"").is_err());
        assert!(
            Config::parse("device = \"DV-1\"\nact = \"enabled\"\nact_socket = \"run/x.sock\"")
                .is_err()
        );
        let c = Config::parse("device = \"DV-1\"").unwrap();
        assert_eq!(c.mode, RunMode::Warn);
        assert!(c.collectors.journal.enabled);
    }

    #[test]
    fn act_is_refused_for_a_macos_config_and_for_any_config_on_a_mac() {
        let mac = "device = \"DV-1\"\nplatform = \"macos\"\nact = \"enabled\"";
        assert!(Config::parse(mac).is_err());
        let linux = "device = \"DV-1\"\nact = \"enabled\"";
        // On a Mac even a linux config may not enable act.
        assert_eq!(Config::parse(linux).is_err(), cfg!(target_os = "macos"));
    }
}
