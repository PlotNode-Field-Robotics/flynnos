//! One run of the updater: find the newest attested release, update ARCADE
//! (the canary), then every other device one at a time, check each, roll back
//! a bad one, and record what happened in FlynnOS.
//!
//! Nothing here starts a process or opens a socket: devices, FlynnOS, GitHub
//! and the clock come in through traits, and the tests use fakes.

use super::release::{self, Github, Verified, Version};
use super::script::{self, Install, Kind};
use super::state::{Pending, State};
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

#[derive(Clone, Debug)]
pub struct Question {
    pub id: String,
    pub answer: Option<String>,
    /// This updater created the item (its own question, not a lookalike).
    pub ours: bool,
    /// The answer was written by the owner role (FlynnOS marks the writer's
    /// role on the change); a relayed or agent answer is not.
    pub by_owner: bool,
}

/// Everything the updater needs from FlynnOS.
pub trait Flynn {
    fn devices(&mut self) -> Result<Vec<Dev>, String>;
    fn run(&mut self, dev: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, RunErr>;
    fn heartbeat(&mut self, dev_id: &str) -> Result<Option<Hb>, String>;
    fn file_ticket(&mut self, key: &str, subject: &str, body: &str) -> Result<(), String>;
    fn status_update(&mut self, key: &str, title: &str, body: &str) -> Result<(), String>;
    fn comment(&mut self, key: &str, ticket: &str, body: &str) -> Result<(), String>;
    /// The question item with this id, if it exists and is a question.
    fn question(&mut self, id: &str) -> Result<Option<Question>, String>;
    /// Write the question to Flynn. Ok means it was written, not that it
    /// can be found yet: look it up with `find_ask`.
    fn ask(&mut self, key: &str, nonce: &str, subject: &str, body: &str) -> Result<(), String>;
    /// Look a question up by its nonce: the id of our own question that
    /// carries it. Ok(None) means the lookup clearly found nothing.
    fn find_ask(&mut self, nonce: &str) -> Result<Option<String>, String>;
}

pub trait Clock {
    fn now_ms(&self) -> i64;
    fn sleep(&self, secs: u64);
    /// Random hex that nobody could have guessed.
    fn nonce(&self) -> String;
}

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
    /// Could not be reached or asked; tried again next run.
    Unreachable(String),
}

#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub outcome: Outcome,
}

#[derive(Debug, Default)]
pub struct Report {
    pub version: Option<Version>,
    pub rows: Vec<Row>,
    /// The release was refused, or the run could not start; the plain reason.
    pub refused: Option<String>,
    pub halted: bool,
}

impl Report {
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
}

/// The longest subject FlynnOS accepts.
pub const MAX_SUBJECT: usize = 80;
/// How long to wait before asking again when a written question could not be
/// found at all.
const REASK_MS: i64 = 24 * 60 * 60 * 1000;

/// The subject of the HA app question: short, with the whole nonce in it.
pub fn ha_ask_subject(latest: &str, nonce: &str) -> String {
    format!("HA Tentacle app {latest}? [{nonce}]")
}

fn ha_ask_body(name: &str, have: &str, latest: &str, epic: &str, nonce: &str) -> String {
    format!(
        "The Tentacle app on {name} can update from {have} to {latest} (Supervisor store). Updating restarts the app only, not Home Assistant. The updater does it after you answer approve; any other answer leaves it as it is. Parent: {epic}. Ref: {nonce}"
    )
}

/// Ask Flynn once, or find the question an earlier run already wrote. A
/// question that was written but not found again is remembered (nonce and key)
/// and looked up again before anything is asked a second time.
fn ask_ha(cx: &mut Ctx, d: &Dev, have: &str, latest: &str) -> Outcome {
    if let Some(m) = cx.state.ha_unconfirmed(&d.id, latest) {
        return match cx.flynn.find_ask(&m.nonce) {
            Err(e) => {
                Outcome::Unreachable(format!("cannot look for the question: {}", clean(&e, 100)))
            }
            Ok(Some(id)) => save_ha_ask(cx, d, have, latest, &id),
            Ok(None) => {
                let now = cx.clock.now_ms();
                if now - m.at_ms < REASK_MS {
                    Outcome::Waiting(
                        "asked Flynn, but the question is not found yet; not asking again today"
                            .into(),
                    )
                } else {
                    // a lookup that clearly found nothing, and a day has passed
                    cx.state.clear_ha_unconfirmed(&d.id, latest);
                    ask_ha_new(cx, d, have, latest)
                }
            }
        };
    }
    ask_ha_new(cx, d, have, latest)
}

