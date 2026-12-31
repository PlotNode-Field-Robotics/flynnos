//! An app that keeps logging errors no playbook explains (FT-1850). Each
//! such line is only counted in the digest, so nothing said "this keeps
//! failing". Kora now keeps, per app of a device, the hours of the last day
//! in which it logged one. At [`RAISE_HOURS`] of them she opens one incident
//! for the app (all its error templates together), which gets one suggestion
//! that counts lines up. It closes when no more than [`THIN_HOURS`] of the
//! last day had one. Report only.
//!
//! "Since when" and the line count are those of the present run: a run that
//! is older than a day and down to [`THIN_HOURS`] starts over from what is
//! left of it.
//!
//! An app is the container the Tentacle names (only the Docker daemon's word
//! is believed there), else the unit. Lines of `docker.service` with no
//! container, and lines with no unit, cannot be told apart and are left out.

use super::*;

/// The fingerprint prefix of these incidents.
pub(super) const PREFIX: &str = "repeat:";
const HOUR_MS: i64 = 3600 * 1000;
/// Distinct clock hours, of the last [`WINDOW_HOURS`], with an error line
/// before Kora speaks: two thirds of a day. A burst is one or two hours, a
/// bad evening a handful.
pub const RAISE_HOURS: usize = 16;
const WINDOW_HOURS: i64 = 24;
/// This few hours of the last [`WINDOW_HOURS`] with a line is not a run any
/// more. Far below [`RAISE_HOURS`], so it cannot open and close in turn; a
/// return within eight days counts on the same suggestion.
pub const THIN_HOURS: usize = 2;
/// Around a start of this server (a restart or an update) errors are ours.
const BEFORE_START_MS: i64 = 10 * 60 * 1000;
const AFTER_START_MS: i64 = 5 * 60 * 1000;
const MAX_STARTS: usize = 16;
/// Most apps watched; the one unseen longest goes first.
const MAX_APPS: usize = 500;
/// Most different lines shown with the suggestion.
const MAX_SAMPLES: usize = 5;
/// Most different lines watched per app; the one unseen longest goes first,
/// so the line failing now always has a place.
const MAX_WATCHED: usize = 10;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Sample {
    #[serde(default)]
    template: String,
    #[serde(default)]
    message: String,
    /// Its lines in the hours of the window.
    #[serde(default)]
    hours: BTreeMap<i64, u64>,
    #[serde(default)]
    last_ms: i64,
}

impl Sample {
    fn count(&self) -> u64 {
        self.hours.values().sum()
    }
}

/// The lines of one clock hour.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Hour {
    #[serde(default)]
    first_ms: i64,
    #[serde(default)]
    lines: u64,
}

/// What is kept about one app.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct AppErrors {
    /// The hours (since 1970) of the last day that had a line.
    #[serde(default)]
    hours: BTreeMap<i64, Hour>,
    /// Since when, and how many lines, in the present run.
    #[serde(default)]
    first_ms: i64,
    #[serde(default)]
    lines: u64,
    #[serde(default)]
    last_ms: i64,
    #[serde(default)]
    samples: Vec<Sample>,
    #[serde(default)]
    incident: Option<String>,
    /// The errors the row was last written with, and in which hour.
    #[serde(default)]
    shown: Vec<String>,
    #[serde(default)]
    shown_hour: i64,
}

impl AppErrors {
    /// Forget the hours that left the window ending at `hour`.
    fn prune(&mut self, hour: i64) {
        self.hours.retain(|h, _| hour - h < WINDOW_HOURS);
        for s in &mut self.samples {
            s.hours.retain(|h, _| hour - h < WINDOW_HOURS);
        }
        self.samples.retain(|s| !s.hours.is_empty());
    }

