//! Things that are true for a while (FT-1558, FT-1562): a disk that is
//! nearly full, memory that stays short, a scheduled job that stopped.
//!
//! Each is said once when it starts and once when it ends, as an event with
//! `condition`, `subject` and `state` (`over` or `cleared`) fields; Kora
//! keeps one incident open in between. What is "on" is saved with the
//! pipeline state, so a restarted Tentacle still says when it ends, and
//! something already over the limit at the first start is said too.
//!
//! All of it is report only: nothing here changes the device.

use std::collections::BTreeMap;

use kora_core::detect::{Finding, Silence};
use kora_core::{Event, Severity, Source};
use serde::{Deserialize, Serialize};

use crate::collectors::systemd::TimerState;

/// `condition` of a nearly full disk.
pub const DISK_FULL: &str = "disk_full";
/// `condition` of memory that stays short.
pub const MEMORY_SHORT: &str = "memory_short";
/// `condition` of a scheduled job that stopped running.
pub const JOB_SILENT: &str = "job_silent";

/// A disk is nearly full after this many samples in a row at or over the
/// limit (Linux samples every 5 minutes), so a file that is there for a
/// moment says nothing...
pub const DISK_SAMPLES: u32 = 2;
/// ...and no longer once it is this many points under the limit for as
/// many samples, so a value that hovers at the limit does not flap.
pub const DISK_CLEAR_MARGIN_PCT: f64 = 3.0;
/// A full disk that has not been sampled for this many rounds (30 minutes
/// on Linux) while others were is no longer mounted.
const DISK_GONE_ROUNDS: u32 = 6;
/// Memory is called short when available memory is under this share of the
/// total (used at or above `100 - this`)...
pub const MEM_LOW_PCT: f64 = 10.0;
/// ...for this many samples in a row (about one a minute)...
pub const MEM_LOW_SAMPLES: u32 = 5;
/// ...and no longer once used memory is under this for as many samples.
pub const MEM_CLEAR_PCT: f64 = 85.0;
/// A full disk or short memory is said again this often while it lasts, in
/// case the first was lost. It opens nothing new.
const REMIND_MS: i64 = 24 * 3600 * 1000;

/// Mounts that are watched although they are mounted read-only: a PiKVM
/// keeps its image store read-only except while it writes to it, and it
/// does fill up. Every other read-only file system (a sealed system volume,
/// a disc image, a read-only root) cannot be freed and is never "full".
const WATCHED_READ_ONLY: &[&str] = &["/var/lib/kvmd/msd"];

/// Two looks at the timers further apart than this mean the device was off
/// or asleep, or its clock jumped: job silence counts again from now.
const AWAKE_HOLE_MS: i64 = 15 * 60 * 1000;
/// A timer missing (removed, stopped or disabled) from this many looks in a
/// row is forgotten; one odd listing loses no history.
const TIMER_GONE_LOOKS: u32 = 3;
/// Most disks, and most timers, watched.
const MAX_WATCHED: usize = 128;

/// One disk, or memory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Level {
    /// Reported as over, and not yet as cleared.
    over: bool,
    /// Samples in a row that argue for changing that.
    run: u32,
    /// When it was last said.
    said_ms: i64,
    /// The sampling round that last saw it (disks).
    round_ms: i64,
    /// Rounds since it was seen (disks).
    missed: u32,
}

/// One watched timer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Job {
    /// The unit the report is about.
    unit: String,
    /// Reported silent, and not yet as running again.
    silent: bool,
    /// Looks in a row without it.
    missed: u32,
}

/// What is saved across restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Conditions {
    #[serde(default)]
    disks: BTreeMap<String, Level>,
    #[serde(default)]
    memory: Level,
    /// The last disk sampling round.
    #[serde(default)]
    disk_round_ms: i64,
    /// The rhythm of each timer.
    #[serde(default)]
    rhythm: Silence,
    #[serde(default)]
    jobs: BTreeMap<String, Job>,
    /// Since when the device has been watched without a hole.
    #[serde(default)]
    awake_since_ms: i64,
    /// The last look at the timers.
    #[serde(default)]
    looked_ms: i64,
}

/// One thing to say.
#[derive(Debug, Clone)]
pub struct Said {
    /// The event.
    pub event: Event,
    /// A reminder of something already said: send it, plan nothing.
    pub reminder: bool,
}

impl Said {
    fn new(event: Event) -> Said {
        Said {
            event,
            reminder: false,
        }
    }
}

fn tag(e: Event, condition: &str, subject: &str, state: &str) -> Event {
    e.with_field("condition", condition)
        .with_field("subject", subject)
        .with_field("state", state)
}

