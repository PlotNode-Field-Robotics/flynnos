//! Typed waits (lane 3A): what a ticket waits for and whether it has come.
//!
//! `release` takes `wake: {on, ref, then, by}`. It is copied to the release's
//! journal record, and the old `WAKE:` line is written into the reason so
//! older readers still work. [`wait_of`] reads a ticket's wait back and checks
//! it against what FlynnOS can see by itself: the ledger and PERISCOPE's saved
//! state. It never calls out to GitHub or a device. What it cannot see is
//! [`WaitState::Unknown`], which is never shown as red.
//! Build a [`WaitCx`] only with [`WaitCx::of`], so fields can be added here
//! without touching its users.

use crate::core::{Core, arg_refused};
use crate::validate::ArgError;
use flynnos_auth::client::is_human_name;
use flynnos_devices::reach::{JobState, Reach};
use flynnos_items::ids::{display, make_id};
use flynnos_items::model::{
    Comment, Event, HIDDEN_KINDS, HistEntry, ItemState, View, id_of_ref, ref_of_id,
};
use flynnos_periscope::{EventKind, Periscope};
use flynnos_platform::HomeZone;
use flynnos_tickets::computed::{lane_of, waits_on_owner};
use flynnos_tron::Principal;
use flynnos_tron::interim::reach::{job_in_view, parse_job};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Flynn,
    Item,
    Ci,
    Review,
    Merge,
    Live,
    Job,
    Returned,
    Time,
    Other,
}

impl On {
    const ALL: [On; 10] = [
        On::Flynn,
        On::Item,
        On::Ci,
        On::Review,
        On::Merge,
        On::Live,
        On::Job,
        On::Returned,
        On::Time,
        On::Other,
    ];

    /// The word the `on` field of a wait holds.
    pub fn as_str(self) -> &'static str {
        match self {
            On::Flynn => "flynn",
            On::Item => "item",
            On::Ci => "ci",
            On::Review => "review",
            On::Merge => "merge",
            On::Live => "live",
            On::Job => "job",
            On::Returned => "returned",
            On::Time => "time",
            On::Other => "other",
        }
    }

    fn parse(s: &str) -> Option<On> {
        On::ALL.into_iter().find(|o| o.as_str() == s)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wake {
    pub on: On,
    /// `ref` in JSON.
    pub reff: String,
    pub then: String,
    pub by: Option<String>,
}

/// The longest `ref` or `then` of a wait, in characters.
const TEXT_MAX: usize = 200;
/// The longest release reason once the disposition tag is in front of it.
const REASON_MAX: usize = 480;

impl Wake {
    /// The JSON shape: `{on, ref, then}`, with `by` when there is one.
    pub fn to_json(&self) -> Value {
        let mut v = json!({"on": self.on.as_str(), "ref": self.reff, "then": self.then});
        if let Some(by) = &self.by {
            v["by"] = json!(by);
        }
        v
    }

    /// A `wake` argument, checked. The error is the pointer under `/wake`
    /// and what is wrong there.
    fn check(v: &Value) -> Result<Wake, (&'static str, String)> {
        let Some(m) = v.as_object() else {
            return Err(("", "wake is an object {on, ref, then, by}".into()));
        };
        if m.keys()
            .any(|k| !["on", "ref", "then", "by"].contains(&k.as_str()))
        {
            return Err(("", "wake takes on, ref, then and by only".into()));
        }
        let words: Vec<&str> = On::ALL.iter().map(|o| o.as_str()).collect();
        let on = m
            .get("on")
            .and_then(Value::as_str)
            .and_then(On::parse)
            .ok_or_else(|| ("/on", format!("wake.on is one of {}", words.join(", "))))?;
        let text = |key: &str| {
            let s = one_line(m.get(key).and_then(Value::as_str).unwrap_or(""));
            (!s.is_empty() && s.chars().count() <= TEXT_MAX).then_some(s)
        };
        let reff = text("ref").ok_or(("/ref", "wake.ref is 1 to 200 characters".to_owned()))?;
        let then = text("then").ok_or(("/then", "wake.then is 1 to 200 characters".to_owned()))?;
        let by = match m.get("by") {
            None => None,
            Some(b) => Some(
                b.as_str()
                    .filter(|d| is_date(d))
                    .ok_or(("/by", "wake.by is a date like 2026-12-08".to_owned()))?
                    .to_owned(),
            ),
        };
        if on == On::Other && by.is_none() {
            return Err((
                "/by",
                "on other needs by, a date to look again, like 2026-12-08".into(),
            ));
        }
        if on == On::Time && !is_date(&reff) {
            return Err(("/ref", "on time, wake.ref is a date like 2026-12-08".into()));
        }
        Ok(Wake { on, reff, then, by })
    }

    /// The old `WAKE:` line that says the same.
    fn line(&self) -> String {
        let (on, reff, then) = (self.on.as_str(), &self.reff, &self.then);
        match (self.on, &self.by) {
            (On::Time, _) => format!("WAKE: after {reff} -> {then}"),
            (On::Other, Some(by)) => format!("WAKE: {reff} (look again {by}) -> {then}"),
            _ => format!("WAKE: {on} {reff} -> {then}"),
        }
    }

    /// An old `WAKE: <condition> -> <next step>` text, as `other`.
    fn from_old(text: &str) -> Option<Wake> {
        let rest = &text[text.find("WAKE:")? + "WAKE:".len()..];
        let rest = rest.lines().next().unwrap_or("");
        let (when, then) = rest.split_once("->").unwrap_or((rest, ""));
        let clip = |s: &str| s.trim().chars().take(TEXT_MAX).collect::<String>();
        Some(Wake {
            on: On::Other,
            reff: clip(when),
            then: clip(then),
            by: None,
        })
    }
}

fn one_line(s: &str) -> String {
    let flat: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.trim().to_owned()
}

/// A real calendar date written `YYYY-MM-DD`.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    let shaped = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    if !shaped {
        return false;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<u32>().unwrap_or(0);
    let (y, m, d) = (n(0..4), n(5..7), n(8..10));
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    (1..=days).contains(&d)
}

