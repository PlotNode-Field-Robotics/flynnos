//! One run of the updater: find the newest attested release, update ARCADE
//! (the canary), then every other device one at a time, check each, roll back
//! a bad one, and record what happened in FlynnOS.
//!
//! # The states a device can be in between runs
//!
//! A run's row says what happened this time; what is kept for the next run is
//! only the files below. `-> ` is what moves a device on.
//!
//! | kept state | means | row | holds others? | -> |
//! |---|---|---|---|---|
//! | none | nothing half done | any | only the canary, until it is current | the normal flow |
//! | `installing-<id>` (Linux, PiKVM) | an install was started and its end is not known: device off, connection lost, device or Kora unreadable, or the install still running | `Waiting` / `Unreachable` | yes: nothing else is touched until it settles | install over and healthy on the new version (settled), on the old one (dropped), else `tentacle.prev` put back and the release halted |
//! | `installing-<id>` (Mac) | the same on a Mac | `Waiting` | never | settled by the Mac's own steps at a later contact |
//! | `installing-<id>` (NixOS, with the generation before) | a switch, or the way back from it, whose end is not known | `Waiting` / `Unreachable`; `Failed` if the release was already found bad | never (unless it is the canary) | healthy on the new one: pin committed, `Updated`; old one on the noted generation: dropped; else back to that generation and the release halted |
//! | `installing-<id>` or `ha-pending-<id>` that cannot be read | what was started is not known; one ticket (`told-unreadable-*`, forgotten when it reads again or is gone) | `Waiting` | only as the canary | a person deletes the file |
//! | `parked-<id>` | the device left the list mid-install; one ticket names it | no row | never | listed again: back to `installing-<id>` |
//! | `ha-pending-<id>` | an app update was begun | see [`ha_flow_with`] | no | settled first, even during a halt |
//! | `netfail-<id>` | a download did not go through and nothing changed | `Waiting` | only as the canary | from the third run in a row one ticket (`told-download-*`); any other result resets the count |
//! | `halted-<v>`, `halted-mac-<v>`, `hold-mac[-<id>]` | a failed release, a person's hold | `Waiting` or a refused run | all / Macs / that Mac | a newer release, or a person removes the file |
//! | `behind-<id>` | not on the newest release (any row but updated or current) | listed with version and reason | no | current again; after [`Config::behind_days`] one ticket per kind and release line (`behind-told-*`, forgotten when current, except for `off`) |
//! | `kind-<id>` | what the last real look found | none | no | no heartbeat shortcut without it; for the app it lasts a day |
//!
//! `Updated` and `Current` are said only for a device seen (or, for `Current`,
//! just heard by Kora) on the release. When the result is not known, or Kora
//! cannot be read, the row is `Waiting` with the reason, the record is kept and
//! nothing is put back. A run that stops early (a halt, a half-done install)
//! still tracks who is behind and writes a status update.
//!
//! Going back to an older version of the updater on the server while a NixOS
//! record is open needs that record (`installing-<id>`, its text says
//! `nixos`) removed first: an older one reads it as a plain Linux install and
//! would put `tentacle.prev` over a NixOS system.
//!
//! Nothing here starts a process or opens a socket: devices, FlynnOS, GitHub
//! and the clock come in through traits, and the tests use fakes.

use super::release::{self, Github, Verified, Version};
use super::script::{self, Install, Kind};
use super::state::{HaAttempt, HaBackup, HaPending, HaStage, Pending, State};
use kora_core::planner::FLEET_EXIT_BAD_FILES;
use serde_json::Value;
use std::path::PathBuf;

/// One device of the FlynnOS list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dev {
    pub id: String,
    pub name: String,
}

/// What a command printed on a device.
#[derive(Clone, Debug, Default)]
pub struct Out {
    pub exit: i32,
    pub stdout: String,
    pub stderr: String,
    /// `stdout` is only the end of what was printed.
    pub cut: bool,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.exit == 0
    }
}

#[derive(Clone, Debug)]
pub enum RunErr {
    /// The device does not answer: off, or not on the network.
    Off(String),
    /// Anything else (login refused, connection broke, FlynnOS refused).
    Other(String),
}

/// What Kora last heard from a device's Tentacle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hb {
    pub version: String,
    pub age_s: i64,
}

/// A question item in FlynnOS, as far as the updater needs to know it.
#[derive(Clone, Debug)]
pub struct Question {
    pub id: String,
    pub answer: Option<String>,
    /// This updater created the item (its own question, not a lookalike).
    pub ours: bool,
    pub subject: String,
    /// Already closed, by whoever and however, answered or not.
    pub closed: bool,
}

/// Everything the updater needs from FlynnOS.
pub trait Flynn {
    fn devices(&mut self) -> Result<Vec<Dev>, String>;
    fn run(&mut self, dev: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, RunErr>;
    fn heartbeat(&mut self, dev_id: &str) -> Result<Option<Hb>, String>;
    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String>;
    fn status_update(&mut self, key: &str, title: &str, body: &str) -> Result<(), String>;
    fn comment(&mut self, key: &str, ticket: &str, body: &str) -> Result<(), String>;
    /// Planned work on a device (FT-1367): from now for `minutes` (at most
    /// 30), `what` ([`kora_core::planned::WHATS`]) is being done to it on
    /// purpose, touching `units`. Kora then keeps the device's silence plan
    /// quiet for that long, and no longer; a device still silent when it
    /// ends is reported. Best effort, never an error: the default says
    /// nothing, and so does a missing place to say it.
    fn planned(&mut self, _dev: &Dev, _what: &str, _units: &[&str], _minutes: u32) {}
    /// The work said by [`Flynn::planned`] on this device is over, good or
    /// failed (FT-1435): end its windows `settle_s` seconds from now.
    fn planned_over(&mut self, _dev: &Dev, _settle_s: u32) {}
    /// The question item with this id, if it exists and is a question.
    fn question(&mut self, id: &str) -> Result<Option<Question>, String>;
    /// Retire a question nobody answered: close it as dropped, with a
    /// reason. The only way an agent may close a question; it never writes
    /// an answer, so it cannot answer for Flynn.
    fn retire_question(&mut self, key: &str, id: &str, reason: &str) -> Result<(), String>;
}

pub trait Clock {
    fn now_ms(&self) -> i64;
    fn sleep(&self, secs: u64);
    /// Random hex that nobody could have guessed.
    fn nonce(&self) -> String;
}

/// How long a planned-work window stays open after the work ended (FT-1435).
/// Three minutes covers what a restart of the Tentacle still makes: false
/// systemd collector stalls came 1 to 2 minutes after a restart (and the
/// earliest a stall can be called is 155 s: a 20 s start delay and three
/// 45 s calls), and Kora calls a device silent after three missed 60 s
/// heartbeats. A device that does not come back is then reported on the
/// normal schedule, not 25 minutes after the work began.
pub const SETTLE_S: u32 = 180;

#[derive(Clone, Debug)]
pub struct Config {
    pub repo: String,
    /// The device name that is updated first and gates the rest.
    pub canary: String,
    /// How long a device gets to show it is healthy after an install.
    pub health_wait_s: u64,
    pub health_poll_s: u64,
    /// The newest heartbeat age that counts as fresh.
    pub hb_max_age_s: i64,
    pub work_dir: PathBuf,
    /// Decide and say, but change nothing and write nothing.
    pub dry_run: bool,
    /// The ticket the question and failures belong to.
    pub epic: String,
    /// Days a device may be behind before one ticket is filed about it.
    pub behind_days: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            repo: release::REPO_DEFAULT.into(),
            canary: "ARCADE".into(),
            health_wait_s: 300,
            health_poll_s: 10,
            hb_max_age_s: 150,
            work_dir: PathBuf::from("/tmp/tentacle-fleet"),
            dry_run: false,
            epic: "FT-1239".into(),
            behind_days: 7,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Installed and healthy.
    Updated(String),
    /// Already on the release (and healthy).
    Current,
    /// Off, or waiting for Flynn; tried again next run.
    Waiting(String),
    /// Not a device this updater changes.
    Skipped(String),
    /// Failed; put back where it was where that was possible. Halts.
    Failed(String),
    /// Not tried: the rollout stopped before it.
    NotTried(String),
    /// Could not be reached or checked; tried again next run.
    Unreachable(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub outcome: Outcome,
}

/// A device that is not on the newest release.
#[derive(Clone, Debug)]
pub struct Behind {
    pub id: String,
    pub name: String,
    /// The Tentacle it has; `None`: a broken one that says nothing.
    pub version: Option<Version>,
    pub days: i64,
    /// `off`, `held`, `broken` or `behind`.
    pub state: &'static str,
    pub reason: String,
}

impl Behind {
    fn short(&self) -> String {
        let v = self.version.map_or("?".into(), |v| v.to_string());
        format!("{} on {v} for {}d ({})", self.name, self.days, self.state)
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub version: Option<Version>,
    pub rows: Vec<Row>,
    /// The release was refused, or the run could not start; the plain reason.
    pub refused: Option<String>,
    pub halted: bool,
    /// A release's files did not check out (possible tampering), for the
    /// Linux devices or the Mac.
    pub bad_files: bool,
    /// Why there is no verified Mac build, when that is not bad files: the
    /// Linux devices are still updated, but the run has failed.
    pub mac_unverified: Option<String>,
    /// Every device seen behind the newest release in this run.
    pub behind: Vec<Behind>,
}

impl Report {
    /// The process exit status of a run. Kora reads it from systemd's line
    /// about the unit: [`FLEET_EXIT_BAD_FILES`] makes her speak up at once,
    /// any other failure only after several runs in a row.
    pub fn exit_code(&self) -> i32 {
        if self.bad_files {
            FLEET_EXIT_BAD_FILES
        } else if self.refused.is_some() || self.failed() > 0 || self.mac_unverified.is_some() {
            1
        } else {
            0
        }
    }

    fn count(&self, f: impl Fn(&Outcome) -> bool) -> usize {
        self.rows.iter().filter(|r| f(&r.outcome)).count()
    }

    pub fn done(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Updated(_) | Outcome::Current))
    }

    pub fn updated(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Updated(_)))
    }

    pub fn waiting(&self) -> usize {
        self.count(|o| {
            matches!(
                o,
                Outcome::Waiting(_) | Outcome::NotTried(_) | Outcome::Unreachable(_)
            )
        })
    }

    pub fn failed(&self) -> usize {
        self.count(|o| matches!(o, Outcome::Failed(_)))
    }

    pub fn names(&self, f: impl Fn(&Outcome) -> bool) -> Vec<String> {
        self.rows
            .iter()
            .filter(|r| f(&r.outcome))
            .map(|r| r.name.clone())
            .collect()
    }

    fn line_rows(&self) -> String {
        self.rows
            .iter()
            .map(|r| format!("{}: {:?}", r.name, r.outcome))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// One line for the journal.
    pub fn line(&self) -> String {
        if let Some(r) = &self.refused {
            return format!("refused: {r}");
        }
        let v = self.version.map(|v| v.to_string()).unwrap_or_default();
        let mut s = format!(
            "tentacle {v}: updated {}, current {}, waiting {}, skipped {}, failed {}",
            self.updated(),
            self.count(|o| *o == Outcome::Current),
            self.waiting(),
            self.count(|o| matches!(o, Outcome::Skipped(_))),
            self.failed()
        );
        for r in &self.rows {
            let d = match &r.outcome {
                Outcome::Updated(f) => format!("updated from {f}"),
                Outcome::Current => continue,
                Outcome::Waiting(w) | Outcome::Skipped(w) | Outcome::Unreachable(w) => w.clone(),
                Outcome::NotTried(w) => format!("not tried: {w}"),
                Outcome::Failed(w) => format!("FAILED: {w}"),
            };
            s.push_str(&format!("; {}: {d}", r.name));
        }
        if !self.behind.is_empty() {
            let b: Vec<String> = self.behind.iter().map(Behind::short).collect();
            s.push_str(&format!("; behind: {}", b.join(", ")));
        }
        // said even when every Mac is held or there is none
        if let Some(why) = &self.mac_unverified {
            s.push_str(&format!("; no verified Mac build: {}", clean(why, 160)));
        }
        s
    }
}

pub(super) struct Ctx<'a> {
    pub(super) cfg: &'a Config,
    pub(super) flynn: &'a mut dyn Flynn,
    pub(super) clock: &'a dyn Clock,
    pub(super) v: &'a Verified,
    pub(super) state: &'a State,
    /// This device is a Mac: health, put-back and logs use the launchd scripts.
    pub(super) mac: bool,
    /// This device is Home Assistant: its device marker is inside the app's
    /// own container, out of the updater's reach.
    pub(super) ha: bool,
    /// A planned-work window was opened for this device and must be ended.
    pub(super) window: bool,
    /// A changing step ended with an unknown result and nothing since showed
    /// how it ended: it may still be running.
    pub(super) unsure: bool,
    /// The last health check could not look (device or Kora did not answer):
    /// that says nothing about the device.
    pub(super) blind: bool,
    /// This device failed with nothing changed on it, for a reason of its
    /// own: the rollout goes on to the next one (never past the canary).
    pub(super) goes_on: bool,
}

pub(super) fn clean(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(max)
        .collect()
}

/// Update the whole fleet once. Safe to run again at any time: it asks each
/// device what it has, so a device that was off gets the release when it is
/// back, and one already current is left alone.
pub fn run_once(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    gh: &dyn Github,
    clock: &dyn Clock,
    state: &State,
) -> Report {
    let mut rep = Report::default();
    if !cfg.dry_run {
        state.migrate_mac_hold();
        state.forget_readable_records();
    }
    // A begun app update on Home Assistant is settled first, on every run,
    // before the release is read: it needs only what its marker recorded, so
    // GitHub being down, a refused release, a halt or a stopped canary never
    // leave it waiting.
    let settled = settle_ha_pending(cfg, flynn, clock, state, None);
    let settle_failed = settled
        .iter()
        .any(|(_, r)| matches!(r.outcome, Outcome::Failed(_)));
    rep.rows.extend(settled.iter().map(|(_, r)| r.clone()));
    if settle_failed && !cfg.dry_run {
        // The release may not be knowable now (GitHub down): remember that
        // it must be halted as soon as it is.
        let _ = state.set_halt_pending("the Tentacle app update on Home Assistant failed");
    }
    let tags = match gh.release_tags() {
        Ok(t) => t,
        Err(e) => {
            rep.refused = Some(format!("cannot list releases: {e}"));
            return rep;
        }
    };
    let (Some(v), prev) = release::newest_two(&tags) else {
        rep.refused = Some("no tentacle release yet".into());
        return rep;
    };
    rep.version = Some(v);
    let halt_now = settle_failed || state.halt_pending().is_some();
    if halt_now {
        rep.halted = true;
        if !cfg.dry_run
            && state
                .halt(
                    v,
                    "the Tentacle app update on Home Assistant failed and was settled",
                )
                .is_ok()
        {
            state.clear_halt_pending();
        }
    }
    let mut left_alone: Vec<String> = Vec::new();
    // a device that was left mid-install is looked at first, even for a
    // halted version, and the rollout does not move on while it is unsure
    if !cfg.dry_run
        && !(state.pending_devices().is_empty() && state.parked_devices().is_empty())
        && let Ok(devs) = flynn.devices()
    {
        for id in state.parked_devices() {
            if devs.iter().any(|d| d.id == id) {
                state.unpark_pending(&id);
            }
        }
        let mut blocked = false;
        let mut failed_now = false;
        // NixOS records still open: their row stands and the main loop leaves
        // the device alone
        let mut kept: Vec<(String, Row)> = Vec::new();
        let base = rep.rows.len();
        for id in state.pending_devices() {
            let Some(d) = devs.iter().find(|d| d.id == id) else {
                // it left the list: set its record aside, never block on it.
                // A list without the canary is not to be believed.
                if devs
                    .iter()
                    .any(|d| d.name.eq_ignore_ascii_case(&cfg.canary))
                {
                    park(cfg, flynn, state, &id);
                } else {
                    blocked = true;
                }
                continue;
            };
            // a record that cannot be read is still a record: nothing is
            // done on that device, and the rest goes on (unless it is the
            // canary)
            let p = state.pending(&id);
            let unreadable = p.is_none() && state.has_pending(&id);
            let is_mac = p.is_some_and(|p| p.mac);
            let is_nix = p.is_some_and(|p| p.generation.is_some());
            let outcome = recover(cfg, flynn, clock, state, d);
            // a laptop (a Mac, a NixOS one) that is asleep, away, or could not
            // be put back waits and holds nobody back; a Mac's failure halts
            // the Macs only, a NixOS one the release. The canary always holds.
            let may_wait =
                (is_mac || is_nix || unreadable) && !d.name.eq_ignore_ascii_case(&cfg.canary);
            let settled_now = matches!(outcome, Outcome::Current);
            // (settling halted the release it was installing; an older one
            // failing says nothing against this one)
            if matches!(outcome, Outcome::Failed(_)) && !is_mac && p.is_some_and(|p| p.target == v)
            {
                failed_now = true;
            }
            blocked |= !settled_now && !may_wait;
            let row = Row {
                name: d.name.clone(),
                outcome,
            };
            if (is_nix || unreadable) && !settled_now {
                kept.push((id.clone(), row.clone()));
            }
            rep.rows.push(row);
        }
        if blocked {
            rep.halted |= failed_now;
            rep.refused = Some(format!(
                "a device was left mid-install and is not settled; no other device is touched ({})",
                clean(&rep.line_rows(), 300)
            ));
            stopped_early(cfg, flynn, clock, gh, state, &mut rep, v, prev);
            return rep;
        }
        rep.rows.truncate(base);
        rep.halted = halt_now || failed_now;
        rep.rows.extend(kept.iter().map(|(_, r)| r.clone()));
        left_alone = kept.into_iter().map(|(id, _)| id).collect();
    }
    if let Some(why) = state.halted(v) {
        rep.refused = Some(format!(
            "{v} is halted ({}); the next release is tried by itself, or delete halted-{v} in the state folder",
            clean(&why, 200)
        ));
        stopped_early(cfg, flynn, clock, gh, state, &mut rep, v, prev);
        return rep;
    }
    let verified = match release::verify(gh, v, &cfg.work_dir.join(v.to_string())) {
        Ok(x) => x,
        Err(e) => {
            rep.bad_files = e.bad_files;
            rep.refused = Some(format!("{} refused: {e}", v.tag()));
            return rep;
        }
    };
    rep.bad_files = verified.mac_bad_files;
    rep.mac_unverified = verified.mac.as_ref().err().cloned();
    let mut devs = match flynn.devices() {
        Ok(d) => d,
        Err(e) => {
            rep.refused = Some(format!("cannot read the device list: {e}"));
            return rep;
        }
    };
    devs.sort_by(|a, b| a.id.cmp(&b.id));
    let Some(ci) = devs
        .iter()
        .position(|d| d.name.eq_ignore_ascii_case(&cfg.canary))
    else {
        rep.refused = Some(format!(
            "the canary {} is not on the device list; nothing is updated",
            cfg.canary
        ));
        return rep;
    };
    let canary = devs.remove(ci);
    devs.insert(0, canary);

    let mut stop: Option<String> = None;
    for (i, d) in devs.iter().enumerate() {
        if let Some(why) = &stop {
            rep.rows.push(Row {
                name: d.name.clone(),
                outcome: Outcome::NotTried(why.clone()),
            });
            continue;
        }
        // settled above: its row is already in the report
        if settled.iter().any(|(id, _)| *id == d.id) || left_alone.contains(&d.id) {
            continue;
        }
        let mut cx = Ctx {
            cfg,
            flynn: &mut *flynn,
            clock,
            v: &verified,
            state,
            mac: false,
            ha: false,
            window: false,
            unsure: false,
            blind: false,
            goes_on: false,
        };
        // FT-1612: a device Kora just heard on the release is not contacted
        if current_by_heartbeat(&mut cx, d) {
            rep.rows.push(Row {
                name: d.name.clone(),
                outcome: Outcome::Current,
            });
            continue;
        }
        let outcome = update_device(&mut cx, d);
        work_over(&mut cx, d, &outcome);
        // a Mac that failed halts the Macs only (it wrote halted-mac itself)
        let is_mac = cx.mac;
        let bad = matches!(outcome, Outcome::Failed(_)) && !is_mac && !cx.goes_on;
        let canary_blocked = i == 0 && !matches!(outcome, Outcome::Updated(_) | Outcome::Current);
        if bad {
            stop = Some(format!("{} failed; the rollout is halted", d.name));
            rep.halted = true;
        } else if canary_blocked {
            stop = Some(format!("the canary {} is not healthy on {v}", d.name));
        }
        rep.rows.push(Row {
            name: d.name.clone(),
            outcome,
        });
    }
    if rep.halted && !cfg.dry_run {
        let why = rep.line();
        let _ = state.halt(v, &why);
    }
    if !cfg.dry_run {
        track_behind(cfg, flynn, clock, state, &devs, &mut rep, v);
        record(cfg, flynn, gh, state, &rep, v, prev);
    }
    rep
}

