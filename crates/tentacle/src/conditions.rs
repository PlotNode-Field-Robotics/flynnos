//! Things that are true for a while (FT-1558, FT-1562): a disk that is
//! nearly full, memory that stays short, a scheduled job that stopped.
//!
//! Each is said once when it starts and once when it ends, as an event with
//! `condition`, `subject` and `state` (`over` or `cleared`) fields; Kora
//! keeps one incident open in between. What is "on" is saved with the
//! pipeline state, so a restarted Tentacle still says when it ends, and
//! something already over the limit at the first start is said too.
//!
//! While it lasts it is said again once a day, whatever the numbers do:
//! Kora closes an incident that goes without that reminder while the device
//! is reporting, so a lost "cleared" (or lost state) cannot keep one open
//! for ever.
//!
//! All of it is report only: nothing here changes the device.

use std::collections::{BTreeMap, BTreeSet};

use kora_core::detect::{Finding, Silence, detector_template};
use kora_core::{Event, Severity, Source};
use serde::{Deserialize, Serialize};

use crate::collectors::systemd::TimerState;
// a time in the future (the clock was set back) counts as passed
use crate::util::due;

/// `condition` of a nearly full disk.
pub const DISK_FULL: &str = "disk_full";
/// `condition` of memory that stays short.
pub const MEMORY_SHORT: &str = "memory_short";
/// `condition` of a scheduled job that stopped running.
pub const JOB_SILENT: &str = "job_silent";
/// `condition` of timers that cannot be read: no stopped job is noticed
/// while it lasts, and Kora does not close the silent jobs she holds.
pub const TIMERS_UNREAD: &str = "timers_unread";
/// The field a disk sample carries its mount point in, as the device has it.
/// The pipeline takes it off before anything is scrubbed or sent.
pub const FIELD_MOUNT_KEY: &str = "mount_key";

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
/// A condition is said again this often while it lasts, in case the first
/// was lost and so Kora knows it still holds. It opens nothing new.
const REMIND_MS: i64 = 24 * 3600 * 1000;
/// A condition that comes back sooner than this after it cleared is the same
/// trouble flapping: the planner keeps its cooldown and tries, so an hourly
/// peak makes at most one suggestion a day.
pub const SETTLED_MS: i64 = 24 * 3600 * 1000;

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

/// Most mounts one disk report remembers being about.
const MAX_ABOUT: usize = 16;
/// A timer's run this far after now was stamped by another clock.
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;

fn mount_id(mount: &str) -> String {
    kora_core::hash::id("mnt-", &[mount])
}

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
    /// The mount as it is sent: scrubbed, and kept so it stays the same
    /// (disks). Two disks may share it.
    #[serde(default)]
    subject: String,
    /// Figures of a whole ZFS pool were seen for it (disks).
    #[serde(default)]
    pooled: bool,
    /// The mounts (hashed) whose figures this report was about. A ZFS
    /// dataset among them that is set read-only still keeps it open; any
    /// other read-only mount does not (FT-1863).
    #[serde(default)]
    about: BTreeSet<String>,
}

/// One watched timer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Job {
    /// The unit the report is about, scrubbed.
    unit: String,
    /// The timer's name as it is sent, scrubbed.
    #[serde(default)]
    subject: String,
    /// When it was last said.
    #[serde(default)]
    said_ms: i64,
    /// Reported silent, and not yet as running again.
    silent: bool,
    /// Looks in a row without it.
    missed: u32,
    /// A last run that was from after now: a clock since set back stamped
    /// it, and it is no run even once time passes it (FT-1722).
    #[serde(default)]
    stale_run_ms: Option<i64>,
}

/// What is saved across restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Conditions {
    /// This sampling round's list of disks was cut short.
    #[serde(default)]
    list_cut: bool,
    /// By a hash of the mount point as the device has it, never sent.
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
    /// The timers cannot be read.
    #[serde(default)]
    unread: Level,
    /// When each `condition|subject` last cleared, for [`SETTLED_MS`].
    #[serde(default)]
    cleared: BTreeMap<String, i64>,
}

/// One thing to say.
#[derive(Debug, Clone)]
pub struct Said {
    /// The event.
    pub event: Event,
    /// A reminder of something already said: send it, plan nothing.
    pub reminder: bool,
    /// It was not said, or was over for [`SETTLED_MS`]: a new trouble, so
    /// the planner starts afresh.
    pub fresh: bool,
}

impl Said {
    fn new(event: Event) -> Said {
        Said {
            event,
            reminder: false,
            fresh: false,
        }
    }
}