/// `Unknown`: the watcher cannot say. Never shown as red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitState {
    Waiting,
    Met,
    Unknown,
}

/// What the watchers need to judge a wait.
pub struct WaitCx<'a> {
    pub now: i64,
    pub periscope_state: Option<&'a Path>,
    pub reach: Option<&'a Reach>,
    /// The home time zone, which says what day it is.
    pub zone: &'a HomeZone,
    /// PERISCOPE's saved state, read once however many waits are judged.
    seen: OnceCell<Option<Periscope>>,
}

impl<'a> WaitCx<'a> {
    pub fn of<S: disc::Store>(core: &'a Core<S>, now: i64) -> Self {
        WaitCx {
            now,
            periscope_state: core.brief_cfg.periscope_state.as_deref(),
            reach: core.reach.as_deref(),
            zone: &core.cfg.time_zone,
            seen: OnceCell::new(),
        }
    }

    /// Reads PERISCOPE's state now, so a caller can do it before it takes the
    /// store lock. It is read once, up to
    /// [`crate::brief::MAX_PERISCOPE_STATE`] bytes.
    pub(crate) fn load(&self) {
        let _ = self.periscope();
    }

    fn periscope(&self) -> Option<&Periscope> {
        self.seen
            .get_or_init(|| {
                let text = crate::brief::read_periscope_state(self.periscope_state?)?;
                let v: Value = serde_json::from_str(&text).ok()?;
                Some(Periscope::from_saved(&v))
            })
            .as_ref()
    }
}

/// What PERISCOPE knows of one pull request.
struct PrSeen {
    merged: bool,
    open: bool,
    /// When the deployed build was seen to hold it.
    live: bool,
    /// Followed until it is live.
    tracked: bool,
}

/// `12`, `#12`, `PR 12`, `name#12`, `gh:owner/name#12`.
fn pr_ref(s: &str) -> Option<(Option<&str>, u64)> {
    let s = s.trim();
    let s = s.strip_prefix("gh:").unwrap_or(s);
    let s = s.strip_prefix("PR ").unwrap_or(s).trim();
    let (repo, n) = s.rsplit_once('#').unwrap_or(("", s));
    Some(((!repo.is_empty()).then_some(repo), n.parse().ok()?))
}

