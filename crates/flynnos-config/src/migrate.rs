//! `flynnos migrate`: today's files become a starting `flynnos.toml`.
//!
//! Reads ARCADE's `flynnosd.toml` and the Mac's PORTAL `flynnos.toml`
//! (either or both), moves each key to its place, and checks that the result
//! resolves. With both given it adds `[machine.arcade]` and `[machine.mac]`
//! so each machine generates only its own file. Comments in the old files do
//! not carry over (the new file starts with its own). Nothing is written
//! here: the caller decides where the text goes.
//!
//! Not read yet (phase 2): ARCADE's `authorized_keys` forced commands, the
//! Claude desktop app's JSON, and the systemd unit.

use crate::model::{Config, Problem, Table, problem};
use crate::record::{Change, FileChange, Recorder};
use crate::store;
use std::path::{Path, PathBuf};
use toml::Value;

/// The old files' text; either may be missing.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub flynnosd: Option<String>,
    pub portal: Option<String>,
}

const MOVED: &[&str] = &[
    "data_dir",
    "log",
    "health",
    "store",
    "remote",
    "ssh",
    "sextant",
    "records",
    "ha_export",
];

pub fn migrate(src: &Sources) -> Result<String, Problem> {
    migrate_for(src, None)
}

/// `migrate`, and with `machine` set (ARCADE, from one flynnosd.toml) the
/// file declares `[machine.NAME] runs = ["flynnosd"]`, so that machine
/// generates flynnosd.toml only and never a portal.toml.
pub fn migrate_for(src: &Sources, machine: Option<&str>) -> Result<String, Problem> {
    if src.flynnosd.is_none() && src.portal.is_none() {
        return Err(problem(
            "migrate",
            "nothing to read: give a flynnosd.toml (--flynnosd) or a PORTAL flynnos.toml (--portal)",
        ));
    }
    let mut root = Table::new();
    root.insert(
        "schema".into(),
        Value::Integer(crate::model::SCHEMA_VERSION),
    );
    if let Some(text) = &src.flynnosd {
        flynnosd::config::Config::parse(text)
            .map_err(|e| problem("flynnosd.toml", e.to_string()))?;
        let old: Table = text
            .parse()
            .map_err(|e: toml::de::Error| problem("flynnosd.toml", e.to_string()))?;
        let mut service = Table::new();
        for (k, v) in old {
            match k.as_str() {
                "time_zone" => {
                    let mut h = Table::new();
                    h.insert("time_zone".into(), v);
                    root.insert("home".into(), Value::Table(h));
                }
                "device" => {
                    root.insert("device".into(), v);
                }
                k if MOVED.contains(&k) => {
                    service.insert(k.to_string(), v);
                }
                other => {
                    return Err(problem("flynnosd.toml", format!("unknown key `{other}`")));
                }
            }
        }
        if !service.is_empty() {
            root.insert("service".into(), Value::Table(service));
        }
    }
    if let Some(text) = &src.portal {
        portal_live::config::parse(text, None).map_err(|e| problem("portal flynnos.toml", e))?;
        let old: Table = text
            .parse()
            .map_err(|e: toml::de::Error| problem("portal flynnos.toml", e.to_string()))?;
        for (k, v) in old {
            match k.as_str() {
                "connectors" | "portal" => {
                    root.insert(k, v);
                }
                "schema" | "home" | "service" | "device" | "machine" => {
                    return Err(problem(
                        "portal flynnos.toml",
                        format!("already has `{k}`: this looks like a flynnos.toml already"),
                    ));
                }
                other => {
                    return Err(problem(
                        "portal flynnos.toml",
                        format!("`{other}` has no place in the new file; move it by hand first"),
                    ));
                }
            }
        }
    }
    if let (Some(name), None) = (machine, &src.portal) {
        if !crate::model::valid_machine(name) {
            return Err(problem(
                "machine",
                format!("`{name}` is not a machine name"),
            ));
        }
        let mut m = Table::new();
        m.insert(
            "runs".into(),
            Value::Array(vec![Value::String("flynnosd".into())]),
        );
        let mut machines = Table::new();
        machines.insert(name.into(), Value::Table(m));
        root.insert("machine".into(), Value::Table(machines));
    }
    if src.flynnosd.is_some() && src.portal.is_some() {
        let mut machines = Table::new();
        for (name, comp) in [("arcade", "flynnosd"), ("mac", "portal")] {
            let mut m = Table::new();
            m.insert(
                "runs".into(),
                Value::Array(vec![Value::String(comp.into())]),
            );
            machines.insert(name.into(), Value::Table(m));
        }
        root.insert("machine".into(), Value::Table(machines));
    }
    let body = toml::to_string(&root).map_err(|e| problem("migrate", e.to_string()))?;
    let text = format!(
        "# FlynnOS environment: one file for everything (F-017).\n# Made by `flynnos migrate`. Preview with `flynnos apply --dry-run`.\n# Secrets are named here, never written.\n\n{body}"
    );
    Config::parse(&text)?.check()?;
    Ok(text)
}

