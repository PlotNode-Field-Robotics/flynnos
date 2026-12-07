//! `flynnos apply`, `rollback`, `keep` and the `--try` deadman.
//!
//! Order of an apply, so a crash never leaves a half-made setup:
//! 1. take the lock; plan against what is on disk; refuse if the plan is not
//!    the one the caller previewed (`expect`) or needs a yes it lacks;
//! 2. write each changed generated file atomically (temp file, sync, rename),
//!    restoring the earlier ones if a later one fails;
//! 3. record the generation and make it current.
//!
//! A crash after step 2 leaves the files right and the generation missing:
//! the next apply sees no file change but a current generation that differs,
//! and records it. Only generated setup files are ever touched; the data dir
//! is never written, so a rollback cannot lose data.

use crate::model::{COMPONENTS, Component, Config, Problem, Table};
use crate::plan::{self, Plan};
use crate::store::{self, Generation, Pending, Store};
use std::fmt;
use std::path::PathBuf;

/// Where each generated file goes on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Targets {
    pub flynnosd: PathBuf,
    pub portal: PathBuf,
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
}

#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub plan: Plan,
    /// The new generation, or `None` when nothing needed doing.
    pub generation: Option<u32>,
    pub written: Vec<PathBuf>,
    /// The deadline of a `--try`, unix seconds.
    pub try_deadline: Option<i64>,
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
    Ok(plan::plan_components(
        &env.machine,
        &d.components,
        &env.targets,
    ))
}

/// The preview of `flynnos rollback N`.
pub fn preview_rollback(env: &Env, n: Option<u32>) -> Result<Plan, Error> {
    let store = Store::new(&env.state_dir);
    let g = store.load(rollback_target(&store, n)?)?;
    check_machine(env, &g)?;
    let d = from_generation(&g, "rollback")?;
    Ok(plan::plan_components(
        &env.machine,
        &d.components,
        &env.targets,
    ))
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
    let _lock = store.lock()?;
    if !is_revert && let Some(p) = store.pending() {
        return Err(Error::Other(format!(
            "a --try of generation {} is waiting: run `flynnos keep` to keep it, or wait for it to revert",
            p.generation
        )));
    }
    let plan = plan::plan_components(&env.machine, &d.components, &env.targets);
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
    let master_now = std::fs::read_to_string(&env.master).ok();
    let write_master = d.kind != "apply" && master_now.as_deref() != Some(d.master.as_str());
    if !plan.changed() && !record_needed && !write_master {
        return Ok(Outcome {
            plan,
            generation: None,
            written: vec![],
            try_deadline: None,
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

    // 2. write the files; undo on failure
    let mut done: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    let mut written = Vec::new();
    let mut fail = None;
    for f in plan.files.iter().filter(|f| f.changed) {
        let before = std::fs::read(&f.path).ok();
        match store::write_atomic(&f.path, f.text.as_bytes()) {
            Ok(()) => {
                done.push((f.path.clone(), before));
                written.push(f.path.clone());
            }
            Err(e) => {
                fail = Some(e);
                break;
            }
        }
    }
    if fail.is_none() && write_master {
        if let Some(old) = &master_now {
            store.save_master_copy(old)?;
        }
        let before = master_now.clone().map(String::into_bytes);
        match store::write_atomic(&env.master, d.master.as_bytes()) {
            Ok(()) => {
                done.push((env.master.clone(), before));
                written.push(env.master.clone());
            }
            Err(e) => fail = Some(e),
        }
    }
    if let Some(e) = fail {
        for (p, before) in done.into_iter().rev() {
            match before {
                Some(b) => {
                    let _ = store::write_atomic(&p, &b);
                }
                None => {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        return Err(Error::Other(format!(
            "{e}; the earlier files were put back"
        )));
    }

    // 3. record
    let number = store.next_number();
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
        why: o.why.clone(),
        rollback_of: d.rollback_of,
        plan_hash: plan.hash.clone(),
        master: d.master,
        files: d
            .components
            .iter()
            .map(|c| (c.name.to_string(), c.text.clone()))
            .collect(),
    };
    store.record(&g)?;
    let mut try_deadline = None;
    if let (Some(secs), Some(back)) = (o.try_secs, cur) {
        let deadline = o.now + i64::from(secs);
        store.set_pending(&Pending {
            generation: number,
            revert_to: back,
            deadline,
        })?;
        try_deadline = Some(deadline);
    }
    Ok(Outcome {
        plan,
        generation: Some(number),
        written,
        try_deadline,
    })
}

/// If a `--try` ran out, go back to the generation before it (recorded as a
/// new `revert` generation). `Ok(None)` when none is waiting or time is left.
pub fn revert_due(env: &Env, now: i64) -> Result<Option<u32>, Error> {
    let store = Store::new(&env.state_dir);
    let Some(p) = store.pending() else {
        return Ok(None);
    };
    if now < p.deadline {
        return Ok(None);
    }
    let g = store.load(p.revert_to)?;
    let d = from_generation(&g, "rollback")?;
    let o = Opts {
        why: format!("--try of generation {} ran out", p.generation),
        approved: true,
        now,
        ..Opts::default()
    };
    let out = commit(env, d, &o, true)?;
    store.clear_pending();
    Ok(out.generation)
}

/// `flynnos keep`: the `--try` stays. Too late if its time has run out.
pub fn keep(env: &Env, now: i64) -> Result<u32, Error> {
    let store = Store::new(&env.state_dir);
    let Some(p) = store.pending() else {
        return Err(Error::Other("there is no --try waiting".into()));
    };
    if now >= p.deadline {
        let back = revert_due(env, now)?;
        return Err(Error::Other(format!(
            "too late: the --try ran out and went back (generation {})",
            back.map_or_else(|| "?".into(), |n| n.to_string())
        )));
    }
    let _lock = store.lock()?;
    store.mark_kept(p.generation)?;
    store.clear_pending();
    Ok(p.generation)
}

/// Seconds left on a waiting `--try`, if any.
pub fn try_left(env: &Env, now: i64) -> Option<(u32, i64)> {
    let p = Store::new(&env.state_dir).pending()?;
    Some((p.generation, p.deadline - now))
}
