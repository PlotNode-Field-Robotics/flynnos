//! `flynnos apply`, `rollback`, `keep` and the `--try` deadman.
//!
//! Order of an apply, so a crash never leaves a half-made setup:
//! 0. (with `--try`) write the pending marker first, so a crash or a reboot
//!    mid-apply still ends in a revert (`flynnos revert-due` at boot or on a timer);
//! 1. take the lock (an `flock`, gone when the process dies); plan against what is on disk; refuse if the plan is not
//!    the one the caller previewed (`expect`) or needs a yes it lacks;
//! 2. write each changed generated file atomically (temp file, sync, rename),
//!    restoring the earlier ones if a later one fails;
//! 3. record the generation and make it current.
//!
//! A crash after step 2 leaves the files right and the generation missing:
//! the next apply sees no file change but a current generation that differs,
//! and records it. Only generated setup files are ever touched; the data dir
//! is never written, so a rollback cannot lose data.

use crate::model::{COMPONENTS, Component, Config, Problem, RETIRED_COMPONENT, Table};
use crate::plan::{self, Plan};
use crate::record::{Change, FileChange, Recorder};
use crate::store::{self, Generation, Lock, LockError, Pending, Store};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

/// Where each generated file goes on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Targets {
    pub flynnosd: PathBuf,
}

/// Everything one run needs to know about this machine.
#[derive(Clone, Debug)]
pub struct Env {
    /// The master `flynnos.toml`.
    pub master: PathBuf,
    pub state_dir: PathBuf,
    pub targets: Targets,
    pub machine: String,
    /// Who is applying; recorded with the generation.
    pub author: String,
    /// Restarts a unit whose file a revert put back ([`restart_after_revert`];
    /// injected so tests touch no service manager).
    pub restart: fn(&str) -> Result<(), String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Problem(Problem),
    /// The plan has NEEDS-YES lines and nobody said yes.
    NeedsYes,
    /// The plan is not the one that was previewed.
    PlanChanged {
        expected: String,
        actual: String,
    },
    /// Another change holds the lock.
    Busy,
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Problem(p) => write!(f, "{p}"),
            Error::NeedsYes => write!(f, "this change needs the owner's yes (NEEDS-YES lines)"),
            Error::PlanChanged { expected, actual } => write!(
                f,
                "the plan changed since the preview (previewed {expected}, now {actual}); preview again"
            ),
            Error::Busy => write!(f, "another flynnos change is running; try again"),
            Error::Other(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<Problem> for Error {
    fn from(p: Problem) -> Error {
        Error::Problem(p)
    }
}

impl From<LockError> for Error {
    fn from(e: LockError) -> Error {
        match e {
            LockError::Busy => Error::Busy,
            LockError::Other(s) => Error::Other(s),
        }
    }
}

/// How long an interactive change waits for another one to finish.
const LOCK_WAIT_SECS: u32 = 10;

impl From<String> for Error {
    fn from(s: String) -> Error {
        Error::Other(s)
    }
}

/// What the caller decided.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    pub why: String,
    /// The owner said yes to NEEDS-YES lines.
    pub approved: bool,
    /// Apply only if the plan hash is this.
    pub expect: Option<String>,
    /// Revert by itself after this many seconds unless kept.
    pub try_secs: Option<u32>,
    /// Unix seconds now (injected so tests need no sleep).
    pub now: i64,
    /// Where the change is recorded before anything is written. With one,
    /// `why` is required and a failed record means nothing is written.
    pub recorder: Option<Arc<dyn Recorder>>,
    /// Record after the change, best effort, and never block it (the deadman
    /// revert: a revert must not wait for a ledger).
    pub record_after: bool,
}

#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub plan: Plan,
    /// The new generation, or `None` when nothing needed doing.
    pub generation: Option<u32>,
    pub written: Vec<PathBuf>,
    /// The deadline of a `--try`, unix seconds.
    pub try_deadline: Option<i64>,
    /// Copies kept of what this replaced (the old flynnos.toml, a hand-edited
    /// generated file), so nothing is lost.
    pub saved: Vec<PathBuf>,
    /// The ledger record's id, when the change was recorded.
    pub record_id: Option<String>,
    /// A revert put the files back but a unit did not restart on them.
    pub restart_failed: Option<String>,
}