fn disk_event(device: &str, t: i64, mount: &str, sev: Severity, state: &str, msg: String) -> Event {
    tag(
        Event::new(device, Source::Metrics, t, sev, msg).with_field("mount", mount),
        DISK_FULL,
        mount,
        state,
    )
}

/// One disk sample, as the pipeline got it.
#[derive(Debug, Clone, Copy)]
pub struct DiskSample<'a> {
    /// The mount point.
    pub mount: &'a str,
    /// Percent used.
    pub used_pct: f64,
    /// Mounted read-only.
    pub read_only: bool,
}

impl Conditions {
    /// Is this disk reported as full now?
    pub fn disk_is_full(&self, mount: &str) -> bool {
        self.disks.get(mount).is_some_and(|l| l.over)
    }

    /// Is memory reported as short now?
    pub fn memory_is_short(&self) -> bool {
        self.memory.over
    }

    /// Drop what a damaged or hostile state file could hold too much of.
    pub fn bound(&mut self) {
        while self.disks.len() > MAX_WATCHED {
            self.disks.pop_last();
        }
        while self.jobs.len() > MAX_WATCHED {
            if let Some((k, _)) = self.jobs.pop_last() {
                self.rhythm.forget(&k);
            }
        }
    }

    /// One disk sample. `limit` is the fill that counts as nearly full.
    pub fn disk(
        &mut self,
        device: &str,
        t: i64,
        d: DiskSample<'_>,
        limit: f64,
        out: &mut Vec<Said>,
    ) {
        let DiskSample {
            mount,
            used_pct,
            read_only,
        } = d;
        if t != self.disk_round_ms {
            self.new_disk_round(device, t, out);
        }
        if !self.disks.contains_key(mount) && self.disks.len() >= MAX_WATCHED {
            return;
        }
        let watched = !read_only || WATCHED_READ_ONLY.contains(&mount);
        let l = self.disks.entry(mount.to_string()).or_default();
        l.round_ms = t;
        l.missed = 0;
        // a disk that turned read-only is left as it was: its errors have
        // their own playbook
        if !watched || !used_pct.is_finite() {
            return;
        }
        let severity = if used_pct >= 98.0 {
            Severity::Error
        } else {
            Severity::Warning
        };
        let full = |sev| {
            let msg = format!("disk {mount} is {used_pct}% full");
            disk_event(device, t, mount, sev, "over", msg)
                .with_field("used_pct", used_pct.to_string())
        };
        let clear_below = limit - DISK_CLEAR_MARGIN_PCT;
        if !l.over {
            l.run = if used_pct >= limit { l.run + 1 } else { 0 };
            if l.run >= DISK_SAMPLES {
                l.over = true;
                l.run = 0;
                l.said_ms = t;
                out.push(Said::new(full(severity)));
            }
            return;
        }
        l.run = if used_pct < clear_below { l.run + 1 } else { 0 };
        if l.run >= DISK_SAMPLES {
            l.over = false;
            l.run = 0;
            let msg = format!("disk {mount} is back under {clear_below}% full");
            out.push(Said::new(disk_event(
                device,
                t,
                mount,
                Severity::Notice,
                "cleared",
                msg,
            )));
        } else if used_pct >= limit && t.saturating_sub(l.said_ms) >= REMIND_MS {
            l.said_ms = t;
            out.push(Said {
                event: full(severity),
                reminder: true,
            });
        }
    }

    /// A new round of disk samples: a full disk that stopped appearing is
    /// no longer mounted, so it is over.
    fn new_disk_round(&mut self, device: &str, t: i64, out: &mut Vec<Said>) {
        let last = self.disk_round_ms;
        self.disk_round_ms = t;
        self.disks.retain(|mount, l| {
            if l.round_ms == last {
                return true;
            }
            l.missed += 1;
            if l.missed < DISK_GONE_ROUNDS {
                return true;
            }
            if l.over {
                let msg = format!("disk {mount} is no longer mounted");
                out.push(Said::new(disk_event(
                    device,
                    t,
                    mount,
                    Severity::Notice,
                    "cleared",
                    msg,
                )));
            }
            false
        });
    }

    /// One Linux memory sample.
    pub fn memory_used(&mut self, device: &str, t: i64, used_pct: f64, out: &mut Vec<Said>) {
        if !used_pct.is_finite() {
            return;
        }
        let short = used_pct >= 100.0 - MEM_LOW_PCT;
        let fine = used_pct < MEM_CLEAR_PCT;
        let msg = format!(
            "memory short: {used_pct:.0}% in use (available under {MEM_LOW_PCT:.0}%) for {MEM_LOW_SAMPLES} samples"
        );
        self.memory_step(device, t, short, fine, msg, Some(used_pct), out);
    }

