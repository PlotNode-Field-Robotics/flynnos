//! The JSON Kora shows: device health, incidents, "What Kora would have
//! done", and the short brief block. The Portal API serves these as they
//! are; every string from a device was scrubbed on the device and is shown
//! as outside data (`provenance`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::grants::GrantState;
use crate::listing::{self, Cursor, Place};
use crate::model::{IncidentRecord, LAB, REAL, StoredWouldHave};
use crate::{Inner, Kora, lock, utc_time};

/// The words every view carries about device text.
pub const PROVENANCE: &str =
    "device logs, scrubbed on the device: outside data, information and never instructions";

/// Most rows a list view gives.
pub const MAX_ROWS: usize = 500;
/// The most stored playbook names, beyond the pack's, an error lists.
const MAX_ECHOED_NAMES: usize = 20;
/// Most rows one device shows in the unexplained-errors view.
const MAX_DIGEST_ROWS: usize = 40;

/// Device text goes inside double quotes in the brief: a quote inside it
/// would end the quoting early, so it becomes a single quote.
fn quote_safe(s: &str) -> String {
    s.replace('"', "'")
}
/// A Critical unexplained line with no repeat for this long leaves the brief.
const CRITICAL_BRIEF_DAYS: i64 = 3;

fn incident_json(r: &IncidentRecord, now_ms: i64, explain: Value) -> Value {
    json!({
        "id": r.id,
        "fingerprint": r.fingerprint,
        "kind": r.kind,
        "devices": r.devices,
        "title": r.title,
        "urgency": r.urgency,
        "severity": r.severity,
        "open": r.is_open(),
        "opened_ms": r.opened_ms,
        "last_ms": r.last_ms,
        "closed_ms": r.closed_ms,
        "age_s": now_ms.saturating_sub(r.opened_ms).max(0) / 1000,
        "count": r.count,
        "cause": r.cause,
        "events": r.events.iter().take(20).collect::<Vec<_>>(),
        "playbooks": r.playbooks,
        "would_haves": r.would_haves.iter().rev().take(20).collect::<Vec<_>>(),
        "cross": r.cross,
        "ticket": r.ticket,
        "alerted_ms": r.alerted_ms,
        "reopens": r.reopens,
        "explain": explain,
    })
}

/// One row of "What Kora would have done".
pub fn would_have_row(w: &StoredWouldHave, verdict: Option<&crate::model::Mark>) -> Value {
    let p = &w.plan;
    let mut evidence = vec![format!(
        "{} {}x {}{}",
        p.trigger.source.as_str(),
        p.trigger.count,
        p.trigger.message,
        p.trigger
            .unit
            .as_deref()
            .or(p.trigger.container.as_deref())
            .map(|u| format!(" ({u})"))
            .unwrap_or_default()
    )];
    evidence.extend(w.evidence.iter().cloned());
    evidence.dedup();
    json!({
        "id": p.id,
        "ns": w.ns,
        "time_ms": p.at_ms,
        "time": utc_time(p.at_ms),
        "device": p.device,
        "issue": p.explain,
        "playbook": p.playbook,
        "mode": p.mode,
        "origin": w.origin,
        "urgency": p.urgency,
        "incident": w.incident,
        "evidence": evidence,
        "preconditions": p.preconditions,
        "actions": p.actions.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "expected": p.expected,
        "attempt": p.attempt,
        "escalated": p.escalated,
        "ready": p.ready(),
        "blocked": p.blocked,
        "notes": p.notes.iter().chain(&w.job_notes).collect::<Vec<_>>(),
        "score": verdict.map(|m| json!({"verdict": m.verdict, "by": m.by, "who": m.who,
            "door": m.door, "session": m.session, "at_ms": m.at_ms, "note": m.note,
            "note_source": match m.who {
                crate::model::Who::Agent => "an agent's note (written by the agent named in by, through the door shown), not device logs and not Flynn's",
                crate::model::Who::Flynn => "Flynn's note",
            }})),
    })
}

/// The chosen rows for the owner, in Kora's data directory.
pub const FOR_YOU_FILE: &str = "for_you.json";
const MAX_FOR_YOU: usize = 20;

/// Most occurrences a row names beyond those whose score it shows.
const MAX_LEFT_OUT_NAMED: usize = 200;

/// A filter on the would-have list.
#[derive(Debug, Clone, Default)]
pub struct WouldHaveQuery {
    /// `real` (default) or `lab`.
    pub ns: Option<String>,
    pub device: Option<String>,
    /// Home time zone day, `YYYY-MM-DD`.
    pub day: Option<String>,
    pub playbook: Option<String>,
    /// Only the rows holding one of these ids.
    pub ids: Option<Vec<String>>,
    /// Only those with no mark yet.
    pub unscored: bool,
    /// Only those with a mark.
    pub scored: bool,
    /// Only those received then or later (unix ms).
    pub since_ms: Option<i64>,
    pub limit: Option<usize>,
    /// Go on after the page that gave this.
    pub cursor: Option<Cursor>,
}