struct Desired {
    master: String,
    components: Vec<Component>,
    kind: &'static str,
    rollback_of: Option<u32>,
}

fn static_name(n: &str) -> Option<&'static str> {
    COMPONENTS.iter().copied().find(|c| *c == n)
}

fn from_master(env: &Env) -> Result<Desired, Error> {
    let text = std::fs::read_to_string(&env.master)
        .map_err(|e| Error::Other(format!("cannot read {}: {e}", env.master.display())))?;
    let resolved = Config::parse(&text)?.resolve(&env.machine)?;
    Ok(Desired {
        master: text,
        components: resolved.components,
        kind: "apply",
        rollback_of: None,
    })
}

fn from_generation(g: &Generation, kind: &'static str) -> Result<Desired, Error> {
    let mut components = Vec::new();
    for (n, text) in &g.files {
        // an old generation can hold the removed Mac app's file: going back
        // must still work, and simply does not write that file
        if n == RETIRED_COMPONENT {
            continue;
        }
        let name = static_name(n).ok_or_else(|| {
            Error::Other(format!("generation {} has an unknown file {n}", g.number))
        })?;
        let table: Table = text
            .parse()
            .map_err(|e| Error::Other(format!("generation {} {n} is damaged: {e}", g.number)))?;
        components.push(Component {
            name,
            table,
            text: text.clone(),
        });
    }
    Ok(Desired {
        master: g.master.clone(),
        components,
        kind,
        rollback_of: Some(g.number),
    })
}

/// The preview of `flynnos apply`: no lock, no writes.
pub fn preview(env: &Env) -> Result<Plan, Error> {
    let d = from_master(env)?;
    plan::plan_components(&env.machine, &d.components, &env.targets).map_err(Error::Other)
}

/// The preview of `flynnos rollback N`.
pub fn preview_rollback(env: &Env, n: Option<u32>) -> Result<Plan, Error> {
    let store = Store::new(&env.state_dir);
    let g = store.load(rollback_target(&store, n)?)?;
    check_machine(env, &g)?;
    let d = from_generation(&g, "rollback")?;
    plan::plan_components(&env.machine, &d.components, &env.targets).map_err(Error::Other)
}

fn rollback_target(store: &Store, n: Option<u32>) -> Result<u32, Error> {
    match (n, store.current()) {
        (Some(n), _) => Ok(n),
        (None, Some(c)) if c > 1 => Ok(c - 1),
        (None, _) => Err(Error::Other(
            "there is no earlier generation to go back to".into(),
        )),
    }
}

fn check_machine(env: &Env, g: &Generation) -> Result<(), Error> {
    if g.machine != env.machine {
        return Err(Error::Other(format!(
            "generation {} was made for the machine `{}`, not `{}`",
            g.number, g.machine, env.machine
        )));
    }
    Ok(())
}

/// `flynnos apply`.
pub fn apply(env: &Env, o: &Opts) -> Result<Outcome, Error> {
    let d = from_master(env)?;
    commit(env, d, o, false)
}

/// `flynnos rollback [N]`: generation N becomes a new generation.
pub fn rollback(env: &Env, n: Option<u32>, o: &Opts) -> Result<Outcome, Error> {
    let store = Store::new(&env.state_dir);
    let g = store.load(rollback_target(&store, n)?)?;
    check_machine(env, &g)?;
    let d = from_generation(&g, "rollback")?;
    commit(env, d, o, false)
}