    fn note_line(&mut self, template: String, e: &Event, hour: i64, count: u64) {
        let i = match self.samples.iter().position(|s| s.template == template) {
            Some(i) => i,
            None => {
                if self.samples.len() >= MAX_WATCHED
                    && let Some(old) =
                        (0..self.samples.len()).min_by_key(|i| self.samples[*i].last_ms)
                {
                    self.samples.remove(old);
                }
                self.samples.push(Sample {
                    template,
                    message: clean(&e.message, 240),
                    ..Sample::default()
                });
                self.samples.len() - 1
            }
        };
        let s = &mut self.samples[i];
        let n = s.hours.entry(hour).or_default();
        *n = n.saturating_add(count);
        s.last_ms = s.last_ms.max(e.time_ms);
    }

    /// The examples: the line seen last, then those with the most lines of
    /// the window.
    fn examples(&self) -> Vec<IncidentEvent> {
        let mut all: Vec<&Sample> = self.samples.iter().collect();
        all.sort_by_key(|s| std::cmp::Reverse((s.count(), s.last_ms)));
        if let Some(i) = (0..all.len()).max_by_key(|i| all[*i].last_ms) {
            all[..=i].rotate_right(1);
        }
        all.into_iter()
            .take(MAX_SAMPLES)
            .map(|s| IncidentEvent {
                fingerprint: s.template.clone(),
                node: None,
                first_ms: self.first_ms,
                last_ms: s.last_ms,
                count: s.count(),
                message: s.message.clone(),
            })
            .collect()
    }

    /// Are the examples other errors than the row was written with? Says so
    /// at most once an hour.
    fn shows_something_else(&mut self, hour: i64) -> bool {
        let mut now: Vec<String> = self.examples().into_iter().map(|e| e.fingerprint).collect();
        // which one is first (the one failing now), then the set
        if let Some(first) = now.first().cloned() {
            now.sort();
            now.insert(0, first);
        }
        if hour == self.shown_hour || now == self.shown {
            return false;
        }
        self.shown = now;
        self.shown_hour = hour;
        true
    }

    /// Has the run been going for longer than the window?
    fn aged(&self, hour: i64) -> bool {
        hour - self.first_ms.div_euclid(HOUR_MS) >= WINDOW_HOURS
    }

    /// The run is now what is left in the window.
    fn start_over(&mut self) {
        self.first_ms = self
            .hours
            .values()
            .map(|h| h.first_ms)
            .min()
            .unwrap_or(self.last_ms);
        self.lines = self.hours.values().map(|h| h.lines).sum();
    }
}

/// What a word says when it stands where a level does: `Some(true)` for an
/// error, `Some(false)` for a lower one, `None` when it is no level.
fn level_of(word: &str) -> Option<bool> {
    let bare = word.trim_matches(['[', ']', '(', ')', ':']);
    // `ERROR:logger:text`
    let (level, rest) = bare.split_once(':').unwrap_or((bare, ""));
    // `ERROR:0` counts errors, it does not say one
    let number = rest.trim_end_matches([',', ';']);
    if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let bracketed = word.starts_with('[');
    match level {
        "ERROR" | "ERR" | "CRITICAL" | "FATAL" | "FTL" => Some(true),
        "TRACE" | "DEBUG" | "DBG" | "VRB" | "INFO" | "INF" | "NOTICE" | "WARNING" | "WARN"
        | "WRN" => Some(false),
        "Error" | "Fatal" if bracketed => Some(true),
        "Trace" | "Debug" | "Info" | "Warn" if bracketed => Some(false),
        _ => None,
    }
}