/// The round trip: the new `flynnos.toml`, resolved for `machine`, must
/// generate exactly the settings the old `flynnosd.toml` holds (compared as
/// parsed TOML, so comments and layout never count). Nothing is moved on
/// faith.
pub fn verify_round_trip(
    old_flynnosd: &str,
    new_master: &str,
    machine: &str,
) -> Result<(), Problem> {
    let old: Table = old_flynnosd
        .parse()
        .map_err(|e: toml::de::Error| problem("flynnosd.toml", e.to_string()))?;
    let resolved = Config::parse(new_master)?.resolve(machine)?;
    let got = resolved
        .components
        .iter()
        .find(|c| c.name == "flynnosd")
        .ok_or_else(|| {
            problem(
                "migrate",
                format!("machine `{machine}` does not generate flynnosd.toml"),
            )
        })?;
    if got.table != old {
        return Err(problem(
            "migrate",
            "the new flynnos.toml would not generate the same flynnosd.toml; nothing was changed",
        ));
    }
    Ok(())
}

/// Where the kept copy of the old file goes.
pub fn pre_migrate_path(flynnosd: &Path) -> PathBuf {
    let mut n = flynnosd.as_os_str().to_owned();
    n.push(".pre-migrate");
    PathBuf::from(n)
}

/// Where an undone `flynnos.toml` is set aside.
pub fn undone_path(master: &Path) -> PathBuf {
    let mut n = master.as_os_str().to_owned();
    n.push(".undone");
    PathBuf::from(n)
}

/// What a migrate run needs.
pub struct MigrateJob<'a> {
    pub flynnosd: &'a Path,
    pub master: &'a Path,
    pub machine: &'a str,
    pub author: &'a str,
    pub why: &'a str,
    pub recorder: Option<&'a dyn Recorder>,
}

fn change(job: &MigrateJob<'_>, kind: &str, files: Vec<FileChange>) -> Change {
    Change {
        kind: kind.into(),
        machine: job.machine.into(),
        author: job.author.into(),
        why: job.why.into(),
        generation: None,
        plan_hash: "-".into(),
        files,
        settings: Vec::new(),
        rollback_of: None,
        master_rewritten: false,
        failed: None,
    }
}

fn fc(component: &str, p: &Path, changed: bool) -> FileChange {
    FileChange {
        component: component.into(),
        path: p.display().to_string(),
        changed,
    }
}

fn record_first(job: &MigrateJob<'_>, c: &Change) -> Result<(), String> {
    if let Some(r) = job.recorder {
        if job.why.trim().is_empty() {
            return Err(
                "a recorded change needs a reason: add --why \"...\"; nothing was written".into(),
            );
        }
        r.record(c)
            .map_err(|e| format!("the ledger record failed: {e}; nothing was written"))?;
    }
    Ok(())
}

/// After the first record, a failed write gets a second record saying so.
fn or_failed<T>(job: &MigrateJob<'_>, c: &Change, r: Result<T, String>) -> Result<T, String> {
    if let (Err(e), Some(rec)) = (&r, job.recorder) {
        let mut f = c.clone();
        f.failed = Some(e.clone());
        let _ = rec.record(&f);
    }
    r
}

