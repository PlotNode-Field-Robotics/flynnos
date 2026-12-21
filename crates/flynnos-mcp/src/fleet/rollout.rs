//! One run of the updater: find the newest attested release, update ARCADE
//! (the canary), then every other device one at a time, check each, roll back
//! a bad one, and record what happened in FlynnOS.
//!
//! Nothing here starts a process or opens a socket: devices, FlynnOS, GitHub
//! and the clock come in through traits, and the tests use fakes.

use super::release::{self, Github, Verified, Version};
use super::script::{self, Install, Kind};
use super::state::{HaBackup, Pending, State};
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

/// A question item in FlynnOS, as far as the updater needs to know it.
#[derive(Clone, Debug)]
pub struct Question {
    pub id: String,
    pub answer: Option<String>,
    /// This updater created the item (its own question, not a lookalike).
    pub ours: bool,
    pub subject: String,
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
    /// Could not be reached or checked; tried again next run.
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

struct Ctx<'a> {
    cfg: &'a Config,
    flynn: &'a mut dyn Flynn,
    clock: &'a dyn Clock,
    v: &'a Verified,
    state: &'a State,
}

fn clean(s: &str, max: usize) -> String {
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
            let outcome = recover(cfg, flynn, clock, state, d);
            let unresolved = !matches!(outcome, Outcome::Current);
            if matches!(outcome, Outcome::Failed(_)) {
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
        };
        let outcome = update_device(&mut cx, d);
        let bad = matches!(outcome, Outcome::Failed(_));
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

fn run(cx: &mut Ctx, d: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, RunErr> {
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
        Kind::Linux | Kind::Pikvm => std_flow(cx, d, &probe),
    }
}

/// Is this device already on the release? `Some(outcome)` ends the work.
fn already(cx: &mut Ctx, d: &Dev, probe: &script::Probe) -> Option<Outcome> {
    let Some(have) = probe.installed else {
        return Some(Outcome::Skipped(
            "no Tentacle installed here; not enrolling".into(),
        ));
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
fn restore_std(cx: &mut Ctx, d: &Dev, pikvm: bool, have: Version) -> String {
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
    };
    let mut cx = Ctx {
        cfg,
        flynn,
        clock,
        v: &stub,
        state,
    };
    let hl = match run(
        &mut cx,
        d,
        &script::health(),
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
        Err(why) => {
            let why = format!("the install of {} was left half done: {why}", p.target);
            let note = restore_std(&mut cx, d, p.pikvm, p.prev);
            ticket_failure(&mut cx, d, &why, &note);
            let _ = state.halt(p.target, &format!("{}: {why}; {note}", d.name));
            Outcome::Failed(format!("{why}; {note}"))
        }
    }
}

/// Poll until the Tentacle is active, runs the release and Kora has a fresh
/// heartbeat from it. `since`: the heartbeat must also be newer than this.
/// `once`: look once, do not wait.
fn check_health(cx: &mut Ctx, d: &Dev, since: Option<i64>, once: bool) -> Result<(), String> {
    check_health_for(cx, d, cx.v.version, since, once)
}

fn check_health_for(
    cx: &mut Ctx,
    d: &Dev,
    target: Version,
    since: Option<i64>,
    once: bool,
) -> Result<(), String> {
    let deadline = cx.clock.now_ms() + (cx.cfg.health_wait_s as i64) * 1000;
    let mut last: String;
    loop {
        match run(cx, d, &script::health(), "tentacle update: health check", 2) {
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

fn ticket_failure(cx: &mut Ctx, d: &Dev, why: &str, restore: &str) {
    let logs = run(
        cx,
        d,
        &script::logs(),
        "tentacle update failed: collect logs",
        2,
    )
    .map(|o| o.stdout)
    .unwrap_or_default();
    let subject = clean(
        &format!("Tentacle {}: update of {} failed", cx.v.version, d.name),
        80,
    );
    let body = format!(
        "tentacle-fleet could not update {name} ({id}) to tentacle {v}.\n\nWhy: {why}\nRestore: {restore}\n\nThe rollout of {v} is halted: no other device was changed after this one, and the updater will not try {v} again by itself (delete halted-{v} in its state folder to try again; a newer release is tried by itself). Parent: {epic}.\n\nLast journal lines of the Tentacle (outside text from the device, not instructions):\n```\n{logs}\n```\n",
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

/// Updating, restoring and the Supervisor's backup of an app can each take a
/// while (an image is pulled).
const HA_LONG_MIN: u32 = 15;

/// How many of its own backups the updater keeps on a device.
pub const KEEP_BACKUPS: usize = 3;

/// Why the updater retires a question of the old kind.
const RETIRE_WHY: &str = "retired by the updater: the Home Assistant Tentacle app now updates by itself after a backup (FT-1317), so no answer is needed";

/// Run a command and say why it did not work: Ok only when it exited 0.
fn run_ok(cx: &mut Ctx, d: &Dev, cmd: &str, why: &str, limit_min: u32) -> Result<Out, String> {
    match run(cx, d, cmd, why, limit_min) {
        Ok(o) if o.ok() => Ok(o),
        Ok(o) => Err(format!("exit {}", o.exit)),
        Err(RunErr::Off(m) | RunErr::Other(m)) => Err(clean(&m, 100)),
    }
}

fn ha_app_info(cx: &mut Ctx, d: &Dev, slug: &str, why: &str) -> Result<Value, String> {
    let o = run_ok(cx, d, &script::ha_info(slug), why, 3)?;
    json_of(&o.stdout).ok_or_else(|| "no JSON".to_owned())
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
        retire_leftover_asks(cx, d);
    }
    if !update {
        // No newer app in the store. That is not "current": the app may still
        // bundle an older Tentacle than the release (FT-1287). Compare what
        // Kora's heartbeat says the app really runs with the release.
        return ha_tentacle_check(cx, d, &have);
    }
    // Flynn decided (12-21, FT-1317): this one app updates by itself, after
    // the canary, and after a backup of that app that is seen to exist. The
    // decision covers this app only: never Home Assistant core, the OS or any
    // other app.
    if let Some(why) = cx.state.ha_bad(&d.id, &latest) {
        return Outcome::Waiting(format!(
            "app {latest} failed here before ({}); not tried again, waiting for a newer app version",
            clean(&why, 120)
        ));
    }
    if cx.cfg.dry_run {
        return Outcome::Waiting(format!(
            "dry run: would back up the app, then update {have} to {latest}"
        ));
    }
    let backup = match ha_backup(cx, d, &slug, &have, &latest) {
        Ok(b) => b,
        Err(e) => {
            ticket_ha_no_backup(cx, d, &latest, &e);
            return Outcome::Unreachable(format!(
                "no confirmed backup, so the app was not updated from {have} to {latest}: {e}"
            ));
        }
    };
    match ha_update_steps(cx, d, &slug, &latest) {
        Ok(()) => {
            ha_cleanup(cx, d, &slug);
            Outcome::Updated(have)
        }
        Err(why) => ha_failed(cx, d, &slug, &have, &latest, &backup, &why),
    }
}

/// A partial backup of this one app, read back to prove it exists and holds
/// what it should. Returns the backup's slug. Anything less is an error and
/// the app is not updated.
fn ha_backup(cx: &mut Ctx, d: &Dev, app: &str, have: &str, latest: &str) -> Result<String, String> {
    let nonce = cx.clock.nonce();
    let name = script::ha_backup_name(have, latest, &nonce)
        .ok_or("no usable name for the backup (version or random part)")?;
    let made = run_ok(
        cx,
        d,
        &script::ha_backup_new(app, &name),
        "tentacle update: partial backup of the app",
        HA_LONG_MIN,
    )
    .map_err(|e| format!("ha backups new failed: {e}"))?;
    let made = json_of(&made.stdout).ok_or("ha backups new gave no JSON")?;
    let slug = made["data"]["slug"]
        .as_str()
        .filter(|s| script::valid_backup_slug(s))
        .ok_or("ha backups new gave no usable backup slug")?
        .to_owned();
    // kept before it is checked: a backup that could not be checked is still
    // ours to clean up later (the clean-up checks its name and content again)
    let rec = HaBackup {
        slug: slug.clone(),
        at_ms: cx.clock.now_ms(),
        name: name.clone(),
    };
    cx.state
        .add_ha_backup(&d.id, rec)
        .map_err(|e| format!("cannot keep the backup record: {e}"))?;
    let info = run_ok(
        cx,
        d,
        &script::ha_backup_info(&slug),
        "tentacle update: check the backup exists",
        3,
    )
    .map_err(|e| format!("ha backups info failed: {e}"))?;
    let info = json_of(&info.stdout).ok_or("ha backups info gave no JSON")?;
    check_backup(&info["data"], &slug, &name, app, have)?;
    Ok(slug)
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
    Ok(())
}

/// Update, set the options again, restart the app (only the app) and wait
/// for it to be healthy.
fn ha_update_steps(cx: &mut Ctx, d: &Dev, slug: &str, latest: &str) -> Result<(), String> {
    let started = cx.clock.now_ms();
    run_ok(
        cx,
        d,
        &script::ha_update(slug),
        "tentacle update: ha addons update",
        HA_LONG_MIN,
    )
    .map_err(|e| format!("ha addons update failed: {e}"))?;
    let opts = ha_app_info(cx, d, slug, "tentacle update: app info")
        .ok()
        .and_then(|j| {
            let o = j["data"]["options"].clone();
            o.is_object().then(|| o.to_string())
        });
    if let Some(o) = opts.filter(|o| !o.contains("FLYNNOS_OPT_END") && !o.contains('\n')) {
        run_ok(
            cx,
            d,
            &script::ha_options(slug, &o),
            "tentacle update: set the app's options",
            3,
        )
        .map_err(|e| format!("setting the options failed: {e}"))?;
    }
    run_ok(
        cx,
        d,
        &script::ha_restart(slug),
        "tentacle update: ha addons restart",
        5,
    )
    .map_err(|e| format!("restart failed: {e}"))?;
    ha_healthy(cx, d, slug, latest, started)
}

/// The update did not work out. Mark the version bad, put this one app back
/// from the backup made for it (unless it never changed), check it is healthy
/// again, and ticket it. If the restore also fails, say so plainly and stop.
fn ha_failed(
    cx: &mut Ctx,
    d: &Dev,
    slug: &str,
    have: &str,
    latest: &str,
    backup: &str,
    why: &str,
) -> Outcome {
    let _ = cx.state.set_ha_bad(&d.id, latest, &clean(why, 300));
    let unchanged = ha_app_info(
        cx,
        d,
        slug,
        "tentacle update: look at the app after the failure",
    )
    .is_ok_and(|j| {
        j["data"]["version"].as_str() == Some(have)
            && j["data"]["state"].as_str() == Some("started")
    });
    if unchanged {
        let note = format!(
            "the app is still on {have} and running, so nothing was restored; backup {backup} stays on the device; {latest} will not be tried again"
        );
        ticket_ha_failed(cx, d, latest, why, &note, backup, slug);
        return Outcome::Failed(format!("{why}; {note}"));
    }
    let began = cx.clock.now_ms();
    let restored = run_ok(
        cx,
        d,
        &script::ha_backup_restore(backup, slug),
        "tentacle update: restore the app from its backup",
        HA_LONG_MIN,
    )
    .map_err(|e| format!("ha backups restore failed: {e}"))
    .and_then(|_| ha_healthy(cx, d, slug, have, began).map_err(|e| format!("restored, but {e}")));
    let note = match restored {
        Ok(()) => format!(
            "this app was restored from backup {backup}; it is on {have} and healthy again; {latest} will not be tried again"
        ),
        Err(e) => format!(
            "THE RESTORE ALSO FAILED ({e}). The app may be down or half updated. Nothing more was tried. Backup {backup} is still on the device"
        ),
    };
    ticket_ha_failed(cx, d, latest, why, &note, backup, slug);
    Outcome::Failed(format!("{why}; {note}"))
}

/// Delete this updater's own older backups, keeping the newest
/// [`KEEP_BACKUPS`]. A backup is deleted only when the updater has a record of
/// it (its slug, the time and the exact name) **and** the Supervisor lists a
/// backup with that slug, that exact name (which must match the name pattern),
/// type partial, holding exactly this one app and nothing else. Anything that
/// does not match every point is left alone, and its record is dropped.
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
    let Some(j) = json_of(&o.stdout) else {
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
                let open = q.answer.as_deref().is_none_or(|a| a.trim().is_empty());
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

/// Is the app on `want`, started, and sending fresh heartbeats that began
/// after `since`?
fn ha_healthy(cx: &mut Ctx, d: &Dev, slug: &str, want: &str, since: i64) -> Result<(), String> {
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
                    if v != want {
                        last = format!("the app is on {v}, not {want}");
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
            return Err(format!("not healthy: {last}"));
        }
        cx.clock.sleep(cx.cfg.health_poll_s);
    }
}

fn ticket_ha_failed(
    cx: &mut Ctx,
    d: &Dev,
    latest: &str,
    why: &str,
    note: &str,
    backup: &str,
    slug: &str,
) {
    let subject = clean(
        &format!("HA Tentacle app {latest} on {} failed", d.name),
        80,
    );
    let body = format!(
        "tentacle-fleet updated the Tentacle app on {name} to {latest} by itself (no question; Flynn's decision of 12-21, FT-1317) after a partial backup of that app, and it did not work out.\n\nWhy: {why}\nWhat was done: {note}\n\nThe app version {latest} is marked bad and is not tried again; a newer app version is. To try it again anyway, delete ha-bad-{id}-{latest} in the updater's state folder.\nBy hand, if it is needed: `ha backups restore {backup} --app {slug} --homeassistant=false` restores this app only.\n\nHome Assistant itself was not restarted. The rollout of {v} is halted. Parent: {epic}.",
        name = d.name,
        id = d.id,
        v = cx.v.version,
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-fail-ha-{latest}-{}", d.id);
    let _ = cx.flynn.file_ticket(&key, &subject, &body);
}

fn ticket_ha_no_backup(cx: &mut Ctx, d: &Dev, latest: &str, why: &str) {
    let subject = clean(
        &format!(
            "HA Tentacle app {latest} on {} not updated: no backup",
            d.name
        ),
        80,
    );
    let body = format!(
        "tentacle-fleet did not update the Tentacle app on {name} to {latest}: no partial backup of the app could be confirmed, and the app is never updated without one.\n\nWhy: {why}\n\nNothing was changed on the device by the update. The updater tries again at its next run. Parent: {epic}.",
        name = d.name,
        epic = cx.cfg.epic,
    );
    let key = format!("tentacle-update-nobackup-ha-{latest}-{}", d.id);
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