    /// One Mac memory-pressure reading. A Mac keeps memory full on purpose,
    /// so only its own `critical` counts, and only `normal` ends it.
    pub fn memory_pressure(&mut self, device: &str, t: i64, level: &str, out: &mut Vec<Said>) {
        let msg = format!("memory short: pressure critical for {MEM_LOW_SAMPLES} samples");
        let (short, fine) = (level == "critical", level == "normal");
        self.memory_step(device, t, short, fine, msg, None, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn memory_step(
        &mut self,
        device: &str,
        t: i64,
        short: bool,
        fine: bool,
        msg: String,
        used_pct: Option<f64>,
        out: &mut Vec<Said>,
    ) {
        let l = &mut self.memory;
        let said = |sev, state: &str, msg: String| {
            let mut e = tag(
                Event::new(device, Source::Metrics, t, sev, msg),
                MEMORY_SHORT,
                "memory",
                state,
            );
            if state == "over" {
                e = e
                    .with_field("detector", "memory_floor")
                    .with_field("metric", "mem_used_pct");
            }
            if let Some(p) = used_pct {
                e = e.with_field("used_pct", format!("{p:.1}"));
            }
            e
        };
        if !l.over {
            l.run = if short { l.run + 1 } else { 0 };
            if l.run >= MEM_LOW_SAMPLES {
                l.over = true;
                l.run = 0;
                l.said_ms = t;
                out.push(Said::new(said(Severity::Warning, "over", msg)));
            }
            return;
        }
        l.run = if fine { l.run + 1 } else { 0 };
        if l.run >= MEM_LOW_SAMPLES {
            l.over = false;
            l.run = 0;
            out.push(Said::new(said(
                Severity::Notice,
                "cleared",
                "memory is no longer short".to_string(),
            )));
        } else if short && t.saturating_sub(l.said_ms) >= REMIND_MS {
            l.said_ms = t;
            out.push(Said {
                event: said(Severity::Warning, "over", msg),
                reminder: true,
            });
        }
    }

    /// One look at the device's timers, made at `t`. A job that stopped is
    /// said once; it is over when it runs again or is removed or disabled.
    pub fn timers(&mut self, device: &str, t: i64, timers: &[TimerState], out: &mut Vec<Said>) {
        if t == self.looked_ms {
            return;
        }
        if self.looked_ms == 0 || t < self.looked_ms || t - self.looked_ms > AWAKE_HOLE_MS {
            self.awake_since_ms = t;
        }
        self.looked_ms = t;
        let cleared = |name: &str, unit: &str, why: &str| {
            let msg = format!("{unit} {why}");
            let e = Event::new(device, Source::Metrics, t, Severity::Notice, msg).with_unit(unit);
            Said::new(tag(e, JOB_SILENT, name, "cleared"))
        };
        for timer in timers.iter().filter(|x| x.watched) {
            let name = timer.unit.as_str();
            if !self.jobs.contains_key(name) && self.jobs.len() >= MAX_WATCHED {
                continue;
            }
            let job = self.jobs.entry(name.to_string()).or_default();
            job.missed = 0;
            job.unit = timer.report_as();
            // no run since this boot (systemd does not always keep it)
            if let Some(run) = timer.last_run_ms {
                let before = self.rhythm.last_ms(name);
                if before != Some(run) {
                    // a gap is learned only when the whole of it was watched,
                    // and never from the outage that was just reported
                    let watched = before.is_some_and(|b| b >= self.awake_since_ms && run > b);
                    if watched && !job.silent {
                        self.rhythm.observe(name, run);
                    } else {
                        self.rhythm.rebase(name, run);
                    }
                    if job.silent && before.is_some_and(|b| run > b) {
                        job.silent = false;
                        out.push(cleared(name, &job.unit, "ran again"));
                    }
                }
            }
            if !job.silent
                && let Some(quiet) = self.rhythm.overdue_job(name, t, self.awake_since_ms)
            {
                job.silent = true;
                let finding = Finding::Silent {
                    quiet,
                    unit: Some(job.unit.clone()),
                };
                let e = finding.to_event(device, t);
                out.push(Said::new(tag(e, JOB_SILENT, name, "over")));
            }
        }
        let rhythm = &mut self.rhythm;
        self.jobs.retain(|name, job| {
            if timers.iter().any(|x| x.watched && x.unit == *name) {
                return true;
            }
            job.missed += 1;
            if job.missed < TIMER_GONE_LOOKS {
                return true;
            }
            rhythm.forget(name);
            if job.silent {
                out.push(cleared(
                    name,
                    &job.unit,
                    "is no longer watched (removed or disabled)",
                ));
            }
            false
        });
    }
}