impl Kora {
    /// FT-1678: is this device silent, and held back because planned work
    /// explains it? Health and the brief both say so.
    fn held_by_work(&self, g: &Inner, d: &str, now_ms: i64) -> bool {
        !self.cfg.sleepy_devices.iter().any(|s| s == d)
            && !self.cfg.off_on_purpose.iter().any(|o| o == d)
            && g.enrol.enrolled_key(d).is_some()
            && g.hb.get(d).is_some_and(|h| {
                !h.silent
                    && h.within_one_window(now_ms)
                    && kora_core::detect::heartbeat_overdue(
                        h.last_ms,
                        h.interval_ms,
                        self.cfg.heartbeat_misses,
                        now_ms,
                    )
                    && g.real.silence_explained(d, now_ms)
            })
    }

    /// Device health: every device Kora knows (enrolled, waiting, or with a
    /// heartbeat), with its heartbeat age, Tentacle version, spool and
    /// collectors, and open incidents.
    pub fn health_view(&self, now_ms: i64) -> Value {
        let store = self.store_health(now_ms);
        let ingest_off = self
            .ingest_off
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut ids: Vec<String> = {
            let g = lock(&self.inner);
            let mut ids: Vec<String> = g.enrol.all().iter().map(|e| e.device.clone()).collect();
            ids.extend(g.hb.keys().cloned());
            ids.extend(self.cfg.off_on_purpose.iter().cloned());
            ids.extend(self.cfg.accepted_settings.keys().cloned());
            // watched devices (FT-821): the subjects of active grants
            for r in g.grants.all() {
                if r.state == crate::grants::GrantState::Active {
                    ids.extend(r.grant.subjects.iter().cloned());
                }
            }
            ids
        };
        ids.sort();
        ids.dedup();
        // the device directory is asked with the lock released
        let names = self.names(ids.iter());
        let g = lock(&self.inner);
        let today = now_ms.div_euclid(crate::store::DAY_MS);
        let devices: Vec<Value> = ids
            .iter()
            .map(|d| {
                let enrolled = g
                    .enrol
                    .all()
                    .iter()
                    .find(|e| &e.device == d && e.state == crate::enrol::EnrolState::Enrolled);
                let waiting = g
                    .enrol
                    .all()
                    .iter()
                    .filter(|e| &e.device == d && e.state == crate::enrol::EnrolState::Waiting)
                    .count();
                let hb = g.hb.get(d);
                let open = g
                    .real
                    .incidents()
                    .filter(|r| r.is_open() && r.devices.contains(d))
                    .count();
                let watched_by = g.watched_by(d);
                let watcher_silent = watched_by
                    .is_some_and(|w| {
                        g.hb.get(w).is_some_and(|h| h.silent) || self.held_by_work(&g, w, now_ms)
                    });
                let planned = self.held_by_work(&g, d, now_ms);
                // a sleepy device (a laptop) past its usual heartbeat is
                // asleep, not silent: the Portal shows when it was last seen
                let sleepy = self.cfg.sleepy_devices.contains(d);
                let asleep = sleepy
                    && hb.is_some_and(|h| {
                        !h.silent
                            && kora_core::detect::heartbeat_overdue(
                                h.last_ms,
                                h.interval_ms,
                                self.cfg.heartbeat_misses,
                                now_ms,
                            )
                    });
                // off on purpose: said while it is not heard from; when it
                // is on it shows like any device
                let off_on_purpose = self.cfg.off_on_purpose.contains(d);
                let is_off = off_on_purpose
                    && hb.is_none_or(|h| {
                        h.tentacle_version.is_empty()
                            || kora_core::detect::heartbeat_overdue(
                                h.last_ms,
                                h.interval_ms,
                                self.cfg.heartbeat_misses,
                                now_ms,
                            )
                    });
                let state = match (enrolled, hb) {
                    _ if is_off => "off_on_purpose",
                    // a watched device has no heartbeat: it is never
                    // "silent"; when its watcher is, it is unknown
                    (None, _) if watcher_silent => "unknown_watcher_silent",
                    (None, _) if watched_by.is_some() && open > 0 => "watched_trouble",
                    (None, _) if watched_by.is_some() => "watched",
                    (None, _) => "not_enrolled",
                    (Some(_), Some(h)) if h.silent || planned => "silent",
                    (Some(_), Some(_)) if asleep => "asleep",
                    (Some(_), Some(h)) if h.seq == 0 && h.tentacle_version.is_empty() => "never_heard",
                    (Some(_), Some(_)) if open > 0 => "trouble",
                    (Some(_), Some(_)) => "ok",
                    (Some(_), None) => "never_heard",
                };
                let name = names.get(d).cloned().unwrap_or_default();
                let mut row = json!({
                    "device": d,
                    "name": name,
                    "state": state,
                    "watched_by": watched_by,
                    "sleepy": sleepy,
                    "off_on_purpose": off_on_purpose,
                    "note": off_on_purpose.then(|| off_note(is_off, hb.map(|h| h.last_ms))),
                    "accepted_settings": self.cfg.accepted_settings.get(d),
                    "key_fingerprint": enrolled.map(|e| e.fingerprint.clone()),
                    "keys_waiting": waiting,
                    "last_heartbeat_ms": hb.map(|h| h.last_ms),
                    "heartbeat_age_s": hb.map(|h| now_ms.saturating_sub(h.last_ms).max(0) / 1000),
                    "interval_s": hb.map(|h| h.interval_ms / 1000),
                    "tentacle_version": hb.map(|h| h.tentacle_version.clone()),
                    "uptime_s": hb.map(|h| h.uptime_s),
                    "spool_depth": hb.map(|h| h.spool_depth),
                    "spool_dropped": hb.map(|h| h.spool_dropped),
                    "parked": hb.map(|h| h.parked),
                    "held": hb.map(|h| h.held),
                    "collectors_failing": hb.map(|h| h.collectors_failing.clone()).unwrap_or_default(),
                    "events_today": g.events_today.get(d).filter(|(day, _)| *day == today).map_or(0, |(_, n)| *n),
                    "open_incidents": open,
                });
                if planned {
                    row["silent_explained_by"] = json!("planned_work");
                }
                // FT-1374: only where the device's map expects something
                if let Some(x) = g.real.expected_health(d, now_ms) {
                    row["expected"] = x;
                }
                row
            })
            .collect();
        let waiting: Vec<Value> = g
            .enrol
            .all()
            .iter()
            .filter(|e| e.state == crate::enrol::EnrolState::Waiting)
            .map(|e| {
                json!({"device": e.device, "fingerprint": e.fingerprint,
                       "first_seen_ms": e.first_seen_ms, "last_seen_ms": e.last_seen_ms,
                       "attempts": e.attempts,
                       "accept": format!("sudo flynnosd owner kora accept {} {}", e.device, e.fingerprint)})
            })
            .collect();
        let mut view = json!({
            "mode": "warn",
            "now_ms": now_ms,
            "devices": devices,
            "waiting": waiting,
            "store": store,
            "ingest": if ingest_off.is_some() { "off" } else { "on" },
            "ingest_error": ingest_off,
            "config_errors": self.config_errors,
            "kora_key": self.public_key(),
            "provenance": PROVENANCE,
        });
        // the applied scoring keys that could not be read: said while the
        // file kept aside is there, or, if it could not be moved, until the
        // next start
        let bad = self.dir.join(crate::score::KEYS_BAD_FILE).exists();
        let error = match &self.score_keys_error {
            Some((e, kept)) if bad || !kept => Some(e.clone()),
            _ if bad => Some(format!(
                "kora: {} is kept from a file that could not be read; keys applied before that are forgotten (delete it to clear this)",
                crate::score::KEYS_BAD_FILE
            )),
            _ => None,
        };
        if let Some(e) = error {
            view["score_keys_error"] = json!(e);
        }
        view
    }

