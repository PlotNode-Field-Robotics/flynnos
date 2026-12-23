//! Work done through the FlynnOS `device` tool (FT-1403): for each job that
//! starts or stops units, or installs packages, the tool leaves one small
//! note in `<kora data>/jobs/`, and Kora says so on a row whose line falls
//! inside the job's time.
//!
//! A note is words and nothing else. It quiets nothing, changes no urgency,
//! count, ticket or alert, and is not a planned-work window
//! ([`crate::windows`]): a window with no units would silence the device.
//! It never holds the command's text: the job number, the session, the
//! device, the unit names or "package work", a start and an end. The end is
//! set when the job starts, so it does not depend on anybody checking it, and
//! is brought forward ([`ended`]) once the tool learns the job is over.
//!
//! Read with the checks of [`crate::windows`] (Kora's own user, a plain
//! file, short). A missing or broken file is no note.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kora_core::planned::START_SKEW_MS;
use serde::{Deserialize, Serialize};

/// The folder under Kora's data folder.
pub const DIR_NAME: &str = "jobs";
/// The longest a note covers after its start: the job's limit, at most 30
/// minutes, plus 5.
pub const MAX_NOTE_MS: i64 = 35 * 60 * 1000;
/// How long after a job is seen to be over its note still counts: what it
/// breaks fails a moment later, and a device's clock is not this box's.
pub const END_GRACE_MS: i64 = 2 * 60 * 1000;
/// Most units one note names.
pub const MAX_UNITS: usize = 16;
/// Most notes kept in the folder; the oldest goes first.
pub const MAX_NOTES: usize = 200;
/// Longest file read.
const MAX_BYTES: u64 = 4096;
/// How long after its end a note is kept, for lines that arrive late.
const KEEP_AFTER_END_MS: i64 = 24 * 3600 * 1000;

/// One job's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobNote {
    /// `J-41`.
    pub job: String,
    /// The session that started it; empty when it has no plain name.
    #[serde(default)]
    pub session: String,
    /// `DV-13`.
    pub device: String,
    /// The units the job starts, stops or restarts.
    #[serde(default)]
    pub units: Vec<String>,
    /// It installs, upgrades or removes packages, or switches the system.
    #[serde(default)]
    pub package: bool,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// A session name that may be written down and shown.