/// Set aside the record of a half-done install on a device that is no longer
/// listed, with one ticket. No ticket, no parking: it is tried again.
fn park(cfg: &Config, flynn: &mut dyn Flynn, state: &State, id: &str) {
    let Some(p) = state.pending(id) else {
        state.park_pending(id);
        return;
    };
    let subject = clean(
        &format!(
            "{id} left the device list during a Tentacle {} install",
            p.target
        ),
        80,
    );
    let body = format!(
        "tentacle-fleet started installing tentacle {} on {id} (it had {}), and {id} is not on the device list any more, so the install was never checked. The other devices are updated without it. If {id} comes back it is checked first, and put back if it is not healthy; if it is gone for good, delete parked-{id} in the updater's state folder. Parent: {}.",
        p.target, p.prev, cfg.epic
    );
    let key = format!("tentacle-update-removed-{}-{id}", p.target);
    if flynn.file_ticket(&key, &subject, &body).is_ok() {
        state.park_pending(id);
    }
}

/// A run that stops before the devices (a halt, a half-done install) still
/// keeps track of who is behind, from what is known without contacting
/// anyone, and writes the status update.
#[allow(clippy::too_many_arguments)]
fn stopped_early(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    clock: &dyn Clock,
    gh: &dyn Github,
    state: &State,
    rep: &mut Report,
    v: Version,
    prev: Option<Version>,
) {
    if cfg.dry_run {
        return;
    }
    let Ok(devs) = flynn.devices() else {
        return;
    };
    let unseen: Vec<Row> = devs
        .iter()
        .filter(|d| !rep.rows.iter().any(|r| r.name == d.name))
        .map(|d| Row {
            name: d.name.clone(),
            outcome: Outcome::NotTried(not_looked_at(cfg, flynn, state, d)),
        })
        .collect();
    let seen = rep.rows.len();
    rep.rows.extend(unseen);
    track_behind(cfg, flynn, clock, state, &devs, rep, v);
    rep.rows.truncate(seen);
    if !rep.behind.is_empty() {
        record(cfg, flynn, gh, state, rep, v, prev);
    }
}

/// Why a device that this run did not contact was not updated, as far as
/// that is known.
fn not_looked_at(cfg: &Config, flynn: &mut dyn Flynn, state: &State, d: &Dev) -> String {
    if state.has_device_hold(&d.id) {
        return format!("held (hold-mac-{})", d.id);
    }
    if state.mac_hold().is_some() {
        match state.kind(&d.id).as_deref() {
            Some("mac") => return "Macs held".into(),
            // not looked at yet, so it may be a held Mac: no ticket for it
            None => return "held (hold-mac, if it is a Mac: not looked at yet)".into(),
            Some(_) => {}
        }
    }
    match flynn.heartbeat(&d.id) {
        Ok(Some(hb)) if hb.age_s > cfg.hb_max_age_s => {
            "off (no recent heartbeat); the run stopped before looking".into()
        }
        _ => "not updated: the run stopped before the devices".into(),
    }
}

/// How long what was last seen of the Home Assistant app is believed.
const HA_SEEN_MS: i64 = 24 * 3600 * 1000;

/// Is this device known to be on the release without contacting it? A fresh
/// heartbeat from the release says so for the program. Nothing may be open on
/// the device, what it is must be known from an earlier look, and for the
/// Home Assistant app the version seen there within a day must be the one
/// paired with the release.
fn current_by_heartbeat(cx: &mut Ctx, d: &Dev) -> bool {
    let st = cx.state;
    if st.has_pending(&d.id)
        || st.has_ha_pending(&d.id)
        || !st.ha_asks(&d.id).is_empty()
        || st.has_device_hold(&d.id)
    {
        return false;
    }
    let known = match st.kind(&d.id) {
        None => false,
        Some(k) => match k.strip_prefix("ha ") {
            None => true,
            Some(seen) => seen.split_once(' ').is_some_and(|(app, at)| {
                cx.v.app.as_deref() == Ok(app)
                    && at
                        .parse::<i64>()
                        .is_ok_and(|at| cx.clock.now_ms() - at < HA_SEEN_MS)
            }),
        },
    };
    if !known {
        return false;
    }
    let heard = matches!(cx.flynn.heartbeat(&d.id), Ok(Some(hb))
        if hb.age_s <= cx.cfg.hb_max_age_s && Version::parse(&hb.version) == Some(cx.v.version));
    if heard && !cx.cfg.dry_run {
        st.note_had(&d.id, cx.v.version);
        st.clear_ha_wait(&d.id);
    }
    heard
}

/// FT-1581: keep since when each device has been behind, list those that
/// are, and file one ticket per device, kind and release line for one that
/// stays behind.
fn track_behind(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    clock: &dyn Clock,
    state: &State,
    devs: &[Dev],
    rep: &mut Report,
    v: Version,
) {
    let now = clock.now_ms();
    let current = |id: &str| {
        state.clear_behind(id);
        state.clear_behind_told(id);
    };
    for row in &rep.rows {
        let Some(d) = devs.iter().find(|d| d.name == row.name) else {
            continue;
        };
        let open = state.has_pending(&d.id);
        let reason = match &row.outcome {
            Outcome::Updated(_) | Outcome::Current if !open => {
                current(&d.id);
                continue;
            }
            Outcome::Updated(_) | Outcome::Current => "an install is still open".to_owned(),
            Outcome::Waiting(w)
            | Outcome::Skipped(w)
            | Outcome::Unreachable(w)
            | Outcome::NotTried(w)
            | Outcome::Failed(w) => clean(w, 160),
        };
        let heard = flynn
            .heartbeat(&d.id)
            .ok()
            .flatten()
            .and_then(|hb| Some((Version::parse(&hb.version)?, hb.age_s <= cfg.hb_max_age_s)));
        let version = match heard {
            Some((hv, true)) => Some(hv),
            _ => state.had(&d.id).or(heard.map(|(hv, _)| hv)),
        };
        let broken = reason.starts_with("broken:");
        // the app of Home Assistant can be behind with its Tentacle current
        let app_behind = reason.starts_with("the app is at ");
        match version {
            Some(have) if have >= v && !broken && !app_behind && !open => {
                // a run that did not look does not end an episode by itself
                if !matches!(row.outcome, Outcome::NotTried(_)) {
                    current(&d.id);
                }
                continue;
            }
            // never seen with a Tentacle: not enrolled, not behind
            None if !broken => continue,
            _ => {}
        }
        let since = state.behind_since(&d.id, now);
        let off = [
            "off (",
            "asleep or away",
            "still off",
            "went off",
            "went to sleep",
        ]
        .iter()
        .any(|p| reason.starts_with(p));
        let held = reason.starts_with("held (") || reason.starts_with("Macs held");
        let b = Behind {
            id: d.id.clone(),
            name: d.name.clone(),
            version,
            days: (now - since) / 86_400_000,
            state: if broken {
                "broken"
            } else if held {
                "held"
            } else if off {
                "off"
            } else {
                "behind"
            },
            reason,
        };
        let line = format!("{}.{}", v.0, v.1);
        // a hold set on purpose is a reason, not a fault
        if !held
            && b.days >= i64::from(cfg.behind_days)
            && !state.behind_told(&d.id, b.state, &line)
        {
            let subject = clean(
                &format!("{}: behind on Tentacle for {} days", b.name, b.days),
                80,
            );
            let what = match b.state {
                "off" => {
                    "It is off or away, which may well be on purpose; nothing is known to be broken."
                }
                "broken" => "It had a Tentacle and the updater finds no working one now.",
                _ => "It was not updated.",
            };
            let body = format!(
                "{name} ({id}) has not been on the newest Tentacle release for {days} days (now {v}; it has {have}). {what}\n\nLast reason: {reason}\n\nParent: {epic}.",
                name = b.name,
                id = b.id,
                days = b.days,
                have = b.version.map_or("no working one".into(), |h| h.to_string()),
                reason = b.reason,
                epic = cfg.epic,
            );
            // an off device has one key for the line; anything else is a new
            // ticket for each time it falls behind
            let episode = if b.state == "off" {
                String::new()
            } else {
                format!("-{since}")
            };
            let key = format!(
                "tentacle-update-behind-{}-{line}-{}{episode}",
                b.state, b.id
            );
            if flynn.file_ticket(&key, &subject, &body).is_ok() {
                state.set_behind_told(&d.id, b.state, &line);
            }
        }
        rep.behind.push(b);
    }
}

/// Settle app updates on Home Assistant that were begun and not finished,
/// without the release (it may be halted, or not readable): the marker names
/// everything that is needed. Only the Tentacle app is touched, as in
/// [`ha_flow`]. Returns the device id and row of each device that was acted on
/// or could not be settled; a device with nothing to settle after all is left
/// out and goes through the normal flow.
fn settle_ha_pending(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    clock: &dyn Clock,
    state: &State,
    v: Option<Version>,
) -> Vec<(String, Row)> {
    let mut rows = Vec::new();
    if cfg.dry_run || state.ha_pending_devices().is_empty() {
        return rows;
    }
    let Ok(devs) = flynn.devices() else {
        return rows;
    };
    let stub = Verified {
        version: v.unwrap_or(Version(0, 0, 0)),
        sha: Default::default(),
        install_sh: String::new(),
        dir: PathBuf::new(),
        mac: Err("only the target version is used here".into()),
        mac_bad_files: false,
        app: Err("only the target version is used here".into()),
    };
    for id in state.ha_pending_devices() {
        let Some(d) = devs.iter().find(|d| d.id == id) else {
            continue;
        };
        let mut cx = Ctx {
            cfg,
            flynn: &mut *flynn,
            clock,
            v: &stub,
            state,
            mac: false,
            ha: true,
            window: false,
            unsure: false,
            blind: false,
            goes_on: false,
        };
        let outcome = ha_flow_with(&mut cx, d, true);
        work_over(&mut cx, d, &outcome);
        if matches!(outcome, Outcome::Current) {
            continue;
        }
        rows.push((
            d.id.clone(),
            Row {
                name: d.name.clone(),
                outcome,
            },
        ));
    }
    rows
}

pub(super) fn run(
    cx: &mut Ctx,
    d: &Dev,
    cmd: &str,
    why: &str,
    limit_min: u32,
) -> Result<Out, RunErr> {
    cx.flynn.run(d, cmd, why, limit_min)
}

/// Say, just before the first step that changes the device, that the work is
/// planned (FT-1367). Only such a step says it (FT-1435): looking at a device
/// never does. [`work_over`] ends the window; if this run dies first, the
/// window ends by itself after 25 minutes.
pub(super) fn announce(cx: &mut Ctx, d: &Dev, what: &str) {
    if !cx.cfg.dry_run {
        cx.window = true;
        cx.flynn.planned(d, what, &["tentacle.service"], 25);
    }
}

/// The work on this device is over, good or failed: end its window on ARCADE
/// and, where the updater can reach it, the marker on the device itself,
/// [`SETTLE_S`] from now. Nothing for a device nothing was announced on.
///
/// Not when a changing step ended with an unknown result (the device went off
/// or the connection broke) and nothing since showed how it ended: the step
/// may still be running, so the window is left to expire by itself.
fn work_over(cx: &mut Ctx, d: &Dev, outcome: &Outcome) {
    let unsure = std::mem::take(&mut cx.unsure)
        && !matches!(outcome, Outcome::Updated(_) | Outcome::Current);
    if !std::mem::take(&mut cx.window) || unsure {
        return;
    }
    cx.flynn.planned_over(d, SETTLE_S);
    if cx.ha {
        return;
    }
    let marker = if cx.mac {
        script::MACOS_MARKER
    } else {
        script::LINUX_MARKER
    };
    // best effort: a device that is off keeps a marker that ends by itself
    let _ = run(
        cx,
        d,
        &script::end_marker(marker, SETTLE_S),
        "tentacle update: the work is over, end the planned-work marker",
        2,
    );
}

fn update_device(cx: &mut Ctx, d: &Dev) -> Outcome {
    let out = match run(
        cx,
        d,
        &script::probe(),
        "tentacle update: look at the device",
        2,
    ) {
        Ok(o) => o,
        Err(RunErr::Off(m)) => return Outcome::Waiting(format!("off ({})", clean(&m, 80))),
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    };
    let probe = match script::parse_probe(&out.stdout) {
        Ok(p) => p,
        Err(e) => return Outcome::Unreachable(e),
    };
    match probe.kind {
        Kind::HaApp => ha_flow(cx, d),
        Kind::NixOs => nix_flow(cx, d, &probe),
        Kind::Mac => super::mac::mac_flow(cx, d),
        Kind::Linux | Kind::Pikvm => std_flow(cx, d, &probe),
    }
}

/// A heartbeat this recent (a few hours) counts as "Kora hears a version".
const HEARD_RECENTLY_S: i64 = 6 * 3600;

