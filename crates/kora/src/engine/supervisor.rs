//! Home Assistant Supervisor issues, unhealthy and unsupported reasons
//! (FT-1851): one condition per device and type, report only.
//!
//! The Tentacle's supervisor sample lists what is open now, and that list,
//! not its "added" and "cleared" lines, decides: the agent says "added"
//! again after every restart, folds lines of the same shape into one, and
//! never says "cleared" for what went away while it was off.
//!
//! The sample also counts the updates that wait (FT-2014): while there are
//! any, one condition says so. Report only.
//!
//! A sample older than the newest one handled for its device (a batch that
//! was held back) is not believed.

use super::*;

/// The condition name, and the playbook's `check` field.
const CHECK: &str = "ha_supervisor";
/// The same for updates waiting.
const UPDATE_CHECK: &str = "ha_update";
/// Sample field, and what its names are.
const LISTS: [(&str, &str); 3] = [
    ("open_issues", "issue"),
    ("open_unhealthy", "unhealthy"),
    ("open_unsupported", "unsupported"),
];

/// A remembered sample time further ahead of now than this came from a clock
/// that was wrong, and does not count.
const AHEAD_MS: i64 = 5 * 60 * 1000;

/// One plain sentence. Only a meaning read in the Supervisor's source is
/// given; anything else is named and called unknown.
fn sentence(what: &str, name: &str) -> String {
    match (what, name) {
        // home-assistant/supervisor, supervisor/api/os.py,
        // `_sync_rpi_firmware_blocked_issue`
        ("issue", "rpi_firmware_update_blocked") => format!(
            "Home Assistant cannot update the Raspberry Pi firmware from the boot device in use ({name})"
        ),
        ("issue", _) => format!(
            "Home Assistant Supervisor reports the issue {name} (Kora does not know what it means)"
        ),
        _ => format!(
            "Home Assistant Supervisor calls this system {what}: {name} (Kora does not know what it means)"
        ),
    }
}

impl Engine {
    /// Raise what the sample lists, close what it no longer lists. A sample
    /// without a list (an older Tentacle, a failed read) changes nothing.
    pub(super) fn supervisor_sample(&mut self, e: &Event, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
        let updates = e.field("updates").and_then(|v| v.parse::<u32>().ok());
        // not all of it could be read this time (FT-2014)
        let stale = e.field("updates_stale") == Some("true");
        if updates.is_none() && !stale && !LISTS.iter().any(|(field, _)| e.field(field).is_some()) {
            return out;
        }
        if self
            .sampled
            .get(&e.device)
            .is_some_and(|t| e.time_ms < *t && *t <= now_ms.saturating_add(AHEAD_MS))
        {
            return out;
        }
        self.sampled.insert(e.device.clone(), e.time_ms);
        self.updates_waiting(e, updates, stale, now_ms, &mut out);
        for (field, what) in LISTS {
            let Some(list) = e.field(field) else {
                continue;
            };
            let names: BTreeSet<&str> = list
                .split_whitespace()
                .filter(|n| {
                    n.len() <= 64
                        && n.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
                .take(64)
                .collect();
            let prefix = format!("{}{}:{CHECK}:{what}/", condition::PREFIX, e.device);
            let mut open = BTreeSet::new();
            for r in self.incidents.values_mut().filter(|r| r.is_open()) {
                let Some(name) = r.fingerprint.strip_prefix(&prefix) else {
                    continue;
                };
                if names.contains(name) {
                    open.insert(name.to_string());
                    // still there: nothing to count, and not unheard
                    r.last_ms = r.last_ms.max(e.time_ms);
                    r.unheard = Default::default();
                } else {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = e.time_ms.max(r.opened_ms);
                    self.dirty.insert(r.id.clone());
                }
            }
            for name in names {
                if open.contains(name) {
                    continue;
                }
                let subject = format!("{what}/{name}");
                let line = Event::new(
                    &e.device,
                    Source::App,
                    e.time_ms,
                    Severity::Warning,
                    sentence(what, name),
                )
                .with_field("check", CHECK)
                .with_field("subject", subject.clone());
                let one = self.condition(&line, CHECK, &subject, now_ms);
                out.plans.extend(one.plans);
                out.touched.extend(one.touched);
            }
        }
        out
    }

    /// One condition while the count is above none. A stale count never
    /// closes it, and it says that it is stale.
    fn updates_waiting(
        &mut self,
        e: &Event,
        n: Option<u32>,
        stale: bool,
        now_ms: i64,
        out: &mut Outcome,
    ) {
        const NOT_READ: &str = " (last known; not read this time)";
        let subject = "updates";
        let fingerprint = format!("{}{}:{UPDATE_CHECK}:{subject}", condition::PREFIX, e.device);
        // a count of none from a stale read is no count
        let n = n.filter(|n| !(stale && *n == 0));
        let said = n.map(|n| {
            let s = if n == 1 { "" } else { "s" };
            let mark = if stale { NOT_READ } else { "" };
            format!("{n} Home Assistant update{s} waiting{mark}")
        });
        let open = self
            .incidents
            .values_mut()
            .find(|r| r.is_open() && r.fingerprint == fingerprint);
        match (open, n, said) {
            // nothing new is known: the last answer stays, marked
            (Some(r), None, _) if stale => {
                // still being reported: it must not age out as unheard
                r.unheard = Default::default();
                self.dirty.insert(r.id.clone());
                if !r.cause.message.ends_with(NOT_READ) {
                    r.cause.message.push_str(NOT_READ);
                    r.title = format!("{}: {}", e.device, r.cause.message);
                }
            }
            // a count of none closes it only when the Supervisor itself was
            // read: an older Tentacle counts none for a failed read too
            (Some(r), Some(0), _) => {
                if e.field("healthy").is_some() {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = e.time_ms.max(r.opened_ms);
                } else {
                    r.unheard = Default::default();
                }
                self.dirty.insert(r.id.clone());
            }
            (Some(r), Some(_), Some(said)) => {
                r.title = format!("{}: {said}", e.device);
                r.cause.message = said;
                r.last_ms = r.last_ms.max(e.time_ms);
                r.unheard = Default::default();
                self.dirty.insert(r.id.clone());
            }
            (None, Some(1..), Some(said)) => {
                let line = Event::new(&e.device, Source::App, e.time_ms, Severity::Info, said)
                    .with_field("check", UPDATE_CHECK)
                    .with_field("subject", subject);
                let one = self.condition(&line, UPDATE_CHECK, subject, now_ms);
                out.plans.extend(one.plans);
                out.touched.extend(one.touched);
            }
            _ => {}
        }
    }
}
