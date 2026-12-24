//! Health: the "Up" status of every configured target (docs/design/plugins.md,
//! F-046.2 to .5).
//!
//! A target is a host and port, with or without a plugin device behind it.
//! Four levels are checked in order and the first that fails decides what
//! Flynn sees: reachable, logged in, doing its job, data fresh. This module
//! holds the pure parts: the config (`[up]` and `[[target]]`), the checks
//! ([`evaluate`]), and the [`Monitor`] that turns results into state,
//! transitions, backoff and alerts. It opens one socket kind only
//! ([`TcpReach`]) and never writes anywhere: `flynnosd` runs it and records
//! what the [`Effect`]s say.

use crate::config::{ConfigError, DeviceConfig, valid_host, valid_id};
use crate::plugin::{Ctx, DevicePlugin, Step};
use serde_json::{Value, json};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Seconds between checks of a healthy target.
pub const DEFAULT_INTERVAL_S: u64 = 30;
/// The longest gap between checks of a target that is down.
pub const DEFAULT_BACKOFF_MAX_S: u64 = 300;
/// How long an important target stays bad before "waiting on Flynn".
pub const DEFAULT_ALERT_S: u64 = 300;
/// How long a first failure waits for its confirming second look.
pub const CONFIRM_S: u64 = 5;
/// How long a connect may take before it counts as "timed out".
pub const DEFAULT_TIMEOUT_MS: u64 = 2_000;
/// The least time between two "last seen" writes for one target.
pub const SEEN_EVERY_S: u64 = 900;
/// The least time between two ledger readings of a state change for one
/// target, so a flapping target cannot flood its asset's log. A Down -> Up
/// after an alert always gets its reading.
pub const READING_EVERY_S: u64 = 300;
/// "Updating" longer than this counts as down for alerting: an update that
/// never ends is a problem somebody should look at.
pub const UPDATING_CAP_S: u64 = 1_800;

/// The four things checked, in order (cheapest first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Reachable,
    LoggedIn,
    DoingJob,
    Fresh,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Reachable => "reachable",
            Level::LoggedIn => "logged_in",
            Level::DoingJob => "doing_job",
            Level::Fresh => "fresh",
        }
    }
}

/// What a target is, worst first (so `sort()` puts the worst on top).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Down,
    KeyFailed,
    Stale,
    Updating,
    /// Not checked yet since start.
    Unknown,
    Up,
    Off,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Down => "down",
            State::KeyFailed => "key_failed",
            State::Stale => "stale",
            State::Updating => "updating",
            State::Unknown => "unknown",
            State::Up => "up",
            State::Off => "off",
        }
    }

    /// The word shown to Flynn.
    pub fn word(self) -> &'static str {
        match self {
            State::Down => "Down",
            State::KeyFailed => "Key failed",
            State::Stale => "Stale",
            State::Updating => "Updating",
            State::Unknown => "Checking",
            State::Up => "Up",
            State::Off => "Off",
        }
    }

    /// A problem: it is what "waiting on Flynn" is raised for.
    pub fn is_bad(self) -> bool {
        matches!(self, State::Down | State::KeyFailed | State::Stale)
    }
}

// ------------------------------------------------------------------ config

/// `[up]`: how often, how far to back off, how long before an alert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpConfig {
    pub interval_s: u64,
    pub backoff_max_s: u64,
    pub down_alert_s: u64,
    pub timeout_ms: u64,
}

impl Default for UpConfig {
    fn default() -> UpConfig {
        UpConfig {
            interval_s: DEFAULT_INTERVAL_S,
            backoff_max_s: DEFAULT_BACKOFF_MAX_S,
            down_alert_s: DEFAULT_ALERT_S,
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

/// One `[[target]]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetConfig {
    pub id: String,
    /// The short name shown in the list (`HA Yellow`).
    pub name: String,
    pub host: String,
    pub port: u16,
    /// A `[[device]]` id: its plugin answers the deeper levels.
    pub device: Option<String>,
    pub enabled: bool,
    /// Down for long enough raises an item in "waiting on Flynn".
    pub important: bool,
    /// Data older than this is Stale (needs a plugin that reports an age).
    pub stale_after_s: Option<u64>,
    /// Overrides `[up] down_alert_s` for this target.
    pub down_alert_s: Option<u64>,
    /// The asset (`AS-12`) that gets "last seen" and the transition readings.
    pub asset: Option<String>,
}

fn err(at: impl Into<String>, message: impl Into<String>) -> ConfigError {
    ConfigError {
        at: at.into(),
        message: message.into(),
    }
}

fn whole(at: &str, v: &toml::Value, lo: u64, hi: u64) -> Result<u64, ConfigError> {
    match v {
        toml::Value::Integer(n) if (lo as i64..=hi as i64).contains(n) => Ok(*n as u64),
        _ => Err(err(at, format!("must be a whole number from {lo} to {hi}"))),
    }
}

fn flag(at: &str, v: &toml::Value) -> Result<bool, ConfigError> {
    v.as_bool().ok_or_else(|| err(at, "must be true or false"))
}

fn short_text(at: &str, v: &toml::Value) -> Result<String, ConfigError> {
    match v {
        toml::Value::String(s)
            if !s.is_empty() && s.chars().count() <= 40 && !s.chars().any(char::is_control) =>
        {
            Ok(s.clone())
        }
        _ => Err(err(at, "must be a short text (up to 40 characters)")),
    }
}

/// An asset id as the ledger spells it: `AS-` and digits.
pub fn valid_asset(s: &str) -> bool {
    s.strip_prefix("AS-")
        .is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.chars().all(|c| c.is_ascii_digit()))
}

/// Parse `[up]` and `[[target]]` out of a whole `flynnos.toml`. Everything
/// else in the file is ignored here (its own parser checks it). Targets with
/// no `host` take it from their `device`'s door when [`resolve`] runs.
pub fn parse_targets(text: &str) -> Result<(UpConfig, Vec<RawTarget>), ConfigError> {
    let doc: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| err("flynnos.toml", e.message().to_string()))?;
    let mut up = UpConfig::default();
    if let Some(v) = doc.get("up") {
        let t = v.as_table().ok_or_else(|| err("up", "must be a table"))?;
        for (k, val) in t {
            let at = format!("up.{k}");
            match k.as_str() {
                "interval_s" => up.interval_s = whole(&at, val, 30, 60)?,
                "backoff_max_s" => up.backoff_max_s = whole(&at, val, 30, 900)?,
                "down_alert_s" => up.down_alert_s = whole(&at, val, 30, 86_400)?,
                "timeout_ms" => up.timeout_ms = whole(&at, val, 200, 10_000)?,
                _ => {
                    return Err(err(
                        at,
                        "unknown key (known: interval_s, backoff_max_s, down_alert_s, timeout_ms)",
                    ));
                }
            }
        }
        if up.backoff_max_s < up.interval_s {
            return Err(err("up.backoff_max_s", "must not be less than interval_s"));
        }
    }
    let mut out: Vec<RawTarget> = Vec::new();
    if let Some(v) = doc.get("target") {
        let list = v
            .as_array()
            .ok_or_else(|| err("target", "must be an array of tables: [[target]]"))?;
        for (i, item) in list.iter().enumerate() {
            let at = format!("target[{i}]");
            let t = item.as_table().ok_or_else(|| err(&at, "must be a table"))?;
            let mut r = RawTarget::default();
            for (k, val) in t {
                let here = format!("{at}.{k}");
                match k.as_str() {
                    "id" => {
                        let s = val.as_str().unwrap_or("");
                        if !valid_id(s) {
                            return Err(err(
                                here,
                                "must be lower-case letters, digits and -, starting with a letter, up to 32 long",
                            ));
                        }
                        r.id = s.to_owned();
                    }
                    "name" => r.name = Some(short_text(&here, val)?),
                    "host" => {
                        let s = val.as_str().unwrap_or("");
                        if !valid_host(s) {
                            return Err(err(
                                here,
                                "must be a host name or address (no leading -, spaces or @)",
                            ));
                        }
                        r.host = Some(s.to_owned());
                    }
                    "port" => r.port = Some(whole(&here, val, 1, 65_535)? as u16),
                    "device" => {
                        let s = val.as_str().unwrap_or("");
                        if !valid_id(s) {
                            return Err(err(here, "must be a [[device]] id"));
                        }
                        r.device = Some(s.to_owned());
                    }
                    "enabled" => r.enabled = Some(flag(&here, val)?),
                    "important" => r.important = Some(flag(&here, val)?),
                    "stale_after_s" => r.stale_after_s = Some(whole(&here, val, 30, 604_800)?),
                    "down_alert_s" => r.down_alert_s = Some(whole(&here, val, 30, 86_400)?),
                    "asset" => {
                        let s = val.as_str().unwrap_or("");
                        if !valid_asset(s) {
                            return Err(err(here, "must be an asset id like AS-12"));
                        }
                        r.asset = Some(s.to_owned());
                    }
                    _ => {
                        return Err(err(
                            here,
                            "unknown key (known: id, name, host, port, device, enabled, important, stale_after_s, down_alert_s, asset)",
                        ));
                    }
                }
            }
            if r.id.is_empty() {
                return Err(err(format!("{at}.id"), "is required"));
            }
            if out.iter().any(|o| o.id == r.id) {
                return Err(err(format!("{at}.id"), format!("{:?} is used twice", r.id)));
            }
            out.push(r);
        }
    }
    Ok((up, out))
}

