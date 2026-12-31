//! Commands on devices over SSH (HydraP0id, F-084): the record around each
//! one.
//!
//! A command writes a `DeviceAction` *intent* before it is sent: what, where,
//! when, who and why. If that can't be written, nothing is sent: no log, no
//! door. Its number is the job's number (`J-41`), so any chat can find the
//! job again. An *outcome* follows when the command ends, or says it is still
//! running; the check that first sees it ended writes the last one. The
//! output itself is never written down, only how it ended.

use crate::Tron;
use crate::principal::Principal;
use flynnos_devices::reach::{Failed, JobReport, JobState, Machine, Reach, Trouble};
use flynnos_items::canon::{hash_value, sha256_hex};
use flynnos_items::model::{DeviceActionRec, DeviceActionState, View};
use serde_json::{Value, json};

/// The action name of a command.
const RUN: &str = "shell.run";
/// The action name of putting a text file on a device (FT-2027).
const PUT: &str = "file.put";
/// The action name of ending one.
const STOP: &str = "shell.stop";
/// The longest command text kept in a record.
const COMMAND_KEPT: usize = 4_000;

/// A command to run.
#[derive(Clone, Copy, Debug)]
pub struct Command<'a> {
    pub text: &'a str,
    /// What the record says instead of `text`, for a command FlynnOS wrote.
    pub label: Option<&'a str>,
    pub why: &'a str,
    pub wait_s: u32,
    pub limit_s: u32,
    pub bytes: usize,
}

/// A job as the ledger knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobOf {
    /// The device, `DV-3`.
    pub device: String,
    pub command: String,
    pub why: String,
    pub started_ms: i64,
    pub by: String,
    /// The session that started it (FT-899).
    pub session: String,
    /// How it stood at the last record: `running`, `done`, ...
    pub state: String,
    /// Whether it worked, once it ended; `None` while it runs.
    pub ok: Option<bool>,
    /// The one line the last record gave (already masked when written).
    pub summary: Option<String>,
    /// Its exit code, once it ended with one (FT-802).
    pub exit: Option<i32>,
    /// Its time limit in seconds, as the intent recorded it (FT-883).
    pub limit_s: Option<u64>,
    /// A file put on the device (FT-2027): the device keeps no job of it.
    pub put: bool,
}

/// How long past its time limit a job may still be running before it is
/// taken as over: the device ends it at the limit (FT-883).
pub const PAST_LIMIT_GRACE_MS: i64 = 5 * 60 * 1000;

impl JobOf {
    /// Started longer ago than its limit and a grace: the device ended it by
    /// now, whatever the last record says (FT-883). A job with no recorded
    /// limit is never taken as over.
    pub fn past_limit(&self, now_ms: i64) -> bool {
        past_limit(self.started_ms, self.limit_s, now_ms)
    }
}

/// [`JobOf::past_limit`] from what the read model keeps of every job.
fn past_limit(started_ms: i64, limit_s: Option<u64>, now_ms: i64) -> bool {
    limit_s.is_some_and(|l| {
        let l = i64::try_from(l)
            .unwrap_or(i64::MAX / 2)
            .saturating_mul(1000);
        now_ms
            > started_ms
                .saturating_add(l)
                .saturating_add(PAST_LIMIT_GRACE_MS)
    })
}

/// `J-41`.
pub fn job_id(no: u64) -> String {
    format!("J-{no}")
}

/// What the intent keeps of a command. `masked` is what may be written down;
/// one too long to keep is cut and says so, with the length and the SHA-256
/// of `raw`, the text that is sent, so what followed the cut still shows.
fn command_args(masked: &str, raw: &str, limit_s: u32) -> Value {
    let mut kept: String = masked.chars().take(COMMAND_KEPT).collect();
    if kept.len() == masked.len() {
        return json!({"command": kept, "limit_s": limit_s});
    }
    let chars = raw.chars().count();
    kept.push_str(&format!(" [cut: {chars} characters in all]"));
    json!({"command": kept, "limit_s": limit_s, "cut": true, "chars": chars,
        "sha256": sha256_hex(raw.as_bytes())})
}