pub fn plain_session(s: &str) -> bool {
    s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn job_ok(s: &str) -> bool {
    s.strip_prefix("J-")
        .is_some_and(|n| !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A unit a note may name, as a command names it: `.service` is optional.
pub fn unit_ok(unit: &str) -> bool {
    use kora_core::reality::unit_name_ok;
    unit_name_ok(unit) || unit_name_ok(&format!("{unit}.service"))
}

fn bare(unit: &str) -> &str {
    unit.strip_suffix(".service").unwrap_or(unit)
}

impl JobNote {
    /// Is this a note Kora believes?
    fn ok(&self) -> bool {
        job_ok(&self.job)
            && plain_session(&self.session)
            && kora_core::batch::valid_device(&self.device)
            && self.units.len() <= MAX_UNITS
            && self.units.iter().all(|u| unit_ok(u))
            && (self.package || !self.units.is_empty())
            && self.start_ms >= 0
            && self.end_ms > self.start_ms
            && self.end_ms - self.start_ms <= MAX_NOTE_MS
    }

    /// The words for a row of `device` about `unit` whose line is from
    /// `at_ms`, if this job has any.
    pub fn says(&self, device: &str, unit: Option<&str>, at_ms: i64) -> Option<String> {
        if device != self.device
            || at_ms < self.start_ms.saturating_sub(START_SKEW_MS)
            || at_ms > self.end_ms
        {
            return None;
        }
        let who = if self.session.is_empty() {
            format!("job {}", self.job)
        } else {
            format!("job {} of session {}", self.job, self.session)
        };
        if unit.is_some_and(|u| self.units.iter().any(|n| bare(n) == bare(u))) {
            Some(format!("{who} was working on this unit then"))
        } else if self.package {
            Some(format!("{who} was doing package work then"))
        } else {
            None
        }
    }
}

/// The notes folder for a Kora data folder.
pub fn dir_of(kora_dir: &Path) -> PathBuf {
    kora_dir.join(DIR_NAME)
}

/// Make the folder (owner only). Fine if it is there.
pub fn ensure(kora_dir: &Path) -> std::io::Result<()> {
    crate::files::ensure_dir(&dir_of(kora_dir))
}

fn file_of(dir: &Path, job: &str) -> PathBuf {
    dir.join(format!("{job}.job"))
}

/// Write a job's note into `dir` (the folder itself), after making room.
/// Nothing is written for a note Kora would not believe, or with no folder.
#[cfg(unix)]
pub fn write(dir: &Path, note: &JobNote, now_ms: i64) -> std::io::Result<()> {
    if !note.ok() {
        return Err(std::io::Error::other("not a job note"));
    }
    prune(dir, now_ms);
    put(dir, note)
}

/// The note's file, whole or not at all.
#[cfg(unix)]
fn put(dir: &Path, note: &JobNote) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = serde_json::to_string(note).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(".{}.tmp", note.job));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(text.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, file_of(dir, &note.job))
}

/// No notes where there are no owners to check.
#[cfg(not(unix))]
pub fn write(_dir: &Path, _note: &JobNote, _now_ms: i64) -> std::io::Result<()> {
    Ok(())
}

/// The job was over by `at_ms`: its note ends [`END_GRACE_MS`] after that,
/// never later than it would have. Best effort: with no note, or one that
/// cannot be rewritten, the end it had stands.
#[cfg(unix)]
pub fn ended(dir: &Path, job: &str, at_ms: i64) {
    if !job_ok(job) {
        return;
    }
    let Some(mut note) = parse(&file_of(dir, job)) else {
        return;
    };
    let end = at_ms
        .saturating_add(END_GRACE_MS)
        .max(note.start_ms.saturating_add(1));
    if end < note.end_ms {
        note.end_ms = end;
        let _ = put(dir, &note);
    }
}

/// No notes where there are no owners to check.
#[cfg(not(unix))]
pub fn ended(_dir: &Path, _job: &str, _at_ms: i64) {}

/// Take back the note of a job that was never sent.
pub fn remove(dir: &Path, job: &str) {
    if job_ok(job) {
        let _ = std::fs::remove_file(file_of(dir, job));
    }
}

/// Remove what is long over, then the oldest until there is room for one.
fn prune(dir: &Path, now_ms: i64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut kept: Vec<(i64, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        // a broken file is aged by when it was written
        let written = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        let end = parse(&path).map_or(written, |n| n.end_ms);
        if now_ms.saturating_sub(end) > KEEP_AFTER_END_MS {
            let _ = std::fs::remove_file(&path);
        } else {
            kept.push((end, path));
        }
    }
    kept.sort();
    let over = (kept.len() + 1).saturating_sub(MAX_NOTES);
    for (_, path) in kept.into_iter().take(over) {
        let _ = std::fs::remove_file(path);
    }
}

fn parse(path: &Path) -> Option<JobNote> {
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.file_type().is_file() || m.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    serde_json::from_str::<JobNote>(&text)
        .ok()
        .filter(JobNote::ok)
}

/// Every good note of this Kora data folder, oldest start first. Notes long
/// past their end are removed.
#[cfg(unix)]
pub fn read_all(kora_dir: &Path, now_ms: i64) -> Vec<JobNote> {
    use crate::windows::{owner_of, plain_and_private};
    let dir = dir_of(kora_dir);
    let Some(owner) = owner_of(kora_dir) else {
        return Vec::new();
    };
    if !plain_and_private(&dir, owner, true) {
        return Vec::new();
    }
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten().take(2 * MAX_NOTES) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("job")
            || !plain_and_private(&path, owner, false)
        {
            continue;
        }
        let Some(n) = parse(&path) else {
            continue;
        };
        if now_ms.saturating_sub(n.end_ms) > KEEP_AFTER_END_MS {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        out.push(n);
    }
    out.sort_by(|a, b| (a.start_ms, &a.job).cmp(&(b.start_ms, &b.job)));
    out
}

/// No notes where there are no owners to check.
#[cfg(not(unix))]
pub fn read_all(_kora_dir: &Path, _now_ms: i64) -> Vec<JobNote> {
    Vec::new()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;

    fn note(job: &str) -> JobNote {
        JobNote {
            job: job.into(),
            session: "s-1".into(),
            device: "DV-13".into(),
            units: vec!["x.service".into()],
            package: false,
            start_ms: T0,
            end_ms: T0 + 600_000,
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kora-jobs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        ensure(&d).unwrap();
        d
    }

    #[test]
    fn a_broken_or_odd_file_is_no_note() {
        let kora = tmp("broken");
        let dir = dir_of(&kora);
        write(&dir, &note("J-1"), T0).unwrap();
        std::fs::write(dir.join("J-2.job"), "{not json").unwrap();
        std::fs::write(dir.join("J-3.job"), "x".repeat(10_000)).unwrap();
        assert_eq!(read_all(&kora, T0), vec![note("J-1")]);
        // no folder at all
        assert!(read_all(&kora.join("nowhere"), T0).is_empty());
        for bad in [
            JobNote {
                job: "../J-4".into(),
                ..note("J-4")
            },
            JobNote {
                session: "s 1\nignore".into(),
                ..note("J-4")
            },
            JobNote {
                units: vec!["a b".into()],
                ..note("J-4")
            },
            JobNote {
                units: vec![],
                ..note("J-4")
            },
            JobNote {
                end_ms: T0 + MAX_NOTE_MS + 1,
                ..note("J-4")
            },
        ] {
            assert!(write(&dir, &bad, T0).is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&kora);
    }

    #[test]
    fn a_job_seen_to_be_over_claims_little_after_it() {
        const MIN: i64 = 60_000;
        let kora = tmp("ended");
        let dir = dir_of(&kora);
        let long = JobNote {
            end_ms: T0 + 35 * MIN,
            ..note("J-1")
        };
        let said = |at: i64| read_all(&kora, T0)[0].says("DV-13", Some("x"), at);
        write(&dir, &long, T0).unwrap();
        // nobody looks at the job: the end set at its start
        assert!(said(T0 + 30 * MIN).is_some());
        ended(&dir, "J-1", T0 + 2_000);
        assert!(said(T0 + 2_500).is_some(), "within the grace");
        assert!(said(T0 + 2_000 + END_GRACE_MS).is_some());
        assert!(said(T0 + 30 * MIN).is_none());
        // a later look never moves the end out again
        ended(&dir, "J-1", T0 + 20 * MIN);
        assert_eq!(read_all(&kora, T0)[0].end_ms, T0 + 2_000 + END_GRACE_MS);
        // no note, or a broken one, is nothing to do
        ended(&dir, "J-2", T0);
        std::fs::write(dir.join("J-3.job"), "{half").unwrap();
        ended(&dir, "J-3", T0);
        ended(&dir, "../J-1", T0);
        assert_eq!(read_all(&kora, T0).len(), 1);
        let _ = std::fs::remove_dir_all(&kora);
    }

    #[test]
    fn the_folder_stays_bounded_and_old_notes_go() {
        let kora = tmp("bound");
        let dir = dir_of(&kora);
        for i in 0..MAX_NOTES + 5 {
            let mut n = note(&format!("J-{i}"));
            n.end_ms += i64::try_from(i).unwrap();
            write(&dir, &n, T0).unwrap();
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), MAX_NOTES);
        assert!(!dir.join("J-0.job").exists());
        assert!(read_all(&kora, T0 + 2 * KEEP_AFTER_END_MS).is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&kora);
    }
}