/// A `[[target]]` as written: host and port may come from its device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawTarget {
    pub id: String,
    pub name: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub device: Option<String>,
    pub enabled: Option<bool>,
    pub important: Option<bool>,
    pub stale_after_s: Option<u64>,
    pub down_alert_s: Option<u64>,
    pub asset: Option<String>,
}

/// `(host, port)` of a device's native door (its URL), else its ssh door.
fn device_address(d: &DeviceConfig) -> Option<(String, u16)> {
    if let Some(url) = d.native.as_ref().and_then(|n| n.url.as_deref()) {
        let (https, rest) = match url.strip_prefix("https://") {
            Some(r) => (true, r),
            None => (false, url.strip_prefix("http://")?),
        };
        let auth = rest.split('/').next()?;
        return Some(match auth.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
                (h.to_owned(), p.parse().ok()?)
            }
            _ => (auth.to_owned(), if https { 443 } else { 80 }),
        });
    }
    d.ssh.as_ref().map(|s| (s.host.clone(), s.port))
}

/// The example targets FlynnOS ships, all **off**: Flynn switches one on by
/// writing a `[[target]]` with the same id and `enabled = true` (and the
/// right host, if the name differs on his network).
pub fn seed_targets() -> Vec<TargetConfig> {
    #[allow(clippy::type_complexity)]
    const SEEDS: &[(&str, &str, &str, u16, bool)] = &[
        ("arcade", "ARCADE", "127.0.0.1", 7870, true),
        ("ha-yellow", "HA Yellow", "homeassistant.local", 8123, true),
        ("macbook-a", "MacBook A", "macbook-a.local", 22, false),
        ("macbook-b", "MacBook B", "macbook-b.local", 22, false),
        ("nuc", "NUC", "nuc.local", 22, false),
        ("solar-pi", "Solar Pi", "solar-pi.local", 22, false),
        ("pikvm", "PiKVM", "pikvm.local", 443, false),
    ];
    SEEDS
        .iter()
        .map(|(id, name, host, port, important)| TargetConfig {
            id: (*id).into(),
            name: (*name).into(),
            host: (*host).into(),
            port: *port,
            device: None,
            enabled: false,
            important: *important,
            stale_after_s: None,
            down_alert_s: None,
            asset: None,
        })
        .collect()
}

/// The final targets: the seeds, replaced by (or added to) what the file
/// says. A target with a `device` takes the missing host and port from that
/// device's door; a device that does not exist is an error.
pub fn resolve(
    raw: &[RawTarget],
    devices: &[DeviceConfig],
) -> Result<Vec<TargetConfig>, ConfigError> {
    let mut out = seed_targets();
    for (i, r) in raw.iter().enumerate() {
        let at = format!("target[{i}]");
        let dev = match &r.device {
            Some(d) => Some(
                devices
                    .iter()
                    .find(|x| &x.id == d)
                    .ok_or_else(|| err(format!("{at}.device"), format!("no [[device]] {d:?}")))?,
            ),
            None => None,
        };
        let seed = out.iter().position(|t| t.id == r.id);
        let base = seed.map(|p| out[p].clone());
        let from_dev = dev.and_then(device_address);
        let host = r
            .host
            .clone()
            .or_else(|| from_dev.as_ref().map(|d| d.0.clone()))
            .or_else(|| base.as_ref().map(|b| b.host.clone()))
            .ok_or_else(|| {
                err(
                    format!("{at}.host"),
                    "is required (or name a device that has a url or ssh host)",
                )
            })?;
        let port = r
            .port
            .or_else(|| from_dev.as_ref().map(|d| d.1))
            .or_else(|| base.as_ref().map(|b| b.port))
            .ok_or_else(|| {
                err(
                    format!("{at}.port"),
                    "is required (or name a device that has a url or ssh port)",
                )
            })?;
        let t = TargetConfig {
            id: r.id.clone(),
            name: r
                .name
                .clone()
                .or_else(|| base.as_ref().map(|b| b.name.clone()))
                .unwrap_or_else(|| r.id.clone()),
            host,
            port,
            device: r.device.clone().or_else(|| base.as_ref()?.device.clone()),
            enabled: r.enabled.unwrap_or(true),
            important: r
                .important
                .or_else(|| base.as_ref().map(|b| b.important))
                .unwrap_or(false),
            stale_after_s: r.stale_after_s,
            down_alert_s: r.down_alert_s,
            asset: r.asset.clone(),
        };
        match seed {
            Some(p) => out[p] = t,
            None => out.push(t),
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ checks

/// Can the target be reached? Returns the time it took, in ms, or why not.
pub trait Reach: Send + Sync {
    fn reach(&self, host: &str, port: u16, timeout: Duration) -> Result<u64, String>;
}

/// Name lookups running now (see [`lookup_within`]).
static LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The most name lookups left running at once.
const LOOKUPS_MAX: usize = 8;

/// Run a name lookup, waiting for it no longer than `timeout`. The system
/// resolver has no deadline of its own, so it runs on a thread; one still
/// stuck inside the resolver is left to finish alone.
///
/// At most [`LOOKUPS_MAX`] lookups run at once: a resolver that never returns
/// must not pile up one thread per check on a small box. Past that the check
/// fails ("name lookup busy") until one of them ends.
fn lookup_within<F>(f: F, timeout: Duration) -> Result<Vec<std::net::SocketAddr>, String>
where
    F: FnOnce() -> std::io::Result<Vec<std::net::SocketAddr>> + Send + 'static,
{
    use std::sync::atomic::Ordering;
    if LOOKUPS.fetch_add(1, Ordering::SeqCst) >= LOOKUPS_MAX {
        LOOKUPS.fetch_sub(1, Ordering::SeqCst);
        return Err("name lookup busy".into());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("up-lookup".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let r = f();
            LOOKUPS.fetch_sub(1, Ordering::SeqCst);
            let _ = tx.send(r);
        });
    if spawned.is_err() {
        LOOKUPS.fetch_sub(1, Ordering::SeqCst);
        return Err("name lookup could not start".into());
    }
    match rx.recv_timeout(timeout) {
        Ok(Ok(a)) => Ok(a),
        Ok(Err(_)) => Err("name not found".into()),
        Err(_) => Err("name lookup timed out".into()),
    }
}

/// A TCP connect: the port answering is the proof, the time is the latency.
/// (ICMP needs raw sockets or root; a port that answers says more.)
pub struct TcpReach;

impl Reach for TcpReach {
    fn reach(&self, host: &str, port: u16, timeout: Duration) -> Result<u64, String> {
        // an address needs no lookup (and no thread)
        let addrs = match host.parse::<std::net::IpAddr>() {
            Ok(ip) => vec![std::net::SocketAddr::new(ip, port)],
            Err(_) => {
                let name = host.to_string();
                lookup_within(
                    move || (name.as_str(), port).to_socket_addrs().map(|a| a.collect()),
                    timeout,
                )?
            }
        };
        if addrs.is_empty() {
            return Err("name not found".into());
        }
        let mut why = "unreachable".to_string();
        for a in addrs {
            let t = Instant::now();
            match TcpStream::connect_timeout(&a, timeout) {
                Ok(_) => return Ok(t.elapsed().as_millis() as u64),
                Err(e) => {
                    why = match e.kind() {
                        std::io::ErrorKind::ConnectionRefused => "connection refused",
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                            "timed out"
                        }
                        _ => "unreachable",
                    }
                    .into()
                }
            }
        }
        Err(why)
    }
}

/// What the plugin behind a target answers (the levels above reachable).
pub trait Checks {
    fn updating(&self) -> Option<String>;
    fn auth(&self) -> Step;
    fn read(&self) -> Step;
    fn age_ms(&self) -> Option<u64>;
    fn version(&self) -> Option<String>;
}

/// [`Checks`] for one device of a hub: the plugin's methods with a context.
pub struct HubChecks<'a> {
    plugin: &'a dyn DevicePlugin,
    cx: Ctx<'a>,
}

impl<'a> HubChecks<'a> {
    pub fn new(plugin: &'a dyn DevicePlugin, cx: Ctx<'a>) -> HubChecks<'a> {
        HubChecks { plugin, cx }
    }
}

