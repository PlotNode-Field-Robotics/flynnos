//! An app that keeps logging errors no playbook explains (FT-1850). Each
//! such line is only counted in the digest, so nothing said "this keeps
//! failing". Kora now keeps, per app of a device, the hours of the last day
//! in which it logged one. At [`RAISE_HOURS`] of them she opens one incident
//! for the app (all its error templates together), which gets one suggestion
//! that counts up. It closes after [`QUIET_MS`] with no such line.
//! Report only.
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
/// No line for this long: it is over. A daily hiccup does not end it, and a
/// return within eight days counts on the same suggestion.
pub const QUIET_MS: i64 = 24 * HOUR_MS;
/// Around a start of this server (a restart or an update) errors are ours.
const BEFORE_START_MS: i64 = 10 * 60 * 1000;
const AFTER_START_MS: i64 = 5 * 60 * 1000;
const MAX_STARTS: usize = 16;
/// Most apps watched; the one unseen longest goes first.
const MAX_APPS: usize = 500;
/// Most different lines shown with the suggestion.
const MAX_SAMPLES: usize = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Sample {
    #[serde(default)]
    template: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    count: u64,
}

/// What is kept about one app.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct AppErrors {
    /// Hours since 1970 with a line, only those of the last day.
    #[serde(default)]
    hours: BTreeSet<i64>,
    /// Since when.
    #[serde(default)]
    first_ms: i64,
    #[serde(default)]
    last_ms: i64,
    #[serde(default)]
    lines: u64,
    #[serde(default)]
    samples: Vec<Sample>,
    #[serde(default)]
    incident: Option<String>,
}

/// Does the line itself say it is an error? The journal's level is not
/// enough: Docker logs all of stderr as an error, so sshd logins, s6's
/// `preinit: info:` and bare continuation lines arrive as errors too.
fn says_error(message: &str) -> bool {
    let time_like = |t: &str| {
        let t = t.trim_matches(['[', ']']);
        t.starts_with(|c: char| c.is_ascii_digit() || c == '+')
            && t.chars()
                .all(|c| c.is_ascii_digit() || ":.,-+/TZ".contains(c))
    };
    let logfmt = message
        .split_whitespace()
        .any(|t| matches!(t, "level=error" | "level=fatal"));
    let Some(word) = message.split_whitespace().take(5).find(|t| !time_like(t)) else {
        return logfmt;
    };
    let level = word.trim_matches(['[', ']', '(', ')', ':']);
    logfmt
        || matches!(level, "ERROR" | "ERR" | "CRITICAL" | "FATAL" | "FTL")
        || (word.starts_with('[') && matches!(level, "Error" | "Fatal"))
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
        if !self.repeats.contains_key(&key) && self.repeats.len() >= MAX_APPS {
            let oldest = self
                .repeats
                .iter()
                .min_by_key(|(_, a)| (a.incident.is_some(), a.last_ms))
                .map(|(k, _)| k.clone())?;
            self.repeats.remove(&oldest);
        }
        // quiet for a whole day, and no tick has seen it yet: a new trouble
        if self
            .repeats
            .get(&key)
            .is_some_and(|a| e.time_ms.saturating_sub(a.last_ms) >= QUIET_MS)
        {
            self.end_repeat(&key, now_ms);
        }
        let a = self.repeats.entry(key.clone()).or_default();
        if a.lines == 0 {
            a.first_ms = e.time_ms;
        }
        a.first_ms = a.first_ms.min(e.time_ms);
        a.last_ms = a.last_ms.max(e.time_ms);
        a.lines = a.lines.saturating_add(e.count.max(1));
        a.hours.insert(e.time_ms.div_euclid(HOUR_MS));
        let newest = a.last_ms.div_euclid(HOUR_MS);
        a.hours.retain(|h| newest - h < WINDOW_HOURS);
        let template = e.template.clone().unwrap_or_else(|| e.fingerprint.clone());
        if let Some(s) = a.samples.iter_mut().find(|s| s.template == template) {
            s.count = s.count.saturating_add(e.count.max(1));
        } else if a.samples.len() < MAX_SAMPLES {
            a.samples.push(Sample {
                template,
                message: clean(&e.message, 240),
                count: e.count.max(1),
            });
        }
        let open = a
            .incident
            .clone()
            .filter(|id| self.incidents.get(id).is_some_and(IncidentRecord::is_open));
        if let Some(id) = open {
            if let Some(r) = self.incidents.get_mut(&id) {
                r.last_ms = r.last_ms.max(e.time_ms);
                r.count = r.count.saturating_add(e.count.max(1));
                self.dirty.insert(id.clone());
            }
            self.count_repeat(&id, now_ms);
            return None;
        }
        if a.hours.len() < RAISE_HOURS {
            return None;
        }
        let fingerprint = format!("{PREFIX}{key}");
        let id = hash::id("rinc-", &[&fingerprint, &now_ms.to_string()]);
        let title = format!(
            "{}: {app} keeps logging errors, in {} of the last {WINDOW_HOURS} hours, {} lines since {} UTC",
            e.device,
            a.hours.len(),
            a.lines,
            crate::utc_time(a.first_ms),
        );
        let events = a
            .samples
            .iter()
            .map(|s| IncidentEvent {
                fingerprint: s.template.clone(),
                node: None,
                first_ms: a.first_ms,
                last_ms: a.last_ms,
                count: s.count,
                message: s.message.clone(),
            })
            .collect();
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
            unheard: Default::default(),
        };
        a.incident = Some(id.clone());
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }

    /// Forget an app's count and close its incident.
    fn end_repeat(&mut self, key: &str, now_ms: i64) {
        let Some(id) = self.repeats.remove(key).and_then(|a| a.incident) else {
            return;
        };
        if let Some(r) = self.incidents.get_mut(&id)
            && r.is_open()
        {
            r.closed_ms = Some(now_ms);
            self.dirty.insert(id);
        }
    }

    /// Close what stayed away for [`QUIET_MS`], and any incident whose count
    /// is gone (pushed out, or a lost state file).
    pub(super) fn close_quiet_repeats(&mut self, now_ms: i64) {
        let quiet: Vec<String> = self
            .repeats
            .iter()
            .filter(|(_, a)| now_ms.saturating_sub(a.last_ms) >= QUIET_MS)
            .map(|(k, _)| k.clone())
            .collect();
        for key in quiet {
            self.end_repeat(&key, now_ms);
        }
        for r in self.incidents.values_mut() {
            if r.is_open()
                && r.fingerprint
                    .strip_prefix(PREFIX)
                    .is_some_and(|k| !self.repeats.contains_key(k))
            {
                r.closed_ms = Some(now_ms);
                self.dirty.insert(r.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::says_error;

    #[test]
    fn only_a_line_that_calls_itself_an_error_counts() {
        for yes in [
            "17:15:32 ERROR [main] 1 exceptions occurred fetching packs",
            "2026-01-02 03:04:05.678 ERROR (MainThread) [x] failed",
            "2026-01-02T03:04:05Z ERR failed to serve",
            "[2026-01-02 03:04:05.678 +00:00] [ERR] [1] x: y",
            "[Error] ApplicationService: it failed",
            "time=\"2026-01-02T03:04:05Z\" level=error msg=\"x\"",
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
            "",
        ] {
            assert!(!says_error(no), "{no}");
        }
    }
}