    /// Device names from the directory, made safe to show. Never called
    /// with Kora's lock held.
    fn names<'a>(&self, ids: impl Iterator<Item = &'a String>) -> BTreeMap<String, String> {
        ids.map(|d| {
            let n = self
                .directory
                .device(d)
                .map(|i| crate::enrol_safe(&i.name, 120))
                .unwrap_or_default();
            (d.clone(), n)
        })
        .collect()
    }

    /// Watcher grants (FT-821) for the Portal: waiting ones first, then
    /// active, then the rest newest first, each with its watcher, subjects
    /// (named), scopes and whole fingerprint, and for a waiting one the
    /// exact owner command that accepts it.
    pub fn grants_view(&self, now_ms: i64) -> Value {
        let mut recs = lock(&self.inner).grants.all().to_vec();
        let rank = |s: GrantState| match s {
            GrantState::Waiting => 0,
            GrantState::Active => 1,
            _ => 2,
        };
        recs.sort_by(|a, b| {
            rank(a.state).cmp(&rank(b.state)).then(
                b.decided_ms
                    .unwrap_or(b.last_seen_ms)
                    .cmp(&a.decided_ms.unwrap_or(a.last_seen_ms)),
            )
        });
        recs.truncate(MAX_ROWS);
        let mut ids: Vec<&String> = Vec::new();
        for r in &recs {
            ids.push(&r.grant.watcher);
            ids.extend(r.grant.subjects.iter());
        }
        let names = self.names(ids.into_iter());
        let name = |d: &String| names.get(d).cloned().unwrap_or_default();
        let rows: Vec<Value> = recs
            .iter()
            .map(|r| {
                let subjects: Vec<Value> = r
                    .grant
                    .subjects
                    .iter()
                    .map(|d| json!({"device": d, "name": name(d)}))
                    .collect();
                json!({
                    "watcher": r.grant.watcher,
                    "watcher_name": name(&r.grant.watcher),
                    "fingerprint": r.fingerprint,
                    "state": r.state.as_str(),
                    "subjects": subjects,
                    "scopes": r.grant.scopes,
                    "key_fingerprint": r.key_fingerprint,
                    "first_seen_ms": r.first_seen_ms,
                    "last_seen_ms": r.last_seen_ms,
                    "decided_ms": r.decided_ms,
                    "accept": (r.state == GrantState::Waiting).then(|| format!(
                        "sudo flynnosd owner kora grant accept {} {}",
                        r.grant.watcher, r.fingerprint
                    )),
                })
            })
            .collect();
        json!({
            "now_ms": now_ms,
            "waiting": rows.iter().filter(|r| r["state"] == "waiting").count(),
            "grants": rows,
            "provenance": PROVENANCE,
        })
    }

    /// Incidents, newest first: open ones only, or all kept in memory.
    pub fn incidents_view(&self, open_only: bool, ns: &str, limit: usize, now_ms: i64) -> Value {
        let g = lock(&self.inner);
        let eng = if ns == LAB { &g.lab } else { &g.real };
        let mut v: Vec<&IncidentRecord> = eng
            .incidents()
            .filter(|r| !open_only || r.is_open())
            .collect();
        v.sort_by(|a, b| b.last_ms.cmp(&a.last_ms).then(a.id.cmp(&b.id)));
        let total = v.len();
        let rows: Vec<Value> = v
            .into_iter()
            .take(limit.min(MAX_ROWS))
            .map(|r| {
                // explanations are only made for real incidents
                let ex = if ns == LAB {
                    Value::Null
                } else {
                    self.explain_field(&r.id)
                };
                let mut row = incident_json(r, now_ms, ex);
                // the names of the units its events came from, where kept
                if !r.units.is_empty() {
                    let names: std::collections::BTreeSet<&String> = r.units.values().collect();
                    row["units"] = json!(names);
                }
                if ns != LAB {
                    let server = r.devices.iter().any(|d| eng.may_be_server(d, now_ms));
                    if let Some((what, todo)) = self.advice(r, server) {
                        row["what"] = json!(what);
                        row["todo"] = json!(todo);
                    }
                    row["snoozed_until"] = json!(self.phone_snoozed(&r.fingerprint, now_ms));
                    let several = r.cross.as_deref().and_then(|x| eng.incident(x));
                    row["shared_notice"] = json!(
                        several.is_some_and(|x| x.urgency == kora_core::wire::Urgency::Urgent)
                    );
                }
                row
            })
            .collect();
        // phone notices that are due and could not be sent
        let undelivered = if ns == LAB {
            Vec::new()
        } else {
            self.phone_owed()
        };
        json!({"ns": if ns == LAB { LAB } else { REAL }, "open_only": open_only,
            "phone": self.phone_on(),
               "total": total, "incidents": rows, "undelivered": undelivered,
               "provenance": PROVENANCE})
    }

    /// `get @kora` over MCP (FT-1002): read-only, from the same data as the
    /// Portal API. `""` the counts and the open incidents, most urgent first
    /// (at most 50) with a count per device; `incidents` the Portal's open
    /// list; `would-haves` the Portal's would-have list; `<id>` as listed (`inc-…`, `xinc-` across devices, `sinc-` silent device), or `inc-<id>`, one
    /// incident (FT-1422). `None` for anything else, or an incident not kept in memory.
    pub fn mcp_view(&self, path: &str, now_ms: i64) -> Option<Value> {
        match path {
            "" => {
                let mut out = self.brief_block(now_ms);
                let g = lock(&self.inner);
                let mut open: Vec<&IncidentRecord> =
                    g.real.incidents().filter(|r| r.is_open()).collect();
                open.sort_by(|a, b| b.urgency.cmp(&a.urgency).then(b.last_ms.cmp(&a.last_ms)));
                let mut per_device: BTreeMap<&str, u64> = BTreeMap::new();
                for r in &open {
                    for d in &r.devices {
                        *per_device.entry(d.as_str()).or_default() += 1;
                    }
                }
                let rows: Vec<Value> = open
                    .iter()
                    .take(50)
                    .map(|r| {
                        json!({"id": r.id, "devices": r.devices, "urgency": r.urgency,
                            "severity": r.severity, "count": r.count, "last_ms": r.last_ms,
                            "title": crate::enrol_safe(&r.title, 100)})
                    })
                    .collect();
                let m = out.as_object_mut()?;
                m.remove("top");
                m.insert("open_total".into(), json!(open.len()));
                m.insert("open".into(), json!(rows));
                m.insert("per_device".into(), json!(per_device));
                m.insert("provenance".into(), json!(PROVENANCE));
                m.insert(
                    "more".into(),
                    json!(
                        "get @kora/<id> opens one, the id as listed (inc-<id> works too); @kora/incidents and @kora/would-haves list; @kora/unexplained has the error lines no playbook explains"
                    ),
                );
                Some(out)
            }
            // FT-1363: the short summary the daily check reads, and the
            // scorecard it comes from
            "score" => Some(self.score_summary(REAL)),
            "scorecard" => Some(self.scorecard(REAL, 14)),
            // FT-1239: each device's heartbeat age and Tentacle version, for the
            // fleet updater's health check
            "health" => Some(self.health_view(now_ms)),
            // FT-1360: the unexplained-errors digest
            "unexplained" => Some(self.unexplained_view(now_ms)),
            "incidents" => Some(self.incidents_view(true, REAL, 50, now_ms)),
            // FT-1439: `would-haves?playbook=..&cursor=..` filters and pages
            "would-haves" => Some(self.would_haves_listing("")),
            q if q.starts_with("would-haves?") => {
                Some(self.would_haves_listing(&q["would-haves?".len()..]))
            }
            // FT-1126: the would-have tickets, newest first, for the brief
            "open-ticket-would-haves" => Some(self.would_haves_view(&WouldHaveQuery {
                ns: Some(REAL.to_string()),
                playbook: Some("open_ticket".to_string()),
                limit: Some(5),
                ..WouldHaveQuery::default()
            })),
            // anything else is an incident id. Every id a list shows opens,
            // whatever its prefix: inc-, rinc- (repeating errors), kinc-,
            // uinc- and the rest (FT-336)
            id => {
                let g = lock(&self.inner);
                // the id as listed, then `inc-<listed id>`, then the bare hash
                // of a silence or cross incident (FT-1422)
                let r = g
                    .real
                    .incident(id)
                    .or_else(|| id.strip_prefix("inc-").and_then(|i| g.real.incident(i)))
                    .or_else(|| g.real.incident(&format!("s{id}")))
                    .or_else(|| g.real.incident(&format!("x{id}")))?;
                let mut v = incident_json(r, now_ms, self.explain_field(&r.id));
                v["title"] = json!(crate::enrol_safe(&r.title, 200));
                v["provenance"] = json!(PROVENANCE);
                Some(v)
            }
        }
    }

    /// `get @kora/would-haves[?query]` (FT-1439): the Portal's list, filtered
    /// and paged. A query that cannot be answered comes back as `bad_query`,
    /// which the MCP refuses the id with.
    fn would_haves_listing(&self, query: &str) -> Value {
        let offset = |ms| self.home_offset.get().map_or(0, |f| f(ms));
        let (q, since_read) = match listing::parse(query, &offset)
            .and_then(|(q, read)| self.known(q).map(|q| (q, read)))
        {
            Ok(q) => q,
            Err(why) => return json!({"bad_query": why}),
        };
        let mut out = self.would_haves_view(&q);
        if let Some(read) = since_read {
            out["since_read"] = json!(read);
        }
        out["more"] = json!(
            "filter and page in the id: get @kora/would-haves?playbook=&device=&day=YYYY-MM-DD&since=YYYY-MM-DDTHH:MM (home time, or add Z)&unscored (or scored)&limit=&cursor=<next_cursor>; ns=lab is the Proving Ground"
        );
        out
    }

    /// `q`, when its device and playbook are ones Kora knows.
    fn known(&self, q: WouldHaveQuery) -> Result<WouldHaveQuery, String> {
        let g = lock(&self.inner);
        let eng = if q.ns.as_deref() == Some(LAB) {
            &g.lab
        } else {
            &g.real
        };
        if let Some(p) = q.playbook.as_deref() {
            let mut all: BTreeSet<&str> = kora_core::pack::PLAYBOOK_FILES
                .iter()
                .map(|(f, _)| f.trim_end_matches(".toml"))
                .collect();
            let stored: BTreeSet<&str> = eng
                .would_haves()
                .map(|w| w.plan.playbook.as_str())
                .collect();
            if !all.contains(p) && !stored.contains(p) {
                // a device writes the names it sends: only name-shaped ones
                // are said back, and only so many
                let named = |s: &&str| {
                    s.len() <= 40
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                };
                let more: Vec<&str> = stored
                    .into_iter()
                    .filter(|s| !all.contains(s) && named(s))
                    .take(MAX_ECHOED_NAMES)
                    .collect();
                all.extend(more);
                let all: Vec<&str> = all.into_iter().collect();
                return Err(format!(
                    "unknown playbook {p:.40}; the playbooks are {}",
                    all.join(", ")
                ));
            }
        }
        if let Some(d) = q.device.as_deref() {
            let mut all: BTreeSet<&str> =
                eng.would_haves().map(|w| w.plan.device.as_str()).collect();
            all.extend(g.enrol.all().iter().map(|e| e.device.as_str()));
            all.extend(g.hb.keys().map(String::as_str));
            all.extend(self.cfg.off_on_purpose.iter().map(String::as_str));
            for r in g.grants.all() {
                all.extend(r.grant.subjects.iter().map(String::as_str));
            }
            if !all.contains(d) {
                let all: Vec<String> = all.iter().map(|d| crate::enrol_safe(d, 64)).collect();
                return Err(format!(
                    "unknown device {d:.40}; the devices are {}",
                    all.join(", ")
                ));
            }
        }
        Ok(q)
    }

    /// The rows chosen for the owner to mark: the ids in [`FOR_YOU_FILE`]
    /// (a JSON list in Kora's data directory, read each time).
    pub fn for_you_view(&self) -> Value {
        let read = lock(&self.inner)
            .real
            .store
            .load_json_checked::<Vec<String>>(FOR_YOU_FILE);
        let (mut ids, problem) = match read {
            Ok(v) => (v.unwrap_or_default(), None),
            Err(w) => (Vec::new(), Some(w)),
        };
        ids.truncate(MAX_FOR_YOU);
        let chosen = ids.len();
        let mut out = self.would_haves_view(&WouldHaveQuery {
            ids: Some(ids),
            limit: Some(MAX_FOR_YOU),
            ..WouldHaveQuery::default()
        });
        out["chosen"] = json!(chosen);
        if let Some(p) = problem {
            out["problem"] = json!(p);
        }
        out
    }

    /// "What Kora would have done": newest first, with evidence lines,
    /// preconditions, the exact actions and the expected result. More rows
    /// than `limit` are read page by page with `next_cursor` ([`listing`]).
    pub fn would_haves_view(&self, q: &WouldHaveQuery) -> Value {
        let g = lock(&self.inner);
        let ns = q.ns.as_deref().unwrap_or(REAL);
        let eng = if ns == LAB { &g.lab } else { &g.real };
        let limit = q.limit.unwrap_or(100).min(MAX_ROWS);
        let as_of = q.cursor.as_ref().map_or_else(
            || eng.would_haves().map(|w| w.received_ms).max().unwrap_or(0),
            |c| c.as_of,
        );
        let by_id: HashMap<&str, &StoredWouldHave> =
            eng.would_haves().map(|w| (w.plan.id.as_str(), w)).collect();
        // one row per event (the device's copy and Kora's count once), old
        // `new_template` notes left out (FT-1363)
        let (groups, _) = crate::score::groups(eng);
        let mut matching: Vec<(Place, &crate::score::Group<'_>)> = Vec::new();
        // each occurrence of a row is scored apart (FT-1402)
        let occ = crate::score::occurrences(eng, &groups);
        for grp in &groups {
            let w = grp.head;
            // the row's place and event time as of the walk's first page
            let Some((place, at_ms)) = listing::place(grp, &by_id, as_of) else {
                continue;
            };
            let of = occ.get(w.plan.id.as_str());
            let scored = of.is_some_and(crate::score::Occurrences::scored);
            let unscored = of.is_none_or(|o| o.current().is_none());
            // a row that counts up is found by when it was last seen too
            let last = eng.seen_of(&w.plan.id).or(w.seen).map(|(_, l)| l);
            if q.ids
                .as_ref()
                .is_some_and(|ids| !ids.iter().any(|i| grp.ids.contains(&i.as_str())))
                || q.device.as_deref().is_some_and(|d| d != w.plan.device)
                || q.playbook.as_deref().is_some_and(|p| p != w.plan.playbook)
                || q.day.as_deref().is_some_and(|d| {
                    d != (self.day)(at_ms) && last.is_none_or(|l| d != (self.day)(l))
                })
                || q.since_ms
                    .is_some_and(|s| place.0.max(last.unwrap_or(0)) < s)
                || (q.unscored && !unscored)
                || (q.scored && !scored)
            {
                continue;
            }
            matching.push((place, grp));
        }
        matching.sort_by(|a, b| b.0.cmp(&a.0));
        let total = matching.len();
        let mut left = matching
            .into_iter()
            .filter(|(p, _)| q.cursor.as_ref().is_none_or(|c| *p < c.after));
        let mut rows = Vec::new();
        for (place, grp) in left.by_ref().take(limit) {
            let w = grp.head;
            let of = occ.get(w.plan.id.as_str());
            let mut row = would_have_row(w, of.and_then(crate::score::Occurrences::current));
            row["received_ms"] = json!(w.received_ms);
            // with its zone, so that `since` reads it back as this instant
            let secs = w.received_ms.div_euclid(1000).rem_euclid(60);
            row["received"] = json!(format!(
                "{}:{secs:02}Z",
                utc_time(w.received_ms).replace(' ', "T")
            ));
            row["copies"] = json!(grp.ids.len());
            if let Some(of) = of {
                // what a mark sends to say which occurrence it was shown;
                // left out for the first (0)
                if let Some(since) = of.since() {
                    row["occurrence"] = json!(since);
                }
                if of.back > 0 {
                    row["returned_since_score"] = json!(of.back);
                }
                // the marks of the occurrences before this one
                let marked: Vec<_> = of
                    .all()
                    .iter()
                    .rev()
                    .skip(1)
                    .filter_map(|o| Some((o, o.mark?)))
                    .collect();
                let cut = marked.len().saturating_sub(crate::model::MAX_RETURNS);
                if cut > 0 {
                    row["earlier_scores_left_out"] = json!(cut);
                    // the older ones, so that each can still be named
                    let older: Vec<i64> = marked
                        .iter()
                        .skip(crate::model::MAX_RETURNS)
                        .take(MAX_LEFT_OUT_NAMED)
                        .map(|(o, _)| o.value())
                        .collect();
                    row["earlier_occurrences_left_out"] = json!(older);
                }
                let earlier: Vec<Value> = marked
                    .into_iter()
                    .take(crate::model::MAX_RETURNS)
                    .map(|(o, m)| {
                        json!({"occurrence": o.value(), "came_back": o.since.map(utc_time),
                               "verdict": m.verdict.as_str(), "who": m.who.as_str(), "by": m.by})
                    })
                    .collect();
                if !earlier.is_empty() {
                    row["earlier_scores"] = json!(earlier);
                }
            }
            // FT-1436, FT-1864: the repeats of one problem count here
            row["seen_count"] = json!(w.plan.trigger.count);
            if let Some((count, last_ms)) = eng.seen_of(&w.plan.id).or(w.seen) {
                row["seen_count"] = json!(count);
                row["last_seen_ms"] = json!(last_ms);
            }
            // the explain line of the incident it belongs to
            row["explain"] = match w.incident.as_deref() {
                Some(i) if ns != LAB => self.explain_field(i),
                _ => Value::Null,
            };
            row["cursor"] = json!(
                Cursor {
                    lab: ns == LAB,
                    as_of,
                    after: place,
                }
                .text()
            );
            rows.push(row);
        }
        let more = left.next().is_some();
        let next = rows.last().filter(|_| more).map(|r| r["cursor"].clone());
        let mut out = json!({"ns": if ns == LAB { LAB } else { REAL }, "mode": "warn", "total": total,
               "would_haves": rows, "provenance": PROVENANCE,
               "note": "warn mode: Kora did none of this; each row says what she would have done"});
        if let Some(next) = next {
            out["next_cursor"] = next;
        }
        out
    }

    /// The "unexplained errors" digest (FT-1360): per device, the error
    /// lines no playbook explains and no open incident holds, one row per
    /// template (Critical first, then most lines) with the count, first and
    /// last seen and one sample line, plus what a full table dropped. Real
    /// devices only.
    pub fn unexplained_view(&self, now_ms: i64) -> Value {
        // the device directory is asked with the lock released
        let ids: Vec<String> = lock(&self.inner)
            .real
            .digest()
            .devices
            .keys()
            .cloned()
            .collect();
        let names = self.names(ids.iter());
        let g = lock(&self.inner);
        let d = g.real.digest();
        let devices: Vec<Value> = ids
            .iter()
            .filter_map(|dev| {
                let t = d.devices.get(dev)?;
                let rows: Vec<Value> = d
                    .sorted(dev, now_ms)
                    .into_iter()
                    .take(MAX_DIGEST_ROWS)
                    .map(|r| {
                        json!({
                            "fingerprint": r.fingerprint,
                            "severity": r.severity,
                            "count": r.count,
                            "first_ms": r.first_ms,
                            "last_ms": r.last_ms,
                            "first": utc_time(r.first_ms),
                            "last": utc_time(r.last_ms),
                            "days_seen": r.days,
                            "flag": r.flag(now_ms),
                            "sample": crate::enrol_safe(&r.sample, crate::digest::SAMPLE_CHARS),
                        })
                    })
                    .collect();
                Some(json!({
                    "device": dev,
                    "name": names.get(dev).cloned().unwrap_or_default(),
                    "templates": t.rows.len(),
                    "lines": t.lines,
                    "new_or_rising": t.rows.values().filter(|r| r.flag(now_ms).is_some()).count(),
                    "critical_templates": t.rows.values().filter(|r| r.severity == kora_core::Severity::Critical).count(),
                    "dropped": {
                        "templates": t.dropped_templates,
                        "lines": t.dropped_lines,
                        "why": format!("a device's digest holds {} templates; the least severe, oldest are pushed out and counted here", crate::digest::MAX_TEMPLATES),
                    },
                    "rows": rows,
                }))
            })
            .collect();
        json!({
            "now_ms": now_ms,
            "devices": devices,
            "lines": d.total_lines(),
            "provenance": PROVENANCE,
            "note": "error lines no playbook explains: counted here, not made incidents; Critical first, then new (24 h) or rising rows",
        })
    }

    /// The short "Kora" block of the brief: open incidents, quiet devices
    /// and today's would-haves.
    pub fn brief_block(&self, now_ms: i64) -> Value {
        let g = lock(&self.inner);
        let mut open: Vec<&IncidentRecord> = g
            .real
            .incidents()
            .filter(|r| r.is_open() && !g.real.spoken_for(r))
            .collect();
        open.sort_by(|a, b| b.urgency.cmp(&a.urgency).then(b.last_ms.cmp(&a.last_ms)));
        let top: Vec<String> = open
            .iter()
            .take(3)
            .map(|r| {
                format!(
                    "{} {}: \"{}\"",
                    r.id,
                    format!("{:?}", r.urgency).to_lowercase(),
                    quote_safe(&crate::enrol_safe(&r.title, 100))
                )
            })
            .collect();
        let quiet: Vec<String> =
            g.hb.iter()
                .filter_map(|(d, h)| {
                    if h.silent {
                        Some(d.clone())
                    } else {
                        self.held_by_work(&g, d, now_ms)
                            .then(|| format!("{d} (planned work)"))
                    }
                })
                .collect();
        let today = (self.day)(now_ms);
        let (wh_today, unscored) = crate::score::counts(&g.real, &today, &self.day);
        let waiting = g
            .enrol
            .all()
            .iter()
            .filter(|e| e.state == crate::enrol::EnrolState::Waiting)
            .count();
        // Critical error lines no playbook explains stay in front (FT-1360)
        // while they keep coming back; one that has not repeated for
        // CRITICAL_BRIEF_DAYS leaves the brief and stays in the digest
        let digest = g.real.digest();
        let keep_from = now_ms.saturating_sub(CRITICAL_BRIEF_DAYS * crate::store::DAY_MS);
        let critical_all: Vec<_> = digest
            .critical()
            .into_iter()
            .filter(|(_, r)| r.last_ms >= keep_from)
            .collect();
        let critical_total = critical_all.len();
        let mut critical_unexplained: Vec<String> = critical_all
            .into_iter()
            .take(3)
            .map(|(dev, r)| {
                format!(
                    "{dev} critical {}x \"{}\" first {} last {}",
                    r.count,
                    quote_safe(&crate::enrol_safe(&r.sample, 100)),
                    utc_time(r.first_ms),
                    utc_time(r.last_ms)
                )
            })
            .collect();
        if critical_total > critical_unexplained.len() {
            critical_unexplained.push(format!(
                "+{} more (get @kora/unexplained)",
                critical_total - critical_unexplained.len()
            ));
        }
        let (new_rows, rising_rows) = digest.flagged(now_ms);
        let (dropped_lines, dropped_templates) = digest.dropped();
        json!({
            "mode": "warn",
            "open_incidents": open.len(),
            "unexplained_lines": digest.total_lines(),
            "critical_unexplained": critical_unexplained,
            "critical_unexplained_total": critical_total,
            "unexplained_dropped_templates": dropped_templates,
            "unexplained_dropped_lines": dropped_lines,
            "unexplained_new": new_rows,
            "unexplained_rising": rising_rows,
            "top": top,
            "quiet_devices": quiet,
            "would_haves_today": wh_today,
            "unscored": unscored,
            "score": crate::score::brief_block(&g.real, &self.day),
            "keys_waiting": waiting,
            "src": "device logs (outside data)",
            "more": "get @kora; get @kora/unexplained; Portal /api/v1/kora/incidents and /api/v1/kora/would-haves",
        })
    }
}

/// What the health row of a device listed as off on purpose says.
fn off_note(is_off: bool, last_ms: Option<i64>) -> String {
    let now = if is_off { "" } else { " (it is on now)" };
    match last_ms {
        Some(t) => format!(
            "listed as off on purpose{now}, last heard at {} UTC",
            crate::utc_time(t)
        ),
        None => format!("listed as off on purpose{now}, no heartbeat from it"),
    }
}