impl Checks for HubChecks<'_> {
    fn updating(&self) -> Option<String> {
        self.plugin.updating(&self.cx)
    }
    fn auth(&self) -> Step {
        self.plugin.check_auth(&self.cx)
    }
    fn read(&self) -> Step {
        self.plugin.check_read(&self.cx)
    }
    fn age_ms(&self) -> Option<u64> {
        self.plugin.last_good_age_ms(&self.cx)
    }
    fn version(&self) -> Option<String> {
        self.plugin.health_version(&self.cx)
    }
}

/// One round of checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub state: State,
    /// Why, for any state but Up: `connection refused`, `key refused: ...`.
    pub why: Option<String>,
    /// The first level that failed, if one did.
    pub failed: Option<Level>,
    pub latency_ms: Option<u64>,
    /// The target answered (so "last seen" moves).
    pub seen: bool,
    pub version: Option<String>,
}

/// Run the levels in order; the first that fails decides.
pub fn evaluate(
    t: &TargetConfig,
    timeout: Duration,
    reach: &dyn Reach,
    checks: Option<&dyn Checks>,
) -> Reading {
    let r = reach.reach(&t.host, t.port, timeout);
    let updating = checks.and_then(|c| c.updating());
    let mk = |state, why: Option<String>, failed, latency, seen| Reading {
        state,
        why,
        failed,
        latency_ms: latency,
        seen,
        version: None,
    };
    let ms = match r {
        Ok(ms) => ms,
        Err(why) => {
            return match updating {
                Some(u) => mk(State::Updating, Some(u), None, None, false),
                None => mk(State::Down, Some(why), Some(Level::Reachable), None, false),
            };
        }
    };
    if let Some(u) = updating {
        return mk(State::Updating, Some(u), None, Some(ms), true);
    }
    let Some(c) = checks else {
        return mk(State::Up, None, None, Some(ms), true);
    };
    if let Step::Failed(m) = c.auth() {
        return mk(
            State::KeyFailed,
            Some(m),
            Some(Level::LoggedIn),
            Some(ms),
            true,
        );
    }
    if let Step::Failed(m) = c.read() {
        return mk(
            State::Down,
            Some(format!("read failed: {m}")),
            Some(Level::DoingJob),
            Some(ms),
            true,
        );
    }
    if let (Some(limit), Some(age)) = (t.stale_after_s, c.age_ms())
        && age / 1000 > limit
    {
        return mk(
            State::Stale,
            Some(format!("last good reading {}", ago(age))),
            Some(Level::Fresh),
            Some(ms),
            true,
        );
    }
    let mut up = mk(State::Up, None, None, Some(ms), true);
    up.version = c.version();
    up
}

/// `45s ago`, `12m ago`, `3h ago`, `2d ago`.
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..=89 => format!("{s}s ago"),
        90..=5_399 => format!("{}m ago", (s + 30) / 60),
        5_400..=129_599 => format!("{}h ago", (s + 1_800) / 3_600),
        _ => format!("{}d ago", (s + 43_200) / 86_400),
    }
}

// ----------------------------------------------------------------- monitor

/// Something to record or raise. The runner applies these; the monitor never
/// touches the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// A state change (not every probe).
    Transition {
        id: String,
        name: String,
        asset: Option<String>,
        from: State,
        to: State,
        why: Option<String>,
        at_ms: i64,
        /// Write a ledger reading for it. False when this target already had
        /// one within [`READING_EVERY_S`] (a flapping target); the change is
        /// still logged and still closes a question.
        record: bool,
    },
    /// The target answered: its asset's "last seen".
    Seen {
        id: String,
        asset: Option<String>,
        at_ms: i64,
    },
    /// An important target has been bad too long: ask Flynn.
    Raise {
        id: String,
        name: String,
        state: State,
        why: Option<String>,
        since_ms: i64,
    },
    /// It is fine again: close that question.
    Clear {
        id: String,
        name: String,
        /// What it is now: Up, or Updating (not a problem, but not "back").
        to: State,
    },
}

struct Tracker {
    cfg: TargetConfig,
    state: State,
    why: Option<String>,
    failed: Option<Level>,
    latency_ms: Option<u64>,
    version: Option<String>,
    last_check_ms: Option<i64>,
    last_seen_ms: Option<i64>,
    seen_written_ms: Option<i64>,
    last_change_ms: Option<i64>,
    bad_since_ms: Option<i64>,
    fails: u32,
    confirming: bool,
    next_due_ms: i64,
    alerted: bool,
    updating_since_ms: Option<i64>,
    reading_written_ms: Option<i64>,
    /// The state the last ledger reading left it in (Unknown before any).
    recorded: State,
}

/// What one target looks like right now, for `get @health` and PORTAL.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetStatus {
    pub id: String,
    pub name: String,
    pub state: State,
    pub why: Option<String>,
    pub failed: Option<Level>,
    pub latency_ms: Option<u64>,
    pub version: Option<String>,
    pub important: bool,
    pub device: Option<String>,
    pub asset: Option<String>,
    pub last_check_ms: Option<i64>,
    pub last_seen_ms: Option<i64>,
    pub last_change_ms: Option<i64>,
    /// The monitor is waiting out a backoff after this many failures.
    pub fails: u32,
}