/// Does the line itself say it is an error? The journal's level is not
/// enough: Docker logs all of stderr as an error, so sshd logins, s6's
/// `preinit: info:` and bare continuation lines arrive as errors too.
///
/// The first level named at the start of the line decides. Before it may
/// stand only a time, a `-` or `|`, a bracketed name and a logger name with a
/// `-` after it. Else a `level=` pair says it.
fn says_error(message: &str) -> bool {
    let time_like = |t: &str| {
        let t = t.trim_matches(['[', ']']);
        t.starts_with(|c: char| c.is_ascii_digit() || c == '+')
            && t.chars()
                .all(|c| c.is_ascii_digit() || ":.,-+/TZ".contains(c))
    };
    let dash = |t: &str| matches!(t, "-" | "|");
    let words: Vec<&str> = message.split_whitespace().take(10).collect();
    // the bracket that closes the group we are inside, `[Server thread]`
    let mut inside = None;
    for (i, word) in words.iter().enumerate() {
        if let Some(close) = inside {
            if word.trim_end_matches(':').ends_with(close) {
                inside = None;
            }
            continue;
        }
        if time_like(word) || dash(word) {
            continue;
        }
        if let Some(error) = level_of(word) {
            return error;
        }
        let close = match word.chars().next() {
            Some('[') => Some(']'),
            Some('(') => Some(')'),
            _ => None,
        };
        if let Some(close) = close {
            if !word.trim_end_matches(':').ends_with(close) {
                inside = Some(close);
            }
            continue;
        }
        let logger = words.get(i + 1).is_some_and(|w| dash(w));
        if !logger {
            break;
        }
    }
    message
        .split_whitespace()
        .find_map(|w| {
            let w = w.to_ascii_lowercase();
            let value = w.strip_prefix("level=")?.trim_matches(['"', '\'', ',']);
            Some(matches!(value, "error" | "fatal" | "critical"))
        })
        .unwrap_or(false)
}

/// The app's name, and its key on this device.
fn app_of(e: &Event) -> Option<(String, String)> {
    if let Some(c) = e.container.as_deref() {
        return Some((c.to_string(), format!("{}|container:{c}", e.device)));
    }
    let unit = e.unit.as_deref().filter(|u| *u != "docker.service")?;
    let scope = e
        .field("unit_scope")
        .filter(|s| !s.is_empty() && *s != "system")
        .map_or_else(String::new, |s| format!("{s}:"));
    Some((unit.to_string(), format!("{}|unit:{scope}{unit}", e.device)))
}

impl Engine {
    /// This server started: what was logged around now is not counted.
    pub fn note_start(&mut self, now_ms: i64) {
        self.starts.push(now_ms);
        if self.starts.len() > MAX_STARTS {
            self.starts.drain(..self.starts.len() - MAX_STARTS);
        }
    }

    /// Is this line ours to count? An error the app itself calls one, not
    /// from a Mac, not during planned work or a restart of this server.
    fn counts_as_app_error(&self, e: &Event) -> bool {
        e.source == Source::Journal
            && e.severity >= Severity::Error
            && e.field("os") != Some("macos")
            && e.field(kora_core::planned::FIELD_PLANNED).is_none()
            && e.field(kora_core::planned::FIELD_AFTER_WINDOW).is_none()
            && says_error(&e.message)
            && !self.starts.iter().any(|s| {
                e.time_ms >= s - BEFORE_START_MS && e.time_ms <= s.saturating_add(AFTER_START_MS)
            })
            && !self
                .windows
                .iter()
                .any(|w| w.device == e.device && w.active(e.time_ms))
    }