fn tag(e: Event, condition: &str, subject: &str, state: &str) -> Event {
    // FT-1559: the numbers in the message are not part of what it is. The
    // state is, so "cleared" is never folded into "over" as a repeat.
    e.with_field("condition", condition)
        .with_field("subject", subject)
        .with_field("state", state)
        .with_template(detector_template(&["condition", condition, subject, state]))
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
    /// The mount point as sent (scrubbed).
    pub mount: &'a str,
    /// The mount point as the device has it: tells apart two disks whose
    /// scrubbed names are equal. Only its hash is kept; it is never sent.
    pub key: &'a str,
    /// Percent used.
    pub used_pct: f64,
    /// Mounted read-only.
    pub read_only: bool,
    /// Figures that can show a disk is full but not that it has room: a ZFS
    /// dataset whose pool could not be read, or a pool with a read-only
    /// dataset that is still nearly full and is not in its figures. They only
    /// hold back the end of a report that pool figures had a part in.
    pub partial: bool,
    /// Figures of a whole ZFS pool.
    pub pool: bool,
    /// The other mount point the fill is from, when a pool's sample says a
    /// dataset's. Said in the report, which stays about `mount`.
    pub fullest: Option<&'a str>,
}

impl Conditions {
    /// Is this disk reported as full now?
    pub fn disk_is_full(&self, mount: &str) -> bool {
        self.disks.values().any(|l| l.over && l.subject == mount)
    }

    /// Was this gone for long enough that coming back is a new trouble?
    fn settled(&self, condition: &str, subject: &str, t: i64) -> bool {
        self.cleared
            .get(&format!("{condition}|{subject}"))
            .is_none_or(|c| due(t, *c, SETTLED_MS))
    }

    fn note_cleared(&mut self, condition: &str, subject: &str, t: i64) {
        note_cleared(&mut self.cleared, condition, subject, t);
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
        for l in self.disks.values_mut() {
            while l.about.len() > MAX_ABOUT {
                l.about.pop_last();
            }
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
            key,
            used_pct,
            read_only,
            partial,
            pool,
            fullest,
        } = d;
        if t != self.disk_round_ms {
            self.new_disk_round(device, t, out);
        }
        let key = mount_id(key);
        if !self.disks.contains_key(&key) && self.disks.len() >= MAX_WATCHED {
            return;
        }
        let watched = !read_only || WATCHED_READ_ONLY.contains(&mount);
        let subject = self
            .disks
            .get(&key)
            .map(|l| l.subject.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| mount.to_string());
        // another full disk that is sent under the same name
        let twin = self.twin(&key, &subject);
        let fresh = !twin && self.settled(DISK_FULL, &subject, t);
        let l = self.disks.entry(key).or_default();
        l.subject.clone_from(&subject);
        l.round_ms = t;
        l.missed = 0;
        l.pooled |= pool;
        // a disk that turned read-only is left as it was: its errors have
        // their own playbook
        if !watched || !used_pct.is_finite() || (partial && l.pooled && l.over && used_pct < limit)
        {
            return;
        }
        let severity = if used_pct >= 98.0 {
            Severity::Error
        } else {
            Severity::Warning
        };
        // not "is N% full": that is the old collector's line, which
        // msd_filling still matches, and one problem is one suggestion
        let full = || {
            let mut msg = format!("disk {subject} nearly full: {used_pct}% used");
            if let Some(at) = fullest {
                msg = format!("{msg} (in {at})");
            }
            let e = disk_event(device, t, &subject, severity, "over", msg)
                .with_field("used_pct", used_pct.to_string());
            match fullest {
                Some(at) => e.with_field("fullest", at),
                None => e,
            }
        };
        let clear_below = limit - DISK_CLEAR_MARGIN_PCT;
        if !l.over {
            l.run = if used_pct >= limit { l.run + 1 } else { 0 };
            if l.run >= DISK_SAMPLES {
                l.over = true;
                l.run = 0;
                l.said_ms = t;
                out.push(Said {
                    fresh,
                    ..Said::new(full())
                });
            }
            return;
        }
        l.run = if used_pct < clear_below { l.run + 1 } else { 0 };
        if l.run >= DISK_SAMPLES {
            l.over = false;
            l.run = 0;
            // Kora has one incident for the name: it ends with the last one
            if !twin {
                let msg = format!("disk {subject} is back under {clear_below}% full");
                let e = disk_event(device, t, &subject, Severity::Notice, "cleared", msg);
                out.push(Said::new(e));
                self.note_cleared(DISK_FULL, &subject, t);
            }
        } else if l.run == 0 && due(t, l.said_ms, REMIND_MS) {
            l.said_ms = t;
            out.push(Said {
                reminder: true,
                ..Said::new(full())
            });
        }
    }