impl TargetStatus {
    /// The registry fields: ages are computed at `now_ms` so a client never
    /// does clock arithmetic against a clock it cannot trust.
    pub fn to_json(&self, now_ms: i64) -> Value {
        let age = |t: Option<i64>| t.map(|t| (now_ms - t).max(0) / 1000);
        let mut v = json!({
            "id": self.id,
            "name": self.name,
            "state": self.state.as_str(),
            "word": self.state.word(),
            "important": self.important,
            "gem": "registry/health",
        });
        let o = v.as_object_mut().expect("object");
        if let Some(w) = &self.why {
            o.insert("why".into(), json!(w));
        }
        if let Some(l) = self.failed {
            o.insert("failed_level".into(), json!(l.as_str()));
        }
        if let Some(m) = self.latency_ms {
            o.insert("latency_ms".into(), json!(m));
        }
        if let Some(x) = &self.version {
            o.insert("version".into(), json!(x));
        }
        if let Some(d) = &self.device {
            o.insert("device".into(), json!(d));
        }
        if let Some(a) = &self.asset {
            o.insert("asset".into(), json!(a));
        }
        for (k, t) in [
            ("checked_s_ago", self.last_check_ms),
            ("seen_s_ago", self.last_seen_ms),
            ("changed_s_ago", self.last_change_ms),
        ] {
            if let Some(a) = age(t) {
                o.insert(k.into(), json!(a));
            }
        }
        if self.fails > 0 {
            o.insert("failures_in_a_row".into(), json!(self.fails));
        }
        v
    }
}

/// The targets and their state. Not thread-safe by itself: [`Board`] wraps it.
pub struct Monitor {
    up: UpConfig,
    targets: Vec<Tracker>,
    silent_off: Option<SilentOff>,
}

/// What a target that does not answer is, when the device list is asked
/// (FT-1798).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silence {
    /// Its own failure, or nobody can tell: Down, with its alarm.
    Alarm,
    /// Its device may be switched off, not yet long enough to say: Down, and
    /// the alarm waits.
    Hold,
    /// Its listed device is silent too, and has been for a while: Off.
    Off,
}

/// Told what every check of a target found, so it follows the device list:
/// whether the target answered, when its silence began and the time now. The
/// verdict counts only for a silent target.
pub type SilentOff = Box<dyn Fn(&TargetConfig, bool, i64, i64) -> Silence + Send>;

/// An always-on device of the list as the last look left it, and the targets
/// that are at one of its addresses.
#[derive(Clone, Debug, PartialEq)]
pub struct WatchedDevice {
    pub status: TargetStatus,
    pub targets: Vec<String>,
}

impl Monitor {
    pub fn new(up: UpConfig, targets: Vec<TargetConfig>, now_ms: i64) -> Monitor {
        Monitor {
            targets: targets
                .into_iter()
                .map(|cfg| Tracker {
                    state: if cfg.enabled {
                        State::Unknown
                    } else {
                        State::Off
                    },
                    cfg,
                    why: None,
                    failed: None,
                    latency_ms: None,
                    version: None,
                    last_check_ms: None,
                    last_seen_ms: None,
                    seen_written_ms: None,
                    last_change_ms: None,
                    bad_since_ms: None,
                    fails: 0,
                    confirming: false,
                    next_due_ms: now_ms,
                    alerted: false,
                    updating_since_ms: None,
                    reading_written_ms: None,
                    recorded: State::Unknown,
                })
                .collect(),
            up,
            silent_off: None,
        }
    }

    /// Ask `off` about each target that does not answer (see [`Silence`]).
    /// The levels above reachable (logged in, doing its job, data fresh) stay
    /// as they are.
    pub fn with_silent_off(mut self, off: SilentOff) -> Monitor {
        self.silent_off = Some(off);
        self
    }

    pub fn up_config(&self) -> &UpConfig {
        &self.up
    }

    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// The enabled targets whose turn it is, as (index, config).
    pub fn due(&self, now_ms: i64) -> Vec<(usize, TargetConfig)> {
        self.targets
            .iter()
            .enumerate()
            .filter(|(_, t)| t.cfg.enabled && t.next_due_ms <= now_ms)
            .map(|(i, t)| (i, t.cfg.clone()))
            .collect()
    }

    /// When the next check is due (for the runner's sleep), if any.
    pub fn next_due_ms(&self) -> Option<i64> {
        self.targets
            .iter()
            .filter(|t| t.cfg.enabled)
            .map(|t| t.next_due_ms)
            .min()
    }

    /// Put a check's result in. One bad result after a good one only asks
    /// for a second look a few seconds later; the state flips on the second.
    pub fn record(&mut self, i: usize, r: Reading, now_ms: i64) -> Vec<Effect> {
        let base = (self.up.interval_s * 1000) as i64;
        let max = (self.up.backoff_max_s * 1000) as i64;
        let alert_default = self.up.down_alert_s;
        let Some(t) = self.targets.get_mut(i) else {
            return Vec::new();
        };
        if !t.cfg.enabled {
            return Vec::new();
        }
        let mut fx = Vec::new();
        t.last_check_ms = Some(now_ms);
        // at once, not after the second look: an answer says its device is on
        if let Some(ask) = &self.silent_off
            && (r.seen || r.state != State::Down)
        {
            ask(&t.cfg, r.seen, now_ms, now_ms);
        }
        let was_good = matches!(t.state, State::Up | State::Updating);
        if r.state.is_bad() && was_good && !t.confirming {
            // look again soon before calling it; the shown line keeps its
            // last good latency and no failed level until the state flips
            t.confirming = true;
            t.next_due_ms = now_ms + (CONFIRM_S * 1000) as i64;
            if r.seen {
                t.last_seen_ms = Some(now_ms);
            }
            return fx;
        }
        t.confirming = false;
        let mut r = r;
        let mut hold = false;
        if r.state == State::Down
            && r.failed == Some(Level::Reachable)
            && let Some(ask) = &self.silent_off
        {
            match ask(&t.cfg, false, t.bad_since_ms.unwrap_or(now_ms), now_ms) {
                Silence::Off => r.state = State::Off,
                Silence::Hold => hold = true,
                Silence::Alarm => {}
            }
        }
        t.latency_ms = r.latency_ms;
        t.failed = r.failed;
        if r.version.is_some() || r.state == State::Up {
            t.version = r.version.clone();
        }
        if r.seen {
            t.last_seen_ms = Some(now_ms);
            let due = t
                .seen_written_ms
                .is_none_or(|w| now_ms - w >= (SEEN_EVERY_S * 1000) as i64);
            if due {
                t.seen_written_ms = Some(now_ms);
                fx.push(Effect::Seen {
                    id: t.cfg.id.clone(),
                    asset: t.cfg.asset.clone(),
                    at_ms: now_ms,
                });
            }
        }
        let from = t.state;
        t.why = r.why.clone();
        if r.state == State::Updating {
            t.updating_since_ms.get_or_insert(now_ms);
        } else {
            t.updating_since_ms = None;
        }
        if r.state != from {
            // a flapping target gets one reading per window, except the
            // recovery of a target Flynn was asked about
            // (the first answer after a start is not a flap and does not
            // use the window up)
            let recovery = from == State::Down && r.state == State::Up && t.alerted;
            let record = recovery
                || from == State::Unknown
                || t.reading_written_ms
                    .is_none_or(|w| now_ms - w >= (READING_EVERY_S * 1000) as i64);
            if record && from != State::Unknown {
                t.reading_written_ms = Some(now_ms);
            }
            if record {
                t.recorded = r.state;
            }
            t.state = r.state;
            t.last_change_ms = Some(now_ms);
            fx.push(Effect::Transition {
                id: t.cfg.id.clone(),
                name: t.cfg.name.clone(),
                asset: t.cfg.asset.clone(),
                from,
                to: r.state,
                why: r.why.clone(),
                at_ms: now_ms,
                record,
            });
        } else if t.recorded != State::Unknown
            && t.recorded != t.state
            && t.reading_written_ms
                .is_none_or(|w| now_ms - w >= (READING_EVERY_S * 1000) as i64)
        {
            // a flap left the ledger on a state it is no longer in (say the
            // last change written was Down -> Up, and it is Down again): once
            // the window is over, write where it settled
            fx.push(Effect::Transition {
                id: t.cfg.id.clone(),
                name: t.cfg.name.clone(),
                asset: t.cfg.asset.clone(),
                from: t.recorded,
                to: t.state,
                why: t.why.clone(),
                at_ms: now_ms,
                record: true,
            });
            t.reading_written_ms = Some(now_ms);
            t.recorded = t.state;
        }
        // "Updating" for too long is a problem too (for the alert only: the
        // state stays Updating, and the checks keep their normal rhythm)
        let stuck = r.state == State::Updating
            && t.updating_since_ms
                .is_some_and(|u| now_ms - u >= (UPDATING_CAP_S * 1000) as i64);
        if r.state.is_bad() {
            t.fails = t.fails.saturating_add(1);
            t.bad_since_ms.get_or_insert(now_ms);
            let shift = (t.fails - 1).min(6);
            // held: keep the rhythm, so it turns Off soon after its device
            t.next_due_ms = now_ms + if hold { base } else { (base << shift).min(max) };
            let after = (t.cfg.down_alert_s.unwrap_or(alert_default) * 1000) as i64;
            if t.cfg.important
                && !hold
                && !t.alerted
                && now_ms - t.bad_since_ms.unwrap_or(now_ms) >= after
            {
                t.alerted = true;
                fx.push(Effect::Raise {
                    id: t.cfg.id.clone(),
                    name: t.cfg.name.clone(),
                    state: r.state,
                    why: r.why,
                    since_ms: t.bad_since_ms.unwrap_or(now_ms),
                });
            }
        } else {
            t.fails = 0;
            t.bad_since_ms = None;
            t.next_due_ms = now_ms + base;
            if stuck {
                if t.cfg.important && !t.alerted {
                    t.alerted = true;
                    fx.push(Effect::Raise {
                        id: t.cfg.id.clone(),
                        name: t.cfg.name.clone(),
                        state: r.state,
                        why: Some("still updating".into()),
                        since_ms: t.updating_since_ms.unwrap_or(now_ms),
                    });
                }
            } else if t.alerted {
                t.alerted = false;
                fx.push(Effect::Clear {
                    id: t.cfg.id.clone(),
                    name: t.cfg.name.clone(),
                    to: r.state,
                });
            }
        }
        fx
    }

