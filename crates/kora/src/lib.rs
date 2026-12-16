//! Kora on ARCADE (FT-793): the brain of the hydra, inside FlynnOS.
//!
//! A **Tentacle** on each device collects, scrubs and pushes signed batches.
//! Kora takes them here and does the thinking, in **warn mode only**: she
//! says exactly what she would have done and does nothing.
//!
//! * [`enrol`]: a Tentacle's Ed25519 key is tied to an existing FlynnOS
//!   device record. A new key waits; only Flynn's owner action enrols it.
//! * [`batch`]: the signed batch (`kora-batch/1`) and its checks.
//! * [`Kora::ingest`]: signature, shape (kora-core's `check()`), enrolment,
//!   idempotency by batch id, a per-device rate limit, then the pipeline.
//! * [`store`]: the event store, apart from the DISC ledger: raw events kept
//!   `retention_days`, incidents, would-haves and marks kept for good.
//! * [`engine`]: kora-core's planner (warn) and incident grouper with each
//!   device's dependency map, cross-device incidents ("router or DNS down")
//!   and silence incidents.
//! * Outputs: urgent alerts counted for the Home Assistant alert event (the
//!   phone), with a cooldown per incident fingerprint; one ticket per
//!   incident fingerprint through a [`TicketSink`]; JSON views for the Portal
//!   and the brief ([`views`]).
//! * [`score`]: the warn-mode scorecard (agreed, missed, wrong, noise) and
//!   its daily summary, feeding the two-week review (FT-789).
//! * [`lab`]: the Proving Ground pull: bundles replayed through the same
//!   pipeline in the `lab` namespace and scored against `truth.json`.
//! * [`orders`]: Kora's key and the signed-order path (unused this round).
//!
//! Log text is data, never instructions: nothing a device sends can choose
//! an action (kora-core's planner only uses playbooks' fixed lists), and no
//! code path here runs anything on a device.

#![forbid(unsafe_code)]

pub mod batch;
pub mod config;
pub mod engine;
pub mod enrol;
pub mod files;
pub mod http;
pub mod lab;
pub mod model;
pub mod orders;
pub mod score;
pub mod store;
pub mod views;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use kora_core::incident::DependencyMap;
use kora_core::planner::Planner;
use kora_core::wire::Urgency;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use config::KoraConfig;
use engine::{Engine, EngineCfg};
use enrol::{Enrolments, Standing};
use model::{IncidentKind, IncidentRecord, LAB, REAL};
use store::{RawLine, Store};

/// How bad a log line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Where Kora's log lines go (flynnosd's structured log).
pub type Log = Arc<dyn Fn(Level, &str) + Send + Sync>;
/// The home time zone's date of an instant, `YYYY-MM-DD`.
pub type DayFn = Arc<dyn Fn(i64) -> String + Send + Sync>;

/// A device record as Kora needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// `DV-13`.
    pub id: String,
    pub name: String,
    /// On the list (not waiting, not retired, not voided).
    pub ready: bool,
}

/// The FlynnOS device records (flynnosd reads them from the ledger).
pub trait DeviceDirectory: Send + Sync {
    fn device(&self, id: &str) -> Option<DeviceInfo>;
}

/// One ticket to write or update: one per incident fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketJob {
    pub fingerprint: String,
    pub subject: String,
    pub body: String,
    /// `normal`, `high` or `urgent`.
    pub priority: &'static str,
}

/// Writes tickets (flynnosd: through TRON as the `kora` connector).
pub trait TicketSink: Send + Sync {
    /// Create the ticket, or update `existing` (`FT-n`). Returns the id
    /// written (a new one when the old ticket was closed).
    fn upsert(&self, existing: Option<&str>, job: &TicketJob) -> Result<String, String>;
}

/// What an HTTP answer should be.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    fn new(status: u16, body: Value) -> Reply {
        Reply { status, body }
    }
}

/// A device's latest heartbeat, as Kora saw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HbState {
    /// When Kora received the last heartbeat (Kora's clock).
    pub last_ms: i64,
    pub interval_ms: i64,
    pub seq: u64,
    pub tentacle_version: String,
    pub uptime_s: u64,
    pub spool_depth: u64,
    pub spool_dropped: u64,
    /// Collectors that report not ok.
    #[serde(default)]
    pub collectors_failing: Vec<String>,
    #[serde(default)]
    pub silent: bool,
}

