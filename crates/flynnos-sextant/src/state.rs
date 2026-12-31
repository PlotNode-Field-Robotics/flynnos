//! The in-memory sextant state (spec sections 1, 5, 6): sessions, the read
//! log, retraction states and remembered plan targets, rebuilt at start by
//! replaying the [`OpStore`].
//!
//! Every persisted change goes through one path ([`Inner::commit`]): build a
//! [`Line`], append it, apply it to the state. Replay applies the same lines
//! through the same function, so a replayed state equals the live one (apart
//! from call counts between logged touches).

use crate::model::{
    Cause, Counters, Door, FailWhy, GateVerdict, RState, Resolved, Retraction, Seq, Session,
    SessionStatus, Shown,
};
use crate::orient::{EvKind, EventLog, WindowStats};
use crate::retract::merge_open;
use crate::store::{Line, MS_PER_DAY, OpStore, RDetail, RStep, SnapRec, day_of};
use flynnos_items::store::{Clock, Rng};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

const LIVE_MS: i64 = 30 * 60_000;
const ENDED_MS: i64 = MS_PER_DAY;
const TOUCH_LOG_MS: i64 = 60_000;
const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

#[derive(Clone, Debug)]
pub struct SextantConfig {
    /// `[sextant].retention_days`, default 90: how long a day file stays in
    /// the live set (replayed at start, its sessions kept in memory).
    pub retention_days: u32,
    /// `[sextant].archive`, default true: an older day file is moved to the
    /// archive instead of being deleted.
    pub archive: bool,
}

impl Default for SextantConfig {
    fn default() -> Self {
        SextantConfig {
            retention_days: 90,
            archive: true,
        }
    }
}

/// Open retractions that need an acknowledgement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unacked {
    /// On sessions still in use.
    pub live: u64,
    pub live_oldest_ms: Option<i64>,
    /// On sessions that have ended (count only).
    pub ended: u64,
}

/// How far back the orientation windows are complete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Windows starting before this are partial; `None`: nothing recorded.
    pub reach_ms: Option<i64>,
    /// The event cap dropped older events.
    pub capped: bool,
    /// Gate verdicts are complete from here; windows before it have no
    /// gate numbers.
    pub gate_since_ms: Option<i64>,
}

/// What the start-up replay did (logged by the daemon as
/// `sextant replay N lines in X ms`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayStats {
    pub lines: u64,
    pub skipped: u64,
    pub ms: u64,
    /// Day files that left the live set at start (archived or deleted).
    pub pruned_files: usize,
    /// What the archive holds, after that.
    pub archived_files: u64,
    pub archived_bytes: u64,
}

/// A copy of the persisted state, for tests and the `@sessions` registry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub sessions: BTreeMap<String, Session>,
    pub shown: BTreeMap<String, BTreeMap<u64, Shown>>,
    pub retractions: BTreeMap<String, BTreeMap<u64, Retraction>>,
    pub next_n: u64,
    pub counters: Counters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckResult {
    Acked,
    /// Delivered earlier and already acknowledged.
    Already,
    /// No such open retraction for this session.
    Unknown,
}

#[derive(Default)]
struct State {
    sessions: BTreeMap<String, Session>,
    shown: BTreeMap<String, BTreeMap<u64, Shown>>,
    retractions: BTreeMap<String, BTreeMap<u64, Retraction>>,
    /// plan id -> (session, targets, expires_ms); memory only.
    plans: HashMap<String, (String, Vec<u64>, i64)>,
    next_n: u64,
    counters: Counters,
    /// What the orientation counters count, by time (see [`crate::orient`]).
    events: EventLog,
    /// Sessions a gate refusal's briefing minted (their writes are not an
    /// orient-first write).
    gate_sessions: BTreeSet<String>,
    /// The earliest time any replayed or written line says it happened.
    first_t: Option<i64>,
    /// When gate recording began (the `h` line); see [`Line::GateOn`].
    gate_since: Option<i64>,
    degraded: bool,
    /// Why the last housekeeping run could not expire old day files; kept
    /// until a run succeeds (a good append says nothing about this).
    upkeep_error: Option<String>,
    /// Sessions already told they named no model (RL-77), since their last
    /// brief. Memory only: a restart says it once more.
    told_no_model: BTreeSet<String>,
}

struct Inner {
    st: State,
    store: Box<dyn OpStore>,
    last_touch_logged: BTreeMap<String, i64>,
    last_day: i64,
    retention_days: u32,
    archive: bool,
}

/// One per TRON holder; share it through an `Arc`.
pub struct Sextant {
    inner: Mutex<Inner>,
    clock: Arc<dyn Clock>,
    rng: Arc<dyn Rng>,
    stats: ReplayStats,
}

/// `s-<n>-<r4>` -> n. `None` if the text is not a handle.
pub fn parse_handle(h: &str) -> Option<u64> {
    if h.len() > 48 {
        return None;
    }
    let rest = h.strip_prefix("s-")?;
    let (n, r4) = rest.split_once('-')?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if r4.len() != 4 || !r4.bytes().all(|b| CROCKFORD.contains(&b)) {
        return None;
    }
    n.parse().ok()
}