    /// The question of an [`Effect::Raise`] for target `i` could not be
    /// written: the next bad probe raises it again (FT-1468).
    pub fn raise_failed(&mut self, i: usize) {
        if let Some(t) = self.targets.get_mut(i) {
            t.alerted = false;
        }
    }

    /// Every target, worst first, important before the rest within a state.
    pub fn status(&self) -> Vec<TargetStatus> {
        let mut v: Vec<TargetStatus> = self
            .targets
            .iter()
            .map(|t| TargetStatus {
                id: t.cfg.id.clone(),
                name: t.cfg.name.clone(),
                state: t.state,
                why: t.why.clone(),
                failed: t.failed,
                latency_ms: t.latency_ms,
                version: t.version.clone(),
                important: t.cfg.important,
                device: t.cfg.device.clone(),
                asset: t.cfg.asset.clone(),
                last_check_ms: t.last_check_ms,
                last_seen_ms: t.last_seen_ms,
                last_change_ms: t.last_change_ms,
                fails: t.fails,
            })
            .collect();
        v.sort_by(|a, b| {
            a.state
                .cmp(&b.state)
                .then(b.important.cmp(&a.important))
                .then(a.id.cmp(&b.id))
        });
        v
    }
}

/// The shared copy of the latest results: the runner writes it, `get @health`
/// and PORTAL read it.
#[derive(Clone, Default)]
pub struct Board {
    inner: Arc<Mutex<Vec<TargetStatus>>>,
    devices: Arc<Mutex<Vec<WatchedDevice>>>,
}

impl Board {
    pub fn new() -> Board {
        Board::default()
    }

    pub fn publish(&self, s: Vec<TargetStatus>) {
        *self.inner.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }

    pub fn snapshot(&self) -> Vec<TargetStatus> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The always-on devices of the list, kept apart from the targets
    /// (FT-1798): Home and Home Assistant add them.
    pub fn publish_devices(&self, d: Vec<WatchedDevice>) {
        *self.devices.lock().unwrap_or_else(|e| e.into_inner()) = d;
    }

    /// As the last look judged them, except that one with a watched address
    /// answering at its last check is not down.
    pub fn devices(&self) -> Vec<WatchedDevice> {
        let targets = self.snapshot();
        let mut devices = self
            .devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for d in &mut devices {
            let answers = targets.iter().any(|t| {
                d.targets.contains(&t.id)
                    && t.last_check_ms.is_some()
                    && t.last_seen_ms == t.last_check_ms
            });
            if d.status.state == State::Down && answers {
                d.status.state = State::Up;
                d.status.why = None;
                d.status.failed = None;
            }
        }
        devices
    }