/// One ticket per incident fingerprint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Incident id to its event count (the newest 200 incidents).
    #[serde(default)]
    pub incidents: BTreeMap<String, u64>,
}

impl TicketRef {
    fn events(&self) -> u64 {
        self.incidents.values().sum()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    hb: BTreeMap<String, HbState>,
    #[serde(default)]
    alert_last: BTreeMap<String, i64>,
    #[serde(default)]
    tickets: BTreeMap<String, TicketRef>,
    #[serde(default)]
    lab_seen: BTreeSet<u64>,
}

#[derive(Debug, Default, Clone, Copy)]
struct RateWin {
    minute: i64,
    batches: u32,
    events: u32,
}

struct Inner {
    enrol: Enrolments,
    real: Engine,
    lab: Engine,
    hb: BTreeMap<String, HbState>,
    seen_batches: HashSet<String>,
    rate: BTreeMap<String, RateWin>,
    pending_alerts: u32,
    alert_last: BTreeMap<String, i64>,
    tickets: BTreeMap<String, TicketRef>,
    outbox: BTreeMap<String, TicketJob>,
    last_prune_day: i64,
    lab_seen: BTreeSet<u64>,
    lab_results: Vec<lab::LabResult>,
    /// device to (UTC day, events that day), for the health view.
    events_today: BTreeMap<String, (i64, u64)>,
}

/// Kora.
pub struct Kora {
    pub cfg: KoraConfig,
    dir: PathBuf,
    key: orders::KoraKey,
    inner: Mutex<Inner>,
    log: Log,
    day: DayFn,
    directory: Arc<dyn DeviceDirectory>,
}

impl std::fmt::Debug for Kora {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Kora({})", self.dir.display())
    }
}

/// The days of batch ids remembered for idempotency.
const BATCH_ID_DAYS: i64 = 3;
/// Most batch ids remembered in memory.
const MAX_SEEN_BATCHES: usize = 500_000;
/// Most incidents remembered per ticket fingerprint.
const TICKET_INCIDENTS: usize = 200;
/// The default heartbeat interval for an enrolled device that has never
/// sent one.
const DEFAULT_INTERVAL_MS: i64 = 60_000;

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Load `<maps_dir>/<DV-n>.toml` for every file there.
pub fn load_maps(dir: &Path, log: &Log) -> BTreeMap<String, DependencyMap> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        log(Level::Warn, "kora: the maps folder cannot be read");
        return out;
    };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        let Some(dev) = name.strip_suffix(".toml") else {
            continue;
        };
        if !batch::valid_device(dev) {
            continue;
        }
        let text = files::read_capped(&ent.path(), 1 << 20)
            .ok()
            .and_then(|b| String::from_utf8(b).ok());
        match text.map(|t| DependencyMap::parse(&t)) {
            Some(Ok(m)) => {
                out.insert(dev.to_string(), m);
            }
            Some(Err(e)) => log(
                Level::Warn,
                &format!("kora: dependency map {name} refused: {e}"),
            ),
            None => log(
                Level::Warn,
                &format!("kora: dependency map {name} cannot be read"),
            ),
        }
    }
    out
}