fn apply_line(st: &mut State, line: Line) {
    if let Some(t) = line.at() {
        st.first_t = Some(st.first_t.map_or(t, |f| f.min(t)));
    }
    match line {
        Line::Mint {
            s,
            a,
            d,
            c,
            t,
            kf,
            gate,
        } => {
            if st.sessions.contains_key(&s) {
                return; // carried-forward duplicate
            }
            if let Some(n) = parse_handle(&s) {
                st.next_n = st.next_n.max(n + 1);
            }
            st.counters.minted += 1;
            if gate {
                st.gate_sessions.insert(s.clone());
                st.events.push(t, EvKind::GateMint);
            } else {
                st.events.push(t, EvKind::OrientedStart(s.clone()));
            }
            st.sessions.insert(
                s.clone(),
                Session {
                    id: s,
                    agent: a,
                    door: d,
                    conn: c,
                    created_ms: t,
                    last_call_ms: t,
                    last_brief_ms: None,
                    cursor: None,
                    focus: None,
                    focus_ms: None,
                    wake: None,
                    key_fp: kf,
                    model: None,
                    work: None,
                    parent: None,
                    client: None,
                    rules_v: None,
                    brief_hash: None,
                    carded: false,
                    briefs: 0,
                    calls: 0,
                    writes: 0,
                },
            );
        }
        Line::Brief {
            s,
            m,
            t,
            f,
            w,
            gate,
        } => {
            st.told_no_model.remove(&s);
            if let Some(x) = st.sessions.get_mut(&s) {
                if !gate && x.briefs >= 1 {
                    st.events.push(t, EvKind::Rebrief);
                }
                x.cursor = m;
                x.last_brief_ms = Some(t);
                x.last_call_ms = x.last_call_ms.max(t);
                x.briefs += 1;
                if f.is_some() {
                    x.focus = f;
                    x.focus_ms = Some(t);
                }
                if w.is_some() {
                    x.wake = w;
                }
            }
        }
        Line::Shown { s, i, v, m } => {
            if st.sessions.contains_key(&s) {
                st.shown.entry(s).or_default().insert(i, Shown { v, m });
            }
        }
        Line::Retract {
            s,
            r,
            st: step,
            t,
            detail,
        } => {
            if !st.sessions.contains_key(&s) {
                return;
            }
            match step {
                RStep::Delivered => {
                    if let Some(d) = detail {
                        st.retractions.entry(s.clone()).or_default().insert(
                            d.item,
                            Retraction {
                                id: r,
                                session: s,
                                item: d.item,
                                class: d.class,
                                seen_v: d.seen_v,
                                seen_m: d.seen_m,
                                now_v: d.now_v,
                                seq: d.seq,
                                changed: d.changed,
                                was: d.was,
                                is: d.is,
                                by: d.by,
                                state: RState::Delivered,
                                delivered_ms: Some(t),
                                acked_ms: None,
                            },
                        );
                    }
                }
                RStep::Acked => {
                    if let Some(x) = find_retraction(st, &s, &r)
                        && x.state == RState::Delivered
                    {
                        x.state = RState::Acknowledged;
                        x.acked_ms = Some(t);
                        if x.class.ack_required() {
                            let lat = x.delivered_ms.map(|d| (t - d).max(0));
                            st.counters.acked += 1;
                            if let Some(l) = lat {
                                st.events.push(t, EvKind::Acked(l));
                            }
                        }
                    }
                }
                RStep::Superseded => {
                    if let Some(x) = find_retraction(st, &s, &r) {
                        x.state = RState::Superseded;
                    }
                }
            }
        }
        Line::Touch { s, t, w } => {
            if let Some(x) = st.sessions.get_mut(&s) {
                x.last_call_ms = x.last_call_ms.max(t);
                x.calls += 1;
                if w {
                    if x.writes == 0 && !st.gate_sessions.contains(&s) {
                        st.events.push(t, EvKind::FirstWrite(s.clone()));
                    }
                    x.writes += 1;
                }
            }
        }
        Line::Snap(x) => {
            let x = *x;
            if let Some(n) = parse_handle(&x.s) {
                st.next_n = st.next_n.max(n + 1);
            }
            if !st.sessions.contains_key(&x.s) {
                st.counters.minted += 1;
            }
            st.sessions.insert(
                x.s.clone(),
                Session {
                    id: x.s,
                    agent: x.a,
                    door: x.d,
                    conn: x.c,
                    created_ms: x.created,
                    last_call_ms: x.last_call,
                    last_brief_ms: x.last_brief,
                    cursor: x.cursor,
                    focus: x.focus,
                    focus_ms: x.focus_ms,
                    wake: x.wake,
                    key_fp: x.key_fp,
                    // said again by the `m` line that follows a snapshot
                    model: None,
                    // said again by the `w` and `d` lines that follow
                    work: None,
                    parent: None,
                    client: None,
                    rules_v: None,
                    brief_hash: None,
                    carded: false,
                    briefs: x.briefs,
                    calls: x.calls,
                    writes: x.writes,
                },
            );
        }
        Line::Model { s, md } => {
            if let Some(x) = st.sessions.get_mut(&s) {
                x.model = Some(md);
            }
        }
        Line::Bind {
            s,
            w,
            p,
            cl,
            rv,
            bh,
        } => {
            if let Some(x) = st.sessions.get_mut(&s) {
                if w.is_some() && w != x.work {
                    // another order: its own parent, and a card not yet written
                    x.work = w;
                    x.parent = None;
                    x.carded = false;
                }
                x.parent = p.or(x.parent.take());
                x.client = cl.or(x.client.take());
                x.rules_v = rv.or(x.rules_v.take());
                x.brief_hash = bh.or(x.brief_hash.take());
            }
        }
        Line::Card { s } => {
            if let Some(x) = st.sessions.get_mut(&s) {
                x.carded = true;
            }
        }
        Line::Fail { a, y, t, .. } => {
            if let Some(why) = FailWhy::parse(&y) {
                st.counters.writes_no_session += 1;
                st.events.push(t, EvKind::NoHandle(why, a));
            }
        }
        Line::GateOn { t } => {
            st.gate_since = Some(st.gate_since.map_or(t, |g| g.min(t)));
        }
        Line::Gate { y, t, .. } => match y {
            GateVerdict::Refused => {
                st.gate_since = Some(st.gate_since.map_or(t, |g| g.min(t)));
                st.counters.gate_refused += 1;
                st.events.push(t, EvKind::GateRefused);
            }
            GateVerdict::Warned => {
                st.gate_since = Some(st.gate_since.map_or(t, |g| g.min(t)));
                st.counters.gate_warned += 1;
                st.events.push(t, EvKind::GateWarned);
            }
        },
    }
}