    /// `get @health`: the `fields` of the registry item.
    pub fn read(&self, id: &str, now_ms: i64) -> Option<Value> {
        let snap = self.snapshot();
        if id == "@health" {
            let list: Vec<Value> = snap.iter().map(|s| s.to_json(now_ms)).collect();
            let worst = snap
                .iter()
                .map(|s| s.state)
                .filter(|s| *s != State::Off)
                .min();
            return Some(json!({
                "targets": list,
                "worst": worst.map(|s| s.as_str()),
                "checked": snap.iter().filter(|s| s.state != State::Off).count(),
                // switched off in the file; a silent one (it has a why) is not
                "off": snap.iter().filter(|s| s.state == State::Off && s.why.is_none()).count(),
            }));
        }
        let name = id.strip_prefix("@health/")?;
        snap.iter()
            .find(|s| s.id == name)
            .map(|s| s.to_json(now_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeDevice, FakeHealth};
    use crate::{Hub, NoCredentials, parse_devices};

    struct Fixed(Result<u64, String>);
    impl Reach for Fixed {
        fn reach(&self, _: &str, _: u16, _: Duration) -> Result<u64, String> {
            self.0.clone()
        }
    }

    struct Script {
        auth: Step,
        read: Step,
        age: Option<u64>,
        updating: Option<String>,
    }
    impl Default for Script {
        fn default() -> Script {
            Script {
                auth: Step::Ok,
                read: Step::Ok,
                age: Some(1_000),
                updating: None,
            }
        }
    }
    impl Checks for Script {
        fn updating(&self) -> Option<String> {
            self.updating.clone()
        }
        fn auth(&self) -> Step {
            self.auth.clone()
        }
        fn read(&self) -> Step {
            self.read.clone()
        }
        fn age_ms(&self) -> Option<u64> {
            self.age
        }
        fn version(&self) -> Option<String> {
            Some("1.2.3".into())
        }
    }

    fn target(important: bool) -> TargetConfig {
        TargetConfig {
            id: "ha".into(),
            name: "HA Yellow".into(),
            host: "ha.example".into(),
            port: 8123,
            device: Some("ha".into()),
            enabled: true,
            important,
            stale_after_s: Some(600),
            down_alert_s: None,
            asset: Some("AS-7".into()),
        }
    }

    const T: Duration = Duration::from_millis(100);

    fn ev(r: Result<u64, String>, s: Option<&Script>) -> Reading {
        evaluate(&target(false), T, &Fixed(r), s.map(|s| s as &dyn Checks))
    }

    #[test]
    fn the_worst_problem_wins_in_level_order() {
        // all good
        let r = ev(Ok(18), Some(&Script::default()));
        assert_eq!((r.state, r.latency_ms, r.seen), (State::Up, Some(18), true));
        assert_eq!(r.version.as_deref(), Some("1.2.3"));
        // unreachable beats everything below it
        let bad = Script {
            auth: Step::Failed("k".into()),
            ..Script::default()
        };
        let r = ev(Err("connection refused".into()), Some(&bad));
        assert_eq!(r.state, State::Down);
        assert_eq!(r.why.as_deref(), Some("connection refused"));
        assert_eq!(r.failed, Some(Level::Reachable));
        assert!(!r.seen);
        // key beats read and freshness
        let all = Script {
            auth: Step::Failed("token refused".into()),
            read: Step::Failed("x".into()),
            age: Some(99_999_000),
            updating: None,
        };
        let r = ev(Ok(5), Some(&all));
        assert_eq!(r.state, State::KeyFailed);
        assert_eq!(r.failed, Some(Level::LoggedIn));
        assert!(r.seen);
        // read beats freshness
        let s = Script {
            read: Step::Failed("no answer".into()),
            age: Some(99_999_000),
            ..Script::default()
        };
        let r = ev(Ok(5), Some(&s));
        assert_eq!(r.state, State::Down);
        assert_eq!(r.why.as_deref(), Some("read failed: no answer"));
        assert_eq!(r.failed, Some(Level::DoingJob));
        // stale last
        let s = Script {
            age: Some(601_000),
            ..Script::default()
        };
        let r = ev(Ok(5), Some(&s));
        assert_eq!(r.state, State::Stale);
        assert_eq!(r.why.as_deref(), Some("last good reading 10m ago"));
        // exactly at the limit is still fresh
        let s = Script {
            age: Some(600_000),
            ..Script::default()
        };
        assert_eq!(ev(Ok(5), Some(&s)).state, State::Up);
    }

    #[test]
    fn a_plain_device_has_only_the_first_level() {
        assert_eq!(ev(Ok(3), None).state, State::Up);
        assert_eq!(ev(Err("timed out".into()), None).state, State::Down);
        // no age reported: freshness is not judged
        let s = Script {
            age: None,
            ..Script::default()
        };
        assert_eq!(ev(Ok(3), Some(&s)).state, State::Up);
    }

    #[test]
    fn updating_is_not_broken() {
        let s = Script {
            updating: Some("installing 2026.12".into()),
            auth: Step::Failed("x".into()),
            ..Script::default()
        };
        // even unreachable (it is rebooting)
        let r = ev(Err("timed out".into()), Some(&s));
        assert_eq!(r.state, State::Updating);
        assert_eq!(r.why.as_deref(), Some("installing 2026.12"));
        assert!(!State::Updating.is_bad());
        let r = ev(Ok(9), Some(&s));
        assert_eq!(r.state, State::Updating);
        assert!(r.seen);
    }

    fn mon(important: bool) -> Monitor {
        let mut t = target(important);
        t.device = None;
        Monitor::new(UpConfig::default(), vec![t], 0)
    }

    fn up() -> Reading {
        evaluate(&target(true), T, &Fixed(Ok(10)), None)
    }
    fn down() -> Reading {
        evaluate(&target(true), T, &Fixed(Err("timed out".into())), None)
    }

    #[test]
    fn first_result_sets_the_state_and_records_a_transition() {
        let mut m = mon(false);
        assert_eq!(m.status()[0].state, State::Unknown);
        let fx = m.record(0, up(), 1_000);
        assert_eq!(m.status()[0].state, State::Up);
        assert!(matches!(
            &fx[..],
            [
                Effect::Seen { .. },
                Effect::Transition {
                    from: State::Unknown,
                    to: State::Up,
                    ..
                }
            ]
        ));
        // the next good probe changes nothing and records nothing
        let fx = m.record(0, up(), 31_000);
        assert!(fx.is_empty(), "{fx:?}");
        assert_eq!(m.status()[0].last_seen_ms, Some(31_000));
    }

    #[test]
    fn one_lost_probe_is_checked_again_before_it_counts() {
        let mut m = mon(false);
        m.record(0, up(), 0);
        let fx = m.record(0, down(), 30_000);
        assert!(fx.is_empty());
        assert_eq!(m.status()[0].state, State::Up);
        assert_eq!(m.next_due_ms(), Some(35_000));
        // the Up line does not half-change while it is being confirmed
        let s = &m.status()[0];
        assert_eq!((s.failed, s.latency_ms), (None, Some(10)));
        // it answers again: no change was ever recorded
        let fx = m.record(0, up(), 35_000);
        assert!(fx.is_empty());
        assert_eq!(m.status()[0].state, State::Up);
        // two bad in a row flips it
        m.record(0, down(), 60_000);
        let fx = m.record(0, down(), 65_000);
        assert!(matches!(
            &fx[..],
            [Effect::Transition {
                from: State::Up,
                to: State::Down,
                ..
            }]
        ));
        let s = &m.status()[0];
        assert_eq!(
            (s.state, s.why.as_deref()),
            (State::Down, Some("timed out"))
        );
        assert_eq!(s.last_change_ms, Some(65_000));
    }

    #[test]
    fn checks_back_off_while_down_and_reset_on_recovery() {
        let mut m = mon(false);
        m.record(0, down(), 0); // unknown -> down at once
        let mut gaps = Vec::new();
        let mut now = 0;
        for _ in 0..6 {
            let due = m.next_due_ms().unwrap();
            gaps.push(due - now);
            now = due;
            m.record(0, down(), now);
        }
        assert_eq!(gaps, [30_000, 60_000, 120_000, 240_000, 300_000, 300_000]);
        let fx = m.record(0, up(), now + 1);
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Transition {
                from: State::Down,
                to: State::Up,
                ..
            }
        )));
        assert_eq!(m.next_due_ms(), Some(now + 1 + 30_000));
        assert_eq!(m.status()[0].fails, 0);
    }

    #[test]
    fn due_skips_off_targets_and_those_not_yet_due() {
        let mut off = target(false);
        off.id = "off".into();
        off.enabled = false;
        let mut m = Monitor::new(UpConfig::default(), vec![target(false), off], 0);
        assert_eq!(m.due(0).len(), 1);
        assert_eq!(
            m.status().iter().filter(|s| s.state == State::Off).count(),
            1
        );
        m.record(0, up(), 0);
        assert!(m.due(1_000).is_empty());
        assert_eq!(m.due(30_000).len(), 1);
        // an off target ignores a stray result
        assert!(m.record(1, up(), 5).is_empty());
    }

    #[test]
    fn an_important_target_down_long_enough_raises_once_and_clears() {
        let mut m = mon(true);
        m.record(0, up(), 0);
        m.record(0, down(), 30_000);
        let fx = m.record(0, down(), 35_000);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        let fx = m.record(0, down(), 35_000 + 299_000);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        let fx = m.record(0, down(), 35_000 + 300_000);
        assert!(
            matches!(
                &fx[..],
                [Effect::Raise {
                    state: State::Down,
                    since_ms: 35_000,
                    ..
                }]
            ),
            "{fx:?}"
        );
        // once only
        assert!(m.record(0, down(), 35_000 + 600_000).is_empty());
        let fx = m.record(0, up(), 35_000 + 700_000);
        assert!(fx.iter().any(|e| matches!(e, Effect::Clear { .. })));
        // an ordinary target never raises
        let mut m = mon(false);
        m.record(0, up(), 0);
        m.record(0, down(), 30_000);
        m.record(0, down(), 35_000);
        assert!(m.record(0, down(), 9_000_000).is_empty());
    }

    #[test]
    fn updating_after_down_clears_the_alert() {
        let mut m = mon(true);
        m.record(0, down(), 0);
        let fx = m.record(0, down(), 300_000);
        assert!(fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        let u = Reading {
            state: State::Updating,
            why: Some("update".into()),
            failed: None,
            latency_ms: None,
            seen: false,
            version: None,
        };
        let fx = m.record(0, u, 330_000);
        assert!(fx.iter().any(|e| matches!(e, Effect::Clear { .. })));
        assert_eq!(m.status()[0].state, State::Updating);
    }

    #[test]
    fn last_seen_is_written_now_and_then_not_every_probe() {
        let mut m = mon(false);
        let mut seen = 0;
        for k in 0..40 {
            let fx = m.record(0, up(), k * 30_000);
            seen += fx
                .iter()
                .filter(|e| matches!(e, Effect::Seen { .. }))
                .count();
        }
        // 40 probes over 20 minutes: the first, then one 15 minutes later
        assert_eq!(seen, 2);
    }

    #[test]
    fn the_list_is_worst_first_and_important_first_within_a_state() {
        let mk = |id: &str, important: bool, state: State| {
            let mut t = target(important);
            t.id = id.into();
            (t, state)
        };
        let items = [
            mk("a-up", false, State::Up),
            mk("b-down", false, State::Down),
            mk("c-down-imp", true, State::Down),
            mk("d-stale", false, State::Stale),
            mk("e-key", false, State::KeyFailed),
            mk("f-upd", false, State::Updating),
        ];
        let mut m = Monitor::new(
            UpConfig::default(),
            items.iter().map(|(t, _)| t.clone()).collect(),
            0,
        );
        for (i, (_, s)) in items.iter().enumerate() {
            m.targets[i].state = *s;
        }
        let order: Vec<String> = m.status().into_iter().map(|s| s.id).collect();
        assert_eq!(
            order,
            ["c-down-imp", "b-down", "e-key", "d-stale", "f-upd", "a-up"]
        );
    }

    #[test]
    fn config_parses_and_checks_every_key() {
        let (up, raw) = parse_targets(
            r#"
[up]
interval_s = 45
backoff_max_s = 600
down_alert_s = 120
timeout_ms = 1500
[[target]]
id = "ha-yellow"
enabled = true
important = true
stale_after_s = 600
asset = "AS-4"
[[target]]
id = "nas"
name = "NAS"
host = "nas.example"
port = 445
"#,
        )
        .unwrap();
        assert_eq!(
            (
                up.interval_s,
                up.backoff_max_s,
                up.down_alert_s,
                up.timeout_ms
            ),
            (45, 600, 120, 1500)
        );
        assert_eq!(raw.len(), 2);
        let t = resolve(&raw, &[]).unwrap();
        // the seed was replaced in place (switched on), the new one added
        let ha = t.iter().find(|t| t.id == "ha-yellow").unwrap();
        assert!(ha.enabled && ha.important);
        assert_eq!((ha.host.as_str(), ha.port), ("homeassistant.local", 8123));
        assert_eq!(ha.name, "HA Yellow");
        assert_eq!(ha.asset.as_deref(), Some("AS-4"));
        assert_eq!(t.len(), seed_targets().len() + 1);
        assert_eq!(t.last().unwrap().name, "NAS");
    }

    fn bad(text: &str) -> ConfigError {
        parse_targets(text).unwrap_err()
    }

    #[test]
    fn config_mistakes_name_their_place() {
        assert_eq!(bad("[up]\ninterval_s = 5").at, "up.interval_s");
        assert_eq!(bad("[up]\ninterval_s = 90").at, "up.interval_s");
        assert_eq!(bad("[up]\nnope = 1").at, "up.nope");
        assert_eq!(
            bad("[up]\ninterval_s = 60\nbackoff_max_s = 30").at,
            "up.backoff_max_s"
        );
        assert_eq!(bad("[[target]]\nname = \"x\"").at, "target[0].id");
        assert_eq!(bad("[[target]]\nid = \"A\"").at, "target[0].id");
        assert_eq!(
            bad("[[target]]\nid = \"a\"\nhost = \"-x\"").at,
            "target[0].host"
        );
        assert_eq!(
            bad("[[target]]\nid = \"a\"\nport = 70000").at,
            "target[0].port"
        );
        assert_eq!(
            bad("[[target]]\nid = \"a\"\nasset = \"FT-1\"").at,
            "target[0].asset"
        );
        assert_eq!(
            bad("[[target]]\nid = \"a\"\ncolour = 1").at,
            "target[0].colour"
        );
        assert_eq!(
            bad("[[target]]\nid = \"a\"\n[[target]]\nid = \"a\"").at,
            "target[1].id"
        );
        // a new target with no host, and no device to take it from
        let (_, raw) = parse_targets("[[target]]\nid = \"zz\"").unwrap();
        assert_eq!(resolve(&raw, &[]).unwrap_err().at, "target[0].host");
        let (_, raw) = parse_targets("[[target]]\nid = \"zz\"\ndevice = \"nope\"").unwrap();
        assert_eq!(resolve(&raw, &[]).unwrap_err().at, "target[0].device");
        // other sections are not this parser's business
        assert!(parse_targets("[log]\nanything = 1").unwrap().1.is_empty());
    }

    #[test]
    fn a_target_takes_host_and_port_from_its_device() {
        let devs = parse_devices(
            "[[device]]\nid = \"ha\"\nplugin = \"fake\"\n[device.native]\nurl = \"http://ha.example:8123/x\"\n\
             [[device]]\nid = \"tls\"\nplugin = \"fake\"\n[device.native]\nurl = \"https://t.example\"\n\
             [[device]]\nid = \"sh\"\nplugin = \"fake\"\n[device.ssh]\nhost = \"s.example\"\nport = 2222\n",
        )
        .unwrap();
        let (_, raw) = parse_targets(
            "[[target]]\nid = \"a\"\ndevice = \"ha\"\n[[target]]\nid = \"b\"\ndevice = \"tls\"\n[[target]]\nid = \"c\"\ndevice = \"sh\"\n",
        )
        .unwrap();
        let t = resolve(&raw, &devs).unwrap();
        let get = |id: &str| {
            let t = t.iter().find(|t| t.id == id).unwrap();
            (t.host.clone(), t.port, t.name.clone())
        };
        assert_eq!(get("a"), ("ha.example".into(), 8123, "a".into()));
        assert_eq!(get("b"), ("t.example".into(), 443, "b".into()));
        assert_eq!(get("c"), ("s.example".into(), 2222, "c".into()));
    }

    #[test]
    fn the_seeds_are_all_off_and_cover_the_named_machines() {
        let s = seed_targets();
        assert!(s.iter().all(|t| !t.enabled));
        let ids: Vec<&str> = s.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "arcade",
                "ha-yellow",
                "macbook-a",
                "macbook-b",
                "nuc",
                "solar-pi",
                "pikvm"
            ]
        );
        let ha = &s[1];
        assert_eq!((ha.host.as_str(), ha.port), ("homeassistant.local", 8123));
        for t in &s {
            assert!(valid_id(&t.id) && valid_host(&t.host), "{}", t.id);
        }
    }

    #[test]
    fn the_hub_gives_a_plugins_checks() {
        let fake = Arc::new(FakeDevice::new());
        let hub = Hub::new(
            vec![fake.clone()],
            parse_devices("[[device]]\nid = \"lab\"\nplugin = \"fake\"\n[device.native]\n")
                .unwrap(),
            Arc::new(NoCredentials),
        )
        .unwrap();
        assert!(hub.checks("nope", 0).is_none());
        let c = hub.checks("lab", 0).unwrap();
        assert_eq!(c.auth(), Step::Ok);
        assert_eq!(c.age_ms(), None);
        fake.set_health(
            "lab",
            FakeHealth {
                auth: Some("token refused".into()),
                age_ms: Some(5_000),
                version: Some("9".into()),
                ..FakeHealth::default()
            },
        );
        let c = hub.checks("lab", 0).unwrap();
        assert_eq!(c.auth(), Step::Failed("token refused".into()));
        assert_eq!(
            (c.age_ms(), c.version().as_deref()),
            (Some(5_000), Some("9"))
        );
        let r = evaluate(&target(false), T, &Fixed(Ok(4)), Some(&c));
        assert_eq!(r.state, State::KeyFailed);
    }

    #[test]
    fn tcp_reach_tells_open_from_closed() {
        // open: a listener we hold for the whole test
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let ok = TcpReach.reach("127.0.0.1", port, Duration::from_secs(2));
        assert!(ok.is_ok(), "{ok:?}");
        // closed: a socket bound but never listening refuses connections on
        // every platform, and nobody else can take its port while it is held
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let closed = s.local_addr().unwrap().port();
        let r = TcpReach.reach("127.0.0.1", closed, Duration::from_secs(2));
        assert!(r.is_err(), "{r:?}");
        // a name that cannot be looked up is an error whatever the resolver says
        let r = TcpReach.reach("not an address", 80, Duration::from_millis(500));
        assert!(r.is_err(), "{r:?}");
    }

    #[test]
    fn a_name_lookup_that_hangs_is_given_up_on() {
        let t = Instant::now();
        let r = lookup_within(
            || {
                std::thread::sleep(Duration::from_secs(5));
                Ok(Vec::new())
            },
            Duration::from_millis(100),
        );
        assert_eq!(r, Err("name lookup timed out".to_string()));
        assert!(t.elapsed() < Duration::from_secs(3));
        let r = lookup_within(|| Err(std::io::Error::other("no")), Duration::from_secs(1));
        assert_eq!(r, Err("name not found".to_string()));
    }

    #[test]
    fn a_flapping_target_gets_one_reading_per_window() {
        let mut m = mon(false);
        m.record(0, up(), 0);
        let rec = |fx: &[Effect]| {
            fx.iter().find_map(|e| match e {
                Effect::Transition { record, .. } => Some(*record),
                _ => None,
            })
        };
        let mut t = 60_000;
        // down, up, down, up inside five minutes: only the first change is
        // recorded (the first answer after the start does not count)
        let mut seen = Vec::new();
        for r in [down(), down(), up(), down(), down(), up()] {
            let fx = m.record(0, r, t);
            if let Some(x) = rec(&fx) {
                seen.push(x);
            }
            t += 5_000;
        }
        assert_eq!(seen, [true, false, false, false], "{seen:?}");
        // after the window the next change is recorded again
        m.record(0, down(), 400_000);
        let fx = m.record(0, down(), 405_000);
        assert_eq!(rec(&fx), Some(true));
    }

    #[test]
    fn a_flap_that_settles_down_gets_its_reading_after_the_window() {
        let mut m = mon(false);
        m.record(0, up(), 0);
        let written = |fx: &[Effect]| {
            fx.iter()
                .filter_map(|e| match e {
                    Effect::Transition {
                        from,
                        to,
                        record: true,
                        ..
                    } => Some((*from, *to)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // up -> down (written), down -> up (held back), up -> down (held back)
        m.record(0, down(), 60_000);
        assert_eq!(
            written(&m.record(0, down(), 65_000)),
            [(State::Up, State::Down)]
        );
        assert!(written(&m.record(0, up(), 70_000)).is_empty());
        m.record(0, down(), 75_000);
        assert!(written(&m.record(0, down(), 80_000)).is_empty());
        // still down inside the window: nothing yet (the ledger says Down,
        // which is where it is)
        assert!(written(&m.record(0, down(), 200_000)).is_empty());
        // a flap that ends Up: held back, then written once the window is over
        assert!(written(&m.record(0, up(), 210_000)).is_empty());
        assert!(written(&m.record(0, up(), 300_000)).is_empty());
        assert_eq!(
            written(&m.record(0, up(), 366_000)),
            [(State::Down, State::Up)]
        );
        // and only once
        assert!(written(&m.record(0, up(), 400_000)).is_empty());
    }

    #[test]
    fn recovery_after_an_alert_is_always_recorded() {
        let mut m = mon(true);
        m.record(0, up(), 0);
        m.record(0, down(), 30_000);
        m.record(0, down(), 35_000);
        let fx = m.record(0, down(), 35_000 + 300_000);
        assert!(fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        // a change a moment ago would normally hold the next one back
        let fx = m.record(0, up(), 35_000 + 301_000);
        assert!(fx.iter().any(|e| matches!(
            e,
            Effect::Transition {
                from: State::Down,
                to: State::Up,
                record: true,
                ..
            }
        )));
    }

    fn updating() -> Reading {
        Reading {
            state: State::Updating,
            why: Some("update".into()),
            failed: None,
            latency_ms: None,
            seen: false,
            version: None,
        }
    }

    #[test]
    fn updating_too_long_counts_as_down_for_alerting() {
        let mut m = mon(true);
        m.record(0, up(), 0);
        let cap = (UPDATING_CAP_S * 1000) as i64;
        let fx = m.record(0, updating(), 1_000);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        let fx = m.record(0, updating(), 1_000 + cap - 1);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Raise { .. })));
        let fx = m.record(0, updating(), 1_000 + cap);
        assert!(
            fx.iter().any(|e| matches!(
                e,
                Effect::Raise {
                    state: State::Updating,
                    since_ms: 1_000,
                    ..
                }
            )),
            "{fx:?}"
        );
        // once only, and the state stays Updating
        assert!(m.record(0, updating(), 1_000 + cap + 60_000).is_empty());
        assert_eq!(m.status()[0].state, State::Updating);
        // done: the question closes, as "updating" no longer
        let fx = m.record(0, up(), 1_000 + cap + 120_000);
        assert!(
            fx.iter()
                .any(|e| matches!(e, Effect::Clear { to: State::Up, .. }))
        );
        // an ordinary target never raises
        let mut m = mon(false);
        m.record(0, up(), 0);
        m.record(0, updating(), 1_000);
        assert!(
            !m.record(0, updating(), 1_000 + cap)
                .iter()
                .any(|e| matches!(e, Effect::Raise { .. }))
        );
    }

    #[test]
    fn the_board_reads_like_a_registry() {
        let mut m = mon(true);
        m.record(0, up(), 0);
        let b = Board::new();
        b.publish(m.status());
        let v = b.read("@health", 12_000).unwrap();
        assert_eq!(v["worst"], "up");
        assert_eq!(v["targets"][0]["word"], "Up");
        assert_eq!(v["targets"][0]["seen_s_ago"], 12);
        assert_eq!(v["targets"][0]["latency_ms"], 10);
        assert_eq!(v["off"], 0);
        let one = b.read("@health/ha", 12_000).unwrap();
        assert_eq!(one["name"], "HA Yellow");
        assert!(b.read("@health/zz", 0).is_none());
        assert!(b.read("@device/ha", 0).is_none());
        // a down target makes the worst "down"
        m.record(0, down(), 30_000);
        m.record(0, down(), 35_000);
        b.publish(m.status());
        let v = b.read("@health", 40_000).unwrap();
        assert_eq!(
            (v["worst"].as_str(), v["targets"][0]["why"].as_str()),
            (Some("down"), Some("timed out"))
        );
    }

    #[test]
    fn ages_use_one_unit() {
        assert_eq!(ago(5_000), "5s ago");
        assert_eq!(ago(600_000), "10m ago");
        assert_eq!(ago(3 * 3_600_000), "3h ago");
        assert_eq!(ago(3 * 86_400_000), "3d ago");
    }
}