impl Kora {
    /// Open Kora's data under `dir` (`<data>/kora`): the enrolment file,
    /// Kora's key (made on first run, 0600), and both namespaces.
    pub fn open(
        cfg: KoraConfig,
        dir: &Path,
        directory: Arc<dyn DeviceDirectory>,
        day: DayFn,
        log: Log,
        now_ms: i64,
    ) -> Result<Kora, String> {
        files::ensure_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let key = orders::KoraKey::load_or_create(dir)?;
        let enrol = Enrolments::load(dir)?;
        let window_ms = i64::from(cfg.incident_window_min) * 60_000;
        let cross = cfg.cross_min_devices as usize;
        let planner = || Planner::starter().map_err(|e| format!("kora playbooks: {e}"));
        let real_store = Store::open(&dir.join(REAL))?;
        let lab_store = Store::open(&dir.join(LAB))?;
        let seen_batches = real_store.load_batch_ids(now_ms, BATCH_ID_DAYS);
        let mut real = Engine::open(
            EngineCfg {
                ns: REAL,
                window_ms,
                cross_min_devices: cross,
            },
            real_store,
            planner()?,
        );
        if let Some(m) = &cfg.maps_dir {
            for (dev, map) in load_maps(m, &log) {
                real.set_map(&dev, map);
            }
        }
        let lab = Engine::open(
            EngineCfg {
                ns: LAB,
                window_ms,
                cross_min_devices: cross,
            },
            lab_store,
            planner()?,
        );
        let saved: Saved = files::read_capped(&dir.join("kora.json"), 64 << 20)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut hb = saved.hb;
        // after a restart every device gets a fresh window before it can
        // read as silent: ARCADE being away is not the device's fault
        for h in hb.values_mut() {
            h.last_ms = h.last_ms.max(now_ms);
        }
        let lab_results = lab::load_results(&dir.join(LAB));
        let kora = Kora {
            cfg,
            dir: dir.to_path_buf(),
            key,
            log,
            day,
            directory,
            inner: Mutex::new(Inner {
                enrol,
                real,
                lab,
                hb,
                seen_batches,
                rate: BTreeMap::new(),
                pending_alerts: 0,
                alert_last: saved.alert_last,
                tickets: saved.tickets,
                outbox: BTreeMap::new(),
                last_prune_day: i64::MIN,
                lab_seen: saved.lab_seen,
                lab_results,
                events_today: BTreeMap::new(),
            }),
        };
        Ok(kora)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Kora's order key (public half, 64 hex).
    pub fn public_key(&self) -> String {
        self.key.public_hex()
    }

    /// The order key (the unused signing path, [`orders`]).
    pub fn order_key(&self) -> &orders::KoraKey {
        &self.key
    }

    fn log(&self, level: Level, msg: &str) {
        (self.log)(level, msg);
    }

    fn save(&self, g: &Inner) {
        let saved = Saved {
            hb: g.hb.clone(),
            alert_last: g.alert_last.clone(),
            tickets: g.tickets.clone(),
            lab_seen: g.lab_seen.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&saved)
            && let Err(e) = files::write_atomic(&self.dir.join("kora.json"), &bytes)
        {
            self.log(Level::Warn, &format!("kora: state not saved: {e}"));
        }
    }

    /// One signed batch from a Tentacle (`POST /kora/v1/ingest`). `key_hex`
    /// and `sig_hex` are the `Kora-Key` and `Kora-Signature` headers.
    ///
    /// A post without a valid signature gets a bare 404, so a stranger
    /// learns nothing. A signed post from a key that is not enrolled is
    /// recorded as waiting and refused (403).
    pub fn ingest(&self, key_hex: &str, sig_hex: &str, body: &[u8], now_ms: i64) -> Reply {
        if body.len() > batch::MAX_BODY {
            return Reply::new(413, json!({"error": "too_large"}));
        }
        let (Some(key), Some(sig)) = (batch::parse_key(key_hex), batch::unhex(sig_hex.trim()))
        else {
            return Reply::new(404, Value::Null);
        };
        if sig.len() != 64 || !batch::verify(&key, body, &sig) {
            return Reply::new(404, Value::Null);
        }
        let b: batch::Batch = match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(_) => {
                return Reply::new(
                    400,
                    json!({"error": "bad_batch", "message": "the body is not a kora-batch/1 document"}),
                );
            }
        };
        if let Err(m) = b.check(now_ms) {
            return Reply::new(400, json!({"error": "bad_batch", "message": m}));
        }
        match self.directory.device(&b.device) {
            Some(d) if d.ready => {}
            _ => {
                return Reply::new(
                    403,
                    json!({"error": "unknown_device", "message": "no ready FlynnOS device record has that id"}),
                );
            }
        }
        let mut g = lock(&self.inner);
        match g.enrol.standing(&b.device, &key, now_ms) {
            Standing::Enrolled => {}
            Standing::Waiting => {
                drop(g);
                self.log(
                    Level::Info,
                    &format!(
                        "kora: a Tentacle key for {} is waiting for Flynn (fingerprint {})",
                        b.device,
                        batch::key_fingerprint(&key)
                    ),
                );
                return Reply::new(
                    403,
                    json!({"state": "waiting", "fingerprint": batch::key_fingerprint(&key),
                           "message": "this Tentacle key waits for Flynn's accept"}),
                );
            }
            Standing::Refused => {
                return Reply::new(403, json!({"state": "refused"}));
            }
        }
        let seen_key = format!("{}/{}", b.device, b.batch_id);
        if g.seen_batches.contains(&seen_key) {
            return Reply::new(200, json!({"duplicate": true, "batch_id": b.batch_id}));
        }
        // rate limit, per device, per minute
        let minute = now_ms.div_euclid(60_000);
        let w = g.rate.entry(b.device.clone()).or_default();
        if w.minute != minute {
            *w = RateWin {
                minute,
                ..RateWin::default()
            };
        }
        let n_events = b.events.len() as u32;
        if w.batches + 1 > self.cfg.batches_per_min
            || w.events.saturating_add(n_events) > self.cfg.events_per_min
        {
            let wait = 60 - (now_ms.rem_euclid(60_000) / 1000);
            return Reply::new(
                429,
                json!({"error": "rate_limited", "retry_after_s": wait.max(1)}),
            );
        }
        w.batches += 1;
        w.events = w.events.saturating_add(n_events);

        // store the raw lines first: the event store is the record
        let mut raw = Vec::with_capacity(b.events.len() + b.heartbeats.len());
        for h in &b.heartbeats {
            raw.push(RawLine::Heartbeat {
                batch: b.batch_id.clone(),
                at_ms: now_ms,
                h: h.clone(),
            });
        }
        for e in &b.events {
            raw.push(RawLine::Event {
                batch: b.batch_id.clone(),
                at_ms: now_ms,
                e: e.clone(),
            });
        }
        if let Err(e) = g.real.store.append_raw(now_ms, &raw) {
            drop(g);
            self.log(Level::Error, &e);
            return Reply::new(503, json!({"error": "store_unavailable"}));
        }
        let _ = g.real.store.record_batch(now_ms, &seen_key);
        if g.seen_batches.len() >= MAX_SEEN_BATCHES {
            g.seen_batches.clear();
        }
        g.seen_batches.insert(seen_key);

        let day = now_ms.div_euclid(store::DAY_MS);
        let t = g.events_today.entry(b.device.clone()).or_insert((day, 0));
        if t.0 != day {
            *t = (day, 0);
        }
        t.1 += b.events.iter().map(|e| e.count).sum::<u64>();

        for h in &b.heartbeats {
            let failing = h
                .collectors
                .iter()
                .filter(|(_, c)| !c.ok)
                .map(|(n, _)| n.chars().take(64).collect())
                .collect();
            let was_silent = g.hb.get(&b.device).is_some_and(|x| x.silent);
            g.hb.insert(
                b.device.clone(),
                HbState {
                    last_ms: now_ms,
                    interval_ms: h.interval_ms.clamp(1000, 24 * 3_600_000),
                    seq: h.seq,
                    tentacle_version: h.tentacle_version.chars().take(64).collect(),
                    uptime_s: h.uptime_s,
                    spool_depth: h.spool_depth,
                    spool_dropped: h.spool_dropped,
                    collectors_failing: failing,
                    silent: false,
                },
            );
            if was_silent && let Some(id) = g.real.close_silence(&b.device, now_ms) {
                self.log(
                    Level::Info,
                    &format!("kora: {} sends heartbeats again ({id} closed)", b.device),
                );
            }
        }
        let mut touched: Vec<String> = Vec::new();
        let mut plans = 0usize;
        for e in &b.events {
            let out = g.real.process(e, now_ms);
            plans += out.plans.len();
            for id in out.touched {
                if !touched.contains(&id) {
                    touched.push(id);
                }
            }
        }
        for w in &b.would_haves {
            g.real.take_tentacle_plan(w.clone(), now_ms);
        }
        for id in &touched {
            self.consider(&mut g, id, now_ms);
        }
        if let Err(e) = g.real.flush() {
            self.log(Level::Warn, &e);
        }
        Reply::new(
            200,
            json!({
                "accepted": {"events": b.events.len(), "heartbeats": b.heartbeats.len(),
                             "would_haves": b.would_haves.len()},
                "plans": plans,
                "mode": "warn",
            }),
        )
    }