/// `flynnos config migrate`: write `flynnos.toml` from the live
/// `flynnosd.toml`. The old file stays exactly where it is and a copy is
/// kept beside it as `flynnosd.toml.pre-migrate`; nothing else changes until
/// the first `flynnos apply`. The new file is private (0600). Returns the
/// text written.
pub fn install(job: &MigrateJob<'_>) -> Result<String, String> {
    if job.master.exists() {
        return Err(format!(
            "{} already exists; migrating again would replace it (undo first with `flynnos config migrate --undo`)",
            job.master.display()
        ));
    }
    let old_bytes = std::fs::read(job.flynnosd)
        .map_err(|e| format!("cannot read {}: {e}", job.flynnosd.display()))?;
    let old = String::from_utf8(old_bytes.clone())
        .map_err(|_| format!("{} is not text", job.flynnosd.display()))?;
    let text = migrate_for(
        &Sources {
            flynnosd: Some(old.clone()),
            portal: None,
        },
        Some(job.machine),
    )
    .map_err(|e| e.to_string())?;
    verify_round_trip(&old, &text, job.machine).map_err(|e| e.to_string())?;
    let keep = pre_migrate_path(job.flynnosd);
    if keep.exists() {
        return Err(format!(
            "{} already exists; move it away first",
            keep.display()
        ));
    }
    let keep_as = store::mode_owner(job.flynnosd)?;
    let c = change(
        job,
        "migrate",
        vec![
            fc("flynnos.toml", job.master, true),
            fc("flynnosd", &keep, true),
        ],
    );
    record_first(job, &c)?;
    let r = (|| {
        store::write_atomic_as(&keep, &old_bytes, keep_as.0, Some(keep_as))?;
        if let Err(e) = store::write_atomic(job.master, text.as_bytes(), 0o600) {
            let _ = std::fs::remove_file(&keep);
            return Err(e);
        }
        Ok(())
    })();
    or_failed(job, &c, r)?;
    Ok(text)
}

/// What `--undo` would do, after every check it makes; nothing is changed.
pub fn undo_plan(job: &MigrateJob<'_>) -> Result<Vec<String>, String> {
    let keep = pre_migrate_path(job.flynnosd);
    let old = std::fs::read(&keep)
        .map_err(|e| format!("cannot read {} (nothing to undo?): {e}", keep.display()))?;
    if !job.master.exists() {
        return Err(format!(
            "{} does not exist; nothing to undo",
            job.master.display()
        ));
    }
    let undone = undone_path(job.master);
    if undone.exists() {
        return Err(format!(
            "{} already exists; move it away first",
            undone.display()
        ));
    }
    let now = std::fs::read(job.flynnosd).ok();
    let mut v = Vec::new();
    if now.as_deref() == Some(old.as_slice()) {
        v.push(format!("{} is already as it was", job.flynnosd.display()));
    } else {
        v.push(format!(
            "{} goes back to the kept copy {}",
            job.flynnosd.display(),
            keep.display()
        ));
        if now.is_some() {
            v.push(format!(
                "the current one is kept as {}.prev",
                job.flynnosd.display()
            ));
        }
    }
    v.push(format!(
        "{} is set aside as {}",
        job.master.display(),
        undone.display()
    ));
    Ok(v)
}

/// `flynnos config migrate --undo`: the live `flynnosd.toml` goes back to
/// the kept pre-migration bytes (the current one is kept as `.prev`), and
/// `flynnos.toml` is set aside as `flynnos.toml.undone`. Nothing is deleted.
pub fn undo(job: &MigrateJob<'_>) -> Result<(), String> {
    undo_plan(job)?;
    let keep = pre_migrate_path(job.flynnosd);
    let old = std::fs::read(&keep).map_err(|e| format!("cannot read {}: {e}", keep.display()))?;
    let undone = undone_path(job.master);
    let now = std::fs::read(job.flynnosd).ok();
    let c = change(
        job,
        "migrate-undo",
        vec![
            fc(
                "flynnosd",
                job.flynnosd,
                now.as_deref() != Some(old.as_slice()),
            ),
            fc("flynnos.toml", &undone, true),
        ],
    );
    record_first(job, &c)?;
    let r = (|| {
        match &now {
            Some(now) if *now != old => {
                store::keep_prev(job.flynnosd, now)?;
                store::write_atomic(job.flynnosd, &old, 0o600)?;
            }
            Some(_) => {}
            None => {
                let m = store::mode_owner(&keep)?;
                store::write_atomic_as(job.flynnosd, &old, m.0, Some(m))?;
            }
        }
        std::fs::rename(job.master, &undone)
            .map_err(|e| format!("cannot set {} aside: {e}", job.master.display()))
    })();
    or_failed(job, &c, r)
}
