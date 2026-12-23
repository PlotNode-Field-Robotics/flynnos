//! The `pi` collector (FT-821 P4): the Raspberry Pi firmware's
//! `get_throttled` word, read from sysfs without root. It says whether the
//! Pi is short of power (under-voltage), has its CPU clock capped, is
//! throttled or is at the soft temperature limit, now and since boot.
//! Kernel lines catch only some of these.
//!
//! **Back-off.** When the file is there but cannot be read, each failed poll
//! doubles the wait, up to one hour ([`IDLE_RECHECK`]), and no new scan for
//! the file follows (only a file that is gone is looked for again). So once
//! it can be read again, up to an hour may pass before a flag is reported; a
//! restart of the Tentacle reads it at once.
//!
//! It only reads one small sysfs file. It never writes anywhere, never
//! talks to kvmd and never touches power, GPIO or USB. On a box that is not
//! a Pi the file is missing and the collector stays idle.
//!
//! Each poll reports changes, not samples:
//! - a warning when a "now" flag is set (again every 6 hours while it
//!   stays set), with `state = "now"`;
//! - a warning when a "since boot" flag appears that was not already
//!   reported as "now", with `state = "since_boot"`;
//! - a notice when the "now" flags clear, with `state = "cleared"`.
//!
//! Every event carries `pi = "get_throttled"` and the raw word in
//! `throttled` (hex), which the `pi_throttled` playbook matches on.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Collector, Sink};
use crate::util::{Edge, now_ms};

/// Where the firmware driver puts `get_throttled`, under /sys, on the
/// boards seen so far (Pi 4, CM4). Other boards are found by a short scan
/// of `devices/platform` ([`find`]).
pub const CANDIDATES: &[&str] = &["devices/platform/soc/soc:firmware/get_throttled"];

/// The flags: bit, name. The same four flags sit 16 bits up for "has
/// happened since boot".
pub const FLAGS: [(u32, &str); 4] = [
    (0, "under-voltage"),
    (1, "arm frequency capped"),
    (2, "throttled"),
    (3, "soft temperature limit"),
];

/// How often a flag that stays set is reported again.
pub const REMIND_MS: i64 = 6 * 3600 * 1000;

/// Most directory entries looked at in all when searching.
pub const SCAN_MAX: usize = 512;

/// One `get_throttled` reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Throttled(pub u32);

impl Throttled {
    /// Parse the file: hex, with or without `0x`, and a newline.
    pub fn parse(text: &str) -> Option<Throttled> {
        let t = text.trim();
        let t = t
            .strip_prefix("0x")
            .or_else(|| t.strip_prefix("0X"))
            .unwrap_or(t);
        if t.is_empty() || t.len() > 8 {
            return None;
        }
        u32::from_str_radix(t, 16).ok().map(Throttled)
    }

    /// The "now" bits (0 to 3).
    pub fn now_bits(self) -> u32 {
        self.0 & 0xf
    }

    /// The "since boot" bits, shifted down to line up with the "now" bits.
    pub fn since_boot_bits(self) -> u32 {
        (self.0 >> 16) & 0xf
    }

    /// The word as `0x...`.
    pub fn hex(self) -> String {
        format!("{:#x}", self.0)
    }
}

/// The names of the flags set in `bits` (lined up with the "now" bits).
pub fn names(bits: u32) -> Vec<&'static str> {
    FLAGS
        .iter()
        .filter(|(b, _)| bits & (1 << b) != 0)
        .map(|(_, n)| *n)
        .collect()
}

/// What has been reported, so each change is reported once.
#[derive(Debug, Default)]
pub struct Tracker {
    now: Edge,
    since_boot_seen: u32,
}

impl Tracker {
    /// A tracker that has seen nothing.
    pub fn new() -> Tracker {
        Tracker::default()
    }

    /// Turn one reading into events.
    pub fn update(&mut self, device: &str, now_ms: i64, t: Throttled, out: &mut Vec<Event>) {
        let now = t.now_bits();
        let since = t.since_boot_bits();
        let event = |sev: Severity, state: &str, msg: String| {
            Event::new(device, Source::Metrics, now_ms, sev, msg)
                .with_field("pi", "get_throttled")
                .with_field("state", state.to_string())
                .with_field("throttled", t.hex())
                .with_field("now", names(now).join(","))
                .with_field("since_boot", names(since).join(","))
                .with_field(
                    "undervoltage",
                    if (now | since) & 1 != 0 { "yes" } else { "no" },
                )
        };
        // A "since boot" flag that is also set now is reported as "now".
        let fresh = since & !self.since_boot_seen & !now;
        self.since_boot_seen |= since | now;
        if now != 0 {
            if self.now.bad(now_ms, REMIND_MS) {
                out.push(event(
                    Severity::Warning,
                    "now",
                    format!(
                        "Raspberry Pi firmware reports {} now",
                        names(now).join(", ")
                    ),
                ));
            }
        } else if self.now.good() {
            out.push(event(
                Severity::Notice,
                "cleared",
                "Raspberry Pi firmware no longer reports throttling".into(),
            ));
        }
        if fresh != 0 {
            out.push(event(
                Severity::Warning,
                "since_boot",
                format!(
                    "Raspberry Pi firmware reports {} since boot",
                    names(fresh).join(", ")
                ),
            ));
        }
    }
}