fn outcome_of(r: &Result<JobReport, Failed>) -> (Option<bool>, String, String) {
    match r {
        Ok(j) => {
            let code = j.state.as_str().to_owned();
            match (j.state, j.exit) {
                (JobState::Running, _) => (None, code, STILL_RUNNING.into()),
                (JobState::Done, Some(0)) => (Some(true), code, "finished".into()),
                (JobState::Done, e) => (
                    Some(false),
                    code,
                    format!("{ENDED_WITH}{}", e.unwrap_or(-1)),
                ),
                (JobState::Timeout, _) => (Some(false), code, "ran into its time limit".into()),
                (JobState::OutputLimit, _) => (
                    Some(false),
                    code,
                    "printed too much and was ended (the end of its output is kept)".into(),
                ),
                (JobState::Stopped, _) => (Some(false), code, "was stopped".into()),
                (JobState::Lost, _) => (
                    Some(false),
                    code,
                    "ended without a result (killed, or the device restarted)".into(),
                ),
            }
        }
        // the connection broke after the command was sent: it may be running
        Err(f) if f.trouble == Trouble::Broke => (None, "running".into(), f.message.clone()),
        Err(f) => (Some(false), NOT_STARTED.into(), f.message.clone()),
    }
}

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    pub(super) fn note_device(&self, who: &Principal, rec: DeviceActionRec) -> Result<u64, String> {
        let phase = rec.phase.clone();
        let role = who.role().as_str();
        self.writer
            .device_action(&who.actor(), &self.stamp(who), rec, |no| {
                let mut b =
                    json!({"interim": 1, "op": "device", "phase": phase, "da": no, "role": role});
                crate::step_up::model_mark(&mut b, who);
                b
            })
            .map(|(no, _)| no)
            .map_err(|f| f.message.chars().take(200).collect())
    }

    /// Run a command on a device. `Err` is the record that could not be
    /// written; the device was not contacted then.
    pub fn device_run(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        c: Command<'_>,
    ) -> Result<(u64, Result<JobReport, Failed>), String> {
        let no = self.device_record_run(who, reach, m, &c)?;
        let r = self.device_send_run(who, reach, m, no, c.text, c.wait_s, c.limit_s, c.bytes);
        Ok((no, r))
    }

    /// Write the intent of a command and give its job number; nothing is
    /// sent. The command waits in line or is sent with
    /// [`Tron::device_send_run`] (FT-2016).
    pub fn device_record_run(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        c: &Command<'_>,
    ) -> Result<u64, String> {
        let hide = reach.masker();
        let args = command_args(&hide.text(c.label.unwrap_or(c.text)), c.text, c.limit_s);
        let intent = DeviceActionRec {
            phase: "intent".into(),
            device: m.id.clone(),
            action: RUN.into(),
            version: 1,
            risk: "SH".into(),
            plan: String::new(),
            args_hash: hash_value(&args),
            args: Some(args),
            why: hide.text(c.why),
            hold: String::new(),
            fence: 0,
            intent: None,
            ok: None,
            code: None,
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        self.note_device(who, intent)
    }

    /// Write down a file about to be put on a device (FT-2027): what, where,
    /// how large, its hash, who and why. Not its text. `Err`: no record, so
    /// nothing may be sent.
    #[allow(clippy::too_many_arguments)]
    pub fn device_record_put(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        name: &str,
        bytes: usize,
        sha256: &str,
        why: &str,
    ) -> Result<u64, String> {
        let hide = reach.masker();
        let command = format!("put {name} ({bytes} bytes, sha256 {sha256}) into ~/FlynnOS-inbox");
        let args = json!({"command": hide.text(&command), "limit_s": 60,
            "file": hide.text(name), "bytes": bytes, "sha256": sha256});
        let intent = DeviceActionRec {
            phase: "intent".into(),
            device: m.id.clone(),
            action: PUT.into(),
            version: 1,
            risk: "SH".into(),
            plan: String::new(),
            args_hash: hash_value(&args),
            args: Some(args),
            why: hide.text(why),
            hold: String::new(),
            fence: 0,
            intent: None,
            ok: None,
            code: None,
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        self.note_device(who, intent)
    }

    /// How put `no` ended: `ok` is `None` when nobody can say.
    pub fn device_note_put(
        &self,
        who: &Principal,
        reach: &Reach,
        no: u64,
        ok: Option<bool>,
        code: &str,
        summary: &str,
    ) -> Result<u64, String> {
        let _one = self.outcome_lock();
        let mut rec = self.intent_to_answer(no)?;
        rec.phase = "outcome".into();
        rec.args = None;
        rec.intent = Some(no);
        rec.ok = ok;
        rec.code = Some(code.into());
        rec.summary = Some(reach.masker().text(summary).chars().take(200).collect());
        self.note_device(who, rec)
    }

    /// Send the command of job `no`, already recorded, and record how it
    /// stands.
    #[allow(clippy::too_many_arguments)]
    pub fn device_send_run(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        no: u64,
        text: &str,
        wait_s: u32,
        limit_s: u32,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let r = reach.start(
            m,
            self.reader.now_ms(),
            &self.job_key(no),
            text,
            wait_s,
            limit_s,
            bytes,
        );
        // the command ran: a lost outcome record must not hide its answer.
        // A start fails as anything but a broken connection only when it is
        // proven that nothing was sent ([`Reach::start`])
        let _ = match &r {
            Err(f) if f.trouble != Trouble::Broke => {
                let message = format!("{NEVER_SENT}{}", f.message);
                let said = Err(Failed {
                    message,
                    ..f.clone()
                });
                self.note_outcome(who, reach, no, RUN, &said)
            }
            _ => self.note_outcome(who, reach, no, RUN, &r),
        };
        r
    }

    /// Job `no` was recorded and never reached its device: the line was
    /// left, or the service stopped, before it was sent.
    /// `stopped`: somebody asked for that with `stop`.
    pub fn device_never_started(
        &self,
        who: &Principal,
        reach: &Reach,
        no: u64,
        stopped: bool,
        why: &str,
    ) -> Result<u64, String> {
        let action = if stopped { STOP } else { RUN };
        let r = Err(Failed {
            trouble: Trouble::NotNow,
            message: why.to_owned(),
        });
        self.note_outcome(who, reach, no, action, &r)
    }

    /// Job `no` was handed over, or may have been, and nothing says what came
    /// of it (FT-2016): the record says it may have run.
    pub fn device_outcome_unknown(
        &self,
        who: &Principal,
        reach: &Reach,
        no: u64,
        why: &str,
    ) -> Result<u64, String> {
        let _one = self.outcome_lock();
        if self.keeps_its_record(no, UNKNOWN) {
            return Ok(no);
        }
        let mut rec = self.intent_to_answer(no)?;
        rec.phase = "outcome".into();
        rec.action = RUN.into();
        rec.args = None;
        rec.intent = Some(no);
        rec.ok = None;
        rec.code = Some(UNKNOWN.into());
        rec.summary = Some(reach.masker().text(why).chars().take(200).collect());
        self.note_device(who, rec)
    }

    fn outcome_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.outcomes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Would writing `code` for job `no` take knowledge away? A verdict is
    /// never replaced by "running" or "unknown", nor a job seen running by
    /// "unknown". Ask with [`Tron::outcome_lock`] held.
    fn keeps_its_record(&self, no: u64, code: &str) -> bool {
        if code != UNKNOWN && code != JobState::Running.as_str() {
            return false;
        }
        self.device_job(no).is_some_and(|j| {
            let open = j.state == JobState::Running.as_str()
                || j.state == UNKNOWN
                || j.state == NOT_STARTED;
            !open || (code == UNKNOWN && j.summary.as_deref() == Some(STILL_RUNNING))
        })
    }

    /// What the device knows job `no` by: its number, and when it was
    /// written down, since numbers repeat after a restore (FT-1613).
    fn job_key(&self, no: u64) -> String {
        match self.device_job(no) {
            Some(j) => format!("{}@{}", job_id(no), j.started_ms),
            None => job_id(no),
        }
    }

    /// Write how job `no` stands, as `action`.
    fn note_outcome(
        &self,
        who: &Principal,
        reach: &Reach,
        no: u64,
        action: &str,
        r: &Result<JobReport, Failed>,
    ) -> Result<u64, String> {
        let (ok, code, summary) = outcome_of(r);
        let _one = self.outcome_lock();
        if self.keeps_its_record(no, &code) {
            return Ok(no);
        }
        let mut rec = self.intent_to_answer(no)?;
        rec.phase = "outcome".into();
        rec.action = action.into();
        // the intent holds the arguments; the hash ties the two together
        rec.args = None;
        rec.intent = Some(no);
        rec.ok = ok;
        rec.code = Some(code);
        rec.summary = Some(reach.masker().text(&summary).chars().take(200).collect());
        self.note_device(who, rec)
    }

    /// The whole record of job `no`, to write its outcome from. One that
    /// cannot be read back is refused: an outcome written from blanks would
    /// be in the ledger for good.
    fn intent_to_answer(&self, no: u64) -> Result<DeviceActionRec, String> {
        self.reader
            .read_chain(|v, s| v.device_actions.get(&no).map(|d| d.full_rec(s)))
            .ok_or("no such job")?
            .map_err(|e| {
                // most callers drop this error: leave a trace of it
                eprintln!("no outcome written for job {}: {e}", job_id(no));
                e.to_string()
            })
    }

    /// What the ledger knows about job `no`; `None` if it is none.
    pub fn device_job(&self, no: u64) -> Option<JobOf> {
        self.reader.read_chain(|v, s| job_in(v, s, no))
    }

    /// The newest `max` commands run on each of `devices` (`DV-3`), newest
    /// first, found in one pass over the history that stops once every device
    /// has enough.
    pub fn device_jobs_of(
        &self,
        devices: &[String],
        max: usize,
    ) -> std::collections::BTreeMap<String, Vec<(u64, JobOf)>> {
        let mut nos: std::collections::BTreeMap<&str, Vec<u64>> =
            devices.iter().map(|d| (d.as_str(), Vec::new())).collect();
        self.reader.read(|v, _| {
            for (no, d) in v.device_actions.iter().rev() {
                if d.rec.phase == "intent"
                    && (d.rec.action == RUN || d.rec.action == PUT)
                    && let Some(l) = nos.get_mut(d.rec.device.as_str())
                    && l.len() < max
                {
                    l.push(*no);
                }
                if nos.values().all(|l| l.len() >= max) {
                    break;
                }
            }
        });
        nos.into_iter()
            .map(|(d, l)| {
                let jobs = l
                    .into_iter()
                    .filter_map(|n| Some((n, self.device_job(n)?)))
                    .collect();
                (d.to_owned(), jobs)
            })
            .collect()
    }

    /// The jobs that were still running at their last record and are not
    /// past their time limit (FT-883), newest first.
    pub fn device_jobs_running(&self, max: usize, now_ms: i64) -> Vec<(u64, JobOf)> {
        let nos: Vec<u64> = self.reader.read(|v, _| {
            // a job's newest outcome is the one that counts (FT-2016)
            let mut seen = std::collections::BTreeSet::new();
            let mut ended = std::collections::BTreeSet::new();
            let mut open = Vec::new();
            for (no, d) in v.device_actions.iter().rev() {
                match (d.rec.phase.as_str(), d.rec.intent) {
                    ("outcome", Some(i)) => {
                        if seen.insert(i) && d.rec.code.as_deref() != Some("running") {
                            ended.insert(i);
                        }
                    }
                    // judged before anything is read back from the ledger
                    ("intent", _)
                        if d.rec.action == RUN
                            && !ended.contains(no)
                            && !past_limit(d.meta.t, d.rec.limit_s, now_ms) =>
                    {
                        open.push(*no)
                    }
                    _ => {}
                }
            }
            open
        });
        nos.into_iter()
            .filter_map(|n| Some((n, self.device_job(n)?)))
            .take(max)
            .collect()
    }

    /// Job `no` ended as the device went down for a restart, which closed
    /// the connection (FT-782): its outcome says so, so it is not left
    /// "running".
    pub fn device_restarting(
        &self,
        who: &Principal,
        reach: &Reach,
        no: u64,
    ) -> Result<u64, String> {
        let _one = self.outcome_lock();
        let mut rec = self.intent_to_answer(no)?;
        rec.phase = "outcome".into();
        rec.action = RUN.into();
        rec.args = None;
        rec.intent = Some(no);
        rec.ok = Some(true);
        rec.code = Some(RESTARTING.into());
        rec.summary = Some(
            reach
                .masker()
                .text("the device is restarting (it closed the connection as it went down)"),
        );
        self.note_device(who, rec)
    }

    /// Look at job `no` on its device; its end is recorded the first time it
    /// is seen.
    pub fn device_check(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        no: u64,
        wait_s: u32,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let r = reach.check(m, self.reader.now_ms(), &self.job_key(no), wait_s, bytes);
        let (was, said) = self
            .device_job(no)
            .map(|j| (j.state, j.summary))
            .unwrap_or_default();
        let ended = was == "running" && r.as_ref().is_ok_and(|j| j.state != JobState::Running);
        // seen running for the first time after a dropped or unheard start
        let seen = was == "running"
            && said.as_deref() != Some(STILL_RUNNING)
            && r.as_ref().is_ok_and(|j| j.state == JobState::Running);
        // recorded as not started or unknown, and the device has it
        if ended || seen || ((was == NOT_STARTED || was == UNKNOWN) && r.is_ok()) {
            let _ = self.note_outcome(who, reach, no, RUN, &r);
        }
        r
    }

    /// End job `no` on its device, and write down who did.
    pub fn device_stop(
        &self,
        who: &Principal,
        reach: &Reach,
        m: &Machine,
        no: u64,
        bytes: usize,
    ) -> Result<JobReport, Failed> {
        let r = reach.stop(m, self.reader.now_ms(), &self.job_key(no), bytes);
        if r.is_ok() {
            let _ = self.note_outcome(who, reach, no, STOP, &r);
        }
        r
    }
}

/// The outcome code of a command that was recorded and never ran.
pub const NOT_STARTED: &str = "not_started";

/// The summary of a job that was seen running.
pub const STILL_RUNNING: &str = "still running";

/// What the summary of a command starts with when it is proven that it was
/// never sent (FT-2016). An older `not_started` without it proves nothing.
pub const NEVER_SENT: &str = "never sent: ";

/// The outcome code of a command that may or may not have run.
pub const UNKNOWN: &str = "unknown";

/// The outcome code of a command that restarted or shut down its device.
pub const RESTARTING: &str = "restarting";

/// The summary an ended job's outcome gives for an exit code other than 0.
const ENDED_WITH: &str = "ended with code ";

/// What `v` and its ledger know about job `no`; `None` if it is none.
pub fn job_in(v: &View, ledger: &disc::State, no: u64) -> Option<JobOf> {
    job_from(v, Some(ledger), no)
}

/// [`job_in`] for a caller with no ledger at hand (an op handler). A job too
/// old to be kept whole (`DEVICE_FULL`) has no command, why, summary or limit
/// here; its state is the same.
pub fn job_in_view(v: &View, no: u64) -> Option<JobOf> {
    job_from(v, None, no)
}

fn job_from(v: &View, ledger: Option<&disc::State>, no: u64) -> Option<JobOf> {
    // with no ledger, what the view still holds
    let whole = |d: &DeviceActionState| match ledger {
        Some(l) => d.full_rec(l).map(Some).map_err(|e| e.to_string()),
        None => Ok(d.held_rec()),
    };
    let d = v.device_actions.get(&no)?;
    let put = d.rec.action == PUT;
    if !(put || d.rec.action == RUN) || d.rec.phase != "intent" {
        return None;
    }
    let last = v
        .device_actions
        .range(no + 1..)
        .rev()
        .find(|(_, o)| o.rec.intent == Some(no))
        .map(|(_, o)| o);
    // a record that cannot be read back says so where its text would be
    let (command, why) = match whole(d) {
        Ok(None) => Default::default(),
        Ok(Some(r)) => {
            let command = r.args.as_ref().and_then(|a| a["command"].as_str());
            (command.unwrap_or("").to_owned(), r.why)
        }
        Err(e) => (e.clone(), e),
    };
    let state = last
        .and_then(|o| o.rec.code.clone())
        // a put with no outcome is not running anywhere: nobody can say
        .unwrap_or_else(|| {
            let none = if put {
                UNKNOWN
            } else {
                JobState::Running.as_str()
            };
            none.to_owned()
        });
    let ok = last.and_then(|o| o.rec.ok);
    let summary = last.and_then(|o| match whole(o) {
        Ok(r) => r?.summary,
        Err(e) => Some(e),
    });
    let exit = match (state.as_str(), ok) {
        ("done", Some(true)) => Some(0),
        ("done", _) => summary
            .as_deref()
            .and_then(|s| s.strip_prefix(ENDED_WITH))
            .and_then(|n| n.parse().ok()),
        _ => None,
    };
    Some(JobOf {
        device: d.rec.device.clone(),
        command,
        why,
        started_ms: d.meta.t,
        by: d.meta.agent.clone(),
        session: d.meta.session.clone(),
        state,
        ok,
        summary,
        exit,
        limit_s: d.rec.limit_s,
        put,
    })
}

/// How long a device keeps a job (its jobs folder is pruned after 14 days).
pub const JOB_KEPT_MS: i64 = 14 * 24 * 3600 * 1000;
/// How far back ended jobs, and jobs with no outcome at all, are named.
pub const RECENT_MS: i64 = 24 * 3600 * 1000;

/// The jobs `agent` started (FT-802), newest first, at most `max`: those
/// still running at their last record and started within [`JOB_KEPT_MS`],
/// and the others (ended, or with no outcome at all) started within
/// [`RECENT_MS`], so old orphans never fill the list.
pub fn jobs_by(
    v: &View,
    ledger: &disc::State,
    agent: &str,
    now_ms: i64,
    max: usize,
) -> Vec<(u64, JobOf)> {
    jobs_from(v, Some(ledger), agent, now_ms, max)
}

/// [`jobs_by`] for a caller with no ledger at hand; see [`job_in_view`].
pub fn jobs_by_view(v: &View, agent: &str, now_ms: i64, max: usize) -> Vec<(u64, JobOf)> {
    jobs_from(v, None, agent, now_ms, max)
}

fn jobs_from(
    v: &View,
    ledger: Option<&disc::State>,
    agent: &str,
    now_ms: i64,
    max: usize,
) -> Vec<(u64, JobOf)> {
    // newest first, so the first outcome seen for a job is its last one
    let mut last: std::collections::BTreeMap<u64, bool> = std::collections::BTreeMap::new();
    let mut nos = Vec::new();
    for (no, d) in v.device_actions.iter().rev() {
        if nos.len() >= max {
            break;
        }
        match (d.rec.phase.as_str(), d.rec.intent) {
            ("outcome", Some(i)) => {
                let running = d.rec.code.as_deref() == Some(JobState::Running.as_str());
                last.entry(i).or_insert(running);
            }
            ("intent", _)
                if (d.rec.action == RUN || d.rec.action == PUT) && d.meta.agent == agent =>
            {
                // a job whose last record says running counts while the
                // device keeps it (14 days); one with no outcome at all (an
                // orphan) only within `since_ms`, like an ended one
                let keep = match last.get(no) {
                    Some(true) => d.meta.t >= now_ms - JOB_KEPT_MS,
                    _ => d.meta.t >= now_ms - RECENT_MS,
                };
                if keep {
                    nos.push(*no);
                }
            }
            _ => {}
        }
    }
    nos.into_iter()
        .filter_map(|n| Some((n, job_from(v, ledger, n)?)))
        .collect()
}

/// `J-41` or `41` to its number.
pub fn parse_job(v: &Value) -> Option<u64> {
    let s = v.as_str()?;
    s.strip_prefix("J-").unwrap_or(s).parse().ok()
}