/// The pull request `reff` names. `None`: not a pull request, not seen, or
/// more than one repository has that number.
fn pr_seen(p: &Periscope, reff: &str) -> Option<PrSeen> {
    let (want, n) = pr_ref(reff)?;
    let fits = |repo: &str| {
        want.is_none_or(|w| repo == w || repo.rsplit_once('/').is_some_and(|(_, name)| name == w))
    };
    let mut repos: BTreeSet<&str> = BTreeSet::new();
    let mut seen = PrSeen {
        merged: false,
        open: false,
        live: false,
        tracked: false,
    };
    for (repo, st) in &p.state {
        if fits(repo) && st.open.iter().any(|pr| pr.number == n) {
            repos.insert(repo);
            seen.open = true;
        }
    }
    for e in p.events() {
        if fits(&e.repo) && matches!(&e.kind, EventKind::Merged { pr, .. } if *pr == n) {
            repos.insert(&e.repo);
            seen.merged = true;
        }
    }
    for t in p.tracks() {
        if fits(&t.repo) && t.pr == n {
            repos.insert(&t.repo);
            seen.merged = true;
            seen.tracked = true;
            seen.live |= t.live_ms.is_some();
        }
    }
    (repos.len() == 1).then_some(seen)
}

/// An id as written, `FT-12` or `cp-3`, without asking which kinds exist.
pub(crate) fn item_id(s: &str) -> Option<u64> {
    let (prefix, n) = s.trim().rsplit_once('-')?;
    make_id(&prefix.to_ascii_uppercase(), n.parse().ok()?)
}

/// The open questions that block `ticket`, with when each was linked.
fn open_asks(v: &View, ticket: u64) -> Vec<(u64, i64)> {
    blockers(v, ticket)
        .filter(|(q, _)| v.items.get(q).is_some_and(|i| i.kind == "question"))
        .collect()
}

/// The open items that block `ticket`, with when each was linked.
fn blockers(v: &View, ticket: u64) -> impl Iterator<Item = (u64, i64)> {
    let open = v.open_blockers(ticket);
    v.backlinks(ticket)
        .into_iter()
        .filter(|l| l.ty == "blocks")
        .filter_map(move |l| {
            let from = open
                .iter()
                .find(|i| ref_of_id(**i).as_ref() == Some(&l.from))?;
            Some((*from, l.at))
        })
}

fn met_if(done: bool) -> WaitState {
    if done {
        WaitState::Met
    } else {
        WaitState::Waiting
    }
}

/// How `w`, a wait of `ticket`, stands now.
fn judge(v: &View, cx: &WaitCx<'_>, ticket: u64, w: &Wake) -> WaitState {
    let today = || cx.zone.date(cx.now);
    let item = |s: &str| item_id(s).and_then(|i| v.items.get(&i));
    let over = |i: &ItemState| i.closed.is_some() || i.voided;
    let pr = |s: &str| cx.periscope().and_then(|p| pr_seen(p, s));
    match w.on {
        On::Flynn => match item(&w.reff) {
            Some(q) if q.kind == "question" => met_if(over(q)),
            _ if !open_asks(v, ticket).is_empty() => WaitState::Waiting,
            _ => WaitState::Unknown,
        },
        On::Item => item(&w.reff).map_or(WaitState::Unknown, |i| met_if(over(i))),
        // the saved state names the branch of an unfinished job only, so a
        // branch can be seen running but not seen finished
        On::Ci => {
            if pr(&w.reff).is_some_and(|s| s.merged) {
                return WaitState::Met;
            }
            let running = cx.periscope().is_some_and(|p| {
                p.state
                    .values()
                    .flat_map(|st| &st.jobs)
                    .any(|j| j.branch == w.reff)
            });
            if running {
                WaitState::Waiting
            } else {
                WaitState::Unknown
            }
        }
        // PERISCOPE reads no reviews: only the merge shows one is over
        On::Review | On::Merge => match pr(&w.reff) {
            Some(s) if s.merged => WaitState::Met,
            Some(s) if s.open => WaitState::Waiting,
            _ => WaitState::Unknown,
        },
        On::Live => match pr(&w.reff) {
            Some(s) if s.live => WaitState::Met,
            Some(s) if s.tracked || (s.open && !s.merged) => WaitState::Waiting,
            _ => WaitState::Unknown,
        },
        On::Job => match parse_job(&json!(w.reff)).and_then(|n| job_in_view(v, n)) {
            Some(j) if j.state != JobState::Running.as_str() => WaitState::Met,
            Some(j) if !j.past_limit(cx.now) => WaitState::Waiting,
            _ => WaitState::Unknown,
        },
        On::Returned => match item(&w.reff).filter(|i| i.kind == "handoff") {
            Some(h) => met_if(
                h.voided
                    || matches!(
                        h.fields.get("state").and_then(Value::as_str),
                        Some("returned" | "closed" | "expired")
                    ),
            ),
            None => WaitState::Unknown,
        },
        On::Time => met_if(today() >= w.reff),
        On::Other => match &w.by {
            Some(by) => met_if(today() >= *by),
            None => WaitState::Unknown,
        },
    }
}

