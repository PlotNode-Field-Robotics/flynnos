//! Kora on ARCADE (FT-793): the brain of the hydra, inside FlynnOS.
//!
//! A **Tentacle** on each device collects, scrubs and pushes signed batches.
//! Kora takes them here and does the thinking, in **warn mode only**: she
//! says exactly what she would have done and does nothing.
//!
//! * [`enrol`]: a Tentacle's Ed25519 key is tied to an existing FlynnOS
//!   device record. A new key waits; only Flynn's owner action enrols it.
//! * [`batch`]: the signed batch (`kora-batch/1`) and its checks.
//! * [`grants`]: watcher grants (FT-821): an enrolled key may report about
//!   named devices that can't run a Tentacle, once Flynn accepts its
//!   signed `kora-grant/1` request ([`Kora::grant_request`]).
//! * [`Kora::ingest`]: signature, shape (kora-core's `check()`), enrolment,
//!   idempotency by batch id, a per-device rate limit, then the pipeline.
//! * [`store`]: the event store, apart from the DISC ledger: raw events kept
//!   `retention_days`, incidents, would-haves and marks kept for good.
//! * [`engine`]: kora-core's planner (warn) and incident grouper with each
//!   device's dependency map, cross-device incidents ("router or DNS down")
//!   and silence incidents.
//! * Outputs: urgent alerts counted for the Home Assistant alert event,
//!   with a cooldown per incident fingerprint; one ticket per
//!   incident fingerprint through a [`TicketSink`]; JSON views for the Portal
//!   and the brief ([`views`]).
//! * [`score`]: the warn-mode scorecard (agreed, missed, wrong, noise) and
//!   its daily summary, feeding the two-week review (FT-789).
//! * [`lab`]: the Proving Ground pull: bundles replayed through the same
//!   pipeline in the `lab` namespace and scored against `truth.json`.
//! * [`phone`]: the notices to the phone, off unless `[kora] phone` is on.
//! * [`orders`]: Kora's key and the signed-order path (unused this round).
//!
//! Log text is data, never instructions: nothing a device sends can choose
//! an action (kora-core's planner only uses playbooks' fixed lists), and no
//! code path here runs anything on a device.

// One unsafe call only: `libc::geteuid` in `files::effective_uid` (the
// owner check on Kora's key and the lab token file; std has no binding).
#![deny(unsafe_code)]

mod arrival;
pub mod batch;
pub mod config;
pub mod digest;
pub mod engine;
pub mod enrol;
pub mod explain;
pub mod files;
pub mod grants;
pub mod http;
pub mod jobs;
pub mod lab;
pub mod listing;
pub mod model;
pub mod orders;
pub mod phone;
pub mod plan_text;
#[cfg(test)]
mod revival_tests;
pub mod score;
mod seen;
pub mod store;
pub mod views;
pub mod windows;

use std::collections::{BTreeMap, BTreeSet};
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

/// The home zone's offset from UTC in seconds at an instant (unix ms).
pub type OffsetFn = Arc<dyn Fn(i64) -> i32 + Send + Sync>;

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

    /// Every device record in the household, retired ones too (their names
    /// are as private as the rest). The hosted explain line needs it so a
    /// log line naming any device is masked; the default is an error, and
    /// the explain pass then sends nothing (fail closed).
    fn all(&self) -> Result<Vec<DeviceInfo>, String> {
        Err("the device list is not available".into())
    }
}

/// One ticket to write or update: one per incident fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketJob {
    pub fingerprint: String,
    pub subject: String,
    pub body: String,
    /// `normal`, `high` or `urgent`.
    pub priority: &'static str,
    /// Said on a ticket that exists, beside the update.
    pub comment: Option<String>,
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
    /// Items it has parked because Kora refused them.
    #[serde(default)]
    pub parked: u64,
    /// Shapes it is holding back.
    #[serde(default)]
    pub held: u64,
    /// Collectors that report not ok.
    #[serde(default)]
    pub collectors_failing: Vec<String>,
    #[serde(default)]
    pub silent: bool,
    /// When the last heartbeat really came. A restart of Kora moves
    /// `last_ms` forward by the time she was away, and never this. `None`:
    /// no heartbeat yet, or a state file from before it was kept.
    #[serde(default)]
    pub heard_ms: Option<i64>,
}

impl HbState {
    /// Is it less than one window's longest length since this device was
    /// really heard? Only then may planned work hold its silence back.
    fn within_one_window(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.heard_ms.unwrap_or(self.last_ms))
            < kora_core::planned::MAX_WINDOW_MS
    }
}

/// One ticket per incident fingerprint.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// When an incident of this fingerprint last changed (0: before this
    /// was kept). Kept for pruning: a fingerprint whose incidents closed
    /// more than [`OUTPUT_KEEP_DAYS`] ago is forgotten.
    #[serde(default)]
    pub last_ms: i64,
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
    #[serde(default)]
    rate: BTreeMap<String, RateWin>,
    #[serde(default)]
    ticket_hour: TicketHour,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollup_id: Option<String>,
    #[serde(default)]
    raw_dropped: DayCount,
    #[serde(default)]
    raw_cap_day: Option<i64>,
    /// The last time a tick ran: how long Kora was down is measured from it.
    #[serde(default)]
    alive_ms: Option<i64>,
}

/// The first Tentacle that keeps its spool on a 409 `clock_skew` and stamps
/// `sent_ms` at every send.
const FIRST_CLOCK_SKEW_TENTACLE: (u32, u32, u32) = (0, 3, 43);

/// Is `User-Agent: tentacle/x.y.z` (a dev build's suffix is ignored) at
/// least that version?
fn understands_clock_skew(user_agent: Option<&str>) -> bool {
    let version = || {
        let v = user_agent?.strip_prefix("tentacle/")?;
        let mut parts = v.split(['-', '+']).next()?.split('.');
        let mut n = || parts.next()?.parse::<u32>().ok();
        let version = (n()?, n()?, n()?);
        parts.next().is_none().then_some(version)
    };
    version().is_some_and(|v| v >= FIRST_CLOCK_SKEW_TENTACLE)
}

/// One device's rate window. Kept across a restart, so a device that was
/// rate-limited before it starts limited.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
struct RateWin {
    minute: i64,
    batches: u32,
    events: u32,
    /// Answered 429 in this window.
    #[serde(default)]
    limited: bool,
}

/// New tickets this hour, and the incident kinds rolled up past the cap.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct TicketHour {
    /// Hours since 1970 (UTC).
    hour: i64,
    created: u32,
    /// Fingerprint to ticket subject, for the rollup ticket (at most
    /// [`ROLLUP_LISTED`]).
    rolled: BTreeMap<String, String>,
    /// Rolled up past the listed ones.
    #[serde(default)]
    extra: u64,
}

impl TicketHour {
    fn rolled_total(&self) -> u64 {
        (self.rolled.len() as u64).saturating_add(self.extra)
    }
}

/// A count for one UTC day.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayCount {
    pub day: i64,
    pub n: u64,
}

struct Inner {
    enrol: Enrolments,
    grants: grants::Grants,
    /// Per watcher, when its grant requests of the last 60 seconds were
    /// taken (at most [`grants::REQUESTS_PER_MIN`]). Memory only.
    grant_rate: BTreeMap<String, Vec<i64>>,
    real: Engine,
    lab: Engine,
    hb: BTreeMap<String, HbState>,
    seen_batches: seen::SeenBatches,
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
    ticket_hour: TicketHour,
    rollup_id: Option<String>,
    /// The rollup ticket needs writing (its count changed, or a write failed).
    rollup_dirty: bool,
    /// Raw events dropped today over the daily cap.
    raw_dropped: DayCount,
    /// The day the over-cap incident was last raised.
    raw_cap_day: Option<i64>,
    /// Ticket writes that failed, per fingerprint: (failures in a row, not
    /// before this time). Memory only (FT-991).
    ticket_retry: BTreeMap<String, (u32, i64)>,
    /// The time of the last tick (saved, so a restart knows how long Kora
    /// was away).
    alive_ms: i64,
}