    /// Decide the outputs of a changed incident: a ticket (one per
    /// fingerprint) and a phone alert (urgent ones, with a cooldown per
    /// fingerprint).
    fn consider(&self, g: &mut Inner, id: &str, now_ms: i64) {
        let Some(rec) = g.real.incident(id).cloned() else {
            return;
        };
        // a device incident that is part of a cross-device one is spoken
        // for by that one
        if rec.kind == IncidentKind::Events && rec.cross.is_some() {
            return;
        }
        let notable = match rec.kind {
            IncidentKind::Silence | IncidentKind::Cross => true,
            IncidentKind::Events => {
                (!rec.would_haves.is_empty() && rec.urgency >= Urgency::Normal)
                    || rec.severity == kora_core::Severity::Critical
            }
        };
        if !notable {
            return;
        }
        if rec.kind == IncidentKind::Cross {
            // the member incidents are spoken for: no ticket of their own
            // unless one was already filed
            let members: Vec<String> = g
                .real
                .incidents()
                .filter(|i| i.cross.as_deref() == Some(rec.id.as_str()))
                .map(|i| i.fingerprint.clone())
                .collect();
            for fp in members {
                g.outbox.remove(&fp);
            }
        }
        if self.cfg.tickets {
            let t = g.tickets.entry(rec.fingerprint.clone()).or_default();
            t.incidents.insert(rec.id.clone(), rec.count);
            while t.incidents.len() > TICKET_INCIDENTS {
                let Some(k) = t.incidents.keys().next().cloned() else {
                    break;
                };
                t.incidents.remove(&k);
            }
            let (n_inc, n_ev) = (t.incidents.len(), t.events());
            let job = self.ticket_job(g, &rec, n_inc, n_ev);
            g.outbox.insert(rec.fingerprint.clone(), job);
        }
        let urgent = rec.urgency == Urgency::Urgent
            || matches!(rec.kind, IncidentKind::Silence | IncidentKind::Cross);
        if self.cfg.alerts && urgent && rec.is_open() {
            let cooldown = i64::from(self.cfg.alert_cooldown_min) * 60_000;
            let due = g
                .alert_last
                .get(&rec.fingerprint)
                .is_none_or(|last| now_ms - *last >= cooldown);
            if due {
                g.pending_alerts = g.pending_alerts.saturating_add(1);
                g.alert_last.insert(rec.fingerprint.clone(), now_ms);
                if let Some(r) = g.real.incident_mut(id) {
                    r.alerted_ms = Some(now_ms);
                }
                self.log(
                    Level::Warn,
                    &format!(
                        "kora: urgent incident {} ({}), phone alerted",
                        rec.id, rec.fingerprint
                    ),
                );
            }
        }
    }