/// The last write of the ticket's `status` or `waiting_on` after it was made.
fn restated(it: &ItemState) -> u64 {
    let says = |f: &str| f == "status" || f == "waiting_on";
    let wrote = |h: &&HistEntry| match &h.ev {
        Event::Patched { set, unset, .. } | Event::KindChanged { set, unset, .. } => {
            set.keys().any(|k| says(k)) || unset.iter().any(|k| says(k))
        }
        Event::Reopened { .. } => true,
        _ => false,
    };
    it.history
        .iter()
        .filter(wrote)
        .map(|h| h.seq)
        .max()
        .unwrap_or(0)
}

/// The last open question put in front of `ticket`, as its link's seq.
fn asked_at(v: &View, ticket: u64) -> u64 {
    let open = open_asks(v, ticket);
    v.backlinks(ticket)
        .into_iter()
        .filter(|l| l.ty == "blocks")
        .filter(|l| {
            open.iter()
                .any(|(q, _)| ref_of_id(*q).as_ref() == Some(&l.from))
        })
        .map(|l| l.seq)
        .max()
        .unwrap_or(0)
}

/// Has Flynn answered about `ticket` since `seq`: a comment of his, or one
/// that keeps his words, or a question in front of it that is over.
fn answered(v: &View, ticket: u64, seq: u64) -> bool {
    let kept = |c: &Comment| {
        let Some(list) = v
            .journal
            .get(&c.meta.rc)
            .and_then(|j| match j.blob.get("said") {
                Some(Value::Array(a)) => Some(a),
                _ => None,
            })
        else {
            return false;
        };
        // an entry names its comment by place in its batch
        let first = v
            .comments
            .values()
            .flatten()
            .filter(|x| x.meta.rc == c.meta.rc)
            .map(|x| x.no)
            .min()
            .unwrap_or(c.no);
        list.iter().any(|e| e["at"].as_u64() == Some(c.no - first))
    };
    let said = v.comments.get(&ticket).is_some_and(|l| {
        l.iter()
            .any(|c| c.seq > seq && (is_human_name(&c.meta.agent) || kept(c)))
    });
    said || v
        .backlinks(ticket)
        .into_iter()
        .filter(|l| l.ty == "blocks")
        .filter_map(|l| v.items.get(&id_of_ref(&l.from)?))
        .any(|q| {
            q.kind == "question"
                && (q.closed.is_some() || q.voided)
                && q.history.iter().any(|h| h.seq > seq)
        })
}

/// A wait, since when (ms) and the ledger position that stated it.
struct Stated {
    wake: Wake,
    since: i64,
    seq: u64,
}

/// The wait the ledger records for `ticket`. The newest statement wins,
/// however it was written.
/// `asks_replace`: does a question put in front of it later, still open, take
/// the place of what was stated?
fn recorded(v: &View, ticket: u64, it: &ItemState, asks_replace: bool) -> Option<Stated> {
    let claim = v.item_claim.get(&ticket).and_then(|n| v.claims.get(n));
    // the release of the newest claim: a later claim ends an older wait
    let released = claim
        .filter(|c| c.released)
        .and_then(|c| c.ended.as_ref())
        .and_then(|end| {
            let typed = v
                .journal
                .get(&end.meta.rc)
                .and_then(|j| j.blob.get("wake"))
                .and_then(|w| Wake::check(&w).ok());
            let old = || end.reason.as_deref().and_then(Wake::from_old);
            Some(Stated {
                wake: typed.or_else(old)?,
                since: end.meta.t,
                seq: end.seq,
            })
        });
    // a `WAKE:` in the last comment, unless the work was taken up after it
    let noted = v
        .comments
        .get(&ticket)
        .and_then(|l| l.iter().max_by_key(|c| c.seq))
        .filter(|c| claim.is_none_or(|k| k.acquired_ms <= c.meta.t))
        .and_then(|c| {
            Some(Stated {
                wake: Wake::from_old(&c.body)?,
                since: c.meta.t,
                seq: c.seq,
            })
        });
    let newest = released.into_iter().chain(noted).max_by_key(|s| s.seq);
    // a later write of what it waits on, or a later question, replaces it
    let asked = if asks_replace { asked_at(v, ticket) } else { 0 };
    let later = restated(it).max(asked);
    if let Some(s) = newest.filter(|s| s.seq > later) {
        return Some(s);
    }
    // what the ticket itself says it waits on
    let derived = |on: On, reff: String| Wake {
        on,
        reff,
        then: String::new(),
        by: None,
    };
    let name = |i: u64| {
        v.items
            .get(&i)
            .filter(|x| !HIDDEN_KINDS.contains(&x.kind.as_str()))
            .map(|_| display(i))
    };
    let stated = |wake: Wake, since: i64, seq: u64| Some(Stated { wake, since, seq });
    if let Some((q, at)) = open_asks(v, ticket).first() {
        // still open, so no earlier answer ends it
        return stated(derived(On::Flynn, name(*q)?), *at, asked_at(v, ticket));
    }
    let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
    let waiting_on = text("waiting_on").filter(|_| text("status") == Some("waiting"));
    let since = it
        .history
        .iter()
        .rev()
        .find(|h| match &h.ev {
            Event::Created { fields, .. } => fields.contains_key("waiting_on"),
            Event::Patched { set, .. } | Event::KindChanged { set, .. } => {
                set.contains_key("waiting_on")
            }
            _ => false,
        })
        .map_or(it.updated.t, |h| h.meta.t);
    // the tickets' own meaning of needs-Flynn, whatever the status; a parked
    // idea only says what would bring it back (FT-2022)
    let owner = waits_on_owner(it) && !(it.kind == "idea" && text("status") == Some("parked"));
    if owner {
        return stated(derived(On::Flynn, String::new()), since, restated(it));
    }
    if let Some((b, at)) = blockers(v, ticket).next()
        && let Some(n) = name(b)
    {
        return stated(derived(On::Item, n), at, 0);
    }
    let w = waiting_on?;
    let other = derived(On::Other, w.chars().take(TEXT_MAX).collect());
    stated(other, since, 0)
}