/// Kora.
pub struct Kora {
    pub cfg: KoraConfig,
    dir: PathBuf,
    key: orders::KoraKey,
    inner: Mutex<Inner>,
    log: Log,
    day: DayFn,
    /// The home zone's offset from UTC; UTC until [`Kora::set_home_offset`].
    home_offset: std::sync::OnceLock<OffsetFn>,
    directory: Arc<dyn DeviceDirectory>,
    /// Lab chunks replayed (each under one hold of the lock), for tests and
    /// the health view.
    lab_chunks: std::sync::atomic::AtomicU64,
    /// Act mode: only then may Kora open tickets. Off (warn mode) by
    /// default and not settable from the config file: in warn mode she only
    /// records an `open_ticket` would-have (Flynn, 12-17).
    act_mode: std::sync::atomic::AtomicBool,
    /// The hosted explain line's cache and call counter (FT-1144).
    explain: explain::store::Store,
    /// The secret behind the tag of a name Kora cleans itself (FT-1378).
    name_key: Vec<u8>,
    /// The last unit lists judged per device (FT-1378). Memory only.
    name_lists: arrival::ListCache,
    /// Batches scrubbed on arrival, for tests.
    arrival_scrubs: std::sync::atomic::AtomicU64,
    /// Scoring plans an agent made over the MCP, waiting to be applied
    /// (FT-1363).
    score_plans: Mutex<score::Book>,
    /// Why the applied scoring keys could not be read at this start.
    score_keys_error: Option<(String, bool)>,
    /// Devices the config names that there is no record of.
    config_errors: Vec<String>,
    /// Why the ingest listener is not listening (FT-1471).
    ingest_off: Mutex<Option<String>>,
    /// What the phone has been told ([`phone`]).
    phone: Mutex<phone::State>,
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
/// Milliseconds in an hour.
const HOUR_MS: i64 = 3_600_000;
/// The fingerprint the rollup ticket is kept under.
pub const ROLLUP_FINGERPRINT: &str = "kora:rollup";
/// The first wait after a refused ticket write; it doubles on each failure
/// in a row, up to [`TICKET_RETRY_MAX_MS`] (FT-991).
pub const TICKET_RETRY_MS: i64 = 60_000;
/// The longest wait between two tries of one ticket write.
pub const TICKET_RETRY_MAX_MS: i64 = 6 * HOUR_MS;
/// Incident kinds listed by name on the rollup ticket; more are counted.
pub const ROLLUP_LISTED: usize = 200;
/// Days the alert times and ticket links of a fingerprint are kept after
/// its last incident closed.
pub const OUTPUT_KEEP_DAYS: i64 = 30;
/// What Kora's own over-the-cap incident is called (`kora:raw_cap`).
pub const RAW_CAP_WHAT: &str = "raw_cap";

/// The one answer to a signed post Kora will not take: an unknown device,
/// a waiting, refused or replaced key, a key for another device, and
/// (before the key is known to be enrolled) a bad shape all look the same,
/// so a stranger learns nothing about which device ids or keys exist.
pub fn forbidden() -> Reply {
    Reply::new(403, json!({"error": "forbidden"}))
}

impl Inner {
    /// The grant a batch from `key` for `device` may use: the device's
    /// active grant, only when it was made with this very key, and without
    /// any subject that has since enrolled a key of its own.
    fn effective_grant(&self, device: &str, key: &[u8; 32]) -> Option<kora_core::Grant> {
        let rec = self.grants.active(device)?;
        if rec.key != batch::hex(key) || !self.enrol.is_enrolled(device, key) {
            return None;
        }
        let mut g = rec.grant.clone();
        g.subjects.retain(|s| self.enrol.enrolled_key(s).is_none());
        Some(g)
    }