fn ask_ha_new(cx: &mut Ctx, d: &Dev, have: &str, latest: &str) -> Outcome {
    let nonce = cx.clock.nonce();
    let subject = ha_ask_subject(latest, &nonce);
    if subject.chars().count() > MAX_SUBJECT {
        return Outcome::Unreachable("cannot ask Flynn: the question subject is too long".into());
    }
    let body = ha_ask_body(&d.name, have, latest, &cx.cfg.epic, &nonce);
    let key = format!("tentacle-update-ask-{}-{latest}-{nonce}", d.id);
    // remember it before it is written, so a run that dies in between never asks twice
    let at = cx.clock.now_ms();
    if let Err(e) = cx.state.set_ha_unconfirmed(&d.id, latest, &nonce, &key, at) {
        return Outcome::Unreachable(format!("cannot keep the ask marker: {e}"));
    }
    if let Err(e) = cx.flynn.ask(&key, &nonce, &subject, &body) {
        // the write may have landed even though the call failed: keep the
        // marker so the next run looks for it instead of asking blindly
        return Outcome::Unreachable(format!("cannot ask Flynn: {}", clean(&e, 100)));
    }
    match cx.flynn.find_ask(&nonce) {
        Ok(Some(id)) => save_ha_ask(cx, d, have, latest, &id),
        Ok(None) => Outcome::Unreachable(
            "asked Flynn, but the question was not found again; will look again next run".into(),
        ),
        Err(e) => Outcome::Unreachable(format!(
            "asked Flynn, but cannot look for it yet: {}",
            clean(&e, 100)
        )),
    }
}

fn save_ha_ask(cx: &mut Ctx, d: &Dev, have: &str, latest: &str, id: &str) -> Outcome {
    match cx.state.set_ha_ask(&d.id, latest, id) {
        Ok(()) => {
            cx.state.clear_ha_unconfirmed(&d.id, latest);
            Outcome::Waiting(format!("asked Flynn to approve {have} to {latest}"))
        }
        Err(e) => Outcome::Unreachable(format!("asked, but cannot keep its id: {e}")),
    }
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
    // a device that was left mid-install is looked at first, even for a
    // halted version, and the rollout does not move on while it is unsure
    if !cfg.dry_run
        && !state.pending_devices().is_empty()
        && let Ok(devs) = flynn.devices()
    {
        let mut blocked = false;
        for id in state.pending_devices() {
            let Some(d) = devs.iter().find(|d| d.id == id) else {
                blocked = true;
                continue;
            };
            let is_mac = state.pending(&id).is_some_and(|p| p.mac);
            let outcome = recover(cfg, flynn, clock, state, d);
            // a laptop that is asleep, away, or could not be put back waits
            // (with its ticket) and holds nobody back; its failure halts the
            // Macs only
            let unresolved = !matches!(outcome, Outcome::Current) && !is_mac;
            if matches!(outcome, Outcome::Failed(_)) && !is_mac {
                rep.halted = true;
            }
            blocked |= unresolved;
            rep.rows.push(Row {
                name: d.name.clone(),
                outcome,
            });
        }
        if blocked {
            rep.refused = Some(format!(
                "a device was left mid-install and is not settled; no other device is touched ({})",
                clean(&rep.line_rows(), 300)
            ));
            return rep;
        }
        rep.rows.clear();
        rep.halted = false;
    }
    if let Some(why) = state.halted(v) {
        rep.refused = Some(format!(
            "{v} is halted ({}); the next release is tried by itself, or delete halted-{v} in the state folder",
            clean(&why, 200)
        ));
        return rep;
    }
    let verified = match release::verify(gh, v, &cfg.work_dir.join(v.to_string())) {
        Ok(x) => x,
        Err(e) => {
            rep.refused = Some(format!("{} refused: {e}", v.tag()));
            return rep;
        }
    };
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
        let mut cx = Ctx {
            cfg,
            flynn: &mut *flynn,
            clock,
            v: &verified,
            state,
            mac: false,
        };
        let outcome = update_device(&mut cx, d);
        // a Mac that failed halts the Macs only (it wrote halted-mac itself)
        let is_mac = cx.mac;
        let bad = matches!(outcome, Outcome::Failed(_)) && !is_mac;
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
        record(cfg, flynn, gh, state, &rep, v, prev);
    }
    rep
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