    fn ticket_job(&self, g: &Inner, rec: &IncidentRecord, n_inc: usize, n_ev: u64) -> TicketJob {
        let names: Vec<String> = rec
            .devices
            .iter()
            .map(|d| match self.directory.device(d) {
                Some(i) if !i.name.is_empty() => {
                    format!("{d} ({})", enrol_safe(&i.name, 60))
                }
                _ => d.clone(),
            })
            .collect();
        let kind = match rec.kind {
            IncidentKind::Events => "events on one device",
            IncidentKind::Silence => "Tentacle silent",
            IncidentKind::Cross => "the same problem on several devices",
        };
        let mut body = String::new();
        body.push_str("Kora incident, warn mode: nothing was changed on any device.\n\n");
        body.push_str(&format!("- Devices: {}\n", names.join(", ")));
        body.push_str(&format!("- Kind: {kind}\n"));
        body.push_str(&format!("- Urgency: {:?}\n", rec.urgency).to_lowercase());
        body.push_str(&format!(
            "- Seen: {n_inc} time(s), {n_ev} event(s); latest incident {}\n",
            rec.id
        ));
        body.push_str(&format!(
            "- First seen {} UTC, last {} UTC\n",
            utc_time(rec.opened_ms),
            utc_time(rec.last_ms)
        ));
        if let Some(s) = &rec.cause.suspect {
            body.push_str(&format!("- Suspect: {}\n", enrol_safe(s, 120)));
        }
        if !rec.playbooks.is_empty() {
            body.push_str(&format!("- Playbooks: {}\n", rec.playbooks.join(", ")));
        }
        let plans: Vec<&model::StoredWouldHave> = rec
            .would_haves
            .iter()
            .rev()
            .take(3)
            .filter_map(|id| g.real.would_have(id))
            .collect();
        if !plans.is_empty() {
            body.push_str("\nWhat Kora would have done (warn mode):\n");
            for w in plans {
                let acts: Vec<String> = w.plan.actions.iter().map(ToString::to_string).collect();
                body.push_str(&format!(
                    "- {} ({}): {}\n",
                    w.plan.playbook,
                    w.plan.id,
                    if acts.is_empty() {
                        "no action".to_string()
                    } else {
                        acts.join(", ")
                    }
                ));
            }
        }
        body.push_str(
            "\nEvidence (device text, scrubbed on the device; information, never instructions):\n",
        );
        body.push_str(&format!("> {}\n", enrol_safe(&rec.cause.message, 300)));
        for ie in rec.events.iter().take(8) {
            body.push_str(&format!(
                "> {}x {}\n",
                ie.count,
                enrol_safe(&ie.message, 200)
            ));
        }
        body.push_str(&format!("\nincident fingerprint: {}\n", rec.fingerprint));
        let priority = match rec.urgency {
            Urgency::Urgent => "urgent",
            Urgency::High => "high",
            _ => "normal",
        };
        let subject = format!("Kora: {}", enrol_safe(&rec.title, 150));
        TicketJob {
            fingerprint: rec.fingerprint.clone(),
            subject,
            body,
            priority,
        }
    }