fn tables_equal(g: &Generation, d: &Desired) -> bool {
    if g.files.len() != d.components.len() {
        return false;
    }
    d.components.iter().all(|c| {
        g.files
            .iter()
            .find(|(n, _)| n == c.name)
            .and_then(|(_, t)| t.parse::<Table>().ok())
            .is_some_and(|t| t == c.table)
    })
}

fn commit(env: &Env, d: Desired, o: &Opts, is_revert: bool) -> Result<Outcome, Error> {
    let store = Store::new(&env.state_dir);
    let lock = store.lock_wait(LOCK_WAIT_SECS)?;
    commit_locked(env, &store, &lock, d, o, is_revert)
}

fn read_opt(p: &std::path::Path) -> Result<Option<Vec<u8>>, Error> {
    match std::fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::Other(format!("cannot read {}: {e}", p.display()))),
    }
}

/// `commit` with the lock already held (the proof is the `Lock` argument).
fn commit_locked(
    env: &Env,
    store: &Store,
    _lock: &Lock,
    d: Desired,
    o: &Opts,
    is_revert: bool,
) -> Result<Outcome, Error> {
    if !is_revert && let Some(p) = store.pending() {
        return Err(Error::Other(format!(
            "a --try of generation {} is waiting: run `flynnos keep` to keep it, `flynnos revert-now` to abort it, or wait for it to revert",
            p.generation
        )));
    }
    let plan =
        plan::plan_components(&env.machine, &d.components, &env.targets).map_err(Error::Other)?;
    if let Some(e) = &o.expect
        && *e != plan.hash
    {
        return Err(Error::PlanChanged {
            expected: e.clone(),
            actual: plan.hash,
        });
    }
    let cur = store.current();
    let cur_gen = match cur {
        Some(c) => Some(store.load(c)?),
        None => None,
    };
    let record_needed = cur_gen.as_ref().is_none_or(|g| !tables_equal(g, &d));
    let master_now = read_opt(&env.master)?.map(|b| String::from_utf8_lossy(&b).into_owned());
    let write_master = d.kind != "apply" && master_now.as_deref() != Some(d.master.as_str());
    if !plan.changed() && !record_needed && !write_master {
        return Ok(Outcome {
            plan,
            generation: None,
            written: vec![],
            try_deadline: None,
            saved: vec![],
            record_id: None,
            restart_failed: None,
        });
    }
    if plan.needs_yes() && !o.approved {
        return Err(Error::NeedsYes);
    }
    if o.try_secs.is_some() && cur.is_none() {
        return Err(Error::Other(
            "--try needs a generation to go back to: run `flynnos apply` once first".into(),
        ));
    }

    let number = store.next_number();
    // RL-47: the ledger record comes first; no record, no write.
    let change = |failed: Option<String>| Change {
        kind: (if is_revert { "revert" } else { d.kind }).to_string(),
        machine: env.machine.clone(),
        author: env.author.clone(),
        why: o.why.clone(),
        generation: Some(number),
        plan_hash: plan.hash.clone(),
        files: plan
            .files
            .iter()
            .map(|f| FileChange {
                component: f.component.to_string(),
                path: f.path.display().to_string(),
                changed: f.changed,
            })
            .collect(),
        settings: plan
            .lines
            .iter()
            .map(|l| format!("{}.{} ({})", l.component, l.key, l.impact.label()))
            .collect(),
        rollback_of: d.rollback_of,
        master_rewritten: write_master,
        failed,
    };
    // after a failure past the first record, say so (best effort)
    let say_failed = |what: &str| {
        if let Some(r) = &o.recorder
            && !o.record_after
        {
            let _ = r.record(&change(Some(what.to_string())));
        }
    };
    let mut record_id = None;
    if let Some(r) = o.recorder.as_ref().filter(|_| !o.record_after) {
        if o.why.trim().is_empty() {
            return Err(Error::Other(
                "a recorded change needs a reason: add --why \"...\"; nothing was written".into(),
            ));
        }
        record_id = Some(r.record(&change(None)).map_err(|e| {
            Error::Other(format!(
                "the ledger record failed: {e}; nothing was written"
            ))
        })?);
    }

    // The deadman first: if we die half way, a revert is already owed.
    let mut try_deadline = None;
    if let (Some(secs), Some(back)) = (o.try_secs, cur) {
        let deadline = o.now + i64::from(secs);
        if let Err(e) = store.set_pending(&Pending {
            generation: number,
            revert_to: back,
            deadline,
        }) {
            say_failed(&format!("the --try marker could not be written: {e}"));
            return Err(e.into());
        }
        try_deadline = Some(deadline);
    }

    // 2. write the files; undo on failure
    let mut done: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    let mut written = Vec::new();
    let mut saved = Vec::new();
    let result = (|| -> Result<(), Error> {
        for f in plan.files.iter().filter(|f| f.changed) {
            let before = read_opt(&f.path)?;
            if let Some(b) = &before {
                // keep a hand edit (or the file a rollback replaces)
                let same_as_gen = std::str::from_utf8(b)
                    .ok()
                    .and_then(|t| t.parse::<crate::model::Table>().ok())
                    .zip(cur_gen.as_ref())
                    .is_some_and(|(t, g)| {
                        g.files
                            .iter()
                            .find(|(n, _)| n == f.component)
                            .and_then(|(_, gt)| gt.parse::<crate::model::Table>().ok())
                            .is_some_and(|gt| gt == t)
                    });
                if d.kind != "apply" || !same_as_gen {
                    saved.push(store.save_copy(&format!("{}.toml", f.component), b)?);
                }
            }
            if let Some(b) = &before {
                saved.push(store::keep_prev(&f.path, b)?);
            }
            store::write_atomic(&f.path, f.text.as_bytes(), f.new_mode)?;
            done.push((f.path.clone(), before));
            written.push(f.path.clone());
        }
        if write_master {
            if let Some(old) = &master_now {
                saved.push(store.save_master_copy(old)?);
            }
            let before = master_now.clone().map(String::into_bytes);
            store::write_atomic(&env.master, d.master.as_bytes(), 0o600)?;
            done.push((env.master.clone(), before));
            written.push(env.master.clone());
        }
        Ok(())
    })();
    if let Err(e) = result {
        // put back what we changed: only a file that was really absent is removed
        for (p, before) in done.into_iter().rev() {
            match before {
                Some(b) => {
                    let _ = store::write_atomic(&p, &b, 0o600);
                }
                None => {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        if try_deadline.is_some() {
            store.clear_pending();
        }
        // the first record said "applying"; say it did not finish
        say_failed(&e.to_string());
        return Err(Error::Other(format!(
            "{e}; the earlier files were put back"
        )));
    }

    // 3. record
    let kind = if is_revert {
        "revert"
    } else if d.kind == "apply" && cur.is_none() && !plan.changed() {
        "adopt"
    } else {
        d.kind
    };
    let g = Generation {
        number,
        parent: cur,
        at: o.now,
        kind: kind.into(),
        machine: env.machine.clone(),
        author: env.author.clone(),
        why: match &record_id {
            Some(id) => format!("{} [ledger {id}]", o.why),
            None => o.why.clone(),
        },
        rollback_of: d.rollback_of,
        plan_hash: plan.hash.clone(),
        master: d.master,
        files: d
            .components
            .iter()
            .map(|c| (c.name.to_string(), c.text.clone()))
            .collect(),
    };
    if let Err(e) = store.record(&g) {
        say_failed(&format!(
            "the files were written but the generation could not be recorded: {e}"
        ));
        return Err(e.into());
    }
    // A revert must leave the service on the restored files, not only the
    // disk. Before the after-the-fact record: the ledger is that service.
    let mut restart_failed = None;
    if is_revert {
        for unit in units_to_restart(&written, &env.targets) {
            if let Err(e) = (env.restart)(unit) {
                restart_failed = Some(format!(
                    "the files went back (generation {number}) but {unit} did not restart: {e}"
                ));
            }
        }
    }
    if o.record_after
        && let Some(r) = &o.recorder
    {
        match r.record(&change(restart_failed.clone())) {
            Ok(id) => record_id = Some(id),
            Err(e) => eprintln!("flynnos: warning: the ledger record of this change failed: {e}"),
        }
    }
    Ok(Outcome {
        plan,
        generation: Some(number),
        written,
        try_deadline,
        saved,
        record_id,
        restart_failed,
    })
}

/// Go back to the generation a waiting `--try` was made from (the caller
/// holds the lock and has just read `p` under it), recorded as a `revert`.
#[allow(clippy::too_many_arguments)]
fn do_revert(
    env: &Env,
    store: &Store,
    lock: &Lock,
    p: &Pending,
    now: i64,
    why: String,
    rec: Option<Arc<dyn Recorder>>,
    force: bool,
) -> Result<Option<u32>, Error> {
    let g = store.load(p.revert_to)?;
    let d = from_generation(&g, "rollback")?;
    let mut o = Opts {
        why,
        approved: true,
        now,
        // revert-now records first; the deadman records after the fact and
        // never blocks the way back
        recorder: rec,
        record_after: !force,
        ..Opts::default()
    };
    if force && o.recorder.is_some() {
        match commit_locked(env, store, lock, from_generation(&g, "rollback")?, &o, true) {
            Err(Error::Other(m)) if m.contains("ledger record failed") => {
                eprintln!(
                    "flynnos: WARNING: {m}; going back first because the way back must not wait; the record is tried again afterwards"
                );
                o.record_after = true;
            }
            other => return reverted(store, other?),
        }
    }
    reverted(store, commit_locked(env, store, lock, d, &o, true)?)
}

/// The files are back, so the try is over; a failed restart is still an error.
fn reverted(store: &Store, out: Outcome) -> Result<Option<u32>, Error> {
    store.clear_pending();
    match out.restart_failed {
        Some(e) => Err(Error::Other(e)),
        None => Ok(out.generation),
    }
}

/// If a `--try` ran out, go back to the generation before it (recorded as a
/// new `revert` generation). `Ok(None)` when none is waiting or time is left.
/// The lock is taken first and the marker is read again under it, so a late
/// or doubled watcher acts on the marker as it is now, never on an old one.
/// `Err(Busy)` means try again.
pub fn revert_due(env: &Env, now: i64) -> Result<Option<u32>, Error> {
    revert_inner(env, now, false, None)
}

/// `revert_due` that records the revert in the ledger after the fact
/// (best effort, never blocking).
pub fn revert_due_with(
    env: &Env,
    now: i64,
    rec: Option<Arc<dyn Recorder>>,
) -> Result<Option<u32>, Error> {
    revert_inner(env, now, false, rec)
}

/// `flynnos revert-now`: abort a waiting `--try` and go back at once.
pub fn revert_now(env: &Env, now: i64) -> Result<Option<u32>, Error> {
    revert_inner(env, now, true, None)
}

/// `revert_now` that records first, and goes back with a loud warning
/// without a record only if the ledger service is down.
pub fn revert_now_with(
    env: &Env,
    now: i64,
    rec: Option<Arc<dyn Recorder>>,
) -> Result<Option<u32>, Error> {
    revert_inner(env, now, true, rec)
}

fn revert_inner(
    env: &Env,
    now: i64,
    force: bool,
    rec: Option<Arc<dyn Recorder>>,
) -> Result<Option<u32>, Error> {
    let store = Store::new(&env.state_dir);
    let lock = store.lock_wait(2)?;
    let Some(p) = store.pending() else {
        return Ok(None);
    };
    if !force && now < p.deadline {
        return Ok(None);
    }
    let why = if force {
        format!(
            "--try of generation {} aborted with revert-now",
            p.generation
        )
    } else {
        format!("--try of generation {} ran out", p.generation)
    };
    do_revert(env, &store, &lock, &p, now, why, rec, force)
}

/// `flynnos keep`: the `--try` stays. Too late if its time has run out.
pub fn keep(env: &Env, now: i64) -> Result<u32, Error> {
    keep_with(env, now, None)
}

/// `keep`; a too-late revert is recorded after the fact when `rec` is given.
pub fn keep_with(env: &Env, now: i64, rec: Option<Arc<dyn Recorder>>) -> Result<u32, Error> {
    let store = Store::new(&env.state_dir);
    let lock = store.lock_wait(LOCK_WAIT_SECS)?;
    let Some(p) = store.pending() else {
        return Err(Error::Other("there is no --try waiting".into()));
    };
    if now >= p.deadline {
        let back = do_revert(
            env,
            &store,
            &lock,
            &p,
            now,
            format!("--try of generation {} ran out", p.generation),
            rec,
            false,
        )?;
        return Err(Error::Other(format!(
            "too late: the --try ran out and went back (generation {})",
            back.map_or_else(|| "?".into(), |n| n.to_string())
        )));
    }
    store.mark_kept(p.generation)?;
    store.clear_pending();
    Ok(p.generation)
}

/// Seconds left on a waiting `--try`, if any.
pub fn try_left(env: &Env, now: i64) -> Option<(u32, i64)> {
    let p = Store::new(&env.state_dir).pending()?;
    Some((p.generation, p.deadline - now))
}

/// Restart a unit on the files a revert just put back: `try-restart` as
/// `apply --restart` does (launchd on the Mac), so a service that was stopped
/// or is not installed stays that way. One that the trial setup left `failed`
/// is started again. A systemd restart returns once flynnosd is ready, so the
/// ledger record that follows can reach it.
pub fn restart_after_revert(unit: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::Command;
    let run = |cmd: &str, args: &[&str]| {
        Command::new(cmd)
            .args(args)
            .output()
            .map_err(|e| format!("cannot run {cmd}: {e}"))
    };
    let must = |cmd: &str, args: &[&str]| {
        let o = run(cmd, args)?;
        if o.status.success() {
            return Ok(());
        }
        Err(format!(
            "`{cmd} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    };
    if cfg!(target_os = "macos") {
        let uid = String::from_utf8_lossy(&run("id", &["-u"])?.stdout)
            .trim()
            .to_string();
        let target = format!("gui/{uid}/{}", flynnos_platform::service::LAUNCHD_LABEL);
        // not loaded: nothing is running the trial setup
        if !run("launchctl", &["print", &target])?.status.success() {
            return Ok(());
        }
        must("launchctl", &["kickstart", "-k", &target])?;
    } else {
        let load = run("systemctl", &["show", "-p", "LoadState", "--value", unit])?;
        if String::from_utf8_lossy(&load.stdout).trim() == "not-found" {
            return Ok(());
        }
        if run("systemctl", &["is-failed", "--quiet", unit])?
            .status
            .success()
        {
            must("systemctl", &["reset-failed", unit])?;
            must("systemctl", &["restart", unit])?;
        } else {
            must("systemctl", &["try-restart", unit])?;
            // a stopped unit was left stopped: claim no restart
            if !run("systemctl", &["is-active", "--quiet", unit])?
                .status
                .success()
            {
                return Ok(());
            }
        }
    }
    // revert-now over a dropped ssh session must not die on a closed stdout
    let _ = writeln!(std::io::stdout(), "restarted {unit} on the restored setup");
    Ok(())
}

/// The systemd units to restart after a change, when the caller asked for a
/// restart (and always after a revert): flynnosd if its file was written.
/// (Nothing else is needed here: flynnosd notices `[remote.client]` edits by
/// itself; the plan says which lines need a restart.)
pub fn units_to_restart(written: &[PathBuf], targets: &Targets) -> Vec<&'static str> {
    let mut v = Vec::new();
    if written.contains(&targets.flynnosd) {
        v.push("flynnosd.service");
    }
    v
}