impl State {
    /// Whether the session has an open retraction that needs its ack.
    fn owes_ack(&self, session: &str) -> bool {
        self.retractions.get(session).is_some_and(|m| {
            m.values()
                .any(|r| r.state.is_open() && r.class.ack_required())
        })
    }
}

fn find_retraction<'a>(st: &'a mut State, session: &str, id: &str) -> Option<&'a mut Retraction> {
    st.retractions
        .get_mut(session)?
        .values_mut()
        .find(|r| r.id == id)
}

impl Inner {
    /// Append the line (a failure only sets `degraded`) and apply it.
    fn commit(&mut self, line: Line) {
        match self.store.append(&line.encode()) {
            Ok(()) => self.st.degraded = false,
            Err(_) => self.st.degraded = true,
        }
        apply_line(&mut self.st, line);
    }

    /// Day roll and start-up housekeeping: fsync, expire old day files, carry live
    /// sessions forward, drop sessions that were never used again.
    fn maintain(&mut self, now: i64, force: bool) -> usize {
        let day = day_of(now);
        if !force && day <= self.last_day {
            return 0;
        }
        self.last_day = day;
        if self.store.sync().is_err() {
            self.st.degraded = true;
        }
        // a move that fails part way still moved some: counted in the archive
        let held = self.archive.then(|| self.store.archive_totals().0);
        let expired = if self.archive {
            self.store.archive(now, self.retention_days)
        } else {
            self.store.prune(now, self.retention_days)
        };
        self.st.upkeep_error = expired.as_ref().err().map(ToString::to_string);
        let pruned = expired.unwrap_or_else(|_| {
            held.map_or(0, |n| {
                self.store.archive_totals().0.saturating_sub(n) as usize
            })
        });
        self.drop_stale(now);
        self.carry_forward(now);
        self.carry_gate_on(now);
        pruned
    }

    /// A session minted before the retention cutoff has lost its mint line
    /// from the live set. While it is still in use, re-state it (whole-session
    /// `n` line, its read log and open retractions) in today's file. All of
    /// these lines are idempotent on replay.
    fn carry_forward(&mut self, now: i64) {
        let cutoff = day_of(now) - i64::from(self.retention_days);
        let ids: Vec<String> = self
            .st
            .sessions
            .values()
            .filter(|x| {
                day_of(x.created_ms) < cutoff
                    && (now - x.last_call_ms < ENDED_MS || self.st.owes_ack(&x.id))
            })
            .map(|x| x.id.clone())
            .collect();
        let mut lines = Vec::new();
        for id in ids {
            let x = &self.st.sessions[&id];
            lines.push(Line::Snap(Box::new(SnapRec {
                s: x.id.clone(),
                a: x.agent.clone(),
                d: x.door,
                c: x.conn.clone(),
                created: x.created_ms,
                last_call: x.last_call_ms,
                last_brief: x.last_brief_ms,
                cursor: x.cursor,
                focus: x.focus.clone(),
                focus_ms: x.focus_ms,
                wake: x.wake.clone(),
                key_fp: x.key_fp.clone(),
                briefs: x.briefs,
                calls: x.calls,
                writes: x.writes,
            })));
            if let Some(md) = &x.model {
                lines.push(Line::Model {
                    s: id.clone(),
                    md: md.clone(),
                });
            }
            if x.work.is_some()
                || x.parent.is_some()
                || x.client.is_some()
                || x.rules_v.is_some()
                || x.brief_hash.is_some()
            {
                lines.push(Line::Bind {
                    s: id.clone(),
                    w: x.work,
                    p: x.parent.clone(),
                    cl: x.client.clone(),
                    rv: x.rules_v.clone(),
                    bh: x.brief_hash.clone(),
                });
            }
            // after the bind: binding an order clears the mark
            if x.carded {
                lines.push(Line::Card { s: id.clone() });
            }
            for (i, sh) in self.st.shown.get(&id).into_iter().flatten() {
                lines.push(Line::Shown {
                    s: id.clone(),
                    i: *i,
                    v: sh.v,
                    m: sh.m,
                });
            }
            for r in self
                .st
                .retractions
                .get(&id)
                .into_iter()
                .flat_map(|m| m.values())
            {
                if r.state.is_open() {
                    lines.push(Line::Retract {
                        s: id.clone(),
                        r: r.id.clone(),
                        st: RStep::Delivered,
                        t: r.delivered_ms.unwrap_or(now),
                        detail: Some(Box::new(RDetail {
                            class: r.class,
                            item: r.item,
                            seen_v: r.seen_v,
                            now_v: r.now_v,
                            seq: r.seq,
                            seen_m: r.seen_m,
                            changed: r.changed.clone(),
                            was: r.was.clone(),
                            is: r.is.clone(),
                            by: r.by.clone(),
                        })),
                    });
                }
            }
        }
        for l in lines {
            if self.store.append(&l.encode()).is_err() {
                self.st.degraded = true;
            }
        }
    }