/// The probe found no Tentacle. "Not installed" is said only when Kora does
/// not hear one either: a device whose heartbeat reports a version has a
/// Tentacle the updater simply cannot see, and that is a hand update (FT-1380).
fn not_found(cx: &mut Ctx, d: &Dev) -> Outcome {
    match cx.flynn.heartbeat(&d.id) {
        Ok(Some(hb)) if !hb.version.trim().is_empty() && hb.age_s <= HEARD_RECENTLY_S => {
            Outcome::Waiting(format!(
                "needs a hand update: Kora hears Tentacle {} from {} ({}s ago), but the updater cannot find the program on it, so it cannot update it safely",
                clean(&hb.version, 20),
                d.name,
                hb.age_s
            ))
        }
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
    if have > cx.v.version {
        return Some(Outcome::Skipped(format!(
            "has {have}, newer than {}; not downgraded",
            cx.v.version
        )));
    }
    if have == cx.v.version {
        // nothing was changed here, so nothing to put back and no halt: the
        // rollout just does not go past a canary that is not healthy
        return Some(match check_health(cx, d, None, true) {
            Ok(()) => Outcome::Current,
            Err(e) => Outcome::Unreachable(format!("already on {have} but not healthy: {e}")),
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
        },
    ) {
        return Outcome::Unreachable(format!("cannot record the install start: {e}"));
    }
    let started = cx.clock.now_ms();
    let res = run(
        cx,
        d,
        &install,
        &format!("tentacle update to {}", cx.v.version),
        20,
    );
    // (why it failed, whether tentacle.prev now holds `have`)
    let (why, prev_saved) = match res {
        Err(RunErr::Off(m)) => {
            // the pending record stays: the next contact settles it
            return Outcome::Waiting(format!(
                "went off during the install ({}); checked and put back if needed at the next contact",
                clean(&m, 80)
            ));
        }
        // the connection broke: it may still be running; look at the device
        Err(RunErr::Other(m)) => (
            Some(format!(
                "the install command did not finish: {}",
                clean(&m, 120)
            )),
            true,
        ),
        Ok(o) if !o.ok() => (
            Some(format!(
                "install exit {}: {}",
                o.exit,
                clean(o.stderr.lines().last().unwrap_or(""), 160)
            )),
            o.stdout.contains(script::PREV_SAVED),
        ),
        Ok(_) => (None, true),
    };
    let why = match why {
        Some(w) => Some(w),
        None => check_health(cx, d, Some(started), false).err(),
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
        ticket_failure(cx, d, &why, note);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    let note = restore_std(cx, d, pikvm, have);
    ticket_failure(cx, d, &why, &note);
    Outcome::Failed(format!("{why}; {note}"))
}

/// Put `have` back from `tentacle.prev` (which must be `have`). The pending
/// record is cleared once that worked, or was refused as unsafe.
pub(super) fn restore_std(cx: &mut Ctx, d: &Dev, pikvm: bool, have: Version) -> String {
    let rb = run(
        cx,
        d,
        &script::rollback(pikvm, have),
        "tentacle update failed: restore tentacle.prev",
        5,
    );
    match rb {
        Ok(o) if o.ok() => {
            cx.state.clear_pending(&d.id);
            "tentacle.prev was restored".to_owned()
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
                clean(o.stderr.lines().last().unwrap_or(""), 120)
            )
        }
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            format!("RESTORE FAILED: {}", clean(&m, 120))
        }
    }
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
        return Outcome::Current;
    };
    // only the target version and the trust-free parts are used here
    let stub = Verified {
        version: p.target,
        sha: Default::default(),
        install_sh: String::new(),
        dir: PathBuf::new(),
        mac: Err("only the target version is used here".into()),
    };
    let mut cx = Ctx {
        cfg,
        flynn,
        clock,
        v: &stub,
        state,
        mac: p.mac,
    };
    let hcmd = health_cmd(&cx);
    let hl = match run(
        &mut cx,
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
    match check_health_for(&mut cx, d, p.target, None, false) {
        Ok(()) => {
            state.clear_pending(&d.id);
            Outcome::Current
        }
        Err(why) if p.mac => {
            let why = format!("the install of {} was left half done: {why}", p.target);
            super::mac::settle(&mut cx, d, p.prev, &why, None)
        }
        Err(why) => {
            let why = format!("the install of {} was left half done: {why}", p.target);
            let note = restore_std(&mut cx, d, p.pikvm, p.prev);
            ticket_failure(&mut cx, d, &why, &note);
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
                    match cx.flynn.heartbeat(&d.id) {
                        Ok(Some(hb)) => {
                            let fresh = hb.age_s <= cx.cfg.hb_max_age_s
                                && since.is_none_or(|s| hb.age_s * 1000 <= cx.clock.now_ms() - s);
                            if hb.version == target.to_string() && fresh {
                                return Ok(());
                            }
                            last = format!(
                                "Kora's last heartbeat says {} and is {}s old",
                                clean(&hb.version, 20),
                                hb.age_s
                            );
                        }
                        Ok(None) => last = "Kora has no heartbeat from it".into(),
                        Err(e) => last = format!("cannot read Kora: {}", clean(&e, 80)),
                    }
                }
            }
            Err(RunErr::Off(m) | RunErr::Other(m)) => last = format!("device: {}", clean(&m, 100)),
        }
        if once || cx.clock.now_ms() >= deadline {
            return Err(format!("not healthy after the install: {last}"));
        }
        cx.clock.sleep(cx.cfg.health_poll_s);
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
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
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
    let back = |cx: &mut Ctx, d: &Dev| {
        let _ = run(
            cx,
            d,
            "sudo -n git -C /etc/nixos checkout -- tentacle-pin.json\n",
            "tentacle update: put the pin back",
            2,
        );
    };
    let why = match run(
        cx,
        d,
        &script::nix_write_pin(&pin),
        "tentacle update: write the pin",
        2,
    ) {
        Ok(o) if o.ok() => None,
        Ok(o) => Some(format!("writing the pin failed: exit {}", o.exit)),
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            Some(format!("writing the pin: {}", clean(&m, 100)))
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
            Ok(o) => Some(format!(
                "nixos-rebuild build refused (nothing was switched): {}",
                clean(o.stderr.lines().last().unwrap_or(""), 200)
            )),
            Err(RunErr::Off(m) | RunErr::Other(m)) => Some(format!("build: {}", clean(&m, 100))),
        }
    });
    if let Some(why) = why {
        back(cx, d);
        ticket_failure(
            cx,
            d,
            &why,
            "the pin file was put back with git checkout; nothing was switched",
        );
        return Outcome::Failed(why);
    }
    // 4. switch, 5. health
    let started = cx.clock.now_ms();
    let why = match run(
        cx,
        d,
        &script::nix_switch(&host),
        "tentacle update: nixos-rebuild switch",
        40,
    ) {
        Ok(o) if o.ok() => check_health(cx, d, Some(started), false).err(),
        Ok(o) => Some(format!(
            "switch failed: exit {}: {}",
            o.exit,
            clean(o.stderr.lines().last().unwrap_or(""), 160)
        )),
        Err(RunErr::Off(m) | RunErr::Other(m)) => Some(format!("switch: {}", clean(&m, 100))),
    };
    let Some(why) = why else {
        // 6. healthy: commit the pin
        let note = match run(
            cx,
            d,
            &script::nix_commit(cx.v.version),
            "tentacle update: commit the pin",
            2,
        ) {
            Ok(o) if o.ok() => None,
            _ => Some("the pin is live but its git commit failed".to_owned()),
        };
        if let Some(n) = note {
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
                    "{n}. Commit /etc/nixos/tentacle-pin.json by hand. Parent: {}.",
                    cx.cfg.epic
                ),
            );
        }
        return Outcome::Updated(have.to_string());
    };
    let (rb, rb_ok) = match run(
        cx,
        d,
        &script::nix_rollback(),
        "tentacle update failed: switch --rollback",
        40,
    ) {
        Ok(o) if o.ok() => (
            "rolled back with nixos-rebuild switch --rollback; the pin was restored with git checkout".to_owned(),
            true,
        ),
        Ok(o) => (
            format!(
                "ROLLBACK FAILED (exit {}): {}",
                o.exit,
                clean(o.stderr.lines().last().unwrap_or(""), 120)
            ),
            false,
        ),
        Err(RunErr::Off(m) | RunErr::Other(m)) => {
            // the pin file may still be changed; the next run ignores that
            // one file when it checks for Flynn's own edits, and rewrites it
            (format!("ROLLBACK FAILED: {}", clean(&m, 100)), false)
        }
    };
    if !rb_ok {
        let key = format!("tentacle-update-rollback-failed-{}-{}", cx.v.version, d.id);
        let _ = cx.flynn.file_ticket(
            &key,
            &clean(&format!("{}: NixOS rollback FAILED after tentacle {}", d.name, cx.v.version), 80),
            &format!(
                "The pinned tentacle {v} was not healthy on {name} and `nixos-rebuild switch --rollback` did not succeed: {rb}. The machine may still be on the new generation; check it by hand (boot menu has the older one) and `git -C /etc/nixos status` for tentacle-pin.json. Parent: {epic}.",
                v = cx.v.version,
                name = d.name,
                epic = cx.cfg.epic
            ),
        );
    }
    ticket_failure(cx, d, &why, &rb);
    Outcome::Failed(format!("{why}; {rb}"))
}