/// Is `item` released with a typed wait on Flynn that still stands? Not when
/// a question it waits on is listed for itself, or he put that one off; a
/// question nobody asked leaves the item to be listed.
pub(crate) fn typed_on_flynn(v: &View, item: u64) -> bool {
    let Some(it) = v
        .items
        .get(&item)
        .filter(|i| i.closed.is_none() && !i.voided)
    else {
        return false;
    };
    if v.released_for_flynn(item).is_none() {
        return false;
    }
    // a question put in front of it later does not end the wait it was released with
    let Some(Stated { wake, seq, .. }) = recorded(v, item, it, false) else {
        return false;
    };
    let question = |i: u64| v.items.get(&i).filter(|q| q.kind == "question");
    let his = |q: &ItemState| lane_of(v, q) == Some("needs_flynn");
    let named = item_id(&wake.reff).and_then(question);
    // only a typed wait has a `then`
    wake.on == On::Flynn
        && !wake.then.is_empty()
        && !named.is_some_and(|q| q.closed.is_some() || q.voided || his(q))
        && !open_asks(v, item)
            .iter()
            .any(|(q, _)| question(*q).is_some_and(his))
        && !answered(v, item, seq)
}

/// Does `item` wait on Flynn only through an open question that is on no
/// list itself, because nobody asked it? Now says such a ticket waits on him.
pub(crate) fn unasked_on_flynn(v: &View, item: u64) -> bool {
    let Some(it) = v
        .items
        .get(&item)
        .filter(|i| i.closed.is_none() && !i.voided)
    else {
        return false;
    };
    let open = open_asks(v, item);
    let listed = |q: &u64| v.items.get(q).and_then(|q| lane_of(v, q)) == Some("needs_flynn");
    if open.is_empty() || open.iter().any(|(q, _)| listed(q)) {
        return false;
    }
    // a wait stated since (a release, a `WAKE:`) says otherwise
    recorded(v, item, it, true).is_some_and(|s| {
        s.wake.on == On::Flynn
            && s.wake.then.is_empty()
            && item_id(&s.wake.reff).is_some_and(|r| open.iter().any(|(q, _)| *q == r))
    })
}

/// What the last release asked him to do, while that ask still stands: not
/// once he has answered, or the ticket's wait was written again.
pub fn standing_ask(v: &View, item: u64) -> Option<String> {
    v.released_for_flynn(item)?;
    let it = v.items.get(&item)?;
    let Stated { wake, seq, .. } = recorded(v, item, it, false)?;
    (wake.on == On::Flynn && !wake.then.is_empty() && !answered(v, item, seq)).then_some(wake.then)
}