    /// Was the open report of `key` about one of these mounts (NUL between)?
    /// A report from before this was recorded (an older state file) is taken
    /// to be about all of them, and they are recorded.
    pub fn disk_was_about(&mut self, key: &str, mounts: &str) -> bool {
        let Some(l) = self.disks.get_mut(&mount_id(key)).filter(|l| l.over) else {
            return false;
        };
        if l.about.is_empty() {
            l.about
                .extend(mounts.split('\0').take(MAX_ABOUT).map(mount_id));
            return true;
        }
        mounts.split('\0').any(|m| l.about.contains(&mount_id(m)))
    }

    /// The figure just taken for `key` is that of the mount `of`.
    pub fn disk_is_about(&mut self, key: &str, of: &str, used_pct: f64, limit: f64) {
        let Some(l) = self.disks.get_mut(&mount_id(key)) else {
            return;
        };
        if used_pct >= limit - DISK_CLEAR_MARGIN_PCT {
            if l.about.len() < MAX_ABOUT {
                l.about.insert(mount_id(of));
            }
        } else if !l.over {
            l.about.clear();
        }
    }

    /// A figure for a mount that has no sample of its own in this round (a
    /// ZFS dataset beside its pool): only for one already watched.
    pub fn disk_if_known(
        &mut self,
        device: &str,
        t: i64,
        key: &str,
        used_pct: f64,
        limit: f64,
        out: &mut Vec<Said>,
    ) {
        let Some(l) = self.disks.get(&mount_id(key)) else {
            return;
        };
        let subject = l.subject.clone();
        let d = DiskSample {
            mount: &subject,
            key,
            used_pct,
            read_only: false,
            partial: false,
            pool: false,
            fullest: None,
        };
        self.disk(device, t, d, limit, out);
    }

    /// Is another disk with this sent name reported as full?
    fn twin(&self, key: &str, subject: &str) -> bool {
        self.disks
            .iter()
            .any(|(k, l)| k != key && l.over && l.subject == subject)
    }

    /// The round's list was cut short: a disk that is not in it may still
    /// be mounted, so none counts as gone for it.
    pub fn disk_list_was_cut(&mut self) {
        self.list_cut = true;
    }