    /// Count a line that no playbook explains and no incident holds. Gives
    /// the id of the incident opened now, if one was.
    pub(super) fn note_app_error(&mut self, e: &Event, now_ms: i64) -> Option<String> {
        if !self.counts_as_app_error(e) {
            return None;
        }
        let (app, key) = app_of(e)?;
        // the window ends now: a line a device held back for a day says
        // nothing about the present
        let hour = e.time_ms.div_euclid(HOUR_MS);
        let now_hour = now_ms.max(e.time_ms).div_euclid(HOUR_MS);
        if now_hour - hour >= WINDOW_HOURS {
            return None;
        }
        if !self.repeats.contains_key(&key) && self.repeats.len() >= MAX_APPS {
            let oldest = self
                .repeats
                .iter()
                .min_by_key(|(_, a)| (a.incident.is_some(), a.last_ms))
                .map(|(k, _)| k.clone())?;
            self.repeats.remove(&oldest);
        }
        let count = e.count.max(1);
        let a = self.repeats.entry(key.clone()).or_default();
        a.prune(now_hour);
        // thin with this line's hour in it: the run before it is over
        let left = a.hours.len() + usize::from(!a.hours.contains_key(&hour));
        if left <= THIN_HOURS && (a.incident.is_some() || a.aged(now_hour)) {
            self.end_run(&key, now_ms);
        }
        let a = self.repeats.get_mut(&key)?;
        if a.hours.is_empty() {
            a.first_ms = e.time_ms;
            a.lines = 0;
            a.samples.clear();
        }
        let h = a.hours.entry(hour).or_insert(Hour {
            first_ms: e.time_ms,
            lines: 0,
        });
        h.first_ms = h.first_ms.min(e.time_ms);
        h.lines = h.lines.saturating_add(count);
        a.first_ms = a.first_ms.min(e.time_ms);
        a.last_ms = a.last_ms.max(e.time_ms);
        a.lines = a.lines.saturating_add(count);
        let template = e.template.clone().unwrap_or_else(|| e.fingerprint.clone());
        a.note_line(template, e, hour, count);
        let open = a
            .incident
            .clone()
            .filter(|id| self.incidents.get(id).is_some_and(IncidentRecord::is_open));
        if let Some(id) = open {
            if let Some(r) = self.incidents.get_mut(&id) {
                r.last_ms = r.last_ms.max(e.time_ms);
                r.count = r.count.saturating_add(count);
                r.events = a.examples();
                self.dirty.insert(id.clone());
            }
            // the row is written again only for another set of errors, and
            // at most once an hour
            let now_hour = now_ms.div_euclid(HOUR_MS);
            if a.shows_something_else(now_hour) {
                self.refresh_examples(&id);
            }
            self.count_lines(&id, count, now_ms);
            return None;
        }
        if a.hours.len() < RAISE_HOURS {
            return None;
        }
        // a run that never thinned may be weeks old: say what the window holds
        a.start_over();
        let fingerprint = format!("{PREFIX}{key}");
        let id = hash::id("rinc-", &[&fingerprint, &now_ms.to_string()]);
        // the row keeps these words: nothing in them may go stale
        let title = format!(
            "{}: {app} began logging errors in most hours at {} UTC",
            e.device,
            crate::utc_time(a.first_ms),
        );
        let events = a.examples();
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.clone(),
            kind: IncidentKind::Events,
            devices: vec![e.device.clone()],
            title: title.clone(),
            urgency: Urgency::Normal,
            severity: Severity::Error,
            opened_ms: a.first_ms,
            last_ms: a.last_ms,
            closed_ms: None,
            count: a.lines,
            cause: Cause {
                fingerprint,
                node: None,
                message: clean(&e.message, 300),
                suspect: None,
            },
            events,
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        a.incident = Some(id.clone());
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// The run is over, the next one is what the window still holds. An open
    /// incident closes; what it counted is on its row, so the hours kept
    /// count again but not their lines.
    fn end_run(&mut self, key: &str, now_ms: i64) {
        let Some(a) = self.repeats.get_mut(key) else {
            return;
        };
        a.start_over();
        let Some(id) = a.incident.take() else {
            return;
        };
        a.samples.clear();
        for h in a.hours.values_mut() {
            h.lines = 0;
        }
        a.lines = 0;
        if let Some(r) = self.incidents.get_mut(&id)
            && r.is_open()
        {
            r.closed_ms = Some(now_ms);
            self.dirty.insert(id);
        }
    }

    /// Close what is down to [`THIN_HOURS`], forget what has nothing left in
    /// the window, and close any incident whose count is gone (pushed out, or
    /// a lost state file).
    pub(super) fn close_quiet_repeats(&mut self, now_ms: i64) {
        let hour = now_ms.div_euclid(HOUR_MS);
        let mut over = Vec::new();
        for (key, a) in &mut self.repeats {
            a.prune(hour);
            if a.hours.is_empty() || (a.incident.is_some() && a.hours.len() <= THIN_HOURS) {
                over.push(key.clone());
            }
        }
        for key in over {
            self.end_run(&key, now_ms);
            if self.repeats.get(&key).is_some_and(|a| a.hours.is_empty()) {
                self.repeats.remove(&key);
            }
        }
        for r in self.incidents.values_mut() {
            if r.is_open()
                && r.fingerprint.strip_prefix(PREFIX).is_some_and(|k| {
                    self.repeats.get(k).and_then(|a| a.incident.as_deref()) != Some(r.id.as_str())
                })
            {
                r.closed_ms = Some(now_ms);
                self.dirty.insert(r.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppErrors, says_error};

    #[test]
    fn samples_saved_by_the_version_before_still_load() {
        let saved = serde_json::json!({
            "hours": {"500000": {"first_ms": 1, "lines": 2}},
            "first_ms": 1, "lines": 2, "last_ms": 2,
            "samples": [{"template": "t-a", "message": "ERROR x", "count": 2}],
            "incident": "rinc-1",
        });
        let mut a: AppErrors = serde_json::from_value(saved).expect("loads");
        assert_eq!(a.samples.len(), 1);
        // with no hours of its own it is not an example of the window
        a.prune(500_000);
        assert!(a.samples.is_empty());
        assert_eq!(a.hours.len(), 1);
    }

    #[test]
    fn only_a_line_that_calls_itself_an_error_counts() {
        for yes in [
            "17:15:32 ERROR [main] 1 exceptions occurred fetching packs",
            "2026-01-02 03:04:05.678 ERROR (MainThread) [x] failed",
            "2026-01-02T03:04:05Z ERR failed to serve",
            "[2026-01-02 03:04:05.678 +00:00] [ERR] [1] x: y",
            "[Error] ApplicationService: it failed",
            "time=\"2026-01-02T03:04:05Z\" level=error msg=\"x\"",
            // Python's default format
            "ERROR:aiohttp.server:Error handling request",
            "CRITICAL:root:out of memory",
            // time - name - level - text
            "2026-01-02 10:00:00,123 - myapp - ERROR - fetch failed",
            "2026-01-02 10:00:00,123 - ERROR - fetch failed",
            // bracketed names before the level
            "[10:00:00] [main] ERROR x",
            "[10:00:00] [Server thread] ERROR x",
            "[12:00:00] [Server thread]: ERROR x",
            // logfmt, any case
            "level=ERROR msg=x",
            "ts=2026-01-02T03:04:05Z Level=Error msg=x",
            "level=\"error\" msg=x",
        ] {
            assert!(says_error(yes), "{yes}");
        }
        for no in [
            "/package/admin/s6-overlay/libexec/preinit: info: container permissions: uid=0",
            "Accepted publickey for root from <ip4:1> port 1 ssh2",
            "EOFError",
            "tentacle: push failed: HTTP 502",
            "13:16:38 INFO [x] no ERROR here",
            "Error reading the thing",
            "[Warn] HttpClient: HTTP Error",
            "INFO:aiohttp.access:ERROR page served",
            "WARNING:root:ERROR follows",
            "2026-01-02 10:00:00,123 - myapp - INFO - no ERROR - here",
            "2026-01-02 10:00:00,123 - myapp - fetch ERROR",
            "[10:00:00] [main] INFO ERROR x",
            "[10:00:00] [main] ran ERROR x",
            "ERROR:0 WARN:0",
            "[10:00:00] ERROR:12, WARN:3",
            "level=info msg=\"level=error\"",
            "level=warn msg=x",
            "INFO retrying, level=error was seen",
            "",
        ] {
            assert!(!says_error(no), "{no}");
        }
    }
}