// ---- Home Assistant app ----

fn json_of(out: &str) -> Option<Value> {
    let s = out.trim();
    let start = s.find('{')?;
    serde_json::from_str(&s[start..]).ok()
}

fn ha_apps(v: &Value) -> Vec<&Value> {
    v["data"]["addons"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn ha_flow(cx: &mut Ctx, d: &Dev) -> Outcome {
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
    let Some(j) = json_of(&ls.stdout) else {
        return Outcome::Unreachable("ha addons gave no JSON".into());
    };
    let slug = ha_apps(&j)
        .iter()
        .filter_map(|a| a["slug"].as_str())
        .find(|s| script::valid_slug(s))
        .map(str::to_owned);
    let Some(slug) = slug else {
        return Outcome::Skipped("the Tentacle app is not installed from the store here".into());
    };
    let info = |cx: &mut Ctx| -> Result<Value, String> {
        match run(
            cx,
            d,
            &script::ha_info(&slug),
            "tentacle update: app info",
            3,
        ) {
            Ok(o) if o.ok() => json_of(&o.stdout).ok_or_else(|| "no JSON".to_owned()),
            Ok(o) => Err(format!("exit {}", o.exit)),
            Err(RunErr::Off(m) | RunErr::Other(m)) => Err(clean(&m, 100)),
        }
    };
    let cur = match info(cx) {
        Ok(j) => j,
        Err(e) => return Outcome::Unreachable(format!("app info: {e}")),
    };
    let have = cur["data"]["version"].as_str().unwrap_or("").to_owned();
    let latest = cur["data"]["version_latest"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let update = cur["data"]["update_available"].as_bool().unwrap_or(false);
    let valid = |s: &str| {
        !s.is_empty()
            && s.len() <= 20
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    if !valid(&have) || !valid(&latest) {
        return Outcome::Unreachable("the app's version is not readable".into());
    }
    if !update {
        // No newer app in the store. That is not "current": the app may still
        // bundle an older Tentacle than the release (FT-1287). Compare what
        // Kora's heartbeat says the app really runs with the release.
        return ha_tentacle_check(cx, d, &have);
    }
    // Restarting the app needs Flynn's yes: a question with one tap in Portal.
    // Only the question this updater created itself counts (its id is kept
    // in the state folder, and its title carries a random nonce), and only an
    // answer the owner role wrote: a lookalike question, a relayed yes or an
    // answer from anyone else is ignored.
    match cx.state.ha_ask(&d.id, &latest) {
        None => {
            if cx.cfg.dry_run {
                return Outcome::Waiting("dry run: would ask Flynn".into());
            }
            return ask_ha(cx, d, &have, &latest);
        }
        Some(id) => match cx.flynn.question(&id) {
            Err(e) => {
                return Outcome::Unreachable(format!(
                    "cannot read the question: {}",
                    clean(&e, 100)
                ));
            }
            Ok(None) => {
                return Outcome::Waiting(format!(
                    "the question {id} is gone; not updating {have} to {latest}"
                ));
            }
            Ok(Some(q)) => {
                let a = q
                    .answer
                    .clone()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                if a.is_empty() {
                    return Outcome::Waiting(format!(
                        "waiting for Flynn's tap on {} ({have} to {latest})",
                        q.id
                    ));
                }
                if !q.ours || q.id != id {
                    return Outcome::Waiting(format!(
                        "{} is not the question this updater asked; ignored",
                        clean(&q.id, 20)
                    ));
                }
                if !q.by_owner {
                    return Outcome::Waiting(format!(
                        "the answer on {} was not written by the owner (relayed or from an agent); ignored",
                        q.id
                    ));
                }
                if !(a.starts_with("approve") || a == "yes") {
                    return Outcome::Waiting(format!(
                        "Flynn answered {}: not updating {have} to {latest}",
                        q.id
                    ));
                }
            }
        },
    }
    if cx.cfg.dry_run {
        return Outcome::Waiting("dry run: approved, would update".into());
    }
    // approved: update (the Supervisor restarts the app), options, restart
    let started = cx.clock.now_ms();
    let mut why: Option<String> = None;
    match run(
        cx,
        d,
        &script::ha_update(&slug),
        "tentacle update: ha addons update",
        15,
    ) {
        Ok(o) if o.ok() => {}
        Ok(o) => why = Some(format!("ha addons update failed: exit {}", o.exit)),
        Err(RunErr::Off(m) | RunErr::Other(m)) => why = Some(format!("update: {}", clean(&m, 100))),
    }
    if why.is_none() {
        let opts = info(cx).ok().and_then(|j| {
            let o = j["data"]["options"].clone();
            o.is_object().then(|| o.to_string())
        });
        if let Some(o) = opts.filter(|o| !o.contains("FLYNNOS_OPT_END") && !o.contains('\n')) {
            match run(
                cx,
                d,
                &script::ha_options(&slug, &o),
                "tentacle update: set the app's options",
                3,
            ) {
                Ok(r) if r.ok() => {}
                Ok(r) => why = Some(format!("setting the options failed: exit {}", r.exit)),
                Err(RunErr::Off(m) | RunErr::Other(m)) => {
                    why = Some(format!("options: {}", clean(&m, 100)))
                }
            }
        }
    }
    if why.is_none() {
        match run(
            cx,
            d,
            &script::ha_restart(&slug),
            "tentacle update: ha addons restart",
            5,
        ) {
            Ok(o) if o.ok() => {}
            Ok(o) => why = Some(format!("restart failed: exit {}", o.exit)),
            Err(RunErr::Off(m) | RunErr::Other(m)) => {
                why = Some(format!("restart: {}", clean(&m, 100)))
            }
        }
    }
    if why.is_none() {
        why = ha_healthy(cx, d, &slug, &latest, started).err();
    }
    match why {
        None => Outcome::Updated(have),
        Some(why) => {
            // the Supervisor has no downgrade: say so, ticket, halt
            let note = "the Supervisor has no downgrade; the app stays on the new version until Flynn restores a backup or fixes it";
            ticket_failure_ha(cx, d, &why, note);
            Outcome::Failed(format!("{why}; {note}"))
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

fn ha_healthy(cx: &mut Ctx, d: &Dev, slug: &str, latest: &str, since: i64) -> Result<(), String> {
    let deadline = cx.clock.now_ms() + (cx.cfg.health_wait_s as i64) * 1000;
    let mut last: String;
    loop {
        match run(
            cx,
            d,
            &script::ha_info(slug),
            "tentacle update: health check",
            3,
        ) {
            Ok(o) => match json_of(&o.stdout) {
                Some(j) => {
                    let v = j["data"]["version"].as_str().unwrap_or("");
                    let st = j["data"]["state"].as_str().unwrap_or("");
                    if v != latest {
                        last = format!("the app is on {v}, not {latest}");
                    } else if st != "started" {
                        last = format!("the app state is {st}");
                    } else {
                        match cx.flynn.heartbeat(&d.id) {
                            Ok(Some(hb))
                                if hb.age_s <= cx.cfg.hb_max_age_s
                                    && hb.age_s * 1000 <= cx.clock.now_ms() - since =>
                            {
                                return Ok(());
                            }
                            Ok(Some(hb)) => {
                                last = format!("Kora's last heartbeat is {}s old", hb.age_s)
                            }
                            Ok(None) => last = "Kora has no heartbeat from it".into(),
                            Err(e) => last = format!("cannot read Kora: {}", clean(&e, 80)),
                        }
                    }
                }
                None => last = "app info is not JSON".into(),
            },
            Err(RunErr::Off(m) | RunErr::Other(m)) => last = format!("device: {}", clean(&m, 100)),
        }
        if cx.clock.now_ms() >= deadline {
            return Err(format!("not healthy after the update: {last}"));
        }
        cx.clock.sleep(cx.cfg.health_poll_s);
    }
}

fn ticket_failure_ha(cx: &mut Ctx, d: &Dev, why: &str, note: &str) {
    let subject = clean(&format!("HA Tentacle app update on {} failed", d.name), 80);
    let body = format!(
        "tentacle-fleet updated the Tentacle app on {} after Flynn's approval and it is not healthy.\n\nWhy: {why}\nNote: {note}\n\nHome Assistant itself was not restarted. The rollout of {} is halted. Parent: {}.",
        d.name, cx.v.version, cx.cfg.epic
    );
    let key = format!("tentacle-update-fail-{}-{}", cx.v.version, d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

// ---- the record ----

fn record(
    cfg: &Config,
    flynn: &mut dyn Flynn,
    gh: &dyn Github,
    state: &State,
    rep: &Report,
    v: Version,
    prev: Option<Version>,
) {
    if rep.rows.is_empty() {
        return;
    }
    let (done, waiting, failed) = (rep.done(), rep.waiting(), rep.failed());
    let key = format!("tentacle-update-su-{v}-d{done}-w{waiting}-r{failed}");
    if state.recorded(v).as_deref() != Some(&key) {
        let title = clean(
            &format!("Tentacle {v} rollout: {done} done, {waiting} waiting, {failed} rolled back"),
            200,
        );
        let list = |names: Vec<String>| {
            if names.is_empty() {
                "none".to_owned()
            } else {
                names.join(", ")
            }
        };
        let body = format!(
            "Tentacle {v}.\n- Done ({done}): {}\n- Waiting ({waiting}): {}\n- Failed or rolled back ({failed}): {}\n\n{}",
            list(rep.names(|o| matches!(o, Outcome::Updated(_) | Outcome::Current))),
            list(rep.names(|o| matches!(
                o,
                Outcome::Waiting(_) | Outcome::NotTried(_) | Outcome::Unreachable(_)
            ))),
            list(rep.names(|o| matches!(o, Outcome::Failed(_)))),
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
