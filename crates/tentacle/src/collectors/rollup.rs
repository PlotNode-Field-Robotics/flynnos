//! Chatty journal lines rolled up into one summary event per window
//! (FT-874), the way the kernel collector rolls up firewall drops (FT-905):
//! a Bluetooth retry every half minute, an MQTT client that reconnects
//! every poll, a battery monitor that says "connected" for every sample.
//! Each line says nothing on its own; how many there were does.
//!
//! What is never rolled up, whatever the rules say:
//! - anything at critical;
//! - a line above its rule's `upto` (default notice);
//! - a line whose text mentions a failure ([`NEVER_DROP`]), for the named
//!   rules.
//!
//! Every other line passes through unchanged, so a new kind of error still
//! arrives as its own event.
//!
//! Two kinds of rule, both off unless configured (`[collectors.journal]`):
//! - `rollup_lines`: a name, an identifier glob (`SYSLOG_IDENTIFIER`) and a
//!   message glob, with `upto` (the most severe line the rule takes) and
//!   `level` (the summary's severity, default info).
//! - `rollup_tracebacks`: the body lines of a Python traceback that a
//!   container prints one journal line at a time ("Traceback (most recent
//!   call last):", the indented `File ...` and source lines, the `^^^`
//!   markers). The line that names the error before it and the exception
//!   line after it are kept, and so is a body line that mentions a failure
//!   (other than a frame's `File "..."` line); the rest is counted, per
//!   container.

use std::collections::BTreeMap;

use kora_core::glob::matches;
use kora_core::{Event, Severity, Source};
use serde::Deserialize;

use super::journal::{level_word, strip_ansi};
use super::quiet::NEVER_DROP;

/// The most distinct (rule, source) keys kept in one window; past this a
/// line counts into one overflow key.
const MAX_KEYS: usize = 64;

fn default_upto() -> Severity {
    Severity::Notice
}

fn default_level() -> Severity {
    Severity::Info
}

/// One chatty line: who writes it and what it says (both globs).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RollupLine {
    /// Short name, used in the summary line.
    pub name: String,
    /// `SYSLOG_IDENTIFIER` glob, for example `bluetoothd`.
    pub identifier: String,
    /// Message glob, for example `No matching connection for device*`.
    pub message: String,
    /// The most severe line this rule takes (default notice). Critical is
    /// never taken.
    #[serde(default = "default_upto")]
    pub upto: Severity,
    /// The summary event's severity (default info).
    #[serde(default = "default_level")]
    pub level: Severity,
}

/// The name of the traceback rule in summaries.
pub const TRACEBACK: &str = "traceback lines";

/// Is `msg` a body line of a Python traceback (never its first error line
/// or its last exception line)?
pub fn traceback_body(msg: &str) -> bool {
    let m = strip_ansi(msg);
    if level_word(&m).is_some() {
        return false;
    }
    let t = m.trim();
    // An indented line that mentions a failure (an exception inside an
    // exception group, a multi-line error message) is kept; a frame's
    // `File "..."` location line is not text about the failure.
    let lower = t.to_ascii_lowercase();
    if !t.starts_with("File \"") && NEVER_DROP.iter().any(|w| lower.contains(w)) {
        return false;
    }
    t.is_empty()
        || m.starts_with([' ', '\t'])
        || t == "Traceback (most recent call last):"
        || t.starts_with("The above exception was the direct cause")
        || t.starts_with("During handling of the above exception")
}

#[derive(Debug, Clone, Default)]
struct Window {
    count: u64,
    upto_seen: Option<Severity>,
}

/// The roll-up.
#[derive(Debug, Clone, Default)]
pub struct Rollup {
    lines: Vec<RollupLine>,
    tracebacks: bool,
    window_ms: i64,
    started_ms: i64,
    /// (rule index, or `usize::MAX` for tracebacks; source) -> window.
    counts: BTreeMap<(usize, String), Window>,
    total: u64,
}

impl Rollup {
    /// A roll-up of `lines` (and traceback bodies when `tracebacks`) over
    /// windows of `window_s` seconds (at least 10).
    pub fn new(lines: Vec<RollupLine>, tracebacks: bool, window_s: u64) -> Rollup {
        Rollup {
            lines,
            tracebacks,
            window_ms: i64::try_from(window_s.max(10).saturating_mul(1000)).unwrap_or(i64::MAX),
            ..Rollup::default()
        }
    }

    /// Does this roll-up have any rule?
    pub fn active(&self) -> bool {
        self.tracebacks || !self.lines.is_empty()
    }