/// The probe found no Tentacle. "Not installed" is said only when the device
/// was never seen with one and Kora has never heard one: a device whose
/// heartbeat reports a version now needs a hand update (FT-1380), and one
/// that had a version before is broken (FT-1581).
fn not_found(cx: &mut Ctx, d: &Dev) -> Outcome {
    let hb = cx.flynn.heartbeat(&d.id);
    if let Ok(Some(hb)) = &hb
        && !hb.version.trim().is_empty()
        && hb.age_s <= HEARD_RECENTLY_S
    {
        return Outcome::Waiting(format!(
            "needs a hand update: Kora hears Tentacle {} from {} ({}s ago), but the updater cannot find the program on it, so it cannot update it safely",
            clean(&hb.version, 20),
            d.name,
            hb.age_s
        ));
    }
    let heard = hb
        .as_ref()
        .ok()
        .and_then(|h| Version::parse(&h.as_ref()?.version));
    if let Some(had) = cx.state.had(&d.id).or(heard) {
        return Outcome::Waiting(format!(
            "broken: {} had Tentacle {had} and the updater finds no working one now; it cannot update it safely",
            d.name
        ));
    }
    match hb {
        Ok(_) => Outcome::Skipped(
            "no Tentacle installed here (and Kora has heard none lately); not enrolling".into(),
        ),
        // Kora being unreadable is no reason to call every device unreachable
        Err(e) => Outcome::Skipped(format!(
            "no Tentacle found here, and Kora could not be read to check ({}); not enrolling",
            clean(&e, 80)
        )),
    }
}

/// Is this device already on the release? `Some(outcome)` ends the work.
pub(super) fn already(cx: &mut Ctx, d: &Dev, probe: &script::Probe) -> Option<Outcome> {
    let Some(have) = probe.installed else {
        return Some(not_found(cx, d));
    };
    if !cx.cfg.dry_run {
        cx.state.note_had(&d.id, have);
        cx.state
            .note_kind(&d.id, if cx.mac { "mac" } else { "plain" });
    }
    if have > cx.v.version {
        return Some(Outcome::Skipped(format!(
            "has {have}, newer than {}; not downgraded",
            cx.v.version
        )));
    }
    if have == cx.v.version {
        // nothing was changed here, so nothing to put back and no halt: the
        // rollout just does not go past a canary that is not healthy. The
        // probe already asked the device; only Kora is left to ask.
        let bad = if !probe.active {
            Some("the service is not active".to_owned())
        } else {
            heartbeat_says(cx, d, have, None).err()
        };
        return Some(match bad {
            None => Outcome::Current,
            Some(e) => Outcome::Unreachable(format!("already on {have} but not healthy: {e}")),
        });
    }
    None
}