/// The ticket's wait, its state and since when (ms). `None`: no wait.
///
/// The newer of the typed or `WAKE:` wait of its last release and a `WAKE:`
/// in its last comment, unless `status` or `waiting_on` was written or a
/// question asked since. Else an open question blocking it, `waiting_on`
/// naming Flynn, an open blocker, any other `waiting_on` of a waiting ticket.
/// A wait on Flynn is met once he has answered.
/// A closed ticket waits for nothing.
pub fn wait_of(v: &View, cx: &WaitCx<'_>, ticket: u64) -> Option<(Wake, WaitState, i64)> {
    let it = v
        .items
        .get(&ticket)
        .filter(|i| i.closed.is_none() && !i.voided)?;
    let Stated { wake, since, seq } = recorded(v, ticket, it, true)?;
    let state = match (wake.on, wake.reff.is_empty()) {
        // his answer ends a wait on him, whichever way it was written
        (On::Flynn, _) if open_asks(v, ticket).is_empty() && answered(v, ticket, seq) => {
            WaitState::Met
        }
        // `waiting_on` says Flynn and names no question: nothing to check
        (On::Flynn, true) => WaitState::Waiting,
        _ => judge(v, cx, ticket, &wake),
    };
    Some((wake, state, since))
}

/// `release` before anything is read from `args`: check `wake`, write the old
/// `WAKE:` line into the reason and put the wait on the release's record. A
/// call without `wake` is left as it was.
pub(crate) fn dress<S: disc::Store>(
    core: &Core<S>,
    args: &mut Value,
    who: Principal,
) -> Result<Principal, Box<CallToolResult>>
where
    S::Error: std::fmt::Debug,
{
    let Some(sent) = args.get("wake") else {
        return Ok(who);
    };
    let wake = Wake::check(sent).map_err(|(at, message)| {
        Box::new(arg_refused(
            core.def("release"),
            &[ArgError {
                argument: format!("/wake{at}"),
                code: "invalid_argument",
                message,
            }],
        ))
    })?;
    let reason = args["reason"].as_str().map(str::trim).unwrap_or("");
    if !reason.contains("WAKE:") {
        let line = wake.line();
        let room = REASON_MAX.saturating_sub(reason.chars().count() + 1);
        // the whole wait is on the record, so the line may be cut to fit; with
        // no room at all the length refusal of `release` answers
        let line: String = if room >= 20 {
            line.chars().take(room).collect()
        } else {
            line
        };
        args["reason"] = json!(if reason.is_empty() {
            line
        } else {
            format!("{reason} {line}")
        });
    }
    Ok(who.with_asked("wake", wake.to_json()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{DeviceActionRec, DeviceActionState, Meta};

    fn action(v: &mut View, no: u64, phase: &str, intent: Option<u64>, code: Option<&str>) {
        let rec = DeviceActionRec {
            phase: phase.into(),
            device: "DV-1".into(),
            action: "shell.run".into(),
            version: 1,
            risk: "SH".into(),
            plan: "pl-1".into(),
            args: Some(json!({"limit_s": 60})),
            args_hash: String::new(),
            why: "test".into(),
            hold: String::new(),
            fence: 1,
            intent,
            ok: intent.map(|_| true),
            code: code.map(str::to_owned),
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        let meta = Meta {
            rc: no,
            t: 1_000,
            agent: "a".into(),
            session: "s".into(),
            wv: 0,
        };
        v.device_actions
            .insert(no, DeviceActionState::new(no, no, meta, &rec));
    }

    #[test]
    fn a_job_is_waiting_until_its_outcome_and_unknown_when_not_recorded() {
        let zone = HomeZone::default();
        let cx = WaitCx {
            now: 2_000,
            periscope_state: None,
            reach: None,
            zone: &zone,
            seen: OnceCell::new(),
        };
        let wake = |reff: &str| Wake {
            on: On::Job,
            reff: reff.into(),
            then: "read it".into(),
            by: None,
        };
        let mut v = View::default();
        action(&mut v, 1, "intent", None, None);
        assert_eq!(judge(&v, &cx, 0, &wake("J-1")), WaitState::Waiting);
        action(&mut v, 2, "outcome", Some(1), Some("done"));
        assert_eq!(judge(&v, &cx, 0, &wake("J-1")), WaitState::Met);
        assert_eq!(judge(&v, &cx, 0, &wake("J-9")), WaitState::Unknown);
    }

    #[test]
    fn dates_are_real_ones() {
        assert!(is_date("2028-02-29") && is_date("2026-12-31"));
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-1-01",
            "tomorrow",
            "2026-12-08T10:00",
        ] {
            assert!(!is_date(bad), "{bad}");
        }
    }
}