    /// The watcher of a device that has no key of its own, if any.
    fn watched_by(&self, device: &str) -> Option<&str> {
        if self.enrol.enrolled_key(device).is_some() {
            return None;
        }
        self.grants.watcher_of(device)
    }
}

/// How old a heartbeat may be when sent for its state report to judge
/// anything: one that waited says what was, not what is.
const LIVE_REPORT_MS: std::ops::RangeInclusive<i64> = -5_000..=90_000;

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Load `<maps_dir>/<DV-n>.toml` for every file there.
pub fn load_maps(dir: &Path, log: &Log) -> BTreeMap<String, DependencyMap> {
    read_maps(dir, log).0
}

/// [`load_maps`], and the devices whose map file is there but was not loaded;
/// `None` when the folder cannot be read at all.
fn read_maps(dir: &Path, log: &Log) -> (BTreeMap<String, DependencyMap>, Option<BTreeSet<String>>) {
    let mut out = BTreeMap::new();
    let mut kept = BTreeSet::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        log(Level::Warn, "kora: the maps folder cannot be read");
        return (out, None);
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
            Some(Err(e)) => {
                kept.insert(dev.to_string());
                log(
                    Level::Warn,
                    &format!("kora: dependency map {name} refused: {e}"),
                );
            }
            None => {
                kept.insert(dev.to_string());
                log(
                    Level::Warn,
                    &format!("kora: dependency map {name} cannot be read"),
                );
            }
        }
    }
    (out, Some(kept))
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
        // FT-1367: where the fleet updater registers planned work
        windows::ensure(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        jobs::ensure(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let key = orders::KoraKey::load_or_create(dir)?;
        let enrol = Enrolments::load(dir)?;
        let mut grants = grants::Grants::load(dir)?;
        // FT-831: an ending that never reached the disk is made again here
        match grants.end_stale(|w, k| enrol.enrolled_since(w, k), now_ms) {
            Ok(0) => {}
            Ok(n) => log(
                Level::Info,
                &format!("kora: {n} watcher grant(s) of an earlier key ended on load"),
            ),
            Err(e) => log(
                Level::Error,
                &format!("kora: watcher grants of an earlier key not marked ended: {e}"),
            ),
        }
        let window_ms = i64::from(cfg.incident_window_min).saturating_mul(60_000);
        let raw_cap = u64::from(cfg.raw_mb_per_day) << 20;
        let cross = cfg.cross_min_devices as usize;
        let planner = || Planner::starter().map_err(|e| format!("kora playbooks: {e}"));
        let real_store = Store::open(&dir.join(REAL))?.with_raw_cap(raw_cap);
        let lab_store = Store::open(&dir.join(LAB))?.with_raw_cap(raw_cap);
        let seen_batches = seen::SeenBatches::new(
            real_store.load_batch_ids(now_ms, BATCH_ID_DAYS),
            MAX_SEEN_BATCHES,
        );
        let mut real = Engine::open(
            EngineCfg {
                ns: REAL,
                window_ms,
                cross_min_devices: cross,
            },
            real_store,
            planner()?,
        );
        let (maps, kept) = cfg.maps_dir.as_deref().map_or_else(
            || (BTreeMap::new(), Some(BTreeSet::new())),
            |m| read_maps(m, &log),
        );
        for (dev, map) in maps {
            real.set_map(&dev, map);
        }
        // FT-1374: what a map no longer expects is over
        if let Some(kept) = kept {
            real.close_dropped_expected(&kept, now_ms);
            if let Err(e) = real.flush() {
                log(Level::Warn, &format!("kora: {e}"));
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
        let mut config_errors = Vec::new();
        for id in cfg
            .off_on_purpose
            .iter()
            .chain(cfg.accepted_settings.keys())
        {
            if directory.device(id).is_none() {
                let e = format!(
                    "[kora] off_on_purpose or accepted_settings names {id}: unknown device, no such device record"
                );
                log(Level::Error, &e);
                config_errors.push(e);
            }
        }
        real.apply_settings(&cfg.off_on_purpose, &cfg.accepted_settings, now_ms);
        real.note_start(now_ms);
        let saved: Saved = files::read_capped(&dir.join("kora.json"), 64 << 20)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut hb = saved.hb;
        // Kora's own downtime is not a device's silence: each device's last
        // heartbeat moves forward by the time Kora was away, and no more. A
        // restart never resets it, so restarts one after another cannot hold
        // a real alarm back (FT-1364). A sleepy device keeps its real last-seen
        // time: its days-long clock is not touched by a restart of ARCADE.
        let downtime = saved
            .alive_ms
            .map_or(0, |a| now_ms.saturating_sub(a).max(0));
        for (d, h) in hb.iter_mut() {
            if cfg.off_on_purpose.contains(d) {
                h.silent = false;
            } else if !cfg.sleepy_devices.contains(d) {
                h.last_ms = h.last_ms.saturating_add(downtime).min(now_ms);
            }
        }
        let lab_results = lab::load_results(&dir.join(LAB));
        // a device rate-limited just before the restart starts limited for
        // the rest of this minute; any other window of this minute carries on
        let now_min = now_ms.div_euclid(60_000);
        let rate: BTreeMap<String, RateWin> = saved
            .rate
            .into_iter()
            .filter_map(|(d, w)| {
                if w.limited && w.minute >= now_min.saturating_sub(1) {
                    Some((
                        d,
                        RateWin {
                            minute: now_min,
                            batches: cfg.batches_per_min,
                            events: cfg.events_per_min,
                            limited: true,
                        },
                    ))
                } else {
                    (w.minute == now_min).then_some((d, w))
                }
            })
            .collect();
        for w in real.open_warnings.iter().chain(lab.open_warnings.iter()) {
            log(Level::Warn, w);
        }
        let (phone_state, unread) = phone::State::load(dir);
        if let Some(e) = unread {
            log(
                Level::Warn,
                &format!("kora: phone state unreadable, started empty: {e}"),
            );
        }
        let (score_plans, warning) = score::Book::load(dir);
        if let Some((w, _)) = &warning {
            log(Level::Warn, w);
        }
        let name_key = key.name_secret();
        let kora = Kora {
            cfg,
            dir: dir.to_path_buf(),
            key,
            log,
            day,
            home_offset: std::sync::OnceLock::new(),
            directory,
            inner: Mutex::new(Inner {
                enrol,
                grants,
                grant_rate: BTreeMap::new(),
                real,
                lab,
                hb,
                seen_batches,
                rate,
                pending_alerts: 0,
                alert_last: saved.alert_last,
                tickets: saved.tickets,
                outbox: BTreeMap::new(),
                last_prune_day: i64::MIN,
                lab_seen: saved.lab_seen,
                lab_results,
                events_today: BTreeMap::new(),
                ticket_hour: saved.ticket_hour,
                rollup_id: saved.rollup_id,
                rollup_dirty: false,
                raw_dropped: saved.raw_dropped,
                raw_cap_day: saved.raw_cap_day,
                ticket_retry: BTreeMap::new(),
                alive_ms: now_ms,
            }),
            lab_chunks: std::sync::atomic::AtomicU64::new(0),
            act_mode: std::sync::atomic::AtomicBool::new(false),
            explain: explain::store::Store::open(dir),
            name_key,
            name_lists: arrival::ListCache::default(),
            arrival_scrubs: std::sync::atomic::AtomicU64::new(0),
            config_errors,
            ingest_off: Mutex::new(None),
            phone: Mutex::new(phone_state),
            score_plans: Mutex::new(score_plans),
            score_keys_error: warning,
        };
        Ok(kora)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The daemon says whether the ingest listener is up: `None` is on, else
    /// why not. The health view shows it.
    pub fn set_ingest(&self, off: Option<String>) {
        *self.ingest_off.lock().unwrap_or_else(|e| e.into_inner()) = off;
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
            rate: g.rate.clone(),
            ticket_hour: g.ticket_hour.clone(),
            rollup_id: g.rollup_id.clone(),
            raw_dropped: g.raw_dropped,
            raw_cap_day: g.raw_cap_day,
            alive_ms: Some(g.alive_ms),
        };
        if let Ok(bytes) = serde_json::to_vec(&saved)
            && let Err(e) = files::write_atomic(&self.dir.join("kora.json"), &bytes)
        {
            self.log(Level::Warn, &format!("kora: state not saved: {e}"));
        }
    }

    /// A batch from an enrolled key that Kora will not take still counts in
    /// the device's rate window, so a refused sender cannot loop past the
    /// limit (FT-1570): over it, `429` instead of `reply`.
    fn refused(&self, g: &mut Inner, device: &str, now_ms: i64, reply: Reply) -> Reply {
        let minute = now_ms.div_euclid(60_000);
        let w = g.rate.entry(device.to_string()).or_default();
        if w.minute != minute {
            *w = RateWin {
                minute,
                ..RateWin::default()
            };
        }
        if w.batches < self.cfg.batches_per_min {
            w.batches = w.batches.saturating_add(1);
            return reply;
        }
        if !w.limited {
            w.limited = true;
            self.save(g);
        }
        let wait = 60 - (now_ms.rem_euclid(60_000) / 1000);
        Reply::new(
            429,
            json!({"error": "rate_limited", "retry_after_s": wait.max(1)}),
        )
    }

    /// One signed batch from a Tentacle (`POST /kora/v1/ingest`). `key_hex`
    /// and `sig_hex` are the `Kora-Key` and `Kora-Signature` headers.
    ///
    /// A post without a valid signature gets a bare 404, so a stranger
    /// learns nothing. A signed post that Kora will not take gets the one
    /// generic 403 ([`forbidden`]) whatever the reason: unknown or not
    /// ready device, a waiting, refused or replaced key, a key enrolled for
    /// another device, or a bad shape from a key not enrolled. A new key is
    /// recorded as waiting (within the waiting path's limits, see
    /// [`enrol::Enrolments::standing`]). Only an enrolled key hears 400 for
    /// a bad shape, or for a `sent_ms` too far from Kora's clock. Both count
    /// in the device's rate window.
    pub fn ingest(&self, key_hex: &str, sig_hex: &str, body: &[u8], now_ms: i64) -> Reply {
        self.ingest_from(key_hex, sig_hex, body, now_ms, None)
    }

    /// Batches scrubbed on arrival since Kora opened: a sender that is not
    /// taken costs none. For tests.
    #[doc(hidden)]
    pub fn arrival_scrubs(&self) -> u64 {
        self.arrival_scrubs
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// [`Kora::ingest`] with the request's `User-Agent`. It is not signed,
    /// so it chooses one thing only: the reply code for a wrong clock. A
    /// Tentacle that understands it hears 409 `clock_skew`; any other (or
    /// an unreadable one) hears the 400 it always did, or it would resend
    /// its stale batch for ever (FT-1570).
    pub fn ingest_from(
        &self,
        key_hex: &str,
        sig_hex: &str,
        body: &[u8],
        now_ms: i64,
        user_agent: Option<&str>,
    ) -> Reply {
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
        let mut b: batch::Batch = match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(_) => {
                let mut g = lock(&self.inner);
                let Some(device) = g.enrol.device_of_key(&key) else {
                    return forbidden();
                };
                let reply = Reply::new(
                    400,
                    json!({"error": "bad_batch", "message": "the body is not a kora-batch/1 document"}),
                );
                return self.refused(&mut g, &device, now_ms, reply);
            }
        };
        // before the shape check: a wrong clock is told apart from bad data
        if b.sent_ms.abs_diff(now_ms) > batch::MAX_SKEW_MS.unsigned_abs() {
            let mut g = lock(&self.inner);
            if !g.enrol.is_enrolled(&b.device, &key) {
                return forbidden();
            }
            let message = "sent_ms is too far from Kora's clock";
            let stamps = understands_clock_skew(user_agent);
            let reply = if stamps {
                Reply::new(
                    409,
                    json!({"error": "clock_skew", "message": message, "kora_ms": now_ms}),
                )
            } else {
                Reply::new(400, json!({"error": "bad_batch", "message": message}))
            };
            let reply = self.refused(&mut g, &b.device, now_ms, reply);
            // it stamps the send time anew each time: a reading, unless the
            // device is over its rate, and at most one a minute
            if stamps
                && reply.status != 429
                && let Some(raised) = g.real.note_refused_clock(&b.device, b.sent_ms, now_ms)
            {
                for id in raised {
                    self.consider(&mut g, &id, now_ms);
                }
                if let Err(e) = g.real.flush() {
                    self.log(Level::Warn, &e);
                }
            }
            return reply;
        }
        // the subjects come from the stored, accepted grant only
        let grant = lock(&self.inner).effective_grant(&b.device, &key);
        if let Err(m) = b.check_with(now_ms, grant.as_ref()) {
            let mut g = lock(&self.inner);
            if g.enrol.is_enrolled(&b.device, &key) {
                let reply = Reply::new(400, json!({"error": "bad_batch", "message": m}));
                return self.refused(&mut g, &b.device, now_ms, reply);
            }
            return forbidden();
        }
        if !self.directory.device(&b.device).is_some_and(|d| d.ready) {
            return forbidden();
        }
        // FT-1367: check answers are a device's own word about itself. An
        // event a watcher sends about another device never carries them.
        let own = b.device.clone();
        for e in b.events.iter_mut().filter(|e| e.device != own) {
            e.fields.remove(kora_core::reality::FIELD_CHECKS);
            e.fields.remove(kora_core::planned::FIELD_PLANNED);
            e.fields.remove(kora_core::planned::FIELD_AFTER_WINDOW);
        }
        let mut g = lock(&self.inner);
        let seen = g.enrol.standing(&b.device, &key, now_ms);
        match seen.standing {
            Standing::Enrolled => {}
            Standing::Waiting => {
                drop(g);
                if seen.noteworthy {
                    self.log(
                        Level::Info,
                        &format!(
                            "kora: a Tentacle key for {} is waiting for Flynn (fingerprint {})",
                            b.device,
                            batch::key_fingerprint(&key)
                        ),
                    );
                }
                return forbidden();
            }
            Standing::Refused => return forbidden(),
        }
        // the grant may have changed since the first check (an owner
        // revoke in between): check again under this lock
        let grant_now = g.effective_grant(&b.device, &key);
        if grant_now != grant
            && let Err(m) = b.check_with(now_ms, grant_now.as_ref())
        {
            let reply = Reply::new(400, json!({"error": "bad_batch", "message": m}));
            return self.refused(&mut g, &b.device, now_ms, reply);
        }
        // more about one watched device than its cap in one batch can
        // never be taken: refused for good, not "try later"
        let mut per_subject: BTreeMap<String, u32> = BTreeMap::new();
        for e in b.events.iter().filter(|e| e.device != b.device) {
            let n = per_subject.entry(e.device.clone()).or_default();
            *n = n.saturating_add(1);
        }
        if per_subject
            .values()
            .any(|n| *n > grants::SUBJECT_EVENTS_PER_MIN)
        {
            let reply = Reply::new(
                400,
                json!({"error": "bad_batch", "message": format!(
                    "more than {} events about one watched device in one batch: split it",
                    grants::SUBJECT_EVENTS_PER_MIN
                )}),
            );
            return self.refused(&mut g, &b.device, now_ms, reply);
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
        let n_events = u32::try_from(b.events.len()).unwrap_or(u32::MAX);
        if w.batches.saturating_add(1) > self.cfg.batches_per_min
            || w.events.saturating_add(n_events) > self.cfg.events_per_min
        {
            let wait = 60 - (now_ms.rem_euclid(60_000) / 1000);
            if !w.limited {
                // kept across a restart: saved once per window, when it starts
                w.limited = true;
                self.save(&g);
            }
            return Reply::new(
                429,
                json!({"error": "rate_limited", "retry_after_s": wait.max(1)}),
            );
        }
        w.batches = w.batches.saturating_add(1);
        w.events = w.events.saturating_add(n_events);
        // each watched device has its own cap, so a buggy watcher can't
        // flood one subject (the batch is still counted to the watcher)
        let over = per_subject.iter().any(|(d, n)| {
            g.rate
                .get(d)
                .filter(|w| w.minute == minute)
                .map_or(0, |w| w.events)
                .saturating_add(*n)
                > grants::SUBJECT_EVENTS_PER_MIN
        });
        if over {
            // undo the watcher's count: nothing of this batch is taken
            if let Some(w) = g.rate.get_mut(&b.device) {
                w.batches = w.batches.saturating_sub(1);
                w.events = w.events.saturating_sub(n_events);
            }
            let wait = 60 - (now_ms.rem_euclid(60_000) / 1000);
            return Reply::new(
                429,
                json!({"error": "rate_limited", "retry_after_s": wait.max(1)}),
            );
        }
        for (d, n) in &per_subject {
            let w = g.rate.entry(d.clone()).or_default();
            if w.minute != minute {
                *w = RateWin {
                    minute,
                    ..RateWin::default()
                };
            }
            w.events = w.events.saturating_add(*n);
        }

        // FT-1378: scrubbed again before it is stored or judged. A full batch
        // is seconds of work: it is done with the lock let go, and only for a
        // batch that is to be taken (its rate is counted above).
        drop(g);
        self.arrival_scrubs
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let arrival = arrival::Arrival::new(&self.name_key, &self.name_lists);
        arrival.fields(&b.events, &b.would_haves);
        for e in &mut b.events {
            arrival.event(e);
        }
        for w in &mut b.would_haves {
            arrival.would_have(w);
        }
        let device = b.device.clone();
        let lists: Vec<arrival::Lists> = b
            .heartbeats
            .iter_mut()
            .map(|h| arrival.heartbeat(&device, h))
            .collect();
        if let Some(what) = arrival.ran_out() {
            self.log(
                Level::Warn,
                &format!("kora: a batch from {device} had too many names: {what} past the share were hidden or dropped unread"),
            );
        }
        let mut g = lock(&self.inner);
        // what may have changed meanwhile: the key revoked, its grant, or
        // the same batch taken by another request
        if !g.enrol.is_enrolled(&b.device, &key) {
            return forbidden();
        }
        let grant_after = g.effective_grant(&b.device, &key);
        if grant_after != grant_now
            && let Err(m) = b.check_with(now_ms, grant_after.as_ref())
        {
            let reply = Reply::new(400, json!({"error": "bad_batch", "message": m}));
            return self.refused(&mut g, &b.device, now_ms, reply);
        }
        if g.seen_batches.contains(&seen_key) {
            // counted when the first of the two was taken
            let mine = per_subject.iter().map(|(d, n)| (d.as_str(), 0, *n));
            for (d, batches, events) in
                mine.chain(std::iter::once((b.device.as_str(), 1, n_events)))
            {
                if let Some(w) = g.rate.get_mut(d).filter(|w| w.minute == minute) {
                    w.batches = w.batches.saturating_sub(batches);
                    w.events = w.events.saturating_sub(events);
                }
            }
            return Reply::new(200, json!({"duplicate": true, "batch_id": b.batch_id}));
        }

        // store the raw lines first: the event store is the record
        let mut raw = Vec::with_capacity(b.events.len() + b.heartbeats.len());
        for (h, renamed) in b.heartbeats.iter().zip(&lists) {
            // the state report is judged, not kept: it is big and says the
            // same thing over and over
            let mut h = h.clone();
            h.state = None;
            if let Some(names) = h.units.as_mut().and_then(|u| u.names.as_mut()) {
                let by: BTreeMap<&String, &String> =
                    renamed.units.iter().map(|(old, new)| (old, new)).collect();
                for n in names {
                    if let Some(new) = by.get(n) {
                        n.clone_from(new);
                    }
                }
            }
            raw.push(RawLine::Heartbeat {
                batch: b.batch_id.clone(),
                at_ms: now_ms,
                h,
            });
        }
        for e in &b.events {
            raw.push(RawLine::Event {
                batch: b.batch_id.clone(),
                at_ms: now_ms,
                e: e.clone(),
                via: (e.device != b.device).then(|| b.device.clone()),
            });
        }
        let raw_dropped = match g.real.store.append_raw(now_ms, &raw) {
            Ok(store::Appended::Written) => 0,
            Ok(store::Appended::OverCap(n)) => {
                self.raw_over_cap(&mut g, n, now_ms);
                n
            }
            Err(e) => {
                drop(g);
                self.log(Level::Error, &e);
                return Reply::new(503, json!({"error": "store_unavailable"}));
            }
        };
        let day = now_ms.div_euclid(store::DAY_MS);
        for e in &b.events {
            let t = g.events_today.entry(e.device.clone()).or_insert((day, 0));
            if t.0 != day {
                *t = (day, 0);
            }
            t.1 = t.1.saturating_add(e.count);
        }

        g.real.set_tickets_live(self.act_mode());
        // said once Kora's lock is let go: logging scrubs too
        let mut notes: Vec<(Level, String)> = Vec::new();
        for (h, renamed) in b.heartbeats.iter().zip(&lists) {
            g.real.note_boot(&b.device, h.uptime_s, h.seq, now_ms);
            let failing = h
                .collectors
                .iter()
                .filter(|(_, c)| !c.ok)
                .map(|(n, _)| n.chars().take(64).collect())
                .collect();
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
                    parked: h.parked,
                    held: h.held,
                    collectors_failing: failing,
                    silent: false,
                    heard_ms: Some(now_ms),
                },
            );
            // the unit list the device told her, or none: then what she
            // held is forgotten (FT-1367)
            match &h.units {
                Some(u) => g.real.take_unit_report(&b.device, u, now_ms),
                None => g.real.forget_device_units(&b.device),
            }
            g.real.rename_units(&b.device, &renamed.units, &[]);
            g.real.device_reported(&b.device, h.held, now_ms);
            // closed whether or not `silent` was remembered: accept and
            // revoke drop the heartbeat state, and a restore may predate the
            // flag, yet the incident stays open on disk (FT-1422)
            if let Some(id) = g.real.close_silence(&b.device, now_ms) {
                notes.push((
                    Level::Info,
                    format!("kora: {} sends heartbeats again ({id} closed)", b.device),
                ));
            }
        }
        let mut touched: Vec<String> = Vec::new();
        let mut plans = 0usize;
        // a posture sample after the lines of its batch: a line's own plan
        // pairs with the agent's copy, the sample raises what was folded away
        let mut events: Vec<&kora_core::Event> = b.events.iter().collect();
        events.sort_by_key(|e| e.field("sample") == Some("posture"));
        // FT-1403: the jobs of the device tool, read now so that a job that
        // just started is said on what its own lines make
        if !events.is_empty() || !b.would_haves.is_empty() {
            g.real.set_job_notes(jobs::read_all(&self.dir, now_ms));
        }
        // FT-1785: what came late is told from what a clock set back stamps
        g.real.set_sent(Some(b.sent_ms));
        for e in events {
            // a watcher saying that a device marked off on purpose cannot be
            // reached is not news: stored raw, goes no further. What else it
            // says about the device counts.
            if e.device != b.device
                && self.cfg.off_on_purpose.contains(&e.device)
                && says_unreachable(e)
            {
                continue;
            }
            let out = g.real.process(e, now_ms);
            plans += out.plans.len();
            for id in out.touched {
                if !touched.contains(&id) {
                    touched.push(id);
                }
            }
        }
        g.real.set_sent(None);
        let late = g.real.take_late_notes();
        notes.extend(late.into_iter().map(|line| (Level::Info, line)));
        for w in &b.would_haves {
            g.real.take_tentacle_plan(w.clone(), now_ms);
        }
        // FT-1374: after the lines, so that a unit's own row of this batch
        // is there to speak for its outage
        for (h, renamed) in b.heartbeats.iter().zip(&lists) {
            let Some(report) = &h.state else { continue };
            let live = LIVE_REPORT_MS.contains(&b.sent_ms.saturating_sub(h.time_ms));
            if live {
                g.real.set_windows(windows::read_all(&self.dir, now_ms));
            }
            let taken = g.real.take_state_report(
                &b.device,
                report,
                h.uptime_s,
                h.interval_ms.clamp(1000, 24 * 3_600_000),
                live,
                now_ms,
            );
            g.real.rename_units(&b.device, &[], &renamed.installed);
            notes.extend(taken.notes.into_iter().map(|line| (Level::Info, line)));
            touched.extend(taken.touched);
        }
        // after the lines: what chrony said in this batch counts
        let clocks = g
            .real
            .note_clock(&b.device, b.sent_ms, &b.heartbeats, &b.events, now_ms);
        touched.extend(clocks);
        for id in &touched {
            self.consider(&mut g, id, now_ms);
        }
        // the id is written down only after what the batch did is: a restart
        // in between (or a failed write) takes the batch again, and its
        // events are not lost (FT-1569)
        match g.real.flush() {
            Ok(()) => {
                let _ = g.real.store.record_batch(now_ms, &seen_key);
            }
            Err(e) => notes.push((Level::Warn, e)),
        }
        g.seen_batches
            .insert(day, day - (BATCH_ID_DAYS - 1), seen_key);
        drop(g);
        for (level, line) in notes {
            self.log(level, &line);
        }
        Reply::new(
            200,
            json!({
                "accepted": {"events": b.events.len(), "heartbeats": b.heartbeats.len(),
                             "would_haves": b.would_haves.len()},
                "plans": plans,
                "raw_dropped": raw_dropped,
                "mode": "warn",
            }),
        )
    }

    /// The raw day file is at its cap: count the drop, and once a day open
    /// Kora's own incident about it (a ticket, no phone alert).
    fn raw_over_cap(&self, g: &mut Inner, lines: usize, now_ms: i64) {
        let day = now_ms.div_euclid(store::DAY_MS);
        if g.raw_dropped.day != day {
            g.raw_dropped = DayCount { day, n: 0 };
        }
        g.raw_dropped.n = g.raw_dropped.n.saturating_add(lines as u64);
        if g.raw_cap_day == Some(day) {
            return;
        }
        g.raw_cap_day = Some(day);
        let title = format!(
            "raw event store over its daily cap ({} MiB): events dropped today",
            self.cfg.raw_mb_per_day
        );
        self.log(
            Level::Warn,
            &format!("kora: {title} (raw_mb_per_day; the rest of today's raw lines are counted, not stored)"),
        );
        if let Some(id) = g.real.open_self(RAW_CAP_WHAT, &title, now_ms) {
            self.consider(g, &id, now_ms);
        }
        self.save(g);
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
        if g.real.spoken_for(&rec) {
            return;
        }
        let notable = match rec.kind {
            IncidentKind::Silence => true,
            // the same observe-only finding on several devices is not news
            IncidentKind::Cross => rec.urgency >= Urgency::Normal,
            IncidentKind::Events => {
                Engine::is_repeating(&rec)
                    || Engine::is_clock(&rec)
                    || Engine::is_flood(&rec)
                    || (!rec.would_haves.is_empty() && rec.urgency >= Urgency::Normal)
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
        if self.cfg.tickets && !self.act_mode() {
            // warn mode (Flynn, 12-17): no ticket is opened on any path,
            // whatever mode the incident's playbook is in; Kora records
            // that she WOULD have, in the would-haves view
            let subject = format!("Kora: {}", enrol_safe(&rec.title, 150));
            g.real.record_open_ticket(&rec, &subject, now_ms);
        } else if self.cfg.tickets
            // a new ticket only for what wants one; one that has a ticket
            // (or a write queued) keeps being updated
            && (g.tickets.contains_key(&rec.fingerprint) || g.real.wants_ticket(&rec))
        {
            // the same problem again goes to the ticket it has (FT-1436)
            let fingerprint = g.real.seen_again(&rec, true, now_ms).unwrap_or_else(|| {
                g.real.start_problem(&rec, None, now_ms);
                rec.fingerprint.clone()
            });
            let t = g.tickets.entry(fingerprint.clone()).or_default();
            t.last_ms = t.last_ms.max(now_ms);
            t.incidents.insert(rec.id.clone(), rec.count);
            while t.incidents.len() > TICKET_INCIDENTS {
                let Some(k) = t.incidents.keys().next().cloned() else {
                    break;
                };
                t.incidents.remove(&k);
            }
            // a reopened incident is one id seen again: count each return
            let (n_inc, n_ev) = (t.incidents.len() + rec.reopens as usize, t.events());
            let mut job = self.ticket_job(g, &rec, n_inc, n_ev);
            job.fingerprint = fingerprint.clone();
            // more members on the same ticket: say which
            let added: Vec<String> = g
                .real
                .grown
                .take()
                .unwrap_or_default()
                .iter()
                .map(|n| engine::readable(n))
                .collect();
            job.comment = (!added.is_empty())
                .then(|| format!("Kora: also on {}", enrol_safe(&added.join(", "), 1500)));
            // a comment still waiting to be written stays with the newer job
            if let Some(waiting) = g.outbox.get(&fingerprint).and_then(|j| j.comment.clone()) {
                job.comment = Some(match job.comment.take() {
                    Some(c) => format!("{waiting}\n{c}"),
                    None => waiting,
                });
            }
            g.outbox.insert(fingerprint, job);
        }
        // a sleepy device's silence never reaches the phone (its incident
        // is high, not urgent). A cross-device incident is as urgent as its
        // most urgent member, and urgent by itself for the shared-cause
        // classes (FT-1365); it pages only when urgent.
        let urgent = rec.urgency == Urgency::Urgent
            || (rec.kind == IncidentKind::Silence
                && !rec
                    .devices
                    .iter()
                    .all(|d| self.cfg.sleepy_devices.contains(d)));
        // with phone notices on, only those go: never two buzzes for one
        // problem, should the old alert automation be installed
        if self.cfg.alerts && !self.cfg.phone && urgent && rec.is_open() {
            let cooldown = i64::from(self.cfg.alert_cooldown_min).saturating_mul(60_000);
            let due = g
                .alert_last
                .get(&rec.fingerprint)
                .is_none_or(|last| now_ms.saturating_sub(*last) >= cooldown);
            if due {
                g.pending_alerts = g.pending_alerts.saturating_add(1);
                g.alert_last.insert(rec.fingerprint.clone(), now_ms);
                // only counted here: `alerted_ms` is set by [`phone`], when
                // Home Assistant really took a notice (RL-16)
                self.log(
                    Level::Warn,
                    &format!(
                        "kora: urgent incident {} ({}), counted for the Home Assistant alert event",
                        rec.id, rec.fingerprint
                    ),
                );
            }
        }
    }

    /// Is Kora in act mode (may she open tickets)? Warn mode is the default.
    pub fn act_mode(&self) -> bool {
        self.act_mode.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The home zone `since` is read in (FT-1439), the one `day` is of. Set
    /// once, at start.
    pub fn set_home_offset(&self, offset: OffsetFn) {
        let _ = self.home_offset.set(offset);
    }

    /// Switch act mode (the owner's promotion, and tests).
    pub fn set_act_mode(&self, on: bool) {
        self.act_mode
            .store(on, std::sync::atomic::Ordering::Relaxed);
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
        if rec.kind == IncidentKind::Cross {
            body.push_str("- What:\n");
            for line in g.real.member_list(&rec.id) {
                body.push_str(&format!("  - {}\n", enrol_safe(&line, 200)));
            }
        }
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
        if rec.reopens > 0 {
            body.push_str(&format!(
                "- Came back after closing: {} time(s)\n",
                rec.reopens
            ));
        }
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
                        plan_text::no_action_text(&w.plan)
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
            comment: None,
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
            // FT-1367: planned work registered on ARCADE, from the folder
            // only this user can write to
            g.real.set_windows(windows::read_all(&self.dir, now_ms));
            g.real.set_job_notes(jobs::read_all(&self.dir, now_ms));
            g.real.set_tickets_live(self.act_mode());
            // silence: enrolled devices whose heartbeat is overdue
            let enrolled = g.enrol.enrolled_devices();
            for dev in enrolled {
                // off on purpose: its silence is not a problem (FT-1437)
                if self.cfg.off_on_purpose.contains(&dev) {
                    continue;
                }
                let explained = g.real.silence_explained(&dev, now_ms);
                let h = g.hb.entry(dev.clone()).or_insert_with(|| HbState {
                    last_ms: now_ms,
                    interval_ms: DEFAULT_INTERVAL_MS,
                    seq: 0,
                    tentacle_version: String::new(),
                    uptime_s: 0,
                    spool_depth: 0,
                    spool_dropped: 0,
                    parked: 0,
                    held: 0,
                    collectors_failing: Vec::new(),
                    silent: false,
                    heard_ms: None,
                });
                // a sleepy device (a laptop) is silent only after days;
                // until then it is asleep and shows when it was last seen
                let sleepy = self.cfg.sleepy_devices.contains(&dev);
                let overdue = if sleepy {
                    now_ms.saturating_sub(h.last_ms) > config::SLEEPY_TICKET_DAYS * store::DAY_MS
                } else {
                    kora_core::detect::heartbeat_overdue(
                        h.last_ms,
                        h.interval_ms,
                        self.cfg.heartbeat_misses,
                        now_ms,
                    )
                };
                // a device marked sleepy after its silence opened (or that
                // spoke into a restart) is not overdue now: the old silence
                // closes (FT-1364)
                let stale_silence = sleepy && h.silent && !overdue;
                if stale_silence {
                    h.silent = false;
                }
                // FT-1678: planned work explains the silence, so no incident
                // and no alert yet; raised once the work ends. However many
                // windows follow each other, none hides a silence for longer
                // than one window can last, by the clock: time Kora was away
                // counts. Only an overdue heartbeat raises it, and overdue is
                // judged without that time, so an outage of hers raises
                // nothing that would not be raised without the window
                let waiting = explained && h.within_one_window(now_ms);
                let open_now = overdue && !h.silent && !waiting;
                if open_now {
                    h.silent = true;
                }
                let (last, interval) = (h.last_ms, h.interval_ms);
                if stale_silence && let Some(id) = g.real.close_silence(&dev, now_ms) {
                    self.log(
                        Level::Info,
                        &format!("kora: {dev} is marked sleepy, its silence closed ({id})"),
                    );
                }
                if open_now
                    && let Some(id) = g.real.open_silence(&dev, now_ms, last, interval, sleepy)
                {
                    self.log(Level::Warn, &format!("kora: {dev} went silent ({id})"));
                    self.consider(&mut g, &id, now_ms);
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
                self.daily(&mut g, now_ms);
            }
            let jobs = if tickets.is_some() {
                self.ticket_jobs(&mut g, now_ms)
            } else {
                Vec::new()
            };
            g.alive_ms = now_ms;
            self.save(&g);
            jobs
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
            if fp == ROLLUP_FINGERPRINT {
                match r {
                    Ok(id) => g.rollup_id = Some(id),
                    Err(e) => {
                        self.log(
                            Level::Warn,
                            &format!("kora: the rollup ticket not written: {e}"),
                        );
                        g.rollup_dirty = true;
                    }
                }
                continue;
            }
            match r {
                Ok(id) => {
                    if let Some((n, _)) = g.ticket_retry.remove(&fp)
                        && n > 1
                    {
                        self.log(
                            Level::Info,
                            &format!(
                                "kora: ticket for {fp} written as {id} after {n} failed tries"
                            ),
                        );
                    }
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
                    // FT-991: said once, then tried again later and later
                    // (never every tick), unless a newer job replaced it
                    let (n, _) = g.ticket_retry.get(&fp).copied().unwrap_or((0, 0));
                    let n = n.saturating_add(1);
                    let wait = TICKET_RETRY_MS
                        .saturating_mul(1i64 << (n - 1).min(20))
                        .min(TICKET_RETRY_MAX_MS);
                    g.ticket_retry
                        .insert(fp.clone(), (n, now_ms.saturating_add(wait)));
                    if n == 1 {
                        self.log(
                            Level::Warn,
                            &format!(
                                "kora: ticket for {fp} not written (tried again later, said once): {e}"
                            ),
                        );
                    }
                    g.outbox.entry(fp).or_insert(job);
                }
            }
        }
        let _ = g.real.flush();
        self.save(&g);
    }

    /// Once a day: prune raw day files, gzip the ones of past days, prune would-haves past
    /// [`store::WOULD_HAVE_DAYS`] and old alert times and ticket links;
    /// compact `incidents.jsonl` to the newest snapshot per id.
    fn daily(&self, g: &mut Inner, now_ms: i64) {
        let n = g.real.store.prune(now_ms, self.cfg.retention_days)
            + g.lab.store.prune(now_ms, self.cfg.retention_days);
        if n > 0 {
            self.log(Level::Info, &format!("kora: pruned {n} raw day files"));
        }
        // Past days' raw files are gzipped once the day is over (FT-838).
        for (ns, eng) in [(REAL, &g.real), (LAB, &g.lab)] {
            match eng.store.gzip_past_days(now_ms) {
                Ok(0) => {}
                Ok(n) => self.log(
                    Level::Info,
                    &format!("kora: gzipped {n} raw day files ({ns})"),
                ),
                Err(e) => self.log(Level::Warn, &e),
            }
        }
        for (ns, eng) in [(REAL, &g.real), (LAB, &g.lab)] {
            match eng.store.prune_would_haves(now_ms) {
                Ok(0) => {}
                Ok(n) => self.log(
                    Level::Info,
                    &format!("kora: pruned {n} old would-haves ({ns})"),
                ),
                Err(e) => self.log(Level::Warn, &e),
            }
            if let Err(e) = eng.store.compact_incidents() {
                self.log(Level::Warn, &e);
            }
        }
        let n = prune_outputs(g, now_ms);
        if n > 0 {
            self.log(
                Level::Info,
                &format!("kora: forgot {n} alert times and ticket links of incidents closed over {OUTPUT_KEEP_DAYS} days ago"),
            );
        }
    }

    /// The ticket writes due now. New tickets are capped at
    /// `tickets_per_hour` across all devices; past the cap an incident kind
    /// gets no ticket of its own and one rollup ticket ("Kora: N more
    /// incidents this hour") is written or updated instead. Updates of an
    /// existing ticket (repeats) are never capped.
    fn ticket_jobs(&self, g: &mut Inner, now_ms: i64) -> Vec<(Option<String>, TicketJob)> {
        let hour = now_ms.div_euclid(HOUR_MS);
        if g.ticket_hour.hour != hour {
            g.ticket_hour = TicketHour {
                hour,
                ..TicketHour::default()
            };
        }
        let outbox = std::mem::take(&mut g.outbox);
        if !self.act_mode() {
            // warn mode: a job queued earlier never becomes a ticket; it
            // turns into the would-have a fresh `consider` would record
            let n = outbox.len();
            for j in outbox.into_values() {
                let rec = g
                    .real
                    .incidents()
                    .find(|i| i.fingerprint == j.fingerprint)
                    .cloned();
                if let Some(rec) = rec {
                    g.real.record_open_ticket(&rec, &j.subject, now_ms);
                }
            }
            g.rollup_dirty = false;
            if n > 0 {
                self.log(
                    Level::Info,
                    &format!("kora: warn mode: {n} queued ticket writes turned into would-haves"),
                );
            }
            return Vec::new();
        }
        let mut jobs = Vec::with_capacity(outbox.len());
        for j in outbox.into_values() {
            // a write that failed waits out its backoff (FT-991)
            if g.ticket_retry
                .get(&j.fingerprint)
                .is_some_and(|(_, at)| *at > now_ms)
            {
                g.outbox.insert(j.fingerprint.clone(), j);
                continue;
            }
            let id = g.tickets.get(&j.fingerprint).and_then(|t| t.id.clone());
            if id.is_none() {
                let th = &mut g.ticket_hour;
                if th.created >= self.cfg.tickets_per_hour {
                    if !th.rolled.contains_key(&j.fingerprint) {
                        if th.rolled.len() < ROLLUP_LISTED {
                            th.rolled.insert(j.fingerprint.clone(), j.subject.clone());
                        } else {
                            th.extra = th.extra.saturating_add(1);
                        }
                        g.rollup_dirty = true;
                    }
                    continue;
                }
                th.created += 1;
            }
            jobs.push((id, j));
        }
        if g.rollup_dirty && g.ticket_hour.rolled_total() > 0 {
            g.rollup_dirty = false;
            jobs.push((g.rollup_id.clone(), self.rollup_job(&g.ticket_hour)));
        }
        jobs
    }

    fn rollup_job(&self, th: &TicketHour) -> TicketJob {
        let n = th.rolled_total();
        let mut body = String::new();
        body.push_str(&format!(
            "Kora made its {} new tickets for the hour from {} UTC; these {n} incident kinds got none of their own. Warn mode: nothing was changed on any device.\n\n",
            self.cfg.tickets_per_hour,
            utc_time(th.hour.saturating_mul(HOUR_MS)),
        ));
        for (fp, subject) in &th.rolled {
            body.push_str(&format!(
                "- {} (fingerprint {fp})\n",
                enrol_safe(subject, 150)
            ));
        }
        if th.extra > 0 {
            body.push_str(&format!("- and {} more\n", th.extra));
        }
        body.push_str("\nEach gets its own ticket when it comes back in an hour under the cap.\n");
        TicketJob {
            fingerprint: ROLLUP_FINGERPRINT.to_string(),
            subject: format!("Kora: {n} more incidents this hour"),
            body,
            priority: "normal",
            comment: None,
        }
    }

    /// Store counters for the health view: drops and skips.
    pub fn store_health(&self, now_ms: i64) -> Value {
        let g = lock(&self.inner);
        let today = now_ms.div_euclid(store::DAY_MS);
        json!({
            "raw_dropped_today": if g.raw_dropped.day == today { g.raw_dropped.n } else { 0 },
            "raw_mb_per_day": self.cfg.raw_mb_per_day,
            "would_haves_unwritten": g.real.unwritten_would_haves.saturating_add(g.lab.unwritten_would_haves),
            "late_messages_dropped": g.real.late_dropped,
            "damaged_lines_skipped": files::skipped_lines(),
            "tickets_this_hour": if g.ticket_hour.hour == now_ms.div_euclid(HOUR_MS) { g.ticket_hour.created } else { 0 },
            "tickets_rolled_up_this_hour": if g.ticket_hour.hour == now_ms.div_euclid(HOUR_MS) { g.ticket_hour.rolled_total() } else { 0 },
            "rollup_ticket": g.rollup_id,
            "lab_chunks": self.lab_chunks.load(std::sync::atomic::Ordering::Relaxed),
        })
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
        // a grant is bound to the key it was made with: a new key ends it
        let ended = g.grants.end_for_watcher(&d.id, now_ms);
        // a fresh heartbeat window from the accept
        g.hb.remove(&d.id);
        self.save(&g);
        drop(g);
        self.log(
            Level::Info,
            &format!("kora: Tentacle key {fp} enrolled for {device}"),
        );
        self.grants_ended(device, &fp, ended)?;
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

    /// Flynn ends a device's key. It and its watcher grants stop at once,
    /// even when that cannot be written (an error then, saying so).
    pub fn revoke(&self, device: &str, now_ms: i64) -> Result<String, String> {
        let mut g = lock(&self.inner);
        let (fp, written) = g.enrol.revoke(device, now_ms)?;
        let ended = g.grants.end_for_watcher(device, now_ms);
        g.hb.remove(device);
        self.save(&g);
        drop(g);
        if let Err(e) = written {
            let m = format!(
                "key {fp} for {device} is not trusted from now, and any watcher grant it had is ended, but the revoke could not be written ({e}): after a restart the key would be trusted again (and a grant whose ending was not written would be back). Run `owner kora revoke {device}` again once the disk can be written"
            );
            self.log(Level::Error, &format!("kora: {m}"));
            return Err(m);
        }
        self.log(
            Level::Info,
            &format!("kora: Tentacle key {fp} for {device} revoked"),
        );
        self.grants_ended(device, &fp, ended)?;
        Ok(fp)
    }

    /// After a key change: log the grants that ended with the old key, or
    /// say plainly that they could not be written. Either way they have
    /// ended and no longer apply.
    fn grants_ended(
        &self,
        device: &str,
        fp: &str,
        ended: Result<usize, String>,
    ) -> Result<(), String> {
        match ended {
            Ok(0) => Ok(()),
            Ok(n) => {
                self.log(
                    Level::Info,
                    &format!("kora: {n} watcher grant(s) of {device} ended with its old key"),
                );
                Ok(())
            }
            Err(e) => {
                self.log(
                    Level::Error,
                    &format!("kora: watcher grants of {device} not marked ended: {e}"),
                );
                Err(format!(
                    "key {fp} for {device} is changed, but its watcher grants could not be marked ended ({e}); they no longer apply, and are ended again when Kora starts"
                ))
            }
        }
    }

    /// One signed grant request from a watcher (`POST /kora/v1/grant`,
    /// FT-821). The same doors as [`Kora::ingest`]: no valid signature over
    /// [`kora_core::grant::GRANT_DOMAIN`] is a bare 404; a key that is not
    /// the enrolled key of the grant's watcher gets the one generic 403
    /// (and, unlike a batch, never becomes a waiting key). Only an enrolled
    /// watcher hears 400 for a bad shape or a subject Kora won't take: not a
    /// ready device record, a device with its own enrolled key, or one in
    /// another watcher's active grant. A good request waits for Flynn
    /// (202); asking again for the active grant is a 200.
    pub fn grant_request(&self, key_hex: &str, sig_hex: &str, body: &[u8], now_ms: i64) -> Reply {
        use kora_core::grant::{Grant, MAX_GRANT_BODY};
        if body.len() > MAX_GRANT_BODY {
            return Reply::new(413, json!({"error": "too_large"}));
        }
        let (Some(key), Some(sig)) = (batch::parse_key(key_hex), batch::unhex(sig_hex.trim()))
        else {
            return Reply::new(404, Value::Null);
        };
        if sig.len() != 64 || !grants::verify(&key, body, &sig) {
            return Reply::new(404, Value::Null);
        }
        let bad = |m: String| Reply::new(400, json!({"error": "bad_grant", "message": m}));
        let req: Grant = match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(_) => {
                if lock(&self.inner).enrol.key_enrolled_anywhere(&key) {
                    return bad("the body is not a kora-grant/1 document".into());
                }
                return forbidden();
            }
        };
        let enrolled = |g: &Inner| {
            batch::valid_device(&req.watcher) && g.enrol.is_enrolled(&req.watcher, &key)
        };
        if let Err(m) = req.check(now_ms) {
            if enrolled(&lock(&self.inner)) {
                return bad(m);
            }
            return forbidden();
        }
        // the device directory is asked before the lock is taken
        if !self.directory.device(&req.watcher).is_some_and(|d| d.ready) {
            return forbidden();
        }
        let ready = self.ready_list(&req.subjects);
        let mut g = lock(&self.inner);
        if !enrolled(&g) {
            return forbidden();
        }
        // a few requests per watcher in any 60 seconds: a sliding window,
        // so no burst gets through across a minute boundary
        let taken = g.grant_rate.entry(req.watcher.clone()).or_default();
        taken.retain(|t| now_ms.abs_diff(*t) < 60_000);
        if taken.len() >= grants::REQUESTS_PER_MIN as usize {
            let oldest = taken.iter().copied().min().unwrap_or(now_ms);
            let wait_ms = oldest.saturating_add(60_000).saturating_sub(now_ms);
            return Reply::new(
                429,
                json!({"error": "rate_limited", "retry_after_s": (wait_ms.saturating_add(999) / 1000).max(1)}),
            );
        }
        taken.push(now_ms);
        if let Err(m) = subjects_ok(&g, &req, &ready) {
            return bad(m);
        }
        let since = g.enrol.enrolled_since(&req.watcher, &batch::hex(&key));
        match g.grants.request(&req, &key, since, now_ms) {
            Ok(grants::Requested::Active(fp)) => {
                Reply::new(200, json!({"state": "active", "fingerprint": fp}))
            }
            Ok(grants::Requested::StillWaiting(fp)) => {
                Reply::new(202, json!({"state": "waiting", "fingerprint": fp}))
            }
            Ok(grants::Requested::New(fp)) => {
                drop(g);
                self.log(
                    Level::Info,
                    &format!(
                        "kora: a watcher grant from {} for {} device(s) is waiting for Flynn (fingerprint {fp})",
                        req.watcher,
                        req.subjects.len()
                    ),
                );
                Reply::new(202, json!({"state": "waiting", "fingerprint": fp}))
            }
            Err(e) => {
                drop(g);
                self.log(Level::Warn, &format!("kora: grant not recorded: {e}"));
                Reply::new(503, json!({"error": "store_unavailable"}))
            }
        }
    }

    /// Whether each device is a ready device record (asked outside the
    /// lock).
    fn ready_list(&self, devices: &[String]) -> Vec<bool> {
        devices
            .iter()
            .map(|d| self.directory.device(d).is_some_and(|i| i.ready))
            .collect()
    }

    /// Flynn accepts a waiting watcher grant (owner action), named by its
    /// whole fingerprint. The subjects are checked again, and the grant's
    /// key must still be the watcher's enrolled key. Returns the grant as
    /// accepted, so the owner sees exactly what was allowed.
    pub fn grant_accept(
        &self,
        watcher: &str,
        fingerprint: &str,
        now_ms: i64,
    ) -> Result<grants::GrantRecord, String> {
        if !self.directory.device(watcher).is_some_and(|d| d.ready) {
            return Err(format!("{watcher} is not a ready device record"));
        }
        let subjects = lock(&self.inner)
            .grants
            .waiting(watcher, fingerprint)?
            .grant
            .subjects
            .clone();
        let ready = self.ready_list(&subjects);
        let mut g = lock(&self.inner);
        // the fingerprint covers the subjects, so this is the same list
        let rec = g.grants.waiting(watcher, fingerprint)?.clone();
        let key = batch::parse_key(&rec.key).ok_or("the grant's key is damaged")?;
        if !g.enrol.is_enrolled(watcher, &key) {
            return Err(format!(
                "the grant was made by a key that is no longer {watcher}'s enrolled key"
            ));
        }
        subjects_ok(&g, &rec.grant, &ready)?;
        let rec = g.grants.accept(watcher, &rec.fingerprint, now_ms)?;
        drop(g);
        self.log(
            Level::Info,
            &format!(
                "kora: watcher grant {} accepted: {watcher} may report about {} ({})",
                rec.fingerprint,
                rec.grant.subjects.join(", "),
                rec.grant.scopes.join(", ")
            ),
        );
        Ok(rec)
    }

    /// Flynn turns a waiting watcher grant away (whole fingerprint).
    pub fn grant_refuse(
        &self,
        watcher: &str,
        fingerprint: &str,
        now_ms: i64,
    ) -> Result<grants::GrantRecord, String> {
        let rec = lock(&self.inner)
            .grants
            .refuse(watcher, fingerprint, now_ms)?;
        self.log(
            Level::Info,
            &format!(
                "kora: watcher grant {} for {watcher} refused",
                rec.fingerprint
            ),
        );
        Ok(rec)
    }

    /// Flynn ends a watcher's active grant.
    pub fn grant_revoke(&self, watcher: &str, now_ms: i64) -> Result<grants::GrantRecord, String> {
        let rec = lock(&self.inner).grants.revoke(watcher, now_ms)?;
        self.log(
            Level::Info,
            &format!(
                "kora: watcher grant {} for {watcher} revoked",
                rec.fingerprint
            ),
        );
        Ok(rec)
    }

    /// Every watcher grant, any state.
    pub fn grants(&self) -> Vec<grants::GrantRecord> {
        lock(&self.inner).grants.all().to_vec()
    }

    /// The enrolment list (owner `kora-keys`).
    pub fn enrolments(&self) -> Vec<enrol::Enrolment> {
        lock(&self.inner).enrol.all().to_vec()
    }

    /// Run `f` with the real namespace's engine (tests, views).
    pub fn with_real<T>(&self, f: impl FnOnce(&Engine) -> T) -> T {
        f(&lock(&self.inner).real)
    }

    /// Run `f` with the real namespace's engine, mutably. For tests.
    #[doc(hidden)]
    pub fn with_real_mut<T>(&self, f: impl FnOnce(&mut Engine) -> T) -> T {
        f(&mut lock(&self.inner).real)
    }

    /// Run `f` with the lab namespace's engine.
    pub fn with_lab<T>(&self, f: impl FnOnce(&Engine) -> T) -> T {
        f(&lock(&self.inner).lab)
    }
}

/// Every subject of `req` is a ready device record (`ready`, asked outside
/// the lock, one per subject), has no enrolled key of its own and is in no
/// other watcher's active grant.
fn subjects_ok(g: &Inner, req: &kora_core::Grant, ready: &[bool]) -> Result<(), String> {
    for (i, s) in req.subjects.iter().enumerate() {
        if !ready.get(i).copied().unwrap_or(false) {
            return Err(format!("subject {i} is not a ready device record"));
        }
        if g.enrol.enrolled_key(s).is_some() {
            return Err(format!(
                "subject {i} reports for itself (it has an enrolled key)"
            ));
        }
        if g.grants.watcher_of(s).is_some_and(|w| w != req.watcher) {
            return Err(format!("subject {i} is already watched by another device"));
        }
    }
    Ok(())
}

/// Forget the alert times and ticket links of fingerprints with no open
/// incident whose last activity (incident closed, ticket touched, alert)
/// is more than [`OUTPUT_KEEP_DAYS`] old. Returns how many entries went.
fn prune_outputs(g: &mut Inner, now_ms: i64) -> usize {
    let cutoff = now_ms.saturating_sub(OUTPUT_KEEP_DAYS.saturating_mul(store::DAY_MS));
    let mut live: std::collections::HashMap<String, i64> = Default::default();
    for r in g.real.incidents() {
        let at = if r.is_open() {
            i64::MAX
        } else {
            r.closed_ms.unwrap_or(r.last_ms)
        };
        let e = live.entry(r.fingerprint.clone()).or_insert(i64::MIN);
        *e = (*e).max(at);
    }
    let keep = |fp: &str, at: i64| live.get(fp).copied().unwrap_or(i64::MIN).max(at) >= cutoff;
    let before = g.alert_last.len() + g.tickets.len();
    g.alert_last.retain(|fp, at| keep(fp, *at));
    g.tickets.retain(|fp, t| keep(fp, t.last_ms));
    before - g.alert_last.len() - g.tickets.len()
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

/// Does a watcher's report say only that the device itself cannot be
/// reached? The probe's own "down" report, or a line that says just that.
/// When in doubt the report is kept: "array offline" or "jellyfin service
/// unavailable" are news about a device that answers.
fn says_unreachable(e: &kora_core::Event) -> bool {
    const PHRASES: &[&str] = &[
        "unreachable",
        "not reachable",
        "not answering",
        "does not answer",
        "no answer",
        "offline",
        "unavailable",
    ];
    let m = e.message.to_ascii_lowercase();
    let m = m.trim().trim_end_matches('.');
    if e.source == kora_core::Source::Network
        && (e.field("state") == Some("down") || m.starts_with("probe failed"))
    {
        return true;
    }
    // without the words naming the device in front
    let device = e.device.to_ascii_lowercase();
    let mut rest = m;
    for subject in [device.as_str(), "the device", "device", "the host", "host"] {
        if let Some(r) = rest.strip_prefix(subject) {
            rest = r.trim_start_matches([':', ' ']);
            break;
        }
    }
    let rest = rest.strip_prefix("is ").unwrap_or(rest);
    PHRASES.iter().any(|p| {
        rest.strip_prefix(p)
            .is_some_and(|after| after.is_empty() || after.starts_with(" on port "))
    })
}

/// `YYYY-MM-DD HH:MM` in UTC.
pub fn utc_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (h, m) = (secs.rem_euclid(86_400) / 3600, secs.rem_euclid(3600) / 60);
    format!("{} {h:02}:{m:02}", store::utc_day(ms))
}