    fn rule_for(&self, e: &Event) -> Option<(usize, String)> {
        if e.severity >= Severity::Critical {
            return None;
        }
        let ident = e.fields.get("identifier").map(String::as_str);
        if let Some(ident) = ident {
            let lower = e.message.to_ascii_lowercase();
            let never = NEVER_DROP.iter().any(|w| lower.contains(w));
            for (i, r) in self.lines.iter().enumerate() {
                if !never
                    && e.severity <= r.upto
                    && matches(&r.identifier, ident)
                    && matches(&r.message, &e.message)
                {
                    // Rules that share a name count together, under the
                    // first of them (one summary per name and source).
                    let first = self
                        .lines
                        .iter()
                        .position(|o| o.name == r.name)
                        .unwrap_or(i);
                    return Some((first, ident.to_string()));
                }
            }
        }
        // Traceback bodies: a container's own output only.
        if self.tracebacks
            && e.source == Source::Journal
            && let Some(c) = e.container.as_deref()
            && e.severity <= Severity::Error
            && traceback_body(&e.message)
        {
            return Some((usize::MAX, c.to_string()));
        }
        None
    }

    /// Count `e` if a rule takes it (true: swallowed).
    pub fn add(&mut self, e: &Event, now_ms: i64) -> bool {
        let Some(key) = self.rule_for(e) else {
            return false;
        };
        if self.total == 0 {
            self.started_ms = now_ms;
        }
        let key = if self.counts.contains_key(&key) || self.counts.len() < MAX_KEYS {
            key
        } else {
            (key.0, "other".into())
        };
        let w = self.counts.entry(key).or_default();
        w.count += 1;
        w.upto_seen = Some(w.upto_seen.map_or(e.severity, |s| s.max(e.severity)));
        self.total += 1;
        true
    }

    /// The summary events when the window is over (or `force`), one per
    /// rule and source. Empties the window.
    pub fn flush(&mut self, device: &str, now_ms: i64, force: bool) -> Vec<Event> {
        if self.total == 0 || (!force && now_ms - self.started_ms < self.window_ms) {
            return Vec::new();
        }
        self.total = 0;
        let secs = ((now_ms - self.started_ms).max(0) + 999) / 1000;
        std::mem::take(&mut self.counts)
            .into_iter()
            .map(|((rule, src), w)| {
                let (name, level) = match self.lines.get(rule) {
                    Some(r) => (r.name.as_str(), r.level),
                    None => (TRACEBACK, Severity::Notice),
                };
                let msg = format!(
                    "{name}: {} lines from {src} in {secs}s (rolled up)",
                    w.count
                );
                let mut e = Event::new(device, Source::Journal, now_ms, level, msg)
                    .with_field("rollup", name.to_string())
                    .with_field("rolled", w.count.to_string())
                    .with_field("window_s", secs.to_string());
                if let Some(s) = w.upto_seen {
                    e = e.with_field("rolled_max", format!("{s:?}").to_ascii_lowercase());
                }
                if rule == usize::MAX && src != "other" {
                    e = e.with_container(src);
                }
                e
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traceback_bodies_but_not_heads_or_exceptions() {
        for m in [
            "Traceback (most recent call last):",
            "  File \"x.py\", line 1, in f",
            "\t^^^",
            "",
            "During handling of the above exception, another exception occurred:",
        ] {
            assert!(traceback_body(m), "{m:?}");
        }
        for m in [
            "13:16:40 ERROR [x] Stack: Traceback (most recent call last):",
            "ValueError: bad",
            "EOFError",
            "    error: disk full",
            "  | ConnectionRefusedError: [Errno 111] Connect call failed",
            "\u{1b}[31m2026-01-02 03:04:05 ERROR (MainThread) [x] boom",
        ] {
            assert!(!traceback_body(m), "{m:?}");
        }
    }

    #[test]
    fn keys_are_bounded() {
        let mut r = Rollup::new(Vec::new(), true, 60);
        for n in 0..(MAX_KEYS + 10) {
            let e = Event::new("DV-0", Source::Journal, 1, Severity::Error, "  body")
                .with_container(format!("c{n}"));
            assert!(r.add(&e, 0));
        }
        let out = r.flush("DV-0", 60_000, false);
        assert_eq!(out.len(), MAX_KEYS + 1);
        let other = out
            .iter()
            .find(|e| e.message.contains("from other"))
            .unwrap();
        assert_eq!(other.fields["rolled"], "10");
        assert!(other.container.is_none());
    }
}