    /// The `h` line must stay in the live set: once the day it sits in is past
    /// retention, say it again in today's file (idempotent on replay).
    fn carry_gate_on(&mut self, now: i64) {
        let cutoff = day_of(now) - i64::from(self.retention_days);
        if let Some(g) = self.st.gate_since
            && day_of(g) < cutoff
            && self.store.append(&Line::GateOn { t: g }.encode()).is_err()
        {
            self.st.degraded = true;
        }
    }

    /// Dropped from memory: one brief and no further call for 24 h, unless a
    /// retraction still waits for its ack; and any session idle for the whole
    /// retention time.
    fn drop_stale(&mut self, now: i64) {
        let retention_ms = i64::from(self.retention_days.max(1)) * MS_PER_DAY;
        let gone: Vec<String> = self
            .st
            .sessions
            .values()
            .filter(|x| {
                let idle = now - x.last_call_ms;
                idle >= retention_ms
                    || x.briefs <= 1 && idle >= ENDED_MS && !self.st.owes_ack(&x.id)
            })
            .map(|x| x.id.clone())
            .collect();
        for id in &gone {
            self.st.sessions.remove(id);
            self.st.shown.remove(id);
            self.st.retractions.remove(id);
            self.st.gate_sessions.remove(id);
            self.st.told_no_model.remove(id);
            self.last_touch_logged.remove(id);
        }
        // Closed-out retractions are history, not state.
        for m in self.st.retractions.values_mut() {
            m.retain(|_, r| {
                r.state.is_open()
                    || r.acked_ms.is_none_or(|a| now - a < ENDED_MS)
                        && r.state != RState::Superseded
            });
        }
        self.st.plans.retain(|_, (_, _, exp)| *exp > now);
    }
}

impl Sextant {
    /// Opens over `store`: replays every line, then prunes and tidies.
    pub fn open(
        store: Box<dyn OpStore>,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
        cfg: SextantConfig,
    ) -> std::io::Result<Sextant> {
        let started = Instant::now();
        let mut st = State {
            next_n: 1,
            ..State::default()
        };
        let mut stats = ReplayStats::default();
        // when each session's call was last logged: without it a restart
        // logs the next call again, a line a running server would not write
        let mut touched = BTreeMap::new();
        store.replay(&mut |l| match Line::decode(l) {
            Some(line) => {
                stats.lines += 1;
                if let Line::Touch { s, t, .. } = &line {
                    touched.insert(s.clone(), *t);
                }
                apply_line(&mut st, line);
            }
            None => stats.skipped += 1,
        })?;
        let now = clock.now_ms();
        // older ones are due again anyway
        touched.retain(|s, t| now - *t < TOUCH_LOG_MS && st.sessions.contains_key(s));
        let mut inner = Inner {
            st,
            store,
            last_touch_logged: touched,
            last_day: day_of(now),
            retention_days: cfg.retention_days,
            archive: cfg.archive,
        };
        if inner.st.gate_since.is_none() {
            inner.commit(Line::GateOn { t: now });
        }
        stats.pruned_files = inner.maintain(now, true);
        (stats.archived_files, stats.archived_bytes) = inner.store.archive_totals();
        stats.ms = started.elapsed().as_millis() as u64;
        Ok(Sextant {
            inner: Mutex::new(inner),
            clock,
            rng,
            stats,
        })
    }