    /// A new round of disk samples: a full disk that stopped appearing is
    /// no longer mounted, so it is over.
    fn new_disk_round(&mut self, device: &str, t: i64, out: &mut Vec<Said>) {
        let last = self.disk_round_ms;
        self.disk_round_ms = t;
        let cut_short = std::mem::take(&mut self.list_cut);
        let mut gone = Vec::new();
        self.disks.retain(|_, l| {
            if l.round_ms == last || cut_short {
                return true;
            }
            l.missed += 1;
            if l.missed < DISK_GONE_ROUNDS {
                return true;
            }
            if l.over {
                gone.push(l.subject.clone());
            }
            false
        });
        for subject in gone {
            if self.disk_is_full(&subject) {
                continue;
            }
            let msg = format!("disk {subject} is no longer mounted");
            let e = disk_event(device, t, &subject, Severity::Notice, "cleared", msg);
            out.push(Said::new(e));
            self.note_cleared(DISK_FULL, &subject, t);
        }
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
        let fresh = self.settled(MEMORY_SHORT, "memory", t);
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
                out.push(Said {
                    fresh,
                    ..Said::new(said(Severity::Warning, "over", msg))
                });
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
            self.note_cleared(MEMORY_SHORT, "memory", t);
        } else if l.run == 0 && due(t, l.said_ms, REMIND_MS) {
            l.said_ms = t;
            let msg = if short {
                msg
            } else {
                "memory is still short: not yet back to normal".to_string()
            };
            out.push(Said {
                reminder: true,
                ..Said::new(said(Severity::Warning, "over", msg))
            });
        }
    }

    /// Whether the timers can be read, as of `t`: said when they cannot,
    /// again once a day, and when they can.
    pub fn timers_unread(&mut self, device: &str, t: i64, unread: bool, out: &mut Vec<Said>) {
        let fresh = self.settled(TIMERS_UNREAD, "timers", t);
        let said = |sev, state: &str, msg: &str| {
            let e = Event::new(device, Source::Metrics, t, sev, msg);
            tag(e, TIMERS_UNREAD, "timers", state)
        };
        let over = || {
            let msg = "cannot read the timers: a stopped job will not be noticed";
            said(Severity::Warning, "over", msg)
        };
        let l = &mut self.unread;
        if unread && !l.over {
            l.over = true;
            l.said_ms = t;
            out.push(Said {
                fresh,
                ..Said::new(over())
            });
        } else if unread && due(t, l.said_ms, REMIND_MS) {
            l.said_ms = t;
            out.push(Said {
                reminder: true,
                ..Said::new(over())
            });
        } else if !unread && l.over {
            l.over = false;
            let msg = "the timers are read again";
            out.push(Said::new(said(Severity::Notice, "cleared", msg)));
            self.note_cleared(TIMERS_UNREAD, "timers", t);
        }
    }

    /// One look at the device's timers, made at `t`. A job that stopped is
    /// said once; it is over when it runs again, or its timer is removed,
    /// masked or disabled. A timer that is only stopped or failed is such a
    /// job, not the end of one. `scrub` is the event scrubber: what is sent
    /// about a timer goes through it.
    pub fn timers(
        &mut self,
        device: &str,
        t: i64,
        timers: &[TimerState],
        scrub: &mut dyn FnMut(&str) -> String,
        out: &mut Vec<Said>,
    ) {
        if t == self.looked_ms {
            return;
        }
        if self.looked_ms == 0 || t < self.looked_ms || t - self.looked_ms > AWAKE_HOLE_MS {
            self.awake_since_ms = t;
        }
        self.looked_ms = t;
        let of = |e: Event, subject: &str, unit: &str, state: &str| {
            tag(e.with_unit(unit), JOB_SILENT, subject, state)
        };
        let cleared = |job: &Job, why: &str| {
            let msg = format!("{} {why}", job.unit);
            let e = Event::new(device, Source::Metrics, t, Severity::Notice, msg);
            Said::new(of(e, &job.subject, &job.unit, "cleared"))
        };
        for timer in timers.iter().filter(|x| x.watched) {
            let name = timer.unit.as_str();
            if !self.jobs.contains_key(name) && self.jobs.len() >= MAX_WATCHED {
                continue;
            }
            let job = self.jobs.entry(name.to_string()).or_default();
            job.missed = 0;
            if job.subject.is_empty() {
                job.subject = scrub(name);
                job.unit = scrub(&timer.report_as());
            }
            let stopped = if timer.running {
                ""
            } else {
                " (the timer is enabled but not running)"
            };
            let subject = job.subject.clone();
            // A run or a last run from after now was stamped by a clock since
            // set back: count from now, or the job could not be late for as
            // long as the clock was wrong (FT-1722).
            let ahead = |x: i64| x > t.saturating_add(CLOCK_SLACK_MS);
            if self.rhythm.last_ms(name).is_some_and(ahead) {
                self.rhythm.rebase(name, t);
            }
            // no run since this boot (systemd does not always keep it)
            if let Some(r) = timer.last_run_ms.filter(|r| ahead(*r)) {
                job.stale_run_ms = Some(r);
            }
            let stale = job.stale_run_ms;
            if let Some(run) = timer
                .last_run_ms
                .filter(|r| !ahead(*r) && Some(*r) != stale)
            {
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
                        let said = cleared(job, "ran again");
                        if !self.jobs.values().any(|j| j.silent && j.subject == subject) {
                            out.push(said);
                            note_cleared(&mut self.cleared, JOB_SILENT, &subject, t);
                        }
                        continue;
                    }
                }
            }
            if !job.silent {
                let Some(quiet) = self.rhythm.overdue_job(name, t, self.awake_since_ms) else {
                    continue;
                };
                job.silent = true;
                job.said_ms = t;
                let finding = Finding::Silent {
                    quiet: kora_core::detect::Quiet {
                        template: subject.clone(),
                        ..quiet
                    },
                    unit: Some(job.unit.clone()),
                };
                let mut e = finding.to_event(device, t);
                e.message.push_str(stopped);
                let fresh = self
                    .cleared
                    .get(&format!("{JOB_SILENT}|{subject}"))
                    .is_none_or(|c| due(t, *c, SETTLED_MS));
                out.push(Said {
                    fresh,
                    ..Said::new(tag(e, JOB_SILENT, &subject, "over"))
                });
            } else if due(t, job.said_ms, REMIND_MS) {
                job.said_ms = t;
                let msg = format!("{} has still not run{stopped}", job.unit);
                let e = Event::new(device, Source::Metrics, t, Severity::Warning, msg)
                    .with_field("detector", "silence");
                out.push(Said {
                    reminder: true,
                    ..Said::new(of(e, &subject, &job.unit, "over"))
                });
            }
        }
        let mut gone = Vec::new();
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
                gone.push(job.clone());
            }
            false
        });
        for job in gone {
            if self
                .jobs
                .values()
                .any(|j| j.silent && j.subject == job.subject)
            {
                continue;
            }
            out.push(cleared(&job, "is no longer watched (removed or disabled)"));
            self.note_cleared(JOB_SILENT, &job.subject, t);
        }
    }
}

fn note_cleared(map: &mut BTreeMap<String, i64>, condition: &str, subject: &str, t: i64) {
    map.retain(|_, c| !due(t, *c, SETTLED_MS));
    if map.len() < MAX_WATCHED {
        map.insert(format!("{condition}|{subject}"), t);
    }
}