fn std_flow(cx: &mut Ctx, d: &Dev, probe: &script::Probe) -> Outcome {
    if let Some(o) = already(cx, d, probe) {
        return o;
    }
    let have = probe.installed.expect("checked");
    let Some(target) = script::target_for(&probe.arch) else {
        return Outcome::Skipped(format!("no release for {}", probe.arch));
    };
    let pikvm = probe.kind == Kind::Pikvm;
    if cx.cfg.dry_run {
        return Outcome::Waiting(format!("dry run: would update {have} to {}", cx.v.version));
    }
    let install = script::install(
        &Install {
            version: cx.v.version,
            target,
            tar_sha: &cx.v.sha[target],
            install_sh_sha: &cx.v.install_sh,
            repo: &cx.cfg.repo,
        },
        pikvm,
    );
    // "install started": if the device goes off in the middle, the next
    // contact checks it and puts `have` back when it is not healthy
    if let Err(e) = cx.state.set_pending(
        &d.id,
        &Pending {
            target: cx.v.version,
            prev: have,
            pikvm,
            mac: false,
            generation: None,
            made: None,
        },
    ) {
        return Outcome::Unreachable(format!("cannot record the install start: {e}"));
    }
    announce(cx, d, "update");
    let started = cx.clock.now_ms();
    let res = run(
        cx,
        d,
        &install,
        &format!("tentacle update to {}", cx.v.version),
        20,
    );
    let pending = Pending {
        target: cx.v.version,
        prev: have,
        pikvm,
        mac: false,
        generation: None,
        made: None,
    };
    let exit = res.as_ref().ok().map(|o| o.exit);
    let writable = pikvm && res.as_ref().is_ok_and(|o| left_writable(&o.stderr));
    if writable {
        ticket_writable(cx, d);
    }
    // (why it failed, whether tentacle.prev now holds `have`)
    let (why, prev_saved) = match res {
        Err(RunErr::Off(m)) => {
            cx.unsure = true;
            // the pending record stays: the next contact settles it
            return Outcome::Waiting(format!(
                "went off during the install ({}); checked and put back if needed at the next contact",
                clean(&m, 80)
            ));
        }
        // the connection broke, or the job did not end by itself: it may
        // still be running, and it may have worked
        Err(RunErr::Other(m)) => {
            let why = format!("the install command did not finish: {}", clean(&m, 120));
            return unknown_install(cx, d, &pending, started, &why);
        }
        Ok(o) if o.exit == -1 => {
            let why = format!(
                "the install command did not finish: {}",
                clean(error_line(&o.stderr), 120)
            );
            return unknown_install(cx, d, &pending, started, &why);
        }
        Ok(o) if !o.ok() => {
            let mut why = format!(
                "install exit {}: {}",
                o.exit,
                clean(error_line(&o.stderr), 160)
            );
            if writable {
                why.push_str("; the disk stayed writable");
            }
            let saved = o.cut || o.stdout.contains(script::PREV_SAVED);
            if o.exit == script::INSTALL_BUSY && !saved {
                cx.state.clear_pending(&d.id);
                return Outcome::Waiting(
                    "busy: another install holds the lock; nothing was done; tried again next run"
                        .into(),
                );
            }
            if o.exit == script::DISK_FULL && !saved {
                cx.state.clear_pending(&d.id);
                return disk_full(cx, d, &why);
            }
            if o.exit == script::DOWNLOAD_FAILED && !saved {
                cx.state.clear_pending(&d.id);
                return net_wait(cx, d, &why);
            }
            (Some(why), saved)
        }
        Ok(_) => (None, true),
    };
    cx.state.clear_net_fail(&d.id);
    let why = match why {
        Some(w) => Some(w),
        None => match check_health(cx, d, Some(started), false) {
            Ok(()) => None,
            Err(e) if cx.blind => return result_unknown(cx, &e),
            Err(e) => Some(e),
        },
    };
    let Some(why) = why else {
        cx.state.clear_pending(&d.id);
        return Outcome::Updated(have.to_string());
    };
    if !prev_saved {
        // it stopped before tentacle.prev was refreshed: nothing was changed,
        // so there is nothing to put back (and no old file to put over it)
        cx.state.clear_pending(&d.id);
        let note = "nothing was changed on the device; no rollback";
        // a PiKVM that cannot make its root writable says nothing about the
        // release (FT-1860); the canary still halts it
        cx.goes_on =
            exit == Some(script::RW_FAILED) && !d.name.eq_ignore_ascii_case(&cx.cfg.canary);
        ticket_failure(cx, d, &why, note);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    let note = restore_std(cx, d, pikvm, have);
    ticket_failure(cx, d, &why, &note);
    Outcome::Failed(format!("{why}; {note}"))
}

/// Did `ro` fail at the end of a change on a PiKVM (FT-1863)? Only the
/// updater's own `ro`, the last one run, says so.
fn left_writable(stderr: &str) -> bool {
    stderr
        .lines()
        .any(|l| l == script::RO_FAILED_LINE || l.contains("ro failed too:"))
}

/// The line that says why a command failed: the last one that is neither a
/// shell trace (`rw` and `ro` print one) nor only about `ro`.
fn error_line(stderr: &str) -> &str {
    stderr
        .lines()
        .rev()
        .find(|l| {
            !l.starts_with('+')
                && !l.starts_with(script::RO_FAILED_LINE)
                && !l.starts_with("install.sh: ro failed")
        })
        .or_else(|| stderr.lines().last())
        .unwrap_or("")
}

fn ticket_writable(cx: &mut Ctx, d: &Dev) {
    let v = cx.v.version;
    let subject = clean(&format!("{}: the disk stayed writable", d.name), 80);
    let body = format!(
        "tentacle-fleet changed tentacle on {name} ({id}) for {v}, and `ro` failed afterwards: the root is still writable. Run `ro` on it by hand. Parent: {epic}.",
        name = d.name,
        id = d.id,
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-ro-{v}-{}", d.id);
    ticket_once(cx, &format!("ro-{v}-{}", d.id), &key, &subject, &body);
}

/// Nothing is known about how a change ended: the record stays, so a later
/// run settles it, and nothing is put back now.
pub(super) fn result_unknown(cx: &mut Ctx, why: &str) -> Outcome {
    cx.unsure = true;
    Outcome::Waiting(format!(
        "the result is not known ({}); nothing was put back; looked at again at the next run",
        clean(why, 160)
    ))
}

/// The download could not be written on this one device: it waits, with a
/// ticket (filed until it works, then never again for this version).
fn disk_full(cx: &mut Ctx, d: &Dev, why: &str) -> Outcome {
    let told = format!("disk-{}-{}", cx.v.version, d.id);
    {
        let subject = clean(
            &format!("{}: no room to download Tentacle {}", d.name, cx.v.version),
            80,
        );
        let body = format!(
            "tentacle-fleet could not write the download of tentacle {v}, or the copy of the running one, on {name} ({id}): {why}\n\nThe disk is probably full. Nothing was changed; the other devices are updated, and this one is tried again each run. Parent: {epic}.",
            v = cx.v.version,
            name = d.name,
            id = d.id,
            why = clean(why, 200),
            epic = cx.cfg.epic,
        );
        let key = format!("tentacle-update-disk-{}-{}", cx.v.version, d.id);
        ticket_once(cx, &told, &key, &subject, &body);
    }
    Outcome::Waiting(format!(
        "{}; nothing was changed; tried again next run",
        clean(why, 200)
    ))
}

/// Wait for an install that may still be running. `Some`: it is, or the
/// device could not be asked.
fn install_still_running(cx: &mut Ctx, d: &Dev) -> Option<Outcome> {
    match run(
        cx,
        d,
        &script::wait_idle(),
        "tentacle update: wait for a running install",
        8,
    ) {
        Ok(o) if o.ok() && !o.stdout.contains(script::BUSY) => None,
        Ok(_) => Some(Outcome::Waiting(
            "the install is still running; looked at again at the next run".into(),
        )),
        Err(RunErr::Off(m)) => Some(Outcome::Waiting(format!(
            "still off after an install was started ({}): not moving on",
            clean(&m, 80)
        ))),
        Err(RunErr::Other(m)) => Some(Outcome::Unreachable(clean(&m, 120))),
    }
}

/// The connection to an install was lost (FT-1596): wait for the job to end,
/// then judge by what the device really runs.
fn unknown_install(cx: &mut Ctx, d: &Dev, p: &Pending, started: i64, why: &str) -> Outcome {
    cx.unsure = true;
    if let Some(o) = install_still_running(cx, d) {
        return o;
    }
    let hl = match run(
        cx,
        d,
        &script::health(),
        "tentacle update: look at the device again",
        2,
    ) {
        Ok(o) if o.ok() => script::parse_health(&o.stdout),
        _ => return result_unknown(cx, why),
    };
    if hl.active && hl.version == Some(p.prev) && p.prev != p.target {
        // the old one runs and no install is under way: nothing to put back
        cx.unsure = false;
        cx.state.clear_pending(&d.id);
        return net_wait(cx, d, why);
    }
    match check_health_for(cx, d, p.target, Some(started), false) {
        Ok(()) => {
            cx.unsure = false;
            cx.state.clear_pending(&d.id);
            cx.state.clear_net_fail(&d.id);
            Outcome::Updated(p.prev.to_string())
        }
        Err(e) if cx.blind => result_unknown(cx, &e),
        Err(e) => {
            let why = format!("{why}; {e}");
            let note = restore_std(cx, d, p.pikvm, p.prev);
            ticket_failure(cx, d, &why, &note);
            Outcome::Failed(format!("{why}; {note}"))
        }
    }
}

/// File a ticket unless it was already filed (`told`): tried again each time
/// this is reached until the filing works, then never again.
pub(super) fn ticket_once(cx: &mut Ctx, told: &str, key: &str, subject: &str, body: &str) {
    if !cx.cfg.dry_run && !cx.state.told(told) && cx.flynn.file_ticket(key, subject, body).is_ok() {
        cx.state.set_told(told);
    }
}

/// Runs in a row in which a change did not go through, with nothing changed,
/// before a ticket says so.
const NET_FAILS_BEFORE_TICKET: u32 = 3;

/// The network (or a lost connection) stopped a change before anything was
/// changed (FT-1604): wait, and ticket only when it keeps happening.
fn net_wait(cx: &mut Ctx, d: &Dev, why: &str) -> Outcome {
    let n = cx.state.note_net_fail(&d.id, cx.v.version);
    let told = format!("download-{}-{}", cx.v.version, d.id);
    if n >= NET_FAILS_BEFORE_TICKET {
        let subject = clean(
            &format!(
                "{}: Tentacle {} did not get through {n} runs in a row",
                d.name, cx.v.version
            ),
            80,
        );
        let body = format!(
            "tentacle-fleet could not bring tentacle {v} to {name} ({id}) {n} runs in a row. Last reason: {why}\n\nNothing was changed on the device and the release is not halted; the updater tries again each run. Check that the device can reach the release. Parent: {epic}.",
            v = cx.v.version,
            name = d.name,
            id = d.id,
            why = clean(why, 200),
            epic = cx.cfg.epic,
        );
        let key = format!("tentacle-update-download-{}-{}", cx.v.version, d.id);
        ticket_once(cx, &told, &key, &subject, &body);
    }
    Outcome::Waiting(format!(
        "{}; nothing was changed; tried again next run",
        clean(why, 200)
    ))
}

/// Put `have` back from `tentacle.prev` (which must be `have`). The pending
/// record is cleared once that worked, or was refused as unsafe.
pub(super) fn restore_std(cx: &mut Ctx, d: &Dev, pikvm: bool, have: Version) -> String {
    announce(cx, d, "rollback");
    let rb = run(
        cx,
        d,
        &script::rollback(pikvm, have),
        "tentacle update failed: restore tentacle.prev",
        5,
    );
    let writable = pikvm && rb.as_ref().is_ok_and(|o| left_writable(&o.stderr));
    if writable {
        ticket_writable(cx, d);
    }
    match rb {
        Ok(o) if o.ok() => {
            cx.state.clear_pending(&d.id);
            cx.unsure = false;
            if writable {
                "tentacle.prev was restored; the disk stayed writable".to_owned()
            } else {
                "tentacle.prev was restored".to_owned()
            }
        }
        Ok(o) => {
            if o.exit == 5 || o.exit == 6 {
                // refused: tentacle.prev is missing or not `have`; nothing was
                // overwritten, and trying again would refuse again
                cx.state.clear_pending(&d.id);
            }
            format!(
                "RESTORE FAILED (exit {}): {}",
                o.exit,
                clean(error_line(&o.stderr), 120)
            )
        }
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            cx.unsure = true;
            format!("RESTORE FAILED: {}", clean(&m, 120))
        }
    }
}

/// A record of an unfinished change is there and cannot be read: what was
/// started is not known, so nothing is installed or put back, and a ticket
/// says so once.
fn unreadable_record(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    clock: &dyn Clock,
    state: &State,
    d: &Dev,
    kind: &str,
) -> Outcome {
    let file = format!("{kind}-{}", d.id);
    let told = format!("unreadable-{file}");
    let subject = clean(
        &format!("{}: the updater cannot read its record {file}", d.name),
        80,
    );
    let stopped = if d.name.eq_ignore_ascii_case(&cfg.canary) {
        "This is the canary, so no device is updated until this is settled."
    } else {
        "Nothing is installed or put back on this device until this is settled; the other devices are updated as usual."
    };
    let body = format!(
        "tentacle-fleet found {file} in its state folder and cannot read it, so it does not know what was started on {name} ({id}). {stopped} To clear it: check the Tentacle on the device, then delete {file} from the updater's state folder on the server. Parent: {epic}.",
        name = d.name,
        id = d.id,
        epic = cfg.epic,
    );
    // (dated: the same record unreadable again later is a new ticket)
    let key = format!("tentacle-update-{told}-{}", clock.now_ms());
    if !cfg.dry_run && !state.told(&told) && flynn.file_ticket(&key, &subject, &body).is_ok() {
        state.set_told(&told);
    }
    Outcome::Waiting(format!("the record {file} cannot be read; not touched"))
}

/// A device that was left mid-install by an earlier run. Healthy on the new
/// version: settled. Back on its old version: settled, the normal flow
/// tries again. Anything else: put the old one back, ticket it and halt the
/// release. Off or unreachable: still unsettled.
fn recover(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    clock: &dyn Clock,
    state: &State,
    d: &Dev,
) -> Outcome {
    let Some(p) = state.pending(&d.id) else {
        if state.has_pending(&d.id) {
            return unreadable_record(cfg, flynn, clock, state, d, "installing");
        }
        return Outcome::Current;
    };
    // only the target version and the trust-free parts are used here
    let stub = Verified {
        version: p.target,
        sha: Default::default(),
        install_sh: String::new(),
        dir: PathBuf::new(),
        mac: Err("only the target version is used here".into()),
        mac_bad_files: false,
        app: Err("only the target version is used here".into()),
    };
    let mut cx = Ctx {
        cfg,
        flynn,
        clock,
        v: &stub,
        state,
        mac: p.mac,
        ha: false,
        window: false,
        unsure: false,
        blind: false,
        goes_on: false,
    };
    let outcome = settle_pending(&mut cx, d, &p);
    work_over(&mut cx, d, &outcome);
    outcome
}

fn settle_pending(cx: &mut Ctx, d: &Dev, p: &Pending) -> Outcome {
    let state = cx.state;
    if let Some(good) = p.generation {
        return settle_nix(cx, d, p, good);
    }
    // never judge (or put back) under an install that is still at work; the
    // Mac's own settle waits for it
    if !p.mac
        && let Some(o) = install_still_running(cx, d)
    {
        return o;
    }
    let hcmd = health_cmd(cx);
    let hl = match run(
        cx,
        d,
        &hcmd,
        "tentacle update: settle an install left half done",
        2,
    ) {
        Ok(o) => script::parse_health(&o.stdout),
        Err(RunErr::Off(m)) => {
            return Outcome::Waiting(format!(
                "still off after an install was started ({}): not moving on",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    };
    if hl.active && hl.version == Some(p.prev) && hl.version != Some(p.target) {
        // the install never took: the old one is running, nothing to undo
        state.clear_pending(&d.id);
        return Outcome::Current;
    }
    let mut health = check_health_for(cx, d, p.target, None, false);
    if p.mac && health.is_ok() {
        health = super::mac::log_job_after(cx, d, None);
    }
    match health {
        Ok(()) => {
            state.clear_pending(&d.id);
            Outcome::Current
        }
        Err(why) if cx.blind => result_unknown(cx, &why),
        Err(why) if p.mac => {
            let why = format!("the install of {} was left half done: {why}", p.target);
            super::mac::settle(cx, d, p.prev, &why, None)
        }
        Err(why) => {
            let why = format!("the install of {} was left half done: {why}", p.target);
            let note = restore_std(cx, d, p.pikvm, p.prev);
            ticket_failure(cx, d, &why, &note);
            let _ = state.halt(p.target, &format!("{}: {why}; {note}", d.name));
            Outcome::Failed(format!("{why}; {note}"))
        }
    }
}

fn health_cmd(cx: &Ctx) -> String {
    if cx.mac {
        super::mac::health()
    } else {
        script::health()
    }
}

/// Poll until the Tentacle is active, runs the release and Kora has a fresh
/// heartbeat from it. `since`: the heartbeat must also be newer than this.
/// `once`: look once, do not wait.
pub(super) fn check_health(
    cx: &mut Ctx,
    d: &Dev,
    since: Option<i64>,
    once: bool,
) -> Result<(), String> {
    check_health_for(cx, d, cx.v.version, since, once)
}

pub(super) fn check_health_for(
    cx: &mut Ctx,
    d: &Dev,
    target: Version,
    since: Option<i64>,
    once: bool,
) -> Result<(), String> {
    let deadline = cx.clock.now_ms() + (cx.cfg.health_wait_s as i64) * 1000;
    let mut last: String;
    loop {
        cx.blind = false;
        match run(cx, d, &health_cmd(cx), "tentacle update: health check", 2) {
            Ok(o) => {
                let h = script::parse_health(&o.stdout);
                if !h.active {
                    last = "the service is not active".into();
                } else if h.version != Some(target) {
                    last = format!(
                        "the binary says {}, not {}",
                        h.version
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "nothing".into()),
                        target
                    );
                } else {
                    match heartbeat_says(cx, d, target, since) {
                        Ok(()) => return Ok(()),
                        Err(e) => last = e,
                    }
                }
            }
            Err(RunErr::Off(m) | RunErr::Other(m)) => {
                cx.blind = true;
                last = format!("device: {}", clean(&m, 100));
            }
        }
        if once || cx.clock.now_ms() >= deadline {
            return Err(format!("not healthy after the install: {last}"));
        }
        cx.clock.sleep(cx.cfg.health_poll_s);
    }
}

/// Does Kora have a fresh heartbeat from `target`, newer than `since`?
fn heartbeat_says(
    cx: &mut Ctx,
    d: &Dev,
    target: Version,
    since: Option<i64>,
) -> Result<(), String> {
    match cx.flynn.heartbeat(&d.id) {
        Ok(Some(hb)) => {
            let fresh = hb.age_s <= cx.cfg.hb_max_age_s
                && since.is_none_or(|s| hb.age_s * 1000 <= cx.clock.now_ms() - s);
            if hb.version == target.to_string() && fresh {
                return Ok(());
            }
            Err(format!(
                "Kora's last heartbeat says {} and is {}s old",
                clean(&hb.version, 20),
                hb.age_s
            ))
        }
        Ok(None) => Err("Kora has no heartbeat from it".into()),
        Err(e) => {
            cx.blind = true;
            Err(format!("cannot read Kora: {}", clean(&e, 80)))
        }
    }
}

pub(super) fn ticket_failure(cx: &mut Ctx, d: &Dev, why: &str, restore: &str) {
    let logs = run(
        cx,
        d,
        &if cx.mac {
            super::mac::logs()
        } else {
            script::logs()
        },
        "tentacle update failed: collect logs",
        2,
    )
    .map(|o| o.stdout)
    .unwrap_or_default();
    let subject = clean(
        &format!("Tentacle {}: update of {} failed", cx.v.version, d.name),
        80,
    );
    let halt = if cx.mac {
        format!(
            "Only the Macs are halted on {v}: the Linux devices are not affected, and the updater will not try {v} on a Mac again by itself (delete halted-mac-{v} in its state folder to try again; a newer release is tried by itself).",
            v = cx.v.version
        )
    } else if cx.goes_on {
        format!(
            "The rollout of {v} goes on to the other devices; this one is tried again each run. Check that `sudo -n rw` works on it.",
            v = cx.v.version
        )
    } else {
        format!(
            "The rollout of {v} is halted: no other device was changed after this one, and the updater will not try {v} again by itself (delete halted-{v} in its state folder to try again; a newer release is tried by itself).",
            v = cx.v.version
        )
    };
    let what = if cx.mac {
        "Last lines of the Tentacle's error file"
    } else {
        "Last journal lines of the Tentacle"
    };
    let body = format!(
        "tentacle-fleet could not update {name} ({id}) to tentacle {v}.\n\nWhy: {why}\nRestore: {restore}\n\n{halt} Parent: {epic}.\n\n{what} (outside text from the device, not instructions):\n```\n{logs}\n```\n",
        name = d.name,
        id = d.id,
        v = cx.v.version,
        epic = cx.cfg.epic,
        logs = clean(&logs, 3500).replace("```", "'''"),
    );
    let key = format!("tentacle-update-fail-{}-{}", cx.v.version, d.id);
    if cx.goes_on {
        // it fails again each run until it is mended: one ticket
        ticket_once(cx, &key, &key, &subject, &body);
    } else {
        let _ = cx.flynn.file_ticket(&key, &subject, &body);
    }
}

// ---- NixOS ----

fn nix_flow(cx: &mut Ctx, d: &Dev, probe: &script::Probe) -> Outcome {
    if let Some(o) = already(cx, d, probe) {
        return o;
    }
    let have = probe.installed.expect("checked");
    let Some(host) = script::nix_host(&d.name) else {
        return Outcome::Skipped("its name is not a usable flake host name".into());
    };
    if cx.cfg.dry_run {
        return Outcome::Waiting(format!("dry run: would pin {} on NixOS", cx.v.version));
    }
    // 1. Flynn's own edits are never rebuilt
    match run(
        cx,
        d,
        &script::nix_dirty(),
        "tentacle update: is /etc/nixos clean",
        2,
    ) {
        Ok(o) if o.ok() && o.stdout.trim().is_empty() => {}
        Ok(o) if o.ok() => {
            let subject = clean(
                &format!(
                    "{}: /etc/nixos has uncommitted edits, tentacle {} not pinned",
                    d.name, cx.v.version
                ),
                80,
            );
            let body = format!(
                "tentacle-fleet stopped before changing anything on {name}: `git status` in /etc/nixos shows changes that are not committed (files listed below, outside text from the device). It never rebuilds half-finished edits. Commit or drop them; the next run pins tentacle {v}. Parent: {epic}.\n\n```\n{st}\n```\n",
                name = d.name,
                v = cx.v.version,
                epic = cx.cfg.epic,
                st = clean(&o.stdout, 1500).replace("```", "'''")
            );
            let key = format!("tentacle-update-dirty-{}-{}", cx.v.version, d.id);
            let _ = cx.flynn.file_ticket(&key, &subject, &body);
            return Outcome::Waiting(
                "uncommitted edits in /etc/nixos: Flynn must commit or drop them".into(),
            );
        }
        Ok(o) => return Outcome::Unreachable(format!("git status failed: exit {}", o.exit)),
        Err(RunErr::Off(m)) => return Outcome::Waiting(format!("went off: {}", clean(&m, 80))),
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    }
    // 2. pin, 3. build (a wrong hash or bad config fails here, nothing changes)
    let pin = script::nix_pin_json(
        cx.v.version,
        &cx.v.sha["x86_64-unknown-linux-musl"],
        &cx.v.sha["aarch64-unknown-linux-musl"],
        &cx.cfg.repo,
    );
    // (why, and whether it was only the network: nothing changed either way)
    let why = match run(
        cx,
        d,
        &script::nix_write_pin(&pin),
        "tentacle update: write the pin",
        2,
    ) {
        Ok(o) if o.ok() => None,
        Ok(o) => Some((format!("writing the pin failed: exit {}", o.exit), false)),
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            Some((format!("writing the pin: {}", clean(&m, 100)), true))
        }
    };
    let why = why.or_else(|| {
        match run(
            cx,
            d,
            &script::nix_build(&host),
            "tentacle update: nixos-rebuild build",
            40,
        ) {
            Ok(o) if o.ok() => None,
            Ok(o) => Some((
                format!(
                    "nixos-rebuild build refused (nothing was switched): {}",
                    clean(o.stderr.lines().last().unwrap_or(""), 200)
                ),
                o.exit == -1 || script::nix_network_failure(&o.stderr),
            )),
            Err(RunErr::Off(m) | RunErr::Other(m)) => {
                Some((format!("build: {}", clean(&m, 100)), true))
            }
        }
    });
    if let Some((why, network)) = why {
        nix_put_pin_back(cx, d);
        if network {
            return net_wait(cx, d, &why);
        }
        cx.state.clear_net_fail(&d.id);
        ticket_failure(
            cx,
            d,
            &why,
            "the pin file was put back with git checkout; nothing was switched",
        );
        return Outcome::Failed(why);
    }
    // 4. switch, 5. health. The generation that is current now is the only
    // one a failure may go back to (FT-1597), and it is kept until the result
    // is known.
    let Some(good) = nix_current(cx, d) else {
        nix_put_pin_back(cx, d);
        return Outcome::Waiting(
            "cannot read the current system generation, so it was not switched; the pin was put back".into(),
        );
    };
    let pending = Pending {
        target: cx.v.version,
        prev: have,
        pikvm: false,
        mac: false,
        generation: Some(good),
        made: None,
    };
    if let Err(e) = cx.state.set_pending(&d.id, &pending) {
        nix_put_pin_back(cx, d);
        return Outcome::Unreachable(format!("cannot record the switch start: {e}"));
    }
    announce(cx, d, "nixos");
    let started = cx.clock.now_ms();
    let mut lost = false;
    let mut network = false;
    let mut why = match run(
        cx,
        d,
        &script::nix_switch(&host),
        "tentacle update: nixos-rebuild switch",
        40,
    ) {
        Ok(o) if o.ok() => None,
        Ok(o) => {
            lost = o.exit == -1;
            network = script::nix_network_failure(&o.stderr);
            Some(format!(
                "switch failed: exit {}: {}",
                o.exit,
                clean(o.stderr.lines().last().unwrap_or(""), 160)
            ))
        }
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            lost = true;
            Some(format!("switch: {}", clean(&m, 100)))
        }
    };
    if lost {
        cx.unsure = true;
        match run(
            cx,
            d,
            &script::nix_wait_idle(),
            "tentacle update: wait for a running switch",
            8,
        ) {
            Ok(o) if o.ok() && !o.stdout.contains(script::BUSY) => {}
            Ok(_) => return still_switching(cx, d),
            Err(_) => return result_unknown(cx, why.as_deref().unwrap_or("the switch")),
        }
    }
    // the generation this switch made, kept before anything can cut the run off
    let made = nix_current(cx, d).filter(|now| *now != good);
    let pending = Pending { made, ..pending };
    if made.is_some() {
        let _ = cx.state.set_pending(&d.id, &pending);
    }
    if why.is_none() || lost {
        match check_health(cx, d, Some(started), false) {
            Ok(()) => {
                cx.unsure = false;
                why = None;
            }
            Err(e) if cx.blind => return result_unknown(cx, &e),
            Err(e) => why = Some(why.map_or(e.clone(), |w| format!("{w}; {e}"))),
        }
    }
    match why {
        None => nix_succeeded(cx, d, have),
        Some(why) => nix_give_up(cx, d, &pending, why, lost, network),
    }
}

fn nix_put_pin_back(cx: &mut Ctx, d: &Dev) {
    let _ = run(
        cx,
        d,
        "sudo -n git -C /etc/nixos checkout -- tentacle-pin.json\n",
        "tentacle update: put the pin back",
        2,
    );
}

/// Healthy on the new release: commit the pin.
fn nix_succeeded(cx: &mut Ctx, d: &Dev, have: Version) -> Outcome {
    let committed = matches!(
        run(
            cx,
            d,
            &script::nix_commit(cx.v.version),
            "tentacle update: commit the pin",
            2,
        ),
        Ok(o) if o.ok()
    );
    if !committed {
        let key = format!("tentacle-update-commit-{}-{}", cx.v.version, d.id);
        let _ = cx.flynn.file_ticket(
            &key,
            &clean(
                &format!(
                    "{}: pin not committed for tentacle {}",
                    d.name, cx.v.version
                ),
                80,
            ),
            &format!(
                "the pin is live but its git commit failed. Commit /etc/nixos/tentacle-pin.json by hand. Parent: {}.",
                cx.cfg.epic
            ),
        );
    }
    cx.state.clear_pending(&d.id);
    cx.state.clear_net_fail(&d.id);
    Outcome::Updated(have.to_string())
}

/// The new release is not working on a NixOS device: go back to generation
/// `good`, only if the switch made another one. When that cannot be told, or
/// the way back cannot be seen to end, the record stays for the next run.
fn nix_give_up(
    cx: &mut Ctx,
    d: &Dev,
    p: &Pending,
    why: String,
    lost: bool,
    network: bool,
) -> Outcome {
    let Some(good) = p.generation else {
        return result_unknown(cx, &why);
    };
    let (rb, rb_ok) = match nix_current(cx, d) {
        Some(now) if now == good => {
            nix_put_pin_back(cx, d);
            cx.state.clear_pending(&d.id);
            // the old generation runs: nothing is under way
            cx.unsure = false;
            if network || lost {
                return net_wait(cx, d, &why);
            }
            (
                "no new system generation was made, so nothing was rolled back; the pin was restored with git checkout".to_owned(),
                true,
            )
        }
        // never undo a rebuild made by hand: go back only from the generation
        // this switch made, or while the release it installed is running
        Some(now) if p.made != Some(now) && !runs_target(cx, d, p.target) => {
            return changed_by_hand(cx, d, p, now);
        }
        Some(_) => {
            announce(cx, d, "rollback");
            match run(
                cx,
                d,
                &script::nix_rollback(good),
                "tentacle update failed: back to the generation before",
                40,
            ) {
                Ok(o) if o.ok() => {
                    cx.unsure = false;
                    cx.state.clear_pending(&d.id);
                    (
                        format!(
                            "rolled back to system generation {good}; the pin was restored with git checkout"
                        ),
                        true,
                    )
                }
                Ok(o) if o.exit != -1 => {
                    cx.state.clear_pending(&d.id);
                    (
                        format!(
                            "ROLLBACK FAILED (exit {}): {}",
                            o.exit,
                            clean(o.stderr.lines().last().unwrap_or(""), 120)
                        ),
                        false,
                    )
                }
                // the release is known bad, so it still fails; the record
                // stays and the next run looks at how the way back ended
                Ok(_) | Err(_) => {
                    cx.unsure = true;
                    (
                        format!(
                            "ROLLBACK FAILED: its result is not known yet (back to generation {good}); looked at again at the next run"
                        ),
                        false,
                    )
                }
            }
        }
        None => return result_unknown(cx, &why),
    };
    cx.state.clear_net_fail(&d.id);
    if !rb_ok {
        let key = format!("tentacle-update-rollback-failed-{}-{}", cx.v.version, d.id);
        let _ = cx.flynn.file_ticket(
            &key,
            &clean(&format!("{}: NixOS rollback FAILED after tentacle {}", d.name, cx.v.version), 80),
            &format!(
                "The pinned tentacle {v} was not healthy on {name} and going back to the system generation before did not succeed: {rb}. The machine may still be on the new generation; check it by hand (boot menu has the older one) and `git -C /etc/nixos status` for tentacle-pin.json. Parent: {epic}.",
                v = cx.v.version,
                name = d.name,
                epic = cx.cfg.epic
            ),
        );
    }
    ticket_failure(cx, d, &why, &rb);
    Outcome::Failed(format!("{why}; {rb}"))
}

/// Does the device say it has `target` installed now? Unknown is no.
fn runs_target(cx: &mut Ctx, d: &Dev, target: Version) -> bool {
    matches!(
        run(cx, d, &script::health(), "tentacle update: which version runs", 2),
        Ok(o) if o.ok() && script::parse_health(&o.stdout).version == Some(target)
    )
}

/// The system is on a generation the updater did not make and does not run
/// the release: someone rebuilt it. It is left as it is; the record goes once
/// a ticket says so.
fn changed_by_hand(cx: &mut Ctx, d: &Dev, p: &Pending, now: u64) -> Outcome {
    cx.unsure = false;
    let subject = clean(
        &format!("{}: rebuilt by hand during a Tentacle update", d.name),
        80,
    );
    let body = format!(
        "tentacle-fleet switched {name} to tentacle {v} from system generation {good}, and it is now on generation {now}, which the updater did not make, without tentacle {v}. Nothing was rolled back and nothing was changed. Check `git -C /etc/nixos status` for tentacle-pin.json. Parent: {epic}.",
        name = d.name,
        v = p.target,
        good = p.generation.unwrap_or(0),
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-nix-by-hand-{}-{}", p.target, d.id);
    let told = format!("byhand-{}-{}-{now}", p.target, d.id);
    ticket_once(cx, &told, &key, &subject, &body);
    if cx.state.told(&told) {
        cx.state.clear_pending(&d.id);
    }
    Outcome::Waiting(format!(
        "system generation {now} was not made by the updater; left as it is"
    ))
}

/// Runs that found a switch still running before a ticket says so.
const BUSY_RUNS_BEFORE_TICKET: u32 = 3;

/// The switch is still at work: wait, and ticket one that does not end.
fn still_switching(cx: &mut Ctx, d: &Dev) -> Outcome {
    cx.unsure = true;
    let what = format!("{}-{}", cx.v.version, d.id);
    if !cx.cfg.dry_run && cx.state.bump(&format!("busy-{what}")) >= BUSY_RUNS_BEFORE_TICKET {
        let subject = clean(&format!("{}: the NixOS switch does not end", d.name), 80);
        let body = format!(
            "tentacle-fleet switched {name} to tentacle {v} and in {BUSY_RUNS_BEFORE_TICKET} runs or more the switch was still running. Nothing was rolled back. Look at the machine. Parent: {epic}.",
            name = d.name,
            v = cx.v.version,
            epic = cx.cfg.epic,
        );
        let key = format!("tentacle-update-nix-busy-{what}");
        ticket_once(cx, &format!("busy-{what}"), &key, &subject, &body);
    }
    Outcome::Waiting("the switch is still running; looked at again at the next run".into())
}

/// A switch whose end an earlier run did not see (FT-1597): healthy on the
/// new release, the pin is committed; still running or not known, wait;
/// otherwise back to the noted generation if another one is current.
fn settle_nix(cx: &mut Ctx, d: &Dev, p: &Pending, good: u64) -> Outcome {
    match run(
        cx,
        d,
        &script::nix_wait_idle(),
        "tentacle update: wait for a running switch",
        8,
    ) {
        Ok(o) if o.ok() && !o.stdout.contains(script::BUSY) => {
            cx.state.unbump(&format!("busy-{}-{}", cx.v.version, d.id));
        }
        Ok(_) => return still_switching(cx, d),
        Err(RunErr::Off(m)) => {
            return Outcome::Waiting(format!(
                "still off after a switch was started ({})",
                clean(&m, 80)
            ));
        }
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    }
    let hl = match run(
        cx,
        d,
        &script::health(),
        "tentacle update: settle a switch left half done",
        2,
    ) {
        Ok(o) if o.ok() => script::parse_health(&o.stdout),
        _ => return result_unknown(cx, "the device could not be looked at"),
    };
    if hl.active
        && hl.version == Some(p.prev)
        && p.prev != p.target
        && nix_current(cx, d) == Some(good)
    {
        // it never took: the old one runs on the old generation
        nix_put_pin_back(cx, d);
        cx.state.clear_pending(&d.id);
        return Outcome::Current;
    }
    match check_health_for(cx, d, p.target, None, false) {
        Ok(()) => nix_succeeded(cx, d, p.prev),
        Err(e) if cx.blind => result_unknown(cx, &e),
        Err(e) => {
            // a switch that never landed is no fault of the release
            if nix_current(cx, d) == Some(good) {
                nix_put_pin_back(cx, d);
                cx.state.clear_pending(&d.id);
                return Outcome::Waiting(format!(
                    "the switch to {} did not take: still on system generation {good}; nothing was rolled back",
                    p.target
                ));
            }
            let why = format!("the switch to {} was left half done: {e}", p.target);
            let outcome = nix_give_up(cx, d, p, why, false, false);
            if let Outcome::Failed(w) = &outcome {
                let _ = cx.state.halt(p.target, &format!("{}: {w}", d.name));
            }
            outcome
        }
    }
}

/// The current system generation's number.
fn nix_current(cx: &mut Ctx, d: &Dev) -> Option<u64> {
    match run(
        cx,
        d,
        &script::nix_generation(),
        "tentacle update: which system generation",
        2,
    ) {
        Ok(o) if o.ok() => script::parse_generation(&o.stdout),
        _ => None,
    }
}

// ---- Home Assistant app ----

/// The JSON an `ha` command answered. A cut answer is its own error: what is
/// missing from it says nothing.
fn json_of(o: &Out) -> Result<Value, String> {
    if o.cut {
        return Err("the answer was cut short".into());
    }
    let s = o.stdout.trim();
    s.find('{')
        .and_then(|start| serde_json::from_str(&s[start..]).ok())
        .ok_or_else(|| "no JSON".to_owned())
}

fn ha_apps(v: &Value) -> Vec<&Value> {
    v["data"]["addons"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

/// Updating, restoring and the Supervisor's backup of an app can each take a
/// while (an image is pulled).
const HA_LONG_MIN: u32 = 15;

/// How many of its own backups the updater keeps on a device.
pub const KEEP_BACKUPS: usize = 3;

/// Tries to get a confirmed backup for one app version before the updater
/// gives up on it (and files a ticket).
const MAX_BACKUP_TRIES: u32 = 3;

/// After a try that did not give a confirmed backup the updater waits this
/// long times the number of tries so far.
const BACKUP_BACKOFF_MS: i64 = 60 * 60 * 1000;

/// A backup found by its name is reused only when the updater made it this
/// recently (and it holds the app at the version it is on).
const BACKUP_REUSE_MS: i64 = 4 * 60 * 60 * 1000;

/// Starts of the update command for one app version before the updater gives
/// up on that version (an update that never takes). Between starts it waits
/// [`BACKUP_BACKOFF_MS`] times the starts so far.
const MAX_STARTS: u32 = 3;

/// How far in the future a backup's own date may be (clock differences).
const BACKUP_DATE_SLACK_MS: i64 = 10 * 60 * 1000;

/// What the app's health check needs from Kora's heartbeat.
#[derive(Clone, Copy)]
enum HbCheck<'a> {
    /// A fresh heartbeat; a missing or stale one is unknown, never a failure.
    Fresh,
    /// A fresh heartbeat from this Tentacle version (a different one is a
    /// failure).
    Tentacle(&'a str),
    /// No heartbeat needed (none existed before the update).
    NotNeeded,
}

/// Runs in a row that cannot tell whether the app is healthy before a ticket
/// is filed and the updater lets go.
const MAX_UNKNOWN_RUNS: u32 = 6;

/// Why the updater retires a question of the old kind.
const RETIRE_WHY: &str = "retired by the updater: the Home Assistant Tentacle app now updates by itself after a backup (FT-1317), so no answer is needed";

/// What went wrong with one step. `Failed`: the device answered and the step
/// did not work. `Unknown`: the device or Kora could not be reached, so
/// nothing is known; such a step never restores or marks a version bad.
enum StepErr {
    Failed(String),
    Unknown(String),
}

impl StepErr {
    fn text(&self) -> &str {
        match self {
            StepErr::Failed(s) | StepErr::Unknown(s) => s,
        }
    }
}

/// Why no confirmed backup was made.
enum BackupErr {
    /// Too soon after the last try; nothing is done now.
    Wait(String),
    /// Out of tries for this app version.
    GaveUp(String),
    Failed(String),
}

fn run_step(cx: &mut Ctx, d: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, StepErr> {
    match run(cx, d, cmd, why, limit_min) {
        Ok(o) if o.ok() => Ok(o),
        Ok(o) => Err(StepErr::Failed(format!("exit {}", o.exit))),
        Err(RunErr::Off(m) | RunErr::Other(m)) => Err(StepErr::Unknown(clean(&m, 100))),
    }
}

/// Run a command and say why it did not work: Ok only when it exited 0.
fn run_ok(cx: &mut Ctx, d: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, String> {
    run_step(cx, d, cmd, why, limit_min).map_err(|e| e.text().to_owned())
}

fn ha_app_info(cx: &mut Ctx, d: &Dev, slug: &str, why: &str) -> Result<Value, String> {
    let o = run_ok(cx, d, &script::ha_info(slug), why, 3)?;
    json_of(&o)
}

fn ha_flow(cx: &mut Ctx, d: &Dev) -> Outcome {
    ha_flow_with(cx, d, false)
}

/// `settle_only`: do nothing but settle a begun update (used while the
/// release is halted); a device with nothing to settle is left alone.
fn ha_flow_with(cx: &mut Ctx, d: &Dev, settle_only: bool) -> Outcome {
    cx.ha = true;
    let ls = match run(
        cx,
        d,
        &script::ha_reload_and_list(),
        "tentacle update: list the apps",
        3,
    ) {
        Ok(o) if o.ok() => o,
        Ok(o) => return Outcome::Unreachable(format!("ha addons failed: exit {}", o.exit)),
        Err(RunErr::Off(m)) => return Outcome::Waiting(format!("off ({})", clean(&m, 80))),
        Err(RunErr::Other(m)) => return Outcome::Unreachable(clean(&m, 120)),
    };
    let j = match json_of(&ls) {
        Ok(j) => j,
        Err(e) => return Outcome::Unreachable(format!("ha addons: {e}")),
    };
    let slug = ha_apps(&j)
        .iter()
        .filter_map(|a| a["slug"].as_str())
        .find(|s| script::valid_slug(s))
        .map(str::to_owned);
    let Some(slug) = slug else {
        return Outcome::Skipped("the Tentacle app is not installed from the store here".into());
    };
    let cur = match ha_app_info(cx, d, &slug, "tentacle update: app info") {
        Ok(j) => j,
        Err(e) => return Outcome::Unreachable(format!("app info: {e}")),
    };
    let have = cur["data"]["version"].as_str().unwrap_or("").to_owned();
    let latest = cur["data"]["version_latest"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let update = cur["data"]["update_available"].as_bool().unwrap_or(false);
    if !script::valid_version(&have) || !script::valid_version(&latest) {
        return Outcome::Unreachable("the app's version is not readable".into());
    }
    if !cx.cfg.dry_run {
        note_app(cx, d, &have);
        retire_leftover_asks(cx, d);
    }
    // An update that was begun and not settled (the run was cut off, or the
    // device could not be asked) is settled first.
    if let Some(p) = cx.state.ha_pending(&d.id) {
        if cx.cfg.dry_run {
            return Outcome::Waiting(
                "dry run: an app update was begun and not settled; would settle it".into(),
            );
        }
        if let Some(o) = ha_resume(cx, d, &slug, p, &cur) {
            return o;
        }
    } else if cx.state.has_ha_pending(&d.id) {
        return unreadable_record(cx.cfg, cx.flynn, cx.clock, cx.state, d, "ha-pending");
    }
    if settle_only {
        return Outcome::Current;
    }
    if !update {
        // No newer app in the store. That is not "current": the app may still
        // bundle an older Tentacle than the release (FT-1287). Compare what
        // Kora's heartbeat says the app really runs with the release.
        let seen = ha_tentacle_check(cx, d, &have);
        // an app behind its pair is not current, whatever its Tentacle says
        if seen == Outcome::Current
            && let Ok(paired) = &cx.v.app
            && script::version_gt(paired, &have)
        {
            let msg = format!(
                "the app is at {have} and the release pairs with {paired}, which the store does not offer yet; waiting"
            );
            return ha_wait(cx, d, &format!("not-offered-{paired}"), &msg);
        }
        cx.state.clear_ha_wait(&d.id);
        return seen;
    }
    // Flynn decided (12-21, FT-1317): this one app updates by itself, after
    // the canary, and after a backup of that app that is seen to exist. The
    // decision covers this app only: never Home Assistant core, the OS or any
    // other app.
    // FT-1419: only the app version paired with this release is ever
    // installed. `ha apps update` has no version flag (it installs the
    // store's latest), so a store that is not on the paired version is
    // waited on, never updated from.
    match &cx.v.app {
        Err(e) => {
            let e = clean(e, 120);
            return ha_wait(
                cx,
                d,
                "pairing-unknown",
                &format!(
                    "the app version paired with the release is not known ({e}); not updating"
                ),
            );
        }
        Ok(paired) if *paired != latest => {
            let side = if script::version_gt(&latest, paired) {
                "newer than"
            } else {
                "not yet at"
            };
            let msg = format!(
                "the store's app {latest} is {side} the {paired} paired with Tentacle {}; not updating, waiting",
                cx.v.version
            );
            return ha_wait(cx, d, &format!("store-{latest}-paired-{paired}"), &msg);
        }
        Ok(_) => {}
    }
    if let Some(why) = cx.state.ha_bad(&d.id, &latest) {
        return Outcome::Waiting(format!(
            "app {latest} failed here before ({}); not tried again, waiting for a newer app version",
            clean(&why, 120)
        ));
    }
    // FT-1419: the store lists a version as soon as config.yaml changes on
    // main; its image is published a few minutes later. Asking the Supervisor
    // for an image that is not there fails the update, and that is not the
    // app's fault. A missing image is waiting: nothing is marked bad, nothing
    // is halted, the next run looks again.
    match ha_image_published(cx, d, &latest) {
        ImageSeen::Published => {}
        ImageSeen::Missing => {
            let msg =
                format!("the image for app {latest} is not published yet; waiting, not marked bad");
            return ha_wait(cx, d, &format!("image-missing-{latest}"), &msg);
        }
        ImageSeen::Unknown(why) => {
            let msg = format!(
                "cannot tell whether the image for app {latest} is published ({why}); not updating, waiting"
            );
            return ha_wait(cx, d, &format!("image-unknown-{latest}"), &msg);
        }
    }
    cx.state.clear_ha_wait(&d.id);
    if cx.cfg.dry_run {
        return Outcome::Waiting(format!(
            "dry run: would back up the app, then update {have} to {latest}"
        ));
    }
    // An update that never takes is not started again at once, and not for
    // ever: a wait between starts, and a ticket after the last.
    if let Some(at) = cx.state.ha_attempt(&d.id, &latest) {
        let now = cx.clock.now_ms();
        if at.starts >= MAX_STARTS {
            let marked = cx.state.set_ha_bad(
                &d.id,
                &latest,
                &format!("the update was started {} times and never took", at.starts),
            );
            let subject = clean(
                &format!(
                    "HA Tentacle app {latest} on {}: the update never takes",
                    d.name
                ),
                80,
            );
            let body = format!(
                "tentacle-fleet started the update of the Tentacle app on {name} from {have} to {latest} {n} times; each time the app was found still on {have}. It will not start it again by itself: {latest} is recorded as not to be tried (ha-bad-{id}-{latest} in the updater's state folder; delete that file, or a newer app version, lets it try again). Parent: {epic}.",
                name = d.name,
                n = at.starts,
                id = d.id,
                epic = cx.cfg.epic,
            );
            let key = format!("tentacle-update-never-takes-ha-{latest}-{}", d.id);
            let _ = cx.flynn.file_ticket(&key, &subject, &body);
            if let Err(e) = marked {
                return Outcome::Failed(format!(
                    "the update never takes, and that could not be written down ({e}); stopped"
                ));
            }
            cx.state.clear_ha_attempt(&d.id, &latest);
            return Outcome::Unreachable(format!(
                "the update was started {} times and never took; one ticket filed, {latest} is not started again by itself",
                at.starts
            ));
        }
        if at.starts > 0 && now - at.start_ms < BACKUP_BACKOFF_MS * i64::from(at.starts) {
            return Outcome::Waiting(format!(
                "the update was started {} time(s) and did not take; waiting before the next start",
                at.starts
            ));
        }
    }
    let backup = match ha_backup(cx, d, &slug, &have, &latest) {
        Ok(b) => b,
        Err(BackupErr::Wait(w)) => return Outcome::Waiting(w),
        Err(BackupErr::GaveUp(e)) => {
            ticket_ha_no_backup(cx, d, &latest, &e, true);
            ha_cleanup(cx, d, &slug);
            return Outcome::Unreachable(format!(
                "no confirmed backup, so the app was not updated from {have} to {latest}; gave up: {e}"
            ));
        }
        Err(BackupErr::Failed(e)) => {
            ticket_ha_no_backup(cx, d, &latest, &e, false);
            ha_cleanup(cx, d, &slug);
            return Outcome::Unreachable(format!(
                "no confirmed backup, so the app was not updated from {have} to {latest}: {e}"
            ));
        }
    };
    // this start is counted before the update command runs
    match cx.state.ha_attempt(&d.id, &latest) {
        Some(mut at) => {
            at.starts += 1;
            at.start_ms = cx.clock.now_ms();
            if let Err(e) = cx.state.set_ha_attempt(&d.id, &latest, &at) {
                return Outcome::Unreachable(format!(
                    "cannot keep the start count, so the app was not updated: {e}"
                ));
            }
        }
        None => {
            return Outcome::Unreachable(
                "no attempt record for the backup, so the app was not updated".into(),
            );
        }
    }
    let hb_before = match cx.flynn.heartbeat(&d.id) {
        Ok(Some(h)) if script::valid_version(&h.version) => Some(h.version),
        _ => None,
    };
    let p = HaPending {
        app: slug.clone(),
        from: have.clone(),
        to: latest.clone(),
        backup,
        stage: HaStage::Updating,
        started_ms: cx.clock.now_ms(),
        checks: 0,
        why: String::new(),
        hb_before,
    };
    // written before the update command: a run cut off after it is settled by
    // the next one. No marker, no update.
    if let Err(e) = cx.state.set_ha_pending(&d.id, &p) {
        return Outcome::Unreachable(format!(
            "cannot keep the pending marker, so the app was not updated: {e}"
        ));
    }
    match ha_update_steps(cx, d, &slug, &latest, p.started_ms) {
        Ok(options_set) => match ha_succeeded(cx, d, &slug, &p) {
            Outcome::Updated(from) if !options_set => Outcome::Updated(format!(
                "{from} (options not set again: they could not be read on the device)"
            )),
            o => o,
        },
        Err(StepErr::Failed(why)) => ha_failed(cx, d, &slug, p, &why),
        Err(StepErr::Unknown(why)) => ha_unknown(cx, d, p, &why),
    }
}

/// The same wait this many runs in a row is not left silent: one ticket
/// (the same count as the unknown-health rule, [`MAX_UNKNOWN_RUNS`]).
const MAX_WAIT_RUNS: u32 = MAX_UNKNOWN_RUNS;

/// `2026-12-21 14:05Z` from epoch milliseconds.
fn utc_stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// A wait for a cause that is not the app's fault (FT-1419): never marked
/// bad, never halts. The line says when the cause was first seen and in how
/// many runs; after [`MAX_WAIT_RUNS`] runs of the same cause one ticket is
/// filed, once (at exactly that run; the key is fixed per device and cause).
fn ha_wait(cx: &mut Ctx, d: &Dev, cause: &str, msg: &str) -> Outcome {
    if cx.cfg.dry_run {
        return Outcome::Waiting(msg.to_owned());
    }
    let now = cx.clock.now_ms();
    let (first, runs) = match cx.state.note_ha_wait(&d.id, cause, now) {
        Ok(x) => x,
        Err(_) => return Outcome::Waiting(msg.to_owned()),
    };
    let since = utc_stamp(first);
    let cause_key: String = cause
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let told = format!("hawait-{cause_key}-{}", d.id);
    if runs == 1 {
        // a new spell of waiting
        cx.state.forget_told(&told);
    }
    if runs >= MAX_WAIT_RUNS {
        let subject = clean(
            &format!("HA Tentacle app on {}: still waiting ({cause})", d.name),
            80,
        );
        let body = format!(
            "tentacle-fleet has been waiting to update the Tentacle app on {name} since {since} ({runs} runs in a row, same cause): {msg}\n\nNothing was changed and nothing is marked bad; it asks again every run. If the image is not coming, look at the addon-images workflow and the registry. Parent: {epic}.",
            name = d.name,
            epic = cx.cfg.epic,
        );
        let key = format!("tentacle-update-ha-wait-{cause_key}-{}", d.id);
        ticket_once(cx, &told, &key, &subject, &body);
    }
    Outcome::Waiting(format!("{msg} (since {since}, run {runs})"))
}

enum ImageSeen {
    Published,
    Missing,
    Unknown(String),
}

/// Is the app image for `version` on the registry? Asked from the device (it
/// is the device that will pull it), anonymously, read-only.
fn ha_image_published(cx: &mut Ctx, d: &Dev, version: &str) -> ImageSeen {
    match run(
        cx,
        d,
        &script::ha_image_check(version),
        "tentacle update: is the app image published",
        3,
    ) {
        Ok(o) => match script::image_status(&o.stdout) {
            Some(200) => ImageSeen::Published,
            Some(404) => ImageSeen::Missing,
            Some(c) => ImageSeen::Unknown(format!("the registry answered {c}")),
            None => ImageSeen::Unknown("the registry gave no answer".into()),
        },
        Err(RunErr::Off(m) | RunErr::Other(m)) => ImageSeen::Unknown(clean(&m, 80)),
    }
}

/// Keep the app version seen on a device, for [`current_by_heartbeat`].
fn note_app(cx: &mut Ctx, d: &Dev, version: &str) {
    cx.state
        .note_kind(&d.id, &format!("ha {version} {}", cx.clock.now_ms()));
}

fn ha_succeeded(cx: &mut Ctx, d: &Dev, slug: &str, p: &HaPending) -> Outcome {
    note_app(cx, d, &p.to);
    cx.state.clear_ha_pending(&d.id);
    cx.state.clear_ha_attempt(&d.id, &p.to);
    ha_cleanup(cx, d, slug);
    Outcome::Updated(p.from.clone())
}

/// What every text about a restore of the app says (FT-1401). The app's
/// `device.key` is kept out of backups on purpose (`backup_exclude`), so a
/// restored app has a new key that waits in Kora, and Kora refuses the
/// device's logs until the owner accepts it.
fn ha_key_advice(dev: &str) -> String {
    format!(
        "A restore gives the app a new device key (backups leave it out), and Kora refuses this device's logs until the key is accepted: take the fingerprint from the app's log and run `sudo flynnosd owner kora accept {dev} <fingerprint>` on ARCADE. That ends any watcher grant the device had: once it asks again, accept it with `sudo flynnosd owner kora grant accept {dev} <fingerprint>`."
    )
}

/// [`ha_key_advice`] when a restore was begun and may not have run: the
/// marker says `Restoring` before the command is sent.
fn ha_key_advice_if_run(dev: &str) -> String {
    format!(
        "Accept a new key only if one is waiting for this device (`sudo flynnosd owner kora` lists them). {}",
        ha_key_advice(dev)
    )
}

/// The app's state could not be learned (the device or Kora did not answer).
/// That is not a failure: nothing is restored and nothing is marked bad. The
/// update stays pending and is looked at again next run; after
/// [`MAX_UNKNOWN_RUNS`] runs in a row a ticket is filed and the updater lets
/// go.
fn ha_unknown(cx: &mut Ctx, d: &Dev, mut p: HaPending, why: &str) -> Outcome {
    cx.unsure = true;
    p.checks += 1;
    // a restore that was begun: the app may wait for its new key
    let restoring = p.stage == HaStage::Restoring;
    let advice = if restoring {
        ha_key_advice_if_run(&d.id)
    } else {
        ha_key_advice(&d.id)
    };
    if p.checks >= MAX_UNKNOWN_RUNS {
        let marked = cx.state.set_ha_bad(
            &d.id,
            &p.to,
            &format!("health unknown for {} runs; a ticket was filed", p.checks),
        );
        let subject = clean(
            &format!("HA Tentacle app {} on {}: health unknown", p.to, d.name),
            80,
        );
        let left = if restoring {
            format!(
                "The update had not worked out ({}), and a restore of the app from backup {} was begun; it may not have run. Nothing more was tried. {advice} The updater has let go of it",
                clean(&p.why, 200),
                p.backup
            )
        } else {
            "Nothing was restored and the app was left exactly as it is. The updater has let go of it"
                .to_owned()
        };
        let by_hand = if restoring {
            "Look at the app by hand; if it is still broken"
        } else {
            "Look at the app by hand; if it is broken"
        };
        let after = if restoring {
            String::new()
        } else {
            format!(" {advice}")
        };
        let body = format!(
            "tentacle-fleet started the update of the Tentacle app on {name} from {from} to {to} (backup {backup} made first) and in {n} runs in a row could not tell whether the app is healthy.\n\nLast reason: {why}\n\n{left} and **will not start this update again by itself**: {to} is recorded as not to be tried (ha-bad-{id}-{to} in the updater's state folder; delete that file, or a newer app version, lets it try again). {by_hand}, `ha backups restore {backup} --app {app} --homeassistant=false` restores this app only.{after} Parent: {epic}.",
            name = d.name,
            from = p.from,
            to = p.to,
            backup = p.backup,
            n = p.checks,
            why = clean(why, 200),
            id = d.id,
            app = p.app,
            epic = cx.cfg.epic,
        );
        // one ticket for this version (the key is fixed)
        let key = format!("tentacle-update-unknown-ha-{}-{}", p.to, d.id);
        let _ = cx.flynn.file_ticket(&key, &subject, &body);
        if let Err(e) = marked {
            let _ = cx.state.set_ha_pending(&d.id, &p);
            let restore = if restoring {
                format!(". A restore was begun and may not have run. {advice}")
            } else {
                String::new()
            };
            return Outcome::Failed(format!(
                "could not tell if the app is healthy in {} runs, and could not write that down ({e}); stopped: {}{restore}",
                p.checks,
                clean(why, 100)
            ));
        }
        cx.state.clear_ha_pending(&d.id);
        cx.state.clear_ha_attempt(&d.id, &p.to);
        let left = if restoring {
            format!("a restore was begun and may not have run. {advice}")
        } else {
            "app left as it is".to_owned()
        };
        return Outcome::Unreachable(format!(
            "could not tell if the app is healthy in {} runs; one ticket filed, {left}, {} is not started again by itself: {}",
            p.checks,
            p.to,
            clean(why, 100)
        ));
    }
    let _ = cx.state.set_ha_pending(&d.id, &p);
    Outcome::Unreachable(if restoring {
        format!(
            "a restore of the app was begun and may not have run; the app cannot be confirmed yet ({}); looked at again next run. {advice}",
            clean(why, 100)
        )
    } else {
        format!(
            "cannot tell yet whether the app is healthy ({}); not restored, not marked bad; looked at again next run",
            clean(why, 100)
        )
    })
}

/// Settle an update that was begun in an earlier run. `None`: nothing to
/// settle after all (the marker was not real, or the update never took and the
/// app is up on the version it had), go on with the normal flow.
///
/// What is done depends on the version the Supervisor shows now: a version
/// that is neither `from` nor `to` was put there by something else, so
/// nothing is restored; `from` is polled (an app that is still booting is
/// given time) and, when up, the update simply never took; `to` is checked
/// for health.
fn ha_resume(cx: &mut Ctx, d: &Dev, slug: &str, p: HaPending, cur: &Value) -> Option<Outcome> {
    // a marker is real only if it names this app and a backup the updater
    // recorded itself
    let recorded = cx
        .state
        .ha_backups(&d.id)
        .iter()
        .any(|b| b.slug == p.backup);
    if p.app != slug || !recorded {
        cx.state.clear_ha_pending(&d.id);
        return None;
    }
    let ver = cur["data"]["version"].as_str().unwrap_or("").to_owned();
    if ver != p.from && ver != p.to {
        return Some(ha_odd_version(cx, d, slug, &p, &ver));
    }
    if p.stage == HaStage::Restoring {
        let why = p.why.clone();
        return Some(ha_restore_and_ticket(cx, d, slug, p, &why));
    }
    if ver == p.to {
        let hb = HbCheck::Fresh;
        return Some(match ha_healthy(cx, d, slug, &p.to, p.started_ms, hb) {
            Ok(()) => ha_succeeded(cx, d, slug, &p),
            Err(StepErr::Failed(w)) => ha_failed(cx, d, slug, p, &w),
            Err(StepErr::Unknown(w)) => ha_unknown(cx, d, p, &w),
        });
    }
    // on `from`: give a booting app time, then decide. Nothing is restored
    // here: the version did not change.
    match ha_healthy(cx, d, slug, &p.from, 0, HbCheck::NotNeeded) {
        Ok(()) => {
            // the update never took effect: the app is as it was, and the
            // backup that was made is still good for the next try
            cx.state.clear_ha_pending(&d.id);
            None
        }
        Err(StepErr::Failed(w) | StepErr::Unknown(w)) => Some(ha_unknown(cx, d, p, &w)),
    }
}

/// The app is on a version that is neither the one it had nor the one the
/// updater put there: something else (a person, the Supervisor) changed it
/// while the update was open. Nothing is restored over it. A ticket says so
/// and the marker is dropped.
fn ha_odd_version(cx: &mut Ctx, d: &Dev, slug: &str, p: &HaPending, ver: &str) -> Outcome {
    let subject = clean(
        &format!(
            "HA Tentacle app on {}: changed by something else during an update",
            d.name
        ),
        80,
    );
    // an earlier run may have begun a restore: then "nothing was restored"
    // is not known
    let (restored, row, advice) = if p.stage == HaStage::Restoring {
        let advice = ha_key_advice_if_run(&d.id);
        (
            "A restore from that backup had been begun and may not have run. **Nothing more is restored**",
            format!(
                "a restore had been begun and may not have run; nothing more restored; ticket filed. {advice}"
            ),
            advice,
        )
    } else {
        (
            "**Nothing was restored**",
            "nothing restored; ticket filed".to_owned(),
            ha_key_advice(&d.id),
        )
    };
    let body = format!(
        "tentacle-fleet began updating the Tentacle app on {name} from {from} to {to} (backup {backup} made first). When it looked again the app was on {ver}, which is neither: someone or something else changed it. {restored}, so a good app is not overwritten with an old backup; the updater let go of this update.\n\nIf the app is not fine, `ha backups restore {backup} --app {app} --homeassistant=false` restores this app only (to {from}). {advice} Parent: {epic}.",
        name = d.name,
        from = p.from,
        to = p.to,
        backup = p.backup,
        app = p.app,
        ver = clean(ver, 30),
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-odd-ha-{}-{}", p.to, d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
    cx.state.clear_ha_pending(&d.id);
    cx.state.clear_ha_attempt(&d.id, &p.to);
    ha_cleanup(cx, d, slug);
    Outcome::Waiting(format!(
        "the app is on {} (not {} or {}): changed by something else, {row}",
        clean(ver, 30),
        p.from,
        p.to
    ))
}

/// A partial backup of this one app, read back to prove it exists and holds
/// what it should. Returns the backup's slug. Anything less is an error and
/// the app is not updated.
///
/// The random part of the backup's name is kept per device and app version,
/// and the Supervisor is asked for a backup of that name before one is made
/// and again if making it failed: a backup that was made but not confirmed
/// (a timeout, a check that cannot read the answer) is found again and never
/// made twice. Tries are spaced out and limited.
fn ha_backup(
    cx: &mut Ctx,
    d: &Dev,
    app: &str,
    have: &str,
    latest: &str,
) -> Result<String, BackupErr> {
    let now = cx.clock.now_ms();
    let mut at = cx
        .state
        .ha_attempt(&d.id, latest)
        .unwrap_or_else(|| HaAttempt {
            nonce: cx.clock.nonce(),
            attempts: 0,
            last_ms: 0,
            starts: 0,
            start_ms: 0,
        });
    let bad_name =
        || BackupErr::Failed("no usable name for the backup (version or random part)".into());
    let mut name = script::ha_backup_name(have, latest, &at.nonce).ok_or_else(bad_name)?;
    if at.attempts >= MAX_BACKUP_TRIES {
        return Err(BackupErr::GaveUp(format!(
            "{} tries did not give a confirmed backup",
            at.attempts
        )));
    }
    let mut unusable: Option<String> = None;
    // A backup of that name that is already there, whose own date (from
    // `ha backups info`) is no older than a few hours by the clock and that
    // holds the app at the version it is on, is reused: no new backup and no
    // try spent (the update may never have taken). An older one is not used:
    // the name is changed and a new backup is made. A recent one that does not
    // check out is not replaced (that would pile up): the try is spent.
    if let Some(found) = backup_by_name(cx, d, &name)? {
        match backup_info(cx, d, &found) {
            Ok(data) => {
                let fresh = data["date"]
                    .as_str()
                    .and_then(parse_date_ms)
                    .is_some_and(|t| now - t <= BACKUP_REUSE_MS && t - now <= BACKUP_DATE_SLACK_MS);
                if fresh {
                    match check_backup(&data, &found, &name, app, have) {
                        Ok(()) => {
                            if !cx.state.ha_backups(&d.id).iter().any(|b| b.slug == found) {
                                let rec = HaBackup {
                                    slug: found.clone(),
                                    at_ms: now,
                                    name: name.clone(),
                                };
                                cx.state.add_ha_backup(&d.id, rec).map_err(|e| {
                                    BackupErr::Failed(format!("cannot keep the backup record: {e}"))
                                })?;
                            }
                            return Ok(found);
                        }
                        Err(e) => unusable = Some(e),
                    }
                } else {
                    at.nonce = cx.clock.nonce();
                    name = script::ha_backup_name(have, latest, &at.nonce).ok_or_else(bad_name)?;
                }
            }
            Err(BackupErr::Failed(e)) => unusable = Some(e),
            Err(e) => return Err(e),
        }
    }
    if at.attempts > 0 && now - at.last_ms < BACKUP_BACKOFF_MS * i64::from(at.attempts) {
        return Err(BackupErr::Wait(format!(
            "the last backup try did not give a confirmed backup; waiting before try {}",
            at.attempts + 1
        )));
    }
    at.attempts += 1;
    at.last_ms = now;
    cx.state
        .set_ha_attempt(&d.id, latest, &at)
        .map_err(|e| BackupErr::Failed(format!("cannot keep the attempt record: {e}")))?;
    if let Some(e) = unusable {
        return Err(BackupErr::Failed(e));
    }
    let made = run_ok(
        cx,
        d,
        &script::ha_backup_new(app, &name),
        "tentacle update: partial backup of the app",
        HA_LONG_MIN,
    );
    let slug = match made {
        Ok(o) => json_of(&o)
            .ok()
            .as_ref()
            .and_then(|j| j["data"]["slug"].as_str())
            .filter(|s| script::valid_backup_slug(s))
            .map(str::to_owned)
            .ok_or_else(|| BackupErr::Failed("ha backups new gave no usable backup slug".into()))?,
        Err(e) => {
            // it may have been made even so (a timeout): look for it by name
            match backup_by_name(cx, d, &name) {
                Ok(Some(s)) => s,
                _ => return Err(BackupErr::Failed(format!("ha backups new failed: {e}"))),
            }
        }
    };
    // kept before it is checked: a backup that could not be checked is still
    // ours to clean up later (the clean-up checks its name and content again)
    let rec = HaBackup {
        slug: slug.clone(),
        at_ms: now,
        name: name.clone(),
    };
    cx.state
        .add_ha_backup(&d.id, rec)
        .map_err(|e| BackupErr::Failed(format!("cannot keep the backup record: {e}")))?;
    confirm_backup(cx, d, &slug, &name, app, have)?;
    Ok(slug)
}

/// Read the backup back (`ha backups info`) and check it is what it should be.
fn confirm_backup(
    cx: &mut Ctx,
    d: &Dev,
    slug: &str,
    name: &str,
    app: &str,
    have: &str,
) -> Result<(), BackupErr> {
    let data = backup_info(cx, d, slug)?;
    check_backup(&data, slug, name, app, have).map_err(BackupErr::Failed)
}

/// `ha backups info` for one backup: its `data`.
fn backup_info(cx: &mut Ctx, d: &Dev, slug: &str) -> Result<Value, BackupErr> {
    let info = run_ok(
        cx,
        d,
        &script::ha_backup_info(slug),
        "tentacle update: check the backup exists",
        3,
    )
    .map_err(|e| BackupErr::Failed(format!("ha backups info failed: {e}")))?;
    let info = json_of(&info).map_err(|e| BackupErr::Failed(format!("ha backups info: {e}")))?;
    Ok(info["data"].clone())
}

/// The Supervisor's date (`2026-12-21T18:04:05.123456+00:00`) as milliseconds
/// since the epoch. `None` when it is not that shape.
fn parse_date_ms(s: &str) -> Option<i64> {
    if !looks_like_a_date(s) {
        return None;
    }
    let b = s.as_bytes();
    let n = |a: usize, l: usize| -> Option<i64> {
        let t = s.get(a..a + l)?;
        if t.bytes().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    };
    let (y, mo, d) = (n(0, 4)?, n(5, 2)?, n(8, 2)?);
    let (h, mi) = (n(11, 2)?, n(14, 2)?);
    let mut i = 16;
    let mut sec = 0;
    if b.get(i) == Some(&b':') {
        sec = n(17, 2)?;
        i = 19;
    }
    let mut ms = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let st = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let frac = format!("{:0<3}", &s[st..i]);
        ms = frac[..3].parse().ok()?;
    }
    let off = match b.get(i) {
        None | Some(b'Z') => 0,
        Some(&c @ (b'+' | b'-')) => {
            let hh = n(i + 1, 2)?;
            let mm = if b.get(i + 3) == Some(&b':') {
                n(i + 4, 2)?
            } else {
                n(i + 3, 2).unwrap_or(0)
            };
            let sign = if c == b'-' { -1 } else { 1 };
            sign * (hh * 60 + mm) * 60_000
        }
        _ => return None,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // days since 1970-01-01 (proleptic Gregorian)
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + mi) * 60_000 + sec * 1000 + ms - off)
}

/// The slug of the backup the Supervisor lists under exactly this name.
fn backup_by_name(cx: &mut Ctx, d: &Dev, name: &str) -> Result<Option<String>, BackupErr> {
    let o = run_ok(
        cx,
        d,
        &script::ha_backup_list(),
        "tentacle update: look for the backup by its name",
        3,
    )
    .map_err(|e| BackupErr::Failed(format!("cannot list the backups: {e}")))?;
    let j = json_of(&o).map_err(|e| BackupErr::Failed(format!("the backup list: {e}")))?;
    let list = j["data"]["backups"]
        .as_array()
        .ok_or_else(|| BackupErr::Failed("the answer holds no backup list".into()))?;
    Ok(list
        .iter()
        .find(|b| b["name"].as_str() == Some(name))
        .and_then(|b| b["slug"].as_str())
        .filter(|s| script::valid_backup_slug(s))
        .map(str::to_owned))
}

/// The apps a backup holds, from either shape (`addons` or `apps`; each a
/// slug string or an object with a `slug`).
fn app_slugs(v: &Value) -> Vec<String> {
    ["addons", "apps"]
        .iter()
        .filter_map(|k| v[*k].as_array())
        .flatten()
        .filter_map(|a| a.as_str().or_else(|| a["slug"].as_str()))
        .map(str::to_owned)
        .collect()
}

/// `2026-12-21T18:04:05...`: a date and a time, as the Supervisor writes it.
fn looks_like_a_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 16
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[10] == b'T'
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[13] == b':'
        && b[14..16].iter().all(u8::is_ascii_digit)
}

/// Does `ha backups info` (its `data`) show the backup we made: this slug,
/// exactly this name, partial, exactly this one app at the version it is on,
/// no folders, no Home Assistant, a date and a size?
fn check_backup(
    data: &Value,
    backup: &str,
    name: &str,
    app: &str,
    have: &str,
) -> Result<(), String> {
    if data["slug"].as_str() != Some(backup) {
        return Err("the Supervisor does not list the backup under its slug".into());
    }
    if data["name"].as_str() != Some(name) {
        return Err("the backup does not have the name it was made with".into());
    }
    if data["type"].as_str() != Some("partial") {
        return Err("the backup is not a partial backup".into());
    }
    if app_slugs(data) != [app] {
        return Err("the backup does not hold exactly this one app".into());
    }
    let version = ["addons", "apps"]
        .iter()
        .filter_map(|k| data[*k].as_array())
        .flatten()
        .find_map(|a| a["version"].as_str());
    if version != Some(have) {
        return Err(format!("the backup does not hold the app at {have}"));
    }
    let folders = data["folders"].as_array().is_some_and(|f| !f.is_empty());
    if folders || !data["homeassistant"].is_null() {
        return Err("the backup holds more than the app".into());
    }
    if !data["date"].as_str().is_some_and(looks_like_a_date) {
        return Err("the backup has no readable date".into());
    }
    if data["size_bytes"].as_u64().is_none_or(|n| n == 0) {
        return Err("the backup has no size".into());
    }
    Ok(())
}

/// Update, set the options again, restart the app (only the app) and wait
/// for it to be healthy.
fn ha_update_steps(
    cx: &mut Ctx,
    d: &Dev,
    slug: &str,
    latest: &str,
    started: i64,
) -> Result<bool, StepErr> {
    announce(cx, d, "ha_app");
    run_step(
        cx,
        d,
        &script::ha_update(slug),
        "tentacle update: ha addons update",
        HA_LONG_MIN,
    )
    .map_err(|e| match e {
        StepErr::Failed(w) => StepErr::Failed(format!("ha addons update failed: {w}")),
        u => u,
    })?;
    let set = run_step(
        cx,
        d,
        &script::ha_options(slug),
        "tentacle update: set the app's options",
        3,
    )
    .map_err(|e| match e {
        StepErr::Failed(w) => StepErr::Failed(format!("setting the options failed: {w}")),
        u => u,
    })?;
    run_step(
        cx,
        d,
        &script::ha_restart(slug),
        "tentacle update: ha addons restart",
        5,
    )
    .map_err(|e| match e {
        StepErr::Failed(w) => StepErr::Failed(format!("restart failed: {w}")),
        u => u,
    })?;
    ha_healthy(cx, d, slug, latest, started, HbCheck::Fresh)?;
    Ok(!set.stdout.contains(script::OPTIONS_SKIPPED))
}

/// The update did not work out. Look at the app (if it cannot be looked at,
/// nothing is decided), record that this version is bad (if that cannot be
/// written, stop), then put this one app back from its backup unless it never
/// changed. See [`ha_restore_and_ticket`].
fn ha_failed(cx: &mut Ctx, d: &Dev, slug: &str, mut p: HaPending, why: &str) -> Outcome {
    let seen = match ha_app_info(
        cx,
        d,
        slug,
        "tentacle update: look at the app after the failure",
    ) {
        Ok(j) => j,
        Err(e) => {
            return ha_unknown(
                cx,
                d,
                p,
                &format!("cannot look at the app after a failure: {e}"),
            );
        }
    };
    if let Err(e) = cx.state.set_ha_bad(&d.id, &p.to, &clean(why, 300)) {
        // a bad version that is not written down would be tried again for
        // ever: report it and stop (the rollout is halted, nothing more is
        // done to the app, the pending marker stays)
        p.why = clean(why, 200);
        let _ = cx.state.set_ha_pending(&d.id, &p);
        let note = format!(
            "COULD NOT WRITE DOWN that {} is bad ({e}). Stopped: nothing was restored or retried by the updater; the pending marker stays. Fix the state folder, then settle the app by hand",
            p.to
        );
        ticket_ha_failed(cx, d, why, &note, &p);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    let unchanged = seen["data"]["version"].as_str() == Some(p.from.as_str())
        && seen["data"]["state"].as_str() == Some("started");
    if unchanged {
        let note = format!(
            "the app is still on {} and running, so nothing was restored; backup {} stays on the device; {} will not be tried again",
            p.from, p.backup, p.to
        );
        ticket_ha_failed(cx, d, why, &note, &p);
        cx.state.clear_ha_pending(&d.id);
        cx.state.clear_ha_attempt(&d.id, &p.to);
        ha_cleanup(cx, d, slug);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    ha_restore_and_ticket(cx, d, slug, p, why)
}

/// Put this one app back from its backup, check it is healthy again (the
/// Supervisor's version and state, and the Tentacle version Kora's heartbeat
/// showed before the update), ticket it and settle. The marker says
/// `Restoring` first, so a run cut off here is finished by the next one. If
/// the app cannot be reached, nothing more is decided and it stays pending.
fn ha_restore_and_ticket(
    cx: &mut Ctx,
    d: &Dev,
    slug: &str,
    mut p: HaPending,
    why: &str,
) -> Outcome {
    let hb_after = match p.hb_before.as_deref() {
        Some(t) => HbCheck::Tentacle(t),
        None => HbCheck::NotNeeded,
    };
    let skipped = if p.hb_before.is_none() {
        " No heartbeat existed before the update, so the Tentacle version Kora shows was NOT checked after the restore."
    } else {
        ""
    };
    let advice = ha_key_advice(&d.id);
    let advice_if_run = ha_key_advice_if_run(&d.id);
    // a restore an earlier run began (and perhaps ran)
    let begun_before = p.stage == HaStage::Restoring;
    // 1. look at the app now: a restore never goes over a good app
    let seen = match ha_app_info(
        cx,
        d,
        slug,
        "tentacle update: look at the app before a restore",
    ) {
        Ok(j) => j,
        Err(e) => {
            return ha_unknown(
                cx,
                d,
                p,
                &format!("cannot look at the app before a restore: {e}"),
            );
        }
    };
    let ver = seen["data"]["version"].as_str().unwrap_or("").to_owned();
    if ver != p.from && ver != p.to {
        return ha_odd_version(cx, d, slug, &p, &ver);
    }
    let mut note = None;
    if ver == p.from {
        match ha_healthy(cx, d, slug, &p.from, 0, hb_after) {
            Ok(()) => {
                note = Some(format!(
                    "this app was restored from backup {} (or never changed): it is on {} and healthy, so nothing was restored again; {} will not be tried again. {advice_if_run}{skipped}",
                    p.backup, p.from, p.to
                ));
            }
            Err(StepErr::Unknown(w)) => return ha_unknown(cx, d, p, &w),
            Err(StepErr::Failed(_)) => {}
        }
    }
    // 2. the backup is read again and must still be what it was
    if note.is_none() {
        let name = cx
            .state
            .ha_backups(&d.id)
            .into_iter()
            .find(|b| b.slug == p.backup)
            .map(|b| b.name);
        let checked = match name {
            None => Err(StepErr::Failed("no record of this backup".into())),
            Some(name) => run_step(
                cx,
                d,
                &script::ha_backup_info(&p.backup),
                "tentacle update: read the backup again before a restore",
                3,
            )
            .and_then(|o| json_of(&o).map_err(|e| StepErr::Unknown(format!("backup info: {e}"))))
            .and_then(|j| {
                check_backup(&j["data"], &p.backup, &name, slug, &p.from).map_err(StepErr::Failed)
            }),
        };
        match checked {
            Ok(()) => {}
            Err(StepErr::Unknown(w)) => return ha_unknown(cx, d, p, &w),
            Err(StepErr::Failed(e)) => {
                let note = if begun_before {
                    format!(
                        "NOT RESTORED this time: backup {} no longer checks out ({e}). A restore had been begun and may not have run; nothing more was tried. {advice_if_run}",
                        p.backup
                    )
                } else {
                    format!(
                        "NOT RESTORED: backup {} no longer checks out ({e}). The app was left as it is",
                        p.backup
                    )
                };
                ticket_ha_failed(cx, d, why, &note, &p);
                cx.state.clear_ha_pending(&d.id);
                cx.state.clear_ha_attempt(&d.id, &p.to);
                ha_cleanup(cx, d, slug);
                return Outcome::Failed(format!("{why}; {note}"));
            }
        }
    }
    let note = match note {
        Some(n) => n,
        None => {
            // 3. the restore, marked first so a cut-off run finishes it
            p.stage = HaStage::Restoring;
            p.why = clean(why, 200);
            let _ = cx.state.set_ha_pending(&d.id, &p);
            announce(cx, d, "rollback");
            let began = cx.clock.now_ms();
            let restored = run_step(
                cx,
                d,
                &script::ha_backup_restore(&p.backup, slug),
                "tentacle update: restore the app from its backup",
                HA_LONG_MIN,
            )
            .map_err(|e| match e {
                StepErr::Failed(w) => StepErr::Failed(format!("ha backups restore failed: {w}")),
                u => u,
            })
            .and_then(|_| ha_healthy(cx, d, slug, &p.from, began, hb_after));
            match restored {
                Ok(()) => format!(
                    "this app was restored from backup {}; it is on {} and healthy again; {} will not be tried again. {advice}{skipped}",
                    p.backup, p.from, p.to
                ),
                Err(StepErr::Unknown(w)) => return ha_unknown(cx, d, p, &w),
                Err(StepErr::Failed(e)) => format!(
                    "THE RESTORE ALSO FAILED ({e}). The app may be down or half updated. Nothing more was tried. Backup {} is still on the device. {advice_if_run}",
                    p.backup
                ),
            }
        }
    };
    ticket_ha_failed(cx, d, why, &note, &p);
    cx.state.clear_ha_pending(&d.id);
    cx.state.clear_ha_attempt(&d.id, &p.to);
    ha_cleanup(cx, d, slug);
    Outcome::Failed(format!("{why}; {note}"))
}

/// Delete this updater's own older backups, keeping the newest
/// [`KEEP_BACKUPS`]. A backup is deleted only when the updater has a record of
/// it (its slug, the time and the exact name) **and** the Supervisor lists a
/// backup with that slug, that exact name (which must match the name pattern),
/// type partial, holding exactly this one app and nothing else. Anything that
/// does not match every point is left alone, and its record is dropped.
/// Runs after a success and after every failure path, so backups cannot pile
/// up.
fn ha_cleanup(cx: &mut Ctx, d: &Dev, app: &str) {
    let recs = cx.state.ha_backups(&d.id);
    if recs.len() <= KEEP_BACKUPS {
        return;
    }
    let Ok(o) = run_ok(
        cx,
        d,
        &script::ha_backup_list(),
        "tentacle update: list backups for clean-up",
        3,
    ) else {
        return;
    };
    let Ok(j) = json_of(&o) else {
        return;
    };
    let listed = j["data"]["backups"].as_array().cloned().unwrap_or_default();
    for rec in recs.into_iter().skip(KEEP_BACKUPS) {
        let Some(b) = listed
            .iter()
            .find(|b| b["slug"].as_str() == Some(&rec.slug))
        else {
            cx.state.drop_ha_backup(&d.id, &rec.slug);
            continue;
        };
        let c = &b["content"];
        let ours = script::valid_backup_slug(&rec.slug)
            && script::is_fleet_backup_name(&rec.name)
            && b["name"].as_str() == Some(rec.name.as_str())
            && b["type"].as_str() == Some("partial")
            && app_slugs(c) == [app]
            && c["folders"].as_array().is_none_or(|f| f.is_empty())
            && c["homeassistant"].as_bool() != Some(true);
        if !ours {
            cx.state.drop_ha_backup(&d.id, &rec.slug);
            continue;
        }
        if run_ok(
            cx,
            d,
            &script::ha_backup_remove(&rec.slug),
            "tentacle update: remove an old backup this updater made",
            3,
        )
        .is_ok()
        {
            cx.state.drop_ha_backup(&d.id, &rec.slug);
        }
    }
}

/// An earlier updater asked Flynn "HA Tentacle app X?". That ask is gone:
/// retire each such question that is still open, closing it as dropped with a
/// reason. Only the updater's own question (it created it, and its subject
/// is the updater's) with no answer is touched; an answered one or any other
/// item is left as it is. The updater never writes an answer.
fn retire_leftover_asks(cx: &mut Ctx, d: &Dev) {
    for (latest, id) in cx.state.ha_asks(&d.id) {
        match cx.flynn.question(&id) {
            Err(_) => {} // looked at again next run
            Ok(None) => cx.state.clear_ha_ask(&d.id, &latest),
            Ok(Some(q)) => {
                // closed (FT-1612): there is nothing left to retire
                let open = !q.closed && q.answer.as_deref().is_none_or(|a| a.trim().is_empty());
                let mine = q.ours && q.id == id && q.subject.starts_with("HA Tentacle app ");
                if !(open && mine) {
                    cx.state.clear_ha_ask(&d.id, &latest);
                    continue;
                }
                let key = format!("tentacle-update-retire-{}-{latest}-{id}", d.id);
                if cx.flynn.retire_question(&key, &id, RETIRE_WHY).is_ok() {
                    cx.state.clear_ha_ask(&d.id, &latest);
                }
            }
        }
    }
}

/// The Home Assistant app has no update waiting. Current only if the Tentacle
/// inside it (Kora's heartbeat `tentacle_version`) is the release or newer;
/// otherwise the release has not reached the app yet.
fn ha_tentacle_check(cx: &mut Ctx, d: &Dev, app: &str) -> Outcome {
    match cx.flynn.heartbeat(&d.id) {
        Err(e) => Outcome::Unreachable(format!(
            "cannot read Kora to see which Tentacle the app runs: {}",
            clean(&e, 100)
        )),
        Ok(None) => Outcome::Waiting(
            "Kora has no heartbeat from the app, so its Tentacle version is not known".into(),
        ),
        Ok(Some(hb)) => match Version::parse(&hb.version) {
            None => Outcome::Unreachable("the app's Tentacle version is not readable".into()),
            Some(have) if have >= cx.v.version => Outcome::Current,
            Some(have) => Outcome::Waiting(format!(
                "waiting for an app release: the app ({app}) runs Tentacle {have}, the release is {}",
                cx.v.version
            )),
        },
    }
}

/// Is the app on `want` and started, and (per `hb`) sending a fresh heartbeat
/// that began after `since`? A device or Kora that cannot be reached, and a
/// missing or stale heartbeat while the Supervisor shows `want` started
/// (Kora may just lag), are `Unknown`, never `Failed`: a working app is not
/// rolled back because Kora is slow. A version or state that is wrong, or a
/// fresh heartbeat from the wrong Tentacle, is `Failed`.
fn ha_healthy(
    cx: &mut Ctx,
    d: &Dev,
    slug: &str,
    want: &str,
    since: i64,
    hb: HbCheck,
) -> Result<(), StepErr> {
    let deadline = cx.clock.now_ms() + (cx.cfg.health_wait_s as i64) * 1000;
    let mut last: String;
    let mut unknown: bool;
    loop {
        unknown = false;
        match run(
            cx,
            d,
            &script::ha_info(slug),
            "tentacle update: health check",
            3,
        ) {
            Ok(o) => match json_of(&o) {
                Ok(j) => {
                    let v = j["data"]["version"].as_str().unwrap_or("");
                    let st = j["data"]["state"].as_str().unwrap_or("");
                    if v != want {
                        last = format!("the app is on {v}, not {want}");
                    } else if st != "started" {
                        last = format!("the app state is {st}");
                    } else if matches!(hb, HbCheck::NotNeeded) {
                        return Ok(());
                    } else {
                        match cx.flynn.heartbeat(&d.id) {
                            Ok(Some(b))
                                if b.age_s <= cx.cfg.hb_max_age_s
                                    && b.age_s * 1000 <= cx.clock.now_ms() - since =>
                            {
                                match hb {
                                    HbCheck::Tentacle(t) if b.version != t => {
                                        last = format!(
                                            "Kora shows Tentacle {}, not {t}, from the app",
                                            clean(&b.version, 20)
                                        );
                                    }
                                    _ => return Ok(()),
                                }
                            }
                            Ok(Some(b)) => {
                                unknown = true;
                                last = format!("Kora's last heartbeat is {}s old", b.age_s);
                            }
                            Ok(None) => {
                                unknown = true;
                                last = "Kora has no heartbeat from it".into();
                            }
                            Err(e) => {
                                unknown = true;
                                last = format!("cannot read Kora: {}", clean(&e, 80));
                            }
                        }
                    }
                }
                Err(e) => {
                    unknown = true;
                    last = format!("app info: {e}");
                }
            },
            Err(RunErr::Off(m) | RunErr::Other(m)) => {
                unknown = true;
                last = format!("device: {}", clean(&m, 100));
            }
        }
        if cx.clock.now_ms() >= deadline {
            let w = format!("not healthy: {last}");
            return Err(if unknown {
                StepErr::Unknown(w)
            } else {
                StepErr::Failed(w)
            });
        }
        cx.clock.sleep(cx.cfg.health_poll_s);
    }
}

fn ticket_ha_failed(cx: &mut Ctx, d: &Dev, why: &str, note: &str, p: &HaPending) {
    let subject = clean(
        &format!("HA Tentacle app {} on {} failed", p.to, d.name),
        80,
    );
    let body = format!(
        "tentacle-fleet updated the Tentacle app on {name} to {to} by itself (no question; Flynn's decision of 12-21, FT-1317) after a partial backup of that app, and it did not work out.\n\nWhy: {why}\nWhat was done: {note}\n\nThe app version {to} is marked bad and is not tried again; a newer app version is. To try it again anyway, delete ha-bad-{id}-{to} in the updater's state folder.\nBy hand, if it is needed: `ha backups restore {backup} --app {app} --homeassistant=false` restores this app only. {advice}\n\nHome Assistant itself was not restarted. {halt} Parent: {epic}.",
        name = d.name,
        to = p.to,
        id = d.id,
        backup = p.backup,
        app = p.app,
        advice = ha_key_advice(&d.id),
        halt = if cx.v.version == Version(0, 0, 0) {
            "**The rollout stays halted even if the restore worked**: when a release is being rolled out, no other device is updated until its halted-<version> file is deleted in the updater's state folder; a newer release is tried by itself.".to_owned()
        } else {
            format!(
                "**The rollout of tentacle {v} stays halted even if the restore worked**: no other device is updated until the file halted-{v} is deleted in the updater's state folder (`rm /var/lib/tentacle-fleet/halted-{v}`); a newer release is tried by itself.",
                v = cx.v.version
            )
        },
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-fail-ha-{}-{}", p.to, d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

fn ticket_ha_no_backup(cx: &mut Ctx, d: &Dev, latest: &str, why: &str, gave_up: bool) {
    let subject = clean(
        &format!(
            "HA Tentacle app {latest} on {} not updated: no backup",
            d.name
        ),
        80,
    );
    let ending = if gave_up {
        "The updater has given up on this app version after several tries; a newer app version is tried, or delete ha-attempt-<device>-<version> in its state folder to try again."
    } else {
        "The updater tries again after a wait (up to three tries for this app version)."
    };
    let body = format!(
        "tentacle-fleet did not update the Tentacle app on {name} to {latest}: no partial backup of the app could be confirmed, and the app is never updated without one.\n\nWhy: {why}\n\nNothing was changed on the app by the update. {ending} Parent: {epic}.",
        name = d.name,
        epic = cx.cfg.epic,
    );
    let key = format!(
        "tentacle-update-nobackup-ha-{latest}-{}{}",
        d.id,
        if gave_up { "-gaveup" } else { "" }
    );
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

// ---- the record ----

/// The status update's title. A failure that changed nothing, or whose way
/// back did not work, is not a rollback (FT-1863).
fn rollout_title(rep: &Report, v: Version) -> String {
    const NOT_ROLLED_BACK: [&str; 7] = [
        "no rollback",
        "nothing was rolled back",
        "nothing was switched",
        "it was not switched",
        "nothing was restored",
        "nothing was overwritten",
        "RESTORE FAILED",
    ];
    // a restore that only left a part over (exit 72, 73) did go back
    let not = rep.count(|o| {
        matches!(o, Outcome::Failed(w) if !w.contains("the old program is back")
            && NOT_ROLLED_BACK.iter().any(|n| w.contains(n)))
    });
    let mut title = format!(
        "Tentacle {v} rollout: {} done, {} waiting, {} rolled back",
        rep.done(),
        rep.waiting(),
        rep.failed() - not
    );
    if not > 0 {
        title.push_str(&format!(", {not} failed without a rollback"));
    }
    title
}

fn record(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    gh: &dyn Github,
    state: &State,
    rep: &Report,
    v: Version,
    prev: Option<Version>,
) {
    if rep.rows.is_empty() && rep.behind.is_empty() {
        return;
    }
    let (done, waiting, failed) = (rep.done(), rep.waiting(), rep.failed());
    let mut key = format!("tentacle-update-su-{v}-d{done}-w{waiting}-r{failed}");
    if rep.refused.is_some() {
        key.push_str(&format!("-stopped-b{}", rep.behind.len()));
    }
    if state.recorded(v).as_deref() != Some(&key) {
        let title = clean(
            &match rep.refused {
                Some(_) => format!("Tentacle {v} rollout stopped: {} behind", rep.behind.len()),
                None => rollout_title(rep, v),
            },
            200,
        );
        let list = |names: Vec<String>| {
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.join(", ")
            }
        };
        let behind: String = rep
            .behind
            .iter()
            .map(|b| format!("\n  - {}: {}", b.short(), clean(&b.reason, 120)))
            .collect();
        let body = format!(
            "Tentacle {v}.\n- Done ({done}): {}\n- Waiting ({waiting}): {}\n- Failed or rolled back ({failed}): {}\n- Behind ({}):{behind}\n\n{}",
            list(rep.names(|o| matches!(o, Outcome::Updated(_) | Outcome::Current))),
            list(rep.names(|o| matches!(
                o,
                Outcome::Waiting(_) | Outcome::NotTried(_) | Outcome::Unreachable(_)
            ))),
            list(rep.names(|o| matches!(o, Outcome::Failed(_)))),
            rep.behind.len(),
            clean(&rep.line(), 1500),
        );
        if flynn.status_update(&key, &title, &body).is_ok() {
            let _ = state.set_recorded(v, &key);
        }
    }
    // the tickets of the PRs this release carries: once per version, after a
    // pass with no failure that put the release on at least one device
    if rep.failed() == 0 && done > 0 && !state.commented(v) {
        let Some(prev) = prev else { return };
        let Ok(subjects) = gh.commit_subjects(&prev.tag(), &v.tag()) else {
            return;
        };
        let mut all_ok = true;
        for t in release::tickets_in(&subjects) {
            let body = format!(
                "Tentacle {v} carries this change and is on {done} device(s): {}. Waiting (off or not yet asked): {}. Rollout by tentacle-fleet ({}).",
                rep.names(|o| matches!(o, Outcome::Updated(_) | Outcome::Current))
                    .join(", "),
                {
                    let w = rep.names(|o| {
                        matches!(
                            o,
                            Outcome::Waiting(_) | Outcome::NotTried(_) | Outcome::Unreachable(_)
                        )
                    });
                    if w.is_empty() {
                        "none".to_owned()
                    } else {
                        w.join(", ")
                    }
                },
                cfg.epic
            );
            if flynn
                .comment(&format!("tentacle-update-cm-{v}-{t}"), &t, &body)
                .is_err()
            {
                all_ok = false;
            }
        }
        if all_ok {
            let _ = state.set_commented(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const APP: &str = "a1b2c3d4_flynnos_tentacle";
    const NAME: &str = "tentacle-fleet app update 0.1.7 to 0.1.8 0123456789abcdef0123456789abcdef";

    /// `ha backups info <slug> --raw-json` as the Supervisor on the device
    /// prints it (keys and nesting read from a real answer), with made-up
    /// values.
    fn real_info() -> Value {
        json!({
            "slug": "b0000001",
            "type": "partial",
            "name": NAME,
            "date": "2026-12-21T18:04:05.123456+00:00",
            "size": 12.5,
            "size_bytes": 13107200,
            "compressed": true,
            "protected": false,
            "location_attributes": {".local": {"protected": false, "size_bytes": 13107200}},
            "supervisor_version": "2026.12.4",
            "homeassistant": null,
            "location": null,
            "locations": [null],
            "repositories": ["https://example.invalid/addons"],
            "folders": [],
            "homeassistant_exclude_database": false,
            "extra": {},
            "addons": [{"slug": APP, "name": "FlynnOS Tentacle", "version": "0.1.7", "size": 0.0}]
        })
    }

    fn check(d: &Value) -> Result<(), String> {
        check_backup(d, "b0000001", NAME, APP, "0.1.7")
    }

    #[test]
    fn the_real_shape_with_the_one_app_passes() {
        assert_eq!(check(&real_info()), Ok(()));
        // the newer Supervisor writes `apps` instead of `addons`
        let mut v = real_info();
        let a = v["addons"].take();
        v["apps"] = a;
        v.as_object_mut().unwrap().remove("addons");
        assert_eq!(check(&v), Ok(()));
    }

    #[test]
    fn each_wrong_backup_is_refused() {
        let with = |f: &dyn Fn(&mut Value)| {
            let mut v = real_info();
            f(&mut v);
            check(&v).unwrap_err()
        };
        assert!(with(&|v| v["addons"][0]["version"] = json!("0.1.6")).contains("at 0.1.7"));
        assert!(with(&|v| v["type"] = json!("full")).contains("not a partial"));
        assert!(with(&|v| v["folders"] = json!(["ssl"])).contains("more than the app"));
        assert!(with(&|v| v["homeassistant"] = json!("2026.12.4")).contains("more than the app"));
        assert!(
            with(&|v| v["addons"] = json!([
                {"slug": APP, "name": "x", "version": "0.1.7", "size": 0.0},
                {"slug": "core_ssh", "name": "x", "version": "10.6.0", "size": 0.0}
            ]))
            .contains("exactly this one app")
        );
        assert!(with(&|v| v["addons"] = json!([])).contains("exactly this one app"));
        assert!(with(&|v| v["addons"][0]["slug"] = json!("core_ssh")).contains("exactly"));
        assert!(with(&|v| v["slug"] = json!("b0000002")).contains("under its slug"));
        assert!(with(&|v| v["name"] = json!("Full backup")).contains("name it was made with"));
        assert!(with(&|v| v["date"] = json!("yesterday")).contains("date"));
        assert!(with(&|v| v["date"] = Value::Null).contains("date"));
        assert!(with(&|v| v["size_bytes"] = json!(0)).contains("size"));
        assert!(with(&|v| v["size_bytes"] = Value::Null).contains("size"));
    }

    #[test]
    fn the_supervisors_date_is_read_as_a_time() {
        assert_eq!(parse_date_ms("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(
            parse_date_ms("1970-01-01T00:16:40.000000+00:00"),
            Some(1_000_000)
        );
        assert_eq!(
            parse_date_ms("2026-12-21T18:04:05.123456+00:00"),
            Some(1_797_876_245_123)
        );
        // an offset is taken off, Z is UTC, no offset is UTC
        assert_eq!(
            parse_date_ms("2026-12-21T20:04:05+02:00"),
            Some(1_797_876_245_000)
        );
        assert_eq!(
            parse_date_ms("2026-12-21T18:04:05Z"),
            Some(1_797_876_245_000)
        );
        assert_eq!(
            parse_date_ms("2026-12-21T18:04:05"),
            Some(1_797_876_245_000)
        );
        for bad in [
            "",
            "x",
            "2026-13-21T18:04:05",
            "2026-12-21T25:04:05",
            "2026-12-21T18:04:05*",
        ] {
            assert_eq!(parse_date_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn dates_are_checked_for_shape() {
        assert!(looks_like_a_date("2026-12-21T18:04:05.123456+00:00"));
        assert!(looks_like_a_date("2026-12-21T18:04"));
        for bad in [
            "",
            "2026-12-21",
            "2026/12/21T18:04:05",
            "20261221T180405",
            "x",
        ] {
            assert!(!looks_like_a_date(bad), "{bad}");
        }
    }

    #[test]
    fn the_title_counts_a_partly_restored_device_as_rolled_back() {
        let row = |w: &str| Row {
            name: "a".into(),
            outcome: Outcome::Failed(w.into()),
        };
        let rep = Report {
            rows: vec![
                row(
                    "x; RESTORE FAILED (exit 72): y; the old program is back, the old log job is not",
                ),
                row(
                    "x; RESTORE FAILED (exit 73): y; the old program is back, the Tentacle did not restart",
                ),
                row("x; RESTORE FAILED (exit 70): y; nothing was overwritten"),
                row("x; nothing was changed on the device; no rollback"),
            ],
            ..Report::default()
        };
        assert!(
            rollout_title(&rep, Version(0, 3, 9))
                .ends_with("2 rolled back, 2 failed without a rollback")
        );
    }
}