    pub fn replay_stats(&self) -> ReplayStats {
        self.stats
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Locks and runs the day-roll check against the injected clock.
    fn enter(&self) -> (MutexGuard<'_, Inner>, i64) {
        let now = self.clock.now_ms();
        let mut g = self.lock();
        g.maintain(now, false);
        (g, now)
    }

    // ------------------------------------------------------- sessions

    /// Mints `s-<n>-<r4>`: `n` from the replayed counter, `r4` Crockford
    /// base32 from the injected rng.
    pub fn mint(&self, agent: &str, door: Door, conn: &str) -> Session {
        self.mint_keyed(agent, door, conn, None)
    }

    /// [`Sextant::mint`], recording the SSH key the session signed in with.
    pub fn mint_keyed(&self, agent: &str, door: Door, conn: &str, key_fp: Option<&str>) -> Session {
        self.mint_caused(agent, door, conn, key_fp, Cause::Brief)
    }

    /// [`Sextant::mint_keyed`], saying whether the agent's own `brief` or a
    /// gate refusal's briefing minted it (the orient-first counter).
    pub fn mint_caused(
        &self,
        agent: &str,
        door: Door,
        conn: &str,
        key_fp: Option<&str>,
        cause: Cause,
    ) -> Session {
        let (mut g, now) = self.enter();
        let n = g.st.next_n.max(1);
        let mut raw = [0u8; 4];
        self.rng.fill(&mut raw);
        let r4: String = raw
            .iter()
            .map(|b| CROCKFORD[(b & 31) as usize] as char)
            .collect();
        let id = format!("s-{n}-{r4}");
        g.commit(Line::Mint {
            s: id.clone(),
            a: agent.to_string(),
            d: door,
            c: conn.to_string(),
            t: now,
            kf: key_fp.map(str::to_string),
            gate: cause == Cause::Gate,
        });
        g.st.sessions[&id].clone()
    }

    /// Looks a handle up for `agent`. A handle only works for the agent it
    /// was minted for.
    pub fn resolve(&self, agent: &str, handle: Option<&str>) -> Resolved {
        let g = self.lock();
        let Some(h) = handle else {
            return Resolved::Missing;
        };
        match g.st.sessions.get(h) {
            None => Resolved::Unknown(h.to_string()),
            Some(s) if s.agent != agent => Resolved::Foreign(h.to_string()),
            Some(s) => Resolved::Ok(s.clone()),
        }
    }

    pub fn session(&self, handle: &str) -> Option<Session> {
        self.lock().st.sessions.get(handle).cloned()
    }

    /// A call arrived on this session. Counts it and logs a `c` line at most
    /// once a minute per session. Returns false for an unknown handle.
    pub fn touch(&self, handle: &str, is_write: bool) -> bool {
        let (mut g, now) = self.enter();
        let Some(s) = g.st.sessions.get_mut(handle) else {
            return false;
        };
        s.last_call_ms = s.last_call_ms.max(now);
        // a session's first write is always logged, so the orient-first
        // counter replays exactly
        let first_write = is_write && s.writes == 0;
        let due = first_write
            || g.last_touch_logged
                .get(handle)
                .is_none_or(|t| now - *t >= TOUCH_LOG_MS);
        if due {
            g.last_touch_logged.insert(handle.to_string(), now);
            // `commit` applies the line, which counts this call.
            g.commit(Line::Touch {
                s: handle.to_string(),
                t: now,
                w: is_write,
            });
        } else if let Some(s) = g.st.sessions.get_mut(handle) {
            s.calls += 1;
            if is_write {
                s.writes += 1;
            }
        }
        true
    }

    /// The session says which model it is (RL-77). Written only when it
    /// differs from what is on record. False for an unknown handle.
    pub fn set_model(&self, handle: &str, model: &str) -> bool {
        let (mut g, _) = self.enter();
        let Some(s) = g.st.sessions.get(handle) else {
            return false;
        };
        if s.model.as_deref() != Some(model) {
            g.commit(Line::Model {
                s: handle.to_string(),
                md: model.to_string(),
            });
        }
        true
    }

    /// True when this session has no model on record and has not been told
    /// so since its last brief (or this start); it now has.
    pub fn tell_no_model(&self, handle: &str) -> bool {
        let mut g = self.lock();
        let unnamed = g.st.sessions.get(handle).is_some_and(|s| s.model.is_none());
        unnamed && g.st.told_no_model.insert(handle.to_owned())
    }

    /// Binds the session to a work order, its parent session and the
    /// harness's own session id. `None` keeps what is on record, except that
    /// another `work` also drops the old parent and the card mark. Written
    /// only when something changes. False for an unknown handle.
    pub fn bind(
        &self,
        handle: &str,
        work: Option<u64>,
        parent: Option<&str>,
        client: Option<&str>,
    ) -> bool {
        self.restate(handle, work, parent, client, None, None)
    }

    /// The rules version and brief hash the session was just served. `None`
    /// keeps what is on record. False for an unknown handle.
    pub fn set_served(
        &self,
        handle: &str,
        rules_v: Option<&str>,
        brief_hash: Option<&str>,
    ) -> bool {
        self.restate(handle, None, None, None, rules_v, brief_hash)
    }

    fn restate(
        &self,
        handle: &str,
        work: Option<u64>,
        parent: Option<&str>,
        client: Option<&str>,
        rules_v: Option<&str>,
        brief_hash: Option<&str>,
    ) -> bool {
        let (mut g, _) = self.enter();
        let Some(s) = g.st.sessions.get(handle) else {
            return false;
        };
        let new =
            |given: Option<&str>, had: &Option<String>| given.is_some() && given != had.as_deref();
        if work.is_some() && work != s.work
            || new(parent, &s.parent)
            || new(client, &s.client)
            || new(rules_v, &s.rules_v)
            || new(brief_hash, &s.brief_hash)
        {
            g.commit(Line::Bind {
                s: handle.to_string(),
                w: work,
                p: parent.map(str::to_string),
                cl: client.map(str::to_string),
                rv: rules_v.map(str::to_string),
                bh: brief_hash.map(str::to_string),
            });
        }
        true
    }

    /// The session's card is on a committed receipt. Call it after the write
    /// committed. False for an unknown handle.
    pub fn mark_carded(&self, handle: &str) -> bool {
        let (mut g, _) = self.enter();
        let Some(s) = g.st.sessions.get(handle) else {
            return false;
        };
        if !s.carded {
            g.commit(Line::Card {
                s: handle.to_string(),
            });
        }
        true
    }

    /// `agent`'s session with the harness id `client`: the one that called
    /// last, then the newest.
    pub fn by_client(&self, agent: &str, client: &str) -> Option<Session> {
        self.lock()
            .st
            .sessions
            .values()
            .filter(|s| s.agent == agent && s.client.as_deref() == Some(client))
            .max_by_key(|s| (s.last_call_ms, parse_handle(&s.id)))
            .cloned()
    }

    /// A brief was DELIVERED to this session: cursor, `last_brief_ms`,
    /// `briefs`. `focus` and `wake` only replace the stored value when given.
    pub fn record_brief(
        &self,
        handle: &str,
        marker: Seq,
        focus: Option<&str>,
        wake: Option<&str>,
    ) -> bool {
        self.record_brief_caused(handle, Some(marker), focus, wake, Cause::Brief)
    }

    /// [`Sextant::record_brief`], saying whether the agent asked for it or a
    /// gate refusal delivered it (only the first can be a re-orient).
    pub fn record_brief_caused(
        &self,
        handle: &str,
        marker: Option<Seq>,
        focus: Option<&str>,
        wake: Option<&str>,
        cause: Cause,
    ) -> bool {
        let (mut g, now) = self.enter();
        if !g.st.sessions.contains_key(handle) {
            return false;
        }
        g.commit(Line::Brief {
            s: handle.to_string(),
            m: marker,
            t: now,
            f: focus.map(str::to_string),
            w: wake.map(str::to_string),
            gate: cause == Cause::Gate,
        });
        true
    }

    /// Newest brief cursor among this agent's sessions (recovery by
    /// principal, FT-151).
    pub fn latest_cursor(&self, agent: &str) -> Option<Seq> {
        self.lock()
            .st
            .sessions
            .values()
            .filter(|s| s.agent == agent)
            .filter_map(|s| s.cursor)
            .max()
    }

    pub fn status_of(&self, s: &Session) -> SessionStatus {
        status(s, self.clock.now_ms())
    }

    /// Sessions whose last call is under 30 minutes ago.
    pub fn live_sessions(&self) -> Vec<Session> {
        let now = self.clock.now_ms();
        self.lock()
            .st
            .sessions
            .values()
            .filter(|s| status(s, now) == SessionStatus::Live)
            .cloned()
            .collect()
    }

    /// Sessions that wrote (`writes > 0`) and have made no call for at least
    /// `quiet_ms` but for less than `max_age_ms`, oldest id first. The upper
    /// bound keeps a first start from reaching back through the whole
    /// retention window. A session that never wrote is never listed.
    pub fn quiet_sessions(&self, quiet_ms: i64, max_age_ms: i64) -> Vec<Session> {
        let now = self.clock.now_ms();
        self.lock()
            .st
            .sessions
            .values()
            .filter(|s| {
                let idle = now - s.last_call_ms;
                s.writes > 0 && idle >= quiet_ms && idle < max_age_ms
            })
            .cloned()
            .collect()
    }

    /// Live and idle sessions with their status (the `@sessions` registry).
    pub fn registry(&self) -> Vec<(Session, SessionStatus)> {
        let now = self.clock.now_ms();
        self.lock()
            .st
            .sessions
            .values()
            .map(|s| (s.clone(), status(s, now)))
            .filter(|(_, st)| *st != SessionStatus::Ended)
            .collect()
    }

    // ------------------------------------------------------- read log

    /// Logs items shown at `(version)` at `marker`. Only a changed
    /// `(item, v)` is written to disk (R8). Returns how many were logged.
    pub fn record_shown(&self, handle: &str, items: &[(u64, u32)], marker: Seq) -> usize {
        let (mut g, _) = self.enter();
        if !g.st.sessions.contains_key(handle) {
            return 0;
        }
        let mut n = 0;
        for &(i, v) in items {
            let same =
                g.st.shown
                    .get(handle)
                    .and_then(|m| m.get(&i))
                    .is_some_and(|x| x.v == v);
            if same {
                continue;
            }
            g.commit(Line::Shown {
                s: handle.to_string(),
                i,
                v,
                m: marker,
            });
            n += 1;
        }
        n
    }

    /// Moves the read log past changes the session has now been told about
    /// (or that do not matter to it). Unlike [`Sextant::record_shown`] the
    /// marker moves even when the version did not: a link change is found by
    /// its seq alone, and must not be found again (FT-1480).
    pub fn advance_shown(&self, handle: &str, items: &[(u64, u32)], marker: Seq) {
        let (mut g, _) = self.enter();
        if !g.st.sessions.contains_key(handle) {
            return;
        }
        for &(i, v) in items {
            let old = g.st.shown.get(handle).and_then(|m| m.get(&i)).copied();
            if old.is_some_and(|x| v <= x.v && marker <= x.m) {
                continue;
            }
            g.commit(Line::Shown {
                s: handle.to_string(),
                i,
                v: old.map_or(v, |x| x.v.max(v)),
                m: old.map_or(marker, |x| x.m.max(marker)),
            });
        }
    }

    pub fn shown(&self, handle: &str) -> BTreeMap<u64, Shown> {
        self.lock()
            .st
            .shown
            .get(handle)
            .cloned()
            .unwrap_or_default()
    }

    pub fn shown_item(&self, handle: &str, item: u64) -> Option<Shown> {
        self.lock().st.shown.get(handle)?.get(&item).copied()
    }

    // ------------------------------------------------------- retractions

    /// First delivery of a retraction (state becomes `Delivered`). If a
    /// different open retraction exists for the same item the new one takes
    /// over what it said ([`merge_open`], FT-1477) and it is then marked
    /// `Superseded`. Re-delivering the same id is a no-op.
    /// Returns false for an unknown session.
    pub fn deliver_retraction(&self, r: &Retraction) -> bool {
        let (mut g, now) = self.enter();
        if !g.st.sessions.contains_key(&r.session) {
            return false;
        }
        let existing =
            g.st.retractions
                .get(&r.session)
                .and_then(|m| m.get(&r.item))
                .cloned();
        let mut r = r.clone();
        let mut replaced = None;
        if let Some(old) = existing {
            if old.id == r.id {
                return true;
            }
            if old.state.is_open() {
                r = merge_open(&old, &r);
                replaced = Some(old.id);
            }
        }
        g.commit(Line::Retract {
            s: r.session.clone(),
            r: r.id.clone(),
            st: RStep::Delivered,
            t: now,
            detail: Some(Box::new(RDetail {
                class: r.class,
                item: r.item,
                seen_v: r.seen_v,
                now_v: r.now_v,
                seq: r.seq,
                seen_m: r.seen_m,
                changed: r.changed.clone(),
                was: r.was.clone(),
                is: r.is.clone(),
                by: r.by.clone(),
            })),
        });
        // FT-1705: after the `Delivered` line, which already replaces the old
        // row, so a crash between the two writes loses neither change
        if let Some(old) = replaced {
            g.commit(Line::Retract {
                s: r.session.clone(),
                r: old,
                st: RStep::Superseded,
                t: now,
                detail: None,
            });
        }
        true
    }

    /// `reconcile.ack`. Only counts (`Counters::acked`) ack-required classes.
    pub fn ack_retraction(&self, handle: &str, id: &str) -> AckResult {
        let (mut g, now) = self.enter();
        let found =
            g.st.retractions
                .get(handle)
                .and_then(|m| m.values().find(|r| r.id == id))
                .map(|r| r.state);
        match found {
            Some(RState::Delivered) => {
                g.commit(Line::Retract {
                    s: handle.to_string(),
                    r: id.to_string(),
                    st: RStep::Acked,
                    t: now,
                    detail: None,
                });
                AckResult::Acked
            }
            Some(RState::Acknowledged | RState::Verified) => AckResult::Already,
            _ => AckResult::Unknown,
        }
    }

    pub fn retraction(&self, handle: &str, id: &str) -> Option<Retraction> {
        self.lock()
            .st
            .retractions
            .get(handle)?
            .values()
            .find(|r| r.id == id)
            .cloned()
    }

    /// Delivered and not yet acknowledged, in display order (class, seq, id).
    pub fn open_retractions(&self, handle: &str) -> Vec<Retraction> {
        let mut v: Vec<Retraction> = self
            .lock()
            .st
            .retractions
            .get(handle)
            .map(|m| m.values().filter(|r| r.state.is_open()).cloned().collect())
            .unwrap_or_default();
        v.sort_by(|a, b| (a.class, a.seq, &a.id).cmp(&(b.class, b.seq, &b.id)));
        v
    }

    // ------------------------------------------------------- failures, counters

    /// A gated write had no usable session: `f` line and counter.
    pub fn note_fail(&self, agent: &str, tool: &str, why: FailWhy) {
        let (mut g, now) = self.enter();
        g.commit(Line::Fail {
            a: agent.to_string(),
            o: tool.to_string(),
            y: why.as_str().to_string(),
            t: now,
        });
    }

    pub fn counters(&self) -> Counters {
        self.lock().st.counters
    }

    /// The gate refused or warned about a write: `g` line and counter.
    pub fn note_gate(&self, agent: &str, tool: &str, verdict: GateVerdict) {
        let (mut g, now) = self.enter();
        g.commit(Line::Gate {
            a: agent.to_string(),
            o: tool.to_string(),
            y: verdict,
            t: now,
        });
    }

    /// The orientation counts for events at or after `from_ms`.
    pub fn window(&self, from_ms: i64) -> WindowStats {
        self.lock().st.events.window(from_ms)
    }

    /// Safety and behavioural retractions delivered and not yet acknowledged,
    /// as of `now_ms`: on sessions still in use (last call under the ended
    /// threshold, 24 h) how many and the age (ms) of the oldest; on ended
    /// sessions only how many.
    pub fn unacked(&self, now_ms: i64) -> Unacked {
        let g = self.lock();
        let mut u = Unacked::default();
        for (sid, m) in &g.st.retractions {
            let live =
                g.st.sessions
                    .get(sid)
                    .is_some_and(|s| now_ms - s.last_call_ms < ENDED_MS);
            for r in m.values() {
                if r.state != RState::Delivered || !r.class.ack_required() {
                    continue;
                }
                let Some(d) = r.delivered_ms else { continue };
                if live {
                    u.live += 1;
                    let age = (now_ms - d).max(0);
                    u.live_oldest_ms = Some(u.live_oldest_ms.map_or(age, |o| o.max(age)));
                } else {
                    u.ended += 1;
                }
            }
        }
        u
    }

    /// Where the read log stands: `(day, line)`, as [`OpStore::position`].
    /// A write's receipt carries it, so what its session had been shown when
    /// it wrote is the lines up to there. `None` when the store cannot say.
    pub fn read_position(&self) -> Option<(i64, u64)> {
        let (mut g, _) = self.enter();
        g.store.position().ok()
    }

    /// True while the last append failed, or old day files could not be
    /// expired (`health.why` store_degraded).
    pub fn degraded(&self) -> bool {
        let g = self.lock();
        g.st.degraded || g.st.upkeep_error.is_some()
    }

    /// Why old day files could not be expired, until a later run succeeds.
    pub fn upkeep_error(&self) -> Option<String> {
        self.lock().st.upkeep_error.clone()
    }

    /// What the orientation windows can be trusted for.
    pub fn coverage(&self) -> Coverage {
        let g = self.lock();
        let oldest = g.st.events.oldest();
        let capped = g.st.events.capped();
        // a capped log is complete only from its oldest held event
        let reach = match (g.st.first_t, capped, oldest) {
            (Some(f), true, Some(o)) => Some(f.max(o)),
            (f, _, _) => f,
        };
        Coverage {
            reach_ms: reach,
            capped,
            gate_since_ms: g.st.gate_since,
        }
    }

    // ------------------------------------------------------- plans (memory only)

    pub fn remember_plan(&self, plan_id: &str, handle: &str, targets: Vec<u64>, expires_ms: i64) {
        let now = self.clock.now_ms();
        let mut g = self.lock();
        g.st.plans.retain(|_, (_, _, exp)| *exp > now);
        g.st.plans.insert(
            plan_id.to_string(),
            (handle.to_string(), targets, expires_ms),
        );
    }

    /// `(session, targets)` of a remembered, unexpired plan.
    pub fn plan_targets(&self, plan_id: &str) -> Option<(String, Vec<u64>)> {
        let now = self.clock.now_ms();
        let g = self.lock();
        let (s, t, exp) = g.st.plans.get(plan_id)?;
        (*exp > now).then(|| (s.clone(), t.clone()))
    }

    pub fn forget_plan(&self, plan_id: &str) {
        self.lock().st.plans.remove(plan_id);
    }

    // ------------------------------------------------------- misc

    pub fn snapshot(&self) -> Snapshot {
        let g = self.lock();
        Snapshot {
            sessions: g.st.sessions.clone(),
            shown: g.st.shown.clone(),
            retractions: g.st.retractions.clone(),
            next_n: g.st.next_n,
            counters: g.st.counters,
        }
    }

    /// fsync (shutdown).
    pub fn sync(&self) -> std::io::Result<()> {
        self.lock().store.sync()
    }

    /// Explicit housekeeping (the daemon's daily tick). Returns how many day
    /// files left the live set.
    pub fn maintain(&self) -> usize {
        let now = self.clock.now_ms();
        self.lock().maintain(now, true)
    }
}

fn status(s: &Session, now: i64) -> SessionStatus {
    let idle = now - s.last_call_ms;
    if idle < LIVE_MS {
        SessionStatus::Live
    } else if idle < ENDED_MS {
        SessionStatus::Idle
    } else {
        SessionStatus::Ended
    }
}

#[cfg(test)]
mod read_position_tests {
    use super::*;
    use crate::store::{FileStore, MemOpStore, file_name};
    use flynnos_items::store::{CounterRng, ManualClock};
    use std::path::Path;

