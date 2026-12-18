//! The explain pass: pick incidents that have no explanation yet, prepare
//! each (scrub, pseudonymise, shield), make at most the day's allowed model
//! calls, and cache what comes back by incident id. A failed call or a
//! dropped answer leaves the incident exactly as it was.

use super::client::{CallError, Completer};
use super::store::{Entry, Status};
use super::{Input, Kind, Known, Refused, prepare};
use crate::model::IncidentRecord;
use crate::{Kora, Level, lock};

/// Most incidents tried in one pass.
pub const PER_PASS: usize = 5;
/// Event lines per incident sent (after the shield's own caps).
const EVENT_LINES: usize = 16;
/// Would-have evidence lines per incident sent.
const EVIDENCE_LINES: usize = 8;

const MIN_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MIN_MS;

impl Kora {
    /// Is the explain line on?
    pub fn explain_on(&self) -> bool {
        self.cfg.explain && self.cfg.explain_token_file.is_some()
    }

    /// Everything private that must be masked in text sent out: every
    /// device in the household (name and id, retired ones too) and the
    /// configured user names. `Err` when the device list cannot be loaded:
    /// the pass then sends nothing.
    fn explain_known(&self, own: &[String]) -> Result<Vec<Known>, String> {
        let all = self.directory.all()?;
        let mut known: Vec<Known> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        // the incident's own devices first, so their placeholders come first
        let mut ids: Vec<String> = own.to_vec();
        ids.extend(all.iter().map(|d| d.id.clone()));
        for id in ids {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let name = all
                .iter()
                .find(|d| d.id == id)
                .map(|d| d.name.trim().to_string())
                .filter(|n| !n.is_empty());
            known.push(match name {
                Some(n) => Known::new(Kind::Device, &[n.as_str(), id.as_str()]),
                None => Known::new(Kind::Device, &[id.as_str()]),
            });
        }
        for u in &self.cfg.explain_users {
            known.push(Known::new(Kind::User, &[u.as_str()]));
        }
        Ok(known)
    }

    /// The incidents still to explain, most urgent first, with their input.
    fn explain_candidates(&self, limit: usize) -> Vec<(String, Input)> {
        let g = lock(&self.inner);
        let mut v: Vec<&IncidentRecord> = g
            .real
            .incidents()
            .filter(|r| !self.explain.has(&r.id))
            .collect();
        v.sort_by(|a, b| {
            b.is_open()
                .cmp(&a.is_open())
                .then(b.urgency.cmp(&a.urgency))
                .then(b.last_ms.cmp(&a.last_ms))
                .then(a.id.cmp(&b.id))
        });
        v.into_iter()
            .take(limit)
            .map(|r| {
                let mut lines: Vec<String> = r
                    .events
                    .iter()
                    .take(EVENT_LINES)
                    .map(|e| e.message.clone())
                    .collect();
                let evidence: Vec<String> = g
                    .real
                    .would_haves()
                    .filter(|w| w.incident.as_deref() == Some(r.id.as_str()))
                    .flat_map(|w| w.evidence.iter().cloned())
                    .take(EVIDENCE_LINES)
                    .collect();
                lines.extend(evidence);
                if lines.is_empty() {
                    lines.push(r.title.clone());
                }
                (
                    r.id.clone(),
                    Input {
                        title: r.title.clone(),
                        lines,
                        known: Vec::new(),
                    },
                )
            })
            .collect()
    }

    /// How many incidents an [`Kora::explain_pass`] would try now: none when
    /// the setting is off, a failure pause is on, or the day's calls are used.
    pub fn explain_pending(&self, now_ms: i64) -> usize {
        if !self.explain_on()
            || self.explain.paused(now_ms)
            || self
                .explain
                .calls_left(&(self.day)(now_ms), self.cfg.explain_calls_per_day)
                == 0
        {
            return 0;
        }
        self.explain_candidates(PER_PASS).len()
    }

    /// Explain what is waiting, with `ai` as the model. Returns how many
    /// incidents got an explanation. Never changes an incident.
    pub fn explain_pass(&self, ai: &mut dyn Completer, now_ms: i64) -> usize {
        if !self.explain_on() || self.explain.paused(now_ms) {
            return 0;
        }
        let day = (self.day)(now_ms);
        let limit = self.cfg.explain_calls_per_day;
        let model = self.cfg.explain_model.clone();
        let mut done = 0;
        for (id, mut input) in self.explain_candidates(PER_PASS) {
            // the whole household's names, or nothing is sent
            let own = self.explain_own_devices(&id);
            match self.explain_known(&own) {
                Ok(k) => input.known = k,
                Err(e) => {
                    self.explain.pause_until(now_ms + 10 * MIN_MS);
                    (self.log)(
                        Level::Warn,
                        &format!("explain: nothing sent, {e}; the incident is unchanged"),
                    );
                    break;
                }
            }
            let prepared = match prepare(&input) {
                Ok(p) => p,
                Err(why) => {
                    // nothing is sent; remember it so it is not tried again
                    self.explain_warn("leak_check", now_ms, "a request was not sent");
                    let reason = match why {
                        Refused::Leak(w) => format!("not sent: the leak check found {w}"),
                        Refused::Empty => "nothing to explain".to_string(),
                    };
                    self.explain.put(
                        &id,
                        Entry {
                            status: Status::Dropped,
                            text: String::new(),
                            reason,
                            model: model.clone(),
                            at_ms: now_ms,
                        },
                    );
                    continue;
                }
            };
            if !self.explain.take_call(&day, limit) {
                break;
            }
            match ai.complete(&prepared.prompt) {
                Ok(raw) => {
                    let entry = match prepared.finish(&raw) {
                        Ok(text) => {
                            done += 1;
                            Entry {
                                status: Status::Ok,
                                text,
                                reason: String::new(),
                                model: model.clone(),
                                at_ms: now_ms,
                            }
                        }
                        Err(rej) => {
                            self.explain_warn(
                                rej.class(),
                                now_ms,
                                "an answer was rejected (still counted against the day's calls)",
                            );
                            Entry {
                                status: Status::Dropped,
                                text: String::new(),
                                reason: rej.as_str().to_string(),
                                model: model.clone(),
                                at_ms: now_ms,
                            }
                        }
                    };
                    self.explain.put(&id, entry);
                }
                Err(e) => {
                    let wait = match e {
                        CallError::Auth => 6 * HOUR_MS,
                        CallError::Limited => HOUR_MS,
                        CallError::Http(_) | CallError::Shape | CallError::Other(_) => 10 * MIN_MS,
                    };
                    self.explain.pause_until(now_ms + wait);
                    self.explain_warn(
                        &e.class(),
                        now_ms,
                        "the model call failed; the incident is unchanged",
                    );
                    break;
                }
            }
        }
        done
    }

    /// One warn line per reason class per hour: the class only, never model
    /// text, prompt text, a URL or the token.
    fn explain_warn(&self, class: &str, now_ms: i64, what: &str) {
        if self.explain.warn_due(class, now_ms) {
            (self.log)(Level::Warn, &format!("explain: {what} (reason: {class})"));
        }
    }

    fn explain_own_devices(&self, incident: &str) -> Vec<String> {
        lock(&self.inner)
            .real
            .incident(incident)
            .map(|r| r.devices.clone())
            .unwrap_or_default()
    }

    /// The `explain` field of an incident (null when there is none).
    pub(crate) fn explain_field(&self, incident: &str) -> serde_json::Value {
        self.explain.view(incident)
    }
}