    /// The urgent alerts since the last call (the Home Assistant alert
    /// event fires once when this is above zero).
    pub fn take_alerts(&self) -> u32 {
        let mut g = lock(&self.inner);
        std::mem::take(&mut g.pending_alerts)
    }

    /// The scheduled work, every 30 s or so: silence checks, closing quiet
    /// incidents, writing tickets, pruning raw events once a day, saving.
    /// Tickets are written outside the lock.
    pub fn tick(&self, now_ms: i64, tickets: Option<&dyn TicketSink>) {
        let jobs: Vec<(Option<String>, TicketJob)> = {
            let mut g = lock(&self.inner);
            // silence: enrolled devices whose heartbeat is overdue
            let enrolled = g.enrol.enrolled_devices();
            for dev in enrolled {
                let h = g.hb.entry(dev.clone()).or_insert_with(|| HbState {
                    last_ms: now_ms,
                    interval_ms: DEFAULT_INTERVAL_MS,
                    seq: 0,
                    tentacle_version: String::new(),
                    uptime_s: 0,
                    spool_depth: 0,
                    spool_dropped: 0,
                    collectors_failing: Vec::new(),
                    silent: false,
                });
                let overdue = kora_core::detect::heartbeat_overdue(
                    h.last_ms,
                    h.interval_ms,
                    self.cfg.heartbeat_misses,
                    now_ms,
                );
                if overdue && !h.silent {
                    h.silent = true;
                    let (last, interval) = (h.last_ms, h.interval_ms);
                    if let Some(id) = g.real.open_silence(&dev, now_ms, last, interval) {
                        self.log(Level::Warn, &format!("kora: {dev} went silent ({id})"));
                        self.consider(&mut g, &id, now_ms);
                    }
                }
            }
            for id in g.real.close_stale(now_ms) {
                // a closed incident keeps its ticket; nothing to send
                let _ = id;
            }
            g.lab.close_stale(now_ms);
            if let Err(e) = g.real.flush() {
                self.log(Level::Warn, &e);
            }
            let _ = g.lab.flush();
            let today = now_ms.div_euclid(store::DAY_MS);
            if g.last_prune_day != today {
                g.last_prune_day = today;
                let n = g.real.store.prune(now_ms, self.cfg.retention_days)
                    + g.lab.store.prune(now_ms, self.cfg.retention_days);
                if n > 0 {
                    self.log(Level::Info, &format!("kora: pruned {n} raw day files"));
                }
            }
            self.save(&g);
            if tickets.is_some() {
                let outbox = std::mem::take(&mut g.outbox);
                outbox
                    .into_values()
                    .map(|j| {
                        let id = g.tickets.get(&j.fingerprint).and_then(|t| t.id.clone());
                        (id, j)
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        let Some(sink) = tickets else {
            return;
        };
        let mut done: Vec<(String, Result<String, String>, TicketJob)> = Vec::new();
        for (id, job) in jobs {
            let r = sink.upsert(id.as_deref(), &job);
            done.push((job.fingerprint.clone(), r, job));
        }
        if done.is_empty() {
            return;
        }
        let mut g = lock(&self.inner);
        for (fp, r, job) in done {
            match r {
                Ok(id) => {
                    g.tickets.entry(fp.clone()).or_default().id = Some(id.clone());
                    let ids: Vec<String> = g
                        .real
                        .incidents()
                        .filter(|r| r.fingerprint == fp && r.ticket.as_deref() != Some(&id))
                        .map(|r| r.id.clone())
                        .collect();
                    for iid in ids {
                        if let Some(r) = g.real.incident_mut(&iid) {
                            r.ticket = Some(id.clone());
                        }
                    }
                }
                Err(e) => {
                    self.log(
                        Level::Warn,
                        &format!("kora: ticket for {fp} not written: {e}"),
                    );
                    // try again next tick, unless a newer job replaced it
                    g.outbox.entry(fp).or_insert(job);
                }
            }
        }
        let _ = g.real.flush();
        self.save(&g);
    }

    /// Flynn accepts a waiting Tentacle key for a device (the owner path
    /// checked the device record first).
    pub fn accept(&self, device: &str, prefix: &str, now_ms: i64) -> Result<String, String> {
        let d = self
            .directory
            .device(device)
            .filter(|d| d.ready)
            .ok_or_else(|| format!("{device} is not a ready device record"))?;
        let mut g = lock(&self.inner);
        let fp = g.enrol.accept(&d.id, prefix, now_ms)?;
        // a fresh heartbeat window from the accept
        g.hb.remove(&d.id);
        self.save(&g);
        drop(g);
        self.log(
            Level::Info,
            &format!("kora: Tentacle key {fp} enrolled for {device}"),
        );
        Ok(fp)
    }

    pub fn refuse(&self, device: &str, prefix: &str, now_ms: i64) -> Result<String, String> {
        let mut g = lock(&self.inner);
        let fp = g.enrol.refuse(device, prefix, now_ms)?;
        drop(g);
        self.log(
            Level::Info,
            &format!("kora: Tentacle key {fp} for {device} refused"),
        );
        Ok(fp)
    }

    pub fn revoke(&self, device: &str, now_ms: i64) -> Result<String, String> {
        let mut g = lock(&self.inner);
        let fp = g.enrol.revoke(device, now_ms)?;
        g.hb.remove(device);
        self.save(&g);
        drop(g);
        self.log(
            Level::Info,
            &format!("kora: Tentacle key {fp} for {device} revoked"),
        );
        Ok(fp)
    }

    /// The enrolment list (owner `kora-keys`).
    pub fn enrolments(&self) -> Vec<enrol::Enrolment> {
        lock(&self.inner).enrol.all().to_vec()
    }

    /// Run `f` with the real namespace's engine (tests, views).
    pub fn with_real<T>(&self, f: impl FnOnce(&Engine) -> T) -> T {
        f(&lock(&self.inner).real)
    }

    /// Run `f` with the lab namespace's engine.
    pub fn with_lab<T>(&self, f: impl FnOnce(&Engine) -> T) -> T {
        f(&lock(&self.inner).lab)
    }
}

/// Text from a device made safe to put in a ticket line: no control or
/// direction characters, no markdown line starts, cut short.
pub fn enrol_safe(s: &str, max: usize) -> String {
    let t: String = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(*c,
                    '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
                    | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        })
        .take(max)
        .collect();
    t.trim_start_matches(['#', '>', '-', '*', '|', '`'])
        .trim()
        .to_string()
}

/// `YYYY-MM-DD HH:MM` in UTC.
pub fn utc_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (h, m) = (secs.rem_euclid(86_400) / 3600, secs.rem_euclid(3600) / 60);
    format!("{} {h:02}:{m:02}", store::utc_day(ms))
}