    const NOON: i64 = 20_000 * MS_PER_DAY + MS_PER_DAY / 2;

    fn open(dir: &Path, clock: &Arc<ManualClock>) -> Sextant {
        Sextant::open(
            Box::new(FileStore::open(dir, clock.clone()).unwrap()),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap()
    }

    fn lines_in(dir: &Path, day: i64) -> u64 {
        std::fs::read_to_string(dir.join(file_name(day)))
            .unwrap()
            .lines()
            .count() as u64
    }

    #[test]
    fn the_position_holds_across_a_day_change_and_a_restart() {
        let dir = std::env::temp_dir().join(format!("sextant-rl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clock = Arc::new(ManualClock::new(NOON));
        let day = day_of(NOON);

        let sx = open(&dir, &clock);
        let s = sx.mint("desk-a", Door::Ssh, "stdio").id;
        sx.record_shown(&s, &[(1, 1)], 10);
        let (d, n) = sx.read_position().unwrap();
        assert_eq!((d, n), (day, lines_in(&dir, day)));
        sx.record_shown(&s, &[(2, 1)], 11);
        assert_eq!(sx.read_position(), Some((day, n + 1)));
        drop(sx);

        // a restart counts what the file already holds
        let sx = open(&dir, &clock);
        assert_eq!(sx.read_position(), Some((day, n + 1)));
        sx.record_shown(&s, &[(3, 1)], 12);
        assert_eq!(sx.read_position(), Some((day, n + 2)));

        // the next day counts its own file from the start
        // past midnight, not a day on: an idle session is dropped after 24 h
        clock.advance(MS_PER_DAY / 2 + 3_600_000);
        let (d, first) = sx.read_position().unwrap();
        assert_eq!(d, day + 1);
        assert_eq!(first, lines_in(&dir, day + 1));
        sx.record_shown(&s, &[(4, 1)], 13);
        assert_eq!(sx.read_position(), Some((day + 1, first + 1)));
        assert_eq!(lines_in(&dir, day), n + 2);
        drop(sx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A restarted server logs what a running one would: no second line for
    /// a call inside the minute, so `rl` does not move by one.
    #[test]
    fn ft1913_a_restart_adds_no_touch_line() {
        let clock = Arc::new(ManualClock::new(NOON));
        let open = |mem: &MemOpStore| {
            Sextant::open(
                Box::new(mem.clone()),
                clock.clone(),
                Arc::new(CounterRng::default()),
                SextantConfig::default(),
            )
            .unwrap()
        };
        let mem = MemOpStore::new(clock.clone());
        let sx = open(&mem);
        let s = sx.mint("desk-a", Door::Ssh, "stdio").id;
        sx.touch(&s, true);
        let before = mem.lines();
        // a torn tail is skipped, not an error
        mem.push_raw(day_of(NOON), "{\"k\":\"c");

        let sx = open(&mem);
        sx.touch(&s, true);
        sx.touch(&s, false);
        assert_eq!(mem.lines().len(), before.len() + 1, "only the torn one");

        // once the minute is over the next call is logged, restart or not
        clock.advance(TOUCH_LOG_MS);
        let sx = open(&mem);
        sx.touch(&s, false);
        assert_eq!(mem.lines().len(), before.len() + 2);
    }

    #[test]
    fn a_torn_last_line_is_counted_as_a_line() {
        let dir = std::env::temp_dir().join(format!("sextant-rl-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let day = day_of(NOON);
        std::fs::write(dir.join(file_name(day)), "junk\n{\"k\":\"r").unwrap();
        let mut store = FileStore::open(&dir, Arc::new(ManualClock::new(NOON))).unwrap();
        assert_eq!(store.position().unwrap(), (day, 2));
        store.append("next").unwrap();
        assert_eq!(store.position().unwrap(), (day, 3));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