/// Find `get_throttled` under `sys_root`: the known places first, then
/// `devices/platform/*/get_throttled` and
/// `devices/platform/*/*firmware/get_throttled`. None when it is not a Pi.
/// Symlinks are never followed, and at most [`SCAN_MAX`] directory
/// entries are looked at in all.
pub fn find(sys_root: &Path) -> Option<PathBuf> {
    find_within(sys_root, SCAN_MAX)
}

/// [`find`] with its own budget of directory entries. Every entry read
/// counts, before any filtering, so a huge or hostile directory cannot
/// make the scan long.
pub fn find_within(sys_root: &Path, budget: usize) -> Option<PathBuf> {
    for c in CANDIDATES {
        let p = sys_root.join(c);
        if plain_file(&p) {
            return Some(p);
        }
    }
    let mut left = budget;
    let mut dirs = plain_dirs(&sys_root.join("devices/platform"), &mut left);
    dirs.sort();
    for d in &dirs {
        let p = d.join("get_throttled");
        if plain_file(&p) {
            return Some(p);
        }
    }
    for d in &dirs {
        let mut subs: Vec<PathBuf> = plain_dirs(d, &mut left)
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with("firmware"))
            })
            .map(|p| p.join("get_throttled"))
            .collect();
        subs.sort();
        if let Some(p) = subs.into_iter().find(|p| plain_file(p)) {
            return Some(p);
        }
    }
    None
}

/// A regular file, not a symlink to one.
fn plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
}

/// The real directories (not symlinks) in `dir`, reading at most `left`
/// entries and counting each one read against it.
fn plain_dirs(dir: &Path, left: &mut usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let Ok(e) = e else { continue };
        // DirEntry::file_type does not follow symlinks.
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            out.push(e.path());
        }
    }
    out
}

/// Read one `get_throttled` file (at most 64 bytes).
pub fn read(path: &Path) -> Result<Throttled, String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(64).read_to_string(&mut text))
        .map_err(|e| format!("get_throttled: {}", e.kind()))?;
    Throttled::parse(&text).ok_or_else(|| "get_throttled: not a hex word".to_string())
}

/// The collector.
pub struct Pi {
    sys_root: PathBuf,
    interval: Duration,
    path: Option<PathBuf>,
    tracker: Tracker,
    failures: u32,
}

impl Pi {
    /// A collector reading under `sys_root` every `interval`.
    pub fn new(sys_root: PathBuf, interval: Duration) -> Pi {
        Pi {
            sys_root,
            interval,
            path: None,
            tracker: Tracker::new(),
            failures: 0,
        }
    }

    /// One poll. `Ok(false)` when there is no `get_throttled` (not a Pi).
    pub fn poll_once(
        &mut self,
        device: &str,
        now_ms: i64,
        out: &mut Vec<Event>,
    ) -> Result<bool, String> {
        if self.path.is_none() {
            self.path = find(&self.sys_root);
        }
        let Some(path) = &self.path else {
            return Ok(false);
        };
        match read(path) {
            Ok(t) => {
                self.failures = 0;
                self.tracker.update(device, now_ms, t, out);
                Ok(true)
            }
            Err(e) => {
                // Keep the path and back off ([`Pi::wait`]); scan again
                // only when the file itself is gone.
                self.failures = self.failures.saturating_add(1);
                if !plain_file(path) {
                    self.path = None;
                }
                Err(e)
            }
        }
    }

    /// The `get_throttled` file in use, if one was found.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// How long to wait before the next poll: the interval, doubled for
    /// each read error in a row, at most [`IDLE_RECHECK`].
    pub fn wait(&self) -> Duration {
        let cap = IDLE_RECHECK.max(self.interval);
        let factor = 1u32 << self.failures.min(16);
        self.interval.saturating_mul(factor).min(cap)
    }
}

/// How long to wait before looking again on a box that is not a Pi, and
/// the longest back-off after read errors.
pub const IDLE_RECHECK: Duration = Duration::from_secs(3600);

impl Collector for Pi {
    fn name(&self) -> &'static str {
        "pi"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        loop {
            if sink.stopped() {
                return Ok(());
            }
            let mut out = Vec::new();
            let res = self.poll_once(sink.device(), now_ms(), &mut out);
            for e in out {
                sink.emit(e);
            }
            let wait = match res {
                Ok(true) => {
                    sink.set_ok();
                    self.interval
                }
                Ok(false) => {
                    sink.set_idle("no get_throttled: not a Raspberry Pi");
                    IDLE_RECHECK.max(self.interval)
                }
                Err(e) => {
                    sink.set_error(&e);
                    self.wait()
                }
            };
            if !sink.sleep(wait) {
                return Ok(());
            }
        }
    }
}
