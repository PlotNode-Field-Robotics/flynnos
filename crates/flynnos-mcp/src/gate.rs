//! The freshness gate, the drift footer and the orientation card, wired into
//! the tool core (Stage 2 WP-G). The decisions themselves are pure functions
//! in `flynnos_sextant::{gate, footer, card}`; this module gathers their
//! facts, acts on the outcome and renders the results.
//!
//! - Gate: `plan`, `apply`, `comment` and `claim` are gated. Not gated: reads,
//!   `release`, `upload`, and an `apply` whose ops are only `mark_seen` or
//!   read-only device ops (they change no item, so they cannot act on a stale
//!   picture; `sessions::gated` is the one place that says so). Exempt:
//!   humans, read-only connections and `exempt_agents`.
//!   Mode `off` decides nothing, `warn` (the default) lets the write through
//!   and shows `gate:warn(..)` in the footer, `enforce` refuses with
//!   `orient_required` and attaches a briefing that counts as the caller's
//!   orient.
//! - Footer: one short text block appended last to every result.
//! - A session bound to a work order is judged inside its scope: drift and
//!   changed reads count only what the scope holds, and its footer also says
//!   `restarted HH:MM` (once), `rules:changed` and `wake:<ticket>`. A session
//!   with no order is told exactly what it was before.
//! - Card: `get @card` and `resources/read flynn://orientation/card`.

use crate::core::{BEFORE_FIRST, Core, Ident, first_unseen, id_str};
use crate::result;
use crate::scope::{Scope, scope_of};
use crate::sessions::gated;
use crate::wait::{WaitCx, WaitState, wait_of};
use flynnos_items::plan::parse_id;
use flynnos_sextant::card::{Card, CardInput, CardSafe};
use flynnos_sextant::footer::{FooterIn, News, Safe, footer_with, safe_from};
use flynnos_sextant::gate::{GateMode, GateOutcome, GateView, Targets, Verdict, decide, is_exempt};
use flynnos_sextant::retract::{classify, compute};
use flynnos_sextant::rules::{WaitingRule, rules_v};
use flynnos_sextant::{Principal, RClass, Resolved, Retraction, Session, Sextant};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};

/// Budget of the briefing a refusal carries, in approximate tokens.
pub const REFUSAL_BRIEF_BUDGET: usize = 3000;

/// The resource that serves the card.
pub const CARD_URI: &str = "flynn://orientation/card";

/// What one call learned that the footer (and the refusal) need.
#[derive(Debug, Default)]
pub(crate) struct CallNote {
    /// The `session` argument as sent (any value, good or not).
    pub handle: Option<String>,
    /// The handle, when it resolved to one of the caller's sessions.
    pub session: Option<String>,
    /// The gate's outcome for this call: only `Warn` and `Refuse` are kept.
    pub gate: Option<GateOutcome>,
    /// A takeover warning for this call, shown by the footer.
    pub warning: Option<String>,
    /// The draft this call's `fix_draft` came from (FT-1643), and the ops
    /// it expanded to, for the activity feed.
    pub draft: Option<String>,
    pub expanded: Option<(Vec<lightcycle::PlannedOp>, u32)>,
}

/// One sextant this process has served: when it was first seen, and which of
/// its sessions have been told of that start.
struct Start {
    sx: Weak<Sextant>,
    at: i64,
    told: BTreeSet<String>,
}

/// Memory only: a restart empties it, which is how a restart is noticed.
static STARTS: Mutex<Vec<Start>> = Mutex::new(Vec::new());

/// Runs `f` on `sx`'s start record, made with time `now` on first sight.
fn with_start<T>(sx: &Arc<Sextant>, now: i64, f: impl FnOnce(&mut Start) -> T) -> T {
    let mut all = STARTS.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|s| s.sx.strong_count() > 0);
    let key = Arc::downgrade(sx);
    let i = match all.iter().position(|s| s.sx.ptr_eq(&key)) {
        Some(i) => i,
        None => {
            all.push(Start {
                sx: key,
                at: now,
                told: BTreeSet::new(),
            });
            all.len() - 1
        }
    };
    f(&mut all[i])
}

/// What a gated call touches, before it is resolved to ids.
enum Touch {
    Ids(Vec<u64>),
    AnySafety,
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The caller as the gate sees it, or `None` when the call is not gated
    /// at all (gate off, no sextant, exempt principal, no identity).
    fn gate_principal(&self, who: &Ident) -> Option<Principal> {
        self.sextant.as_ref()?;
        if self.brief_cfg.gate == GateMode::Off {
            return None;
        }
        let p = self.principal_of(who)?;
        (!is_exempt(&p, &self.brief_cfg.exempt_agents)).then_some(p)
    }

    /// Every item id a write's arguments name (`id`, `ids`, `parent`, the
    /// keys of `targets`, both ends of a `link` op), for `comment`, `claim` and inline `apply`.
    fn named_ids(&self, v: &Value, out: &mut Vec<u64>) {
        let schema = self.store.schema();
        let mut one = |s: &str| {
            if let Ok(n) = parse_id(&**schema, s) {
                out.push(n);
            }
        };
        match v {
            Value::Object(m) => {
                let mut nested: Vec<&Value> = Vec::new();
                for (k, x) in m {
                    match (k.as_str(), x) {
                        ("id" | "parent", Value::String(s)) => one(s),
                        ("ids", Value::Array(a)) => {
                            a.iter().filter_map(Value::as_str).for_each(&mut one)
                        }
                        ("targets", Value::Object(t)) => t.keys().for_each(|s| one(s)),
                        // add_asset's links name their other end without an op
                        ("links", Value::Array(a))
                            if m.get("op").and_then(Value::as_str) == Some("add_asset") =>
                        {
                            a.iter()
                                .flat_map(|l| [&l["from"], &l["to"]])
                                .filter_map(Value::as_str)
                                .for_each(&mut one)
                        }
                        ("from" | "to", Value::String(s))
                            if m.get("op").and_then(Value::as_str) == Some("link") =>
                        {
                            one(s)
                        }
                        _ => {}
                    }
                    nested.push(x);
                }
                for x in nested {
                    if matches!(x, Value::Object(_) | Value::Array(_)) {
                        self.named_ids(x, out);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.named_ids(x, out)),
            _ => {}
        }
    }

    /// Notes the time of this process's first call on this sextant. Asked
    /// before any handler can mint a session, so a session older than that
    /// time is one that lived through a restart.
    fn note_start(&self) {
        if let Some(sx) = self.sextant.as_ref() {
            let now = self.store.read(|_, now| now);
            with_start(sx, now, |_| ());
        }
    }

    /// The local `HH:MM` of the restart `s` lived through, the first time it
    /// is asked for; `None` after that and for a session minted since.
    fn take_restart(&self, sx: &Arc<Sextant>, s: &Session) -> Option<String> {
        let now = self.store.read(|_, now| now);
        let at = with_start(sx, now, |start| {
            (s.created_ms < start.at && start.told.insert(s.id.clone())).then_some(start.at)
        })?;
        self.cfg.time_zone.format(at).get(11..16).map(str::to_owned)
    }

    /// The scope of a session bound to a work order; `None` for any other.
    fn bound_scope(&self, sx: &Sextant, s: &Session) -> Option<Scope> {
        s.work?;
        let shown = sx.shown(&s.id);
        Some(self.store.read(|v, now| scope_of(v, now, s, &shown)))
    }

    /// Have the rules this session is served changed since it was served
    /// them? False until a brief has recorded which it got.
    fn rules_changed(&self, agent: &str, s: &Session) -> bool {
        let Some(served) = s.rules_v.as_deref() else {
            return false;
        };
        let rules = self
            .store
            .read(|v, _| self.rules_for(v, Some(agent), s.focus.as_deref()));
        rules_v(&rules) != served
    }

    /// The scope's ticket, when what it waits for has come.
    fn met_wait(&self, scope: &Scope) -> Option<String> {
        let ticket = scope.ticket?;
        self.store.read(|v, now| {
            let (_, state, _) = wait_of(v, &WaitCx::of(self, now), ticket)?;
            (state == WaitState::Met).then(|| id_str(self, v, ticket))
        })
    }

    /// Events by other sessions after the session's cursor. When the marker
    /// distance is already within the limit it is returned as is (an upper
    /// bound that cannot trip the limit), so the history scan runs only for
    /// a session that is far behind.
    fn events_by_others(&self, sid: &str, cursor: Option<u64>) -> u64 {
        self.others_since(sid, cursor, self.brief_cfg.stale_after_events)
    }

    /// The items in the session's read log that another session changed or
    /// commented on after it read them and after its cursor, newest change
    /// first (FT-1649). A new read of a changed version drops the item. With
    /// it: whether a brief has something to set out, that is, another session
    /// wrote on a rule, a decision or the like (read or not), or a change
    /// retracts what was read.
    ///
    /// With a `scope` (a bound session) only items it holds are looked at.
    fn read_changed(
        &self,
        sx: &Sextant,
        sid: &str,
        cursor: Option<u64>,
        scope: Option<&Scope>,
    ) -> (Vec<String>, bool) {
        let Some(c) = cursor else {
            return (Vec::new(), false);
        };
        let lo = first_unseen(c);
        let shown = sx.shown(sid);
        let schema = self.store.schema();
        let inside = |id: u64| scope.is_none_or(|s| s.holds(id));
        let (mut found, due): (Vec<(u64, u64)>, bool) = self.store.read(|v, _| {
            let theirs = |seq: u64, by: &str| seq >= lo && by != sid;
            let due = !compute(sid, &shown, v).retractions.is_empty()
                || v.items
                    .values()
                    .filter(|it| inside(it.id) && classify(it) != RClass::Informational)
                    .any(|it| {
                        let notes = v.comments.get(&it.id).into_iter().flatten();
                        it.history.iter().any(|h| theirs(h.seq, &h.meta.session))
                            || notes.into_iter().any(|n| theirs(n.seq, &n.meta.session))
                    });
            let found = shown
                .iter()
                .filter(|(id, _)| inside(**id))
                .filter_map(|(id, read)| {
                    let it = v.items.get(id).filter(|it| !schema.quiet(&it.kind))?;
                    let new = |seq: u64, by: &str| seq >= lo && seq > read.m && by != sid;
                    let hist = it.history.iter().filter(|h| new(h.seq, &h.meta.session));
                    let notes = v.comments.get(id).into_iter().flatten();
                    let notes = notes.filter(|n| new(n.seq, &n.meta.session));
                    let last = hist.map(|h| h.seq).chain(notes.map(|n| n.seq)).max()?;
                    Some((last, *id))
                })
                .collect();
            (found, due)
        });
        found.sort_unstable_by(|a, b| b.cmp(a));
        let ids = self.store.read(|v, _| {
            let name = |(_, id): (u64, u64)| id_str(self, v, id);
            found.into_iter().map(name).collect()
        });
        (ids, due)
    }

    /// Events by others since `cursor`; exact above `limit`, else the cheap
    /// upper bound `head - cursor` (which cannot exceed `limit`). The gate
    /// uses `stale_after_events` as the limit, the footer `drift_quiet - 1`,
    /// so both share one count and one basis.
    fn others_since(&self, sid: &str, cursor: Option<u64>, limit: u64) -> u64 {
        // `None`: a session that has not briefed, nothing to measure. A
        // session whose brief was on an empty ledger is `BEFORE_FIRST`: every
        // seq counts.
        let Some(c) = cursor else { return 0 };
        let lo = first_unseen(c);
        self.store.read(|v, _| {
            let dist = if v.any_entry {
                (v.last_seq + 1).saturating_sub(lo)
            } else {
                0
            };
            if dist <= limit {
                return dist;
            }
            let hist = v
                .items
                .values()
                .flat_map(|it| it.history.iter())
                .filter(|h| h.seq >= lo && h.meta.session != sid)
                // links made from an item's text are derived: a status
                // update counts once, not once a mention (FT-2023)
                .filter(|h| {
                    use flynnos_items::model::Event::{LinkAdded, LinkRemoved};
                    let (LinkAdded { link } | LinkRemoved { link }) = &h.ev else {
                        return true;
                    };
                    !link
                        .meta
                        .as_ref()
                        .is_some_and(flynnos_links::index::is_text_link_meta)
                })
                .count();
            let notes = v
                .comments
                .values()
                .flatten()
                .filter(|n| n.seq >= lo && n.meta.session != sid)
                .count();
            (hist + notes) as u64
        })
    }

    /// Decide one gated write and act on it. `None`: the call goes on (the
    /// outcome, if it is a warning, is kept on `note` for the footer).
    /// `Some`: the `orient_required` refusal to return instead.
    fn gate_check(
        &self,
        name: &str,
        who: &Ident,
        note: &mut CallNote,
        touch: Touch,
    ) -> Option<CallToolResult> {
        let p = self.gate_principal(who)?;
        let sx = self.sextant.as_ref()?;
        let cfg = &self.brief_cfg;
        let resolved = sx.resolve(&p.agent, note.handle.as_deref());
        let (events, open) = match &resolved {
            Resolved::Ok(s) => (
                match self.bound_scope(sx, s) {
                    Some(scope) => self
                        .store
                        .read(|v, _| scope.changes_by_others(v, &s.id, effective_cursor(s))),
                    None => self.events_by_others(&s.id, effective_cursor(s)),
                },
                sx.open_retractions(&s.id),
            ),
            _ => (0, Vec::new()),
        };
        let now = self.store.read(|_, now| now);
        let view = GateView {
            stale_after_min: cfg.stale_after_min,
            stale_after_events: cfg.stale_after_events,
            events_by_others_since_cursor: events,
            retractions: &open,
        };
        let ids;
        let targets = match &touch {
            Touch::Ids(v) => {
                ids = v.as_slice();
                Targets::Items(ids)
            }
            Touch::AnySafety => Targets::AnySafety,
        };
        let out = decide(cfg.gate, &resolved, targets, now, &view);
        if out.verdict == Verdict::Allow {
            return None;
        }
        let reasons = out.reason_names();
        // a missing or unknown handle already logged its own line when the
        // call was opened (`sessions::open_call`)
        let own_line = out
            .reasons
            .iter()
            .any(|r| !matches!(r.as_str(), "no_session" | "unknown_session"));
        let joined = reasons.join(",");
        let mut refusal = None;
        match out.verdict {
            Verdict::Warn => {
                sx.note_gate(&p.agent, name, flynnos_sextant::GateVerdict::Warned);
                if own_line {
                    self.gate_log("gate warned", &p.agent, name, &joined);
                }
            }
            _ => {
                sx.note_gate(&p.agent, name, flynnos_sextant::GateVerdict::Refused);
                self.gate_log("gate refused", &p.agent, name, &joined);
                // the briefing mints or refreshes the session and counts as
                // the orient, so one retry with its handle passes
                let (briefing, text) =
                    self.briefing(who, note.handle.as_deref(), REFUSAL_BRIEF_BUDGET);
                let session = briefing.get("session").and_then(Value::as_str);
                refusal = Some(result::orient_required(
                    name,
                    &reasons,
                    session,
                    &out.ack_needed,
                    briefing.clone(),
                    &text,
                ));
            }
        }
        note.gate = Some(out);
        refusal
    }

    fn gate_log(&self, msg: &str, agent: &str, tool: &str, reasons: &str) {
        self.logs.log(
            "sextant",
            iotower::Level::Warn,
            msg,
            &[("agent", agent), ("tool", tool), ("reasons", reasons)],
        );
    }

    /// The gate for every gated tool except `plan` (which gates after its
    /// planner has run, see [`Core::gate_after_plan`]).
    pub(crate) fn gate_pre(
        &self,
        name: &str,
        args: &Value,
        who: &Ident,
        note: &mut CallNote,
    ) -> Option<CallToolResult> {
        note.warning = crate::takeover::warning(self, name, args, note);
        self.note_start();
        if name == "plan" || !gated::<S>(name, args) || self.gate_principal(who).is_none() {
            return None;
        }
        let touch = match (name, args.get("plan_id").and_then(Value::as_str)) {
            ("apply", Some(pid)) => match self.sextant.as_ref()?.plan_targets(pid) {
                Some((_, ids)) => Touch::Ids(ids),
                // a plan this process does not remember (restart)
                None => Touch::AnySafety,
            },
            _ => {
                let mut ids = Vec::new();
                self.named_ids(args, &mut ids);
                ids.sort_unstable();
                ids.dedup();
                Touch::Ids(ids)
            }
        };
        self.gate_check(name, who, note, touch)
    }

    /// The gate for `plan`, run on the planner's answer `r`: the targets are
    /// the items the plan read plus the existing items its effects write. On
    /// a refusal the plan id is not returned. A good plan is remembered
    /// against the session so `apply {plan_id}` gates on the same targets.
    pub(crate) fn gate_after_plan(
        &self,
        who: &Ident,
        note: &mut CallNote,
        r: CallToolResult,
        targets: Vec<u64>,
    ) -> CallToolResult {
        if r.is_error == Some(true) {
            return r;
        }
        if let Some(refusal) = self.gate_check("plan", who, note, Touch::Ids(targets.clone())) {
            return refusal;
        }
        let pid = r
            .structured_content
            .as_ref()
            .and_then(|v| v.get("plan_id"))
            .and_then(Value::as_str);
        if let (Some(sx), Some(sid), Some(pid)) =
            (self.sextant.as_ref(), note.session.as_deref(), pid)
        {
            let now = self.store.read(|_, now| now);
            sx.remember_plan(pid, sid, targets, now + crate::core::PLAN_TTL_MS);
        }
        r
    }

    // ---------------------------------------------------------------- footer

    /// FT-1879: the rules that are not in force and should be: the `why`
    /// codes, one plain line naming them (never their text), and whether it
    /// is a fault (`safe` is `no`) and not only a wait for the owner's yes.
    pub(crate) fn rule_gaps(&self) -> (Vec<&'static str>, Option<String>, bool) {
        // worked out once per ledger head: every footer asks
        let gaps = self.store.read(|v, _| {
            let head = v.any_entry.then_some(v.last_seq);
            let cfg = &self.brief_cfg;
            let mut seen = cfg.gaps_seen.lock().unwrap_or_else(|e| e.into_inner());
            match &*seen {
                Some((at, gaps)) if *at == head => gaps.clone(),
                _ => {
                    let gaps = cfg.rules.gaps(v);
                    *seen = Some((head, gaps.clone()));
                    gaps
                }
            }
        });
        let (mut why, mut lines) = (Vec::new(), Vec::new());
        if !gaps.altered.is_empty() {
            why.push("rule_altered");
            let (was, them, are) = match gaps.altered.len() {
                1 => ("was", "it", "it is"),
                _ => ("were", "them", "they are"),
            };
            lines.push(format!(
                "{} {was} changed after Flynn confirmed {them}; {are} not in force here.",
                gaps.altered.join(", ")
            ));
        }
        if gaps.no_safety {
            why.push("no_safety_rules");
            lines.push("No safety rule is in force.".to_owned());
        }
        if !lines.is_empty() {
            lines.push("Ask Flynn.".to_owned());
        }
        let fault = !why.is_empty() || gaps.waiting.iter().any(|w| w.safety);
        if !gaps.waiting.is_empty() {
            why.push("rule_waiting");
            lines.push(waiting_line(&gaps.waiting));
        }
        let line = (!lines.is_empty()).then(|| lines.join(" "));
        (why, line, fault)
    }

    /// The one `health.safe` rule, used by the brief health block, the card
    /// (in `brief`, in `get @card` and the resource) and the footer.
    ///
    /// Durable inputs, the same for every caller of the same state: the
    /// session's open ack-required retractions, a degraded sextant store, an
    /// unsigned card (no key), an unknown principal, and rules missing from
    /// force (`no`, except a `must` or `should` rule that only waits for the
    /// owner's yes; it only tells, the write gate does not read it). A remote grant's
    /// agent (`remote-<client>`) is named by its grant, so the remote door
    /// makes it known. `transient` is for causes that exist only inside one
    /// `brief` call (`wake_outdated`, `session_replaced`); only `brief`
    /// passes it. Returns the answer and the `why` codes for the durable
    /// causes (closed list of spec section 3).
    pub(crate) fn safe_state(
        &self,
        who: &Ident,
        ack_open: &[Retraction],
        transient: bool,
    ) -> (Safe, std::collections::BTreeSet<&'static str>) {
        let cfg = &self.brief_cfg;
        let agent = who.actor.as_ref().map(|a| a.agent.as_str());
        let from_grant = who.door == flynnos_sextant::Door::Remote
            && agent.is_some_and(|a| a.starts_with("remote-"));
        let known = from_grant
            || cfg.principals.is_empty()
            || agent.is_some_and(|a| cfg.principals.iter().any(|p| p == a));
        let degraded = self.sextant.as_ref().is_some_and(|s| s.degraded());
        let mut why = std::collections::BTreeSet::new();
        if !known {
            why.insert("unknown_principal");
        }
        if degraded {
            why.insert("store_degraded");
        }
        if ack_open
            .iter()
            .any(|r| r.class == flynnos_sextant::RClass::Safety)
        {
            why.insert("ack_safety");
        }
        if ack_open
            .iter()
            .any(|r| r.class == flynnos_sextant::RClass::Behavioural)
        {
            why.insert("ack_behavioural");
        }
        if cfg.card_key.is_none() {
            why.insert("card_unsigned");
        }
        let other = transient || !known || cfg.card_key.is_none();
        let (missing, _, fault) = self.rule_gaps();
        let safe = if fault {
            Safe::No
        } else {
            safe_from(ack_open, degraded, other)
        };
        why.extend(missing);
        (safe, why)
    }

    /// Append the drift footer as the last content block (spec section 9).
    /// When it says something to act on, `structured_content` gets it as
    /// `_footer` too (FT-977). A core without a sextant has no
    /// session or drift to report and adds nothing.
    pub(crate) fn append_footer(
        &self,
        name: &str,
        who: &Ident,
        note: &CallNote,
        r: &mut CallToolResult,
    ) {
        let Some(sx) = self.sextant.as_ref() else {
            return;
        };
        // a call refused before the gate still counts as the first one
        self.note_start();
        let agent = who.actor.as_ref().map(|a| a.agent.as_str());
        let sc = r.structured_content.as_ref();
        // handles a result itself carries: a brief's own session, and the
        // session a refusal's briefing minted
        let top = (name == "brief")
            .then(|| sc.and_then(|v| v.get("session")).and_then(Value::as_str))
            .flatten();
        let refused = sc
            .and_then(|v| v.pointer("/error/session"))
            .and_then(Value::as_str)
            .filter(|_| {
                sc.and_then(|v| v.pointer("/error/code"))
                    .and_then(Value::as_str)
                    == Some("orient_required")
            });
        let session = agent.and_then(|a| {
            [
                note.session.as_deref(),
                top,
                refused,
                note.handle.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find_map(|h| match sx.resolve(a, Some(h)) {
                Resolved::Ok(s) => Some(s),
                _ => None,
            })
        });
        let head = self.store.read(|v, _| v.last_seq);
        let open = session
            .as_ref()
            .map(|s| sx.open_retractions(&s.id))
            .unwrap_or_default();
        let ack_open: Vec<Retraction> = open
            .iter()
            .filter(|x| x.class.ack_required())
            .cloned()
            .collect();
        // a brief call's footer repeats the answer the brief itself gave
        // (it may include one-call causes); every other call uses the
        // durable state, which is what `get @card` shows too
        let footer_safe = (name == "brief")
            .then(|| {
                sc.and_then(|v| v.pointer("/health/safe"))
                    .and_then(Value::as_str)
            })
            .flatten()
            .and_then(|s| match s {
                "yes" => Some(Safe::Yes),
                "partial" => Some(Safe::Partial),
                "no" => Some(Safe::No),
                _ => None,
            })
            .unwrap_or_else(|| self.safe_state(who, &ack_open, false).0);
        let scope = session.as_ref().and_then(|s| self.bound_scope(sx, s));
        let drift = session.as_ref().map_or(0, |s| match &scope {
            Some(scope) => self
                .store
                .read(|v, _| scope.changes_by_others(v, &s.id, effective_cursor(s))),
            None => self.others_since(
                &s.id,
                effective_cursor(s),
                self.brief_cfg.drift_quiet.saturating_sub(1),
            ),
        });
        let session_capable = self
            .principal_of(who)
            .is_none_or(|p| p.can_write && !p.human);
        // FT-1649: past the quiet count, which of the items it read changed
        let changed = session
            .as_ref()
            .filter(|_| drift >= self.brief_cfg.drift_quiet)
            .map(|s| self.read_changed(sx, &s.id, effective_cursor(s), scope.as_ref()));
        let (changed, brief_due) = changed.map_or((None, false), |(c, due)| (Some(c), due));
        let wrote = wrote(name, r);
        let means = footer_means(&Means {
            wrote,
            handle_sent: note.handle.is_some(),
            has_session: session.is_some(),
            session_capable,
            acks: &ack_open,
            gate: note.gate.as_ref(),
            drift: drift >= self.brief_cfg.drift_quiet
                && session
                    .as_ref()
                    .is_some_and(|s| effective_cursor(s).is_some()),
            changes: drift,
            changed: changed.as_deref(),
            brief_due,
        });
        // the news is only for a session bound to a work order
        let bound = session.as_ref().filter(|s| s.work.is_some());
        let restarted = bound.and_then(|s| self.take_restart(sx, s));
        let rules_changed = bound
            .zip(agent)
            .is_some_and(|(s, a)| self.rules_changed(a, s));
        let wake = scope.as_ref().and_then(|s| self.met_wait(s));
        let news = News {
            restarted: restarted.as_deref(),
            rules_changed,
            wake: wake.as_deref(),
        };
        let line = FooterIn {
            head,
            has_session: session.is_some(),
            session_capable,
            // a brief on an empty ledger shows session:0, as before
            cursor: session
                .as_ref()
                .and_then(|s| effective_cursor(s).map(|c| if c == BEFORE_FIRST { 0 } else { c })),
            open: &open,
            safe: footer_safe,
            drift,
            drift_quiet: self.brief_cfg.drift_quiet,
            changed_read: changed.as_deref(),
            brief_due,
            gate: note.gate.as_ref(),
        };
        let mut text = footer_with(&line, &news);
        // FT-977: clients show the structured answer when there is one, so
        // a footer that says something to act on (drift, an ack, the gate,
        // call brief) goes in it too, as `_footer`
        if let Some(w) = &note.warning {
            text = format!("{text}\n{w}");
        }
        if (footer_acts(&text) || note.warning.is_some())
            && let Some(Value::Object(m)) = r.structured_content.as_mut()
        {
            m.insert("_footer".into(), json!(text));
            // not on a brief: it says all this itself, and the words would
            // push a small budget over (FT-887)
            if let Some(means) = means.filter(|_| name != "brief") {
                m.insert("_footer_means".into(), json!(means));
            }
        }
        r.content.push(ContentBlock::text(text));
    }

    // ------------------------------------------------------------------ card

    /// The card document `get @card` and the resource serve: the card for
    /// the caller's session (`handle` must be one of the caller's own; else
    /// the card has no session), the current key's `kid` and public key, and
    /// the replaced keys' public halves.
    ///
    /// The replaced keys come from `BriefCfg::prev_keys`, which the daemon
    /// fills; a core built without it serves an empty list.
    pub(crate) fn card_doc(&self, who: &Ident, handle: Option<&str>) -> Value {
        let cfg = &self.brief_cfg;
        let agent = who.actor.as_ref().map(|a| a.agent.as_str());
        let session = match (self.sextant.as_ref(), agent, handle) {
            (Some(sx), Some(a), Some(h)) => match sx.resolve(a, Some(h)) {
                Resolved::Ok(s) => Some(s),
                _ => None,
            },
            _ => None,
        };
        let ack_open: Vec<Retraction> = match (self.sextant.as_ref(), session.as_ref()) {
            (Some(sx), Some(s)) => sx
                .open_retractions(&s.id)
                .into_iter()
                .filter(|r| r.class.ack_required())
                .collect(),
            _ => Vec::new(),
        };
        let safe = match self.safe_state(who, &ack_open, false).0 {
            Safe::Yes => CardSafe::Yes,
            Safe::Partial => CardSafe::Partial,
            Safe::No => CardSafe::No,
        };
        let focus = session.as_ref().and_then(|s| s.focus.as_deref());
        let (rules, checkpoint, marker, now) = self.store.read(|v, now| {
            (
                self.rules_for(v, agent, focus),
                self.card_checkpoint(v, agent, session.as_ref().map(|s| s.id.as_str()), focus),
                crate::core::head_marker(v),
                now,
            )
        });
        let marker_text = crate::core::marker_text(marker);
        let input = CardInput {
            t: now.max(0) as u64,
            marker: &marker_text,
            session: session.as_ref().map(|s| s.id.as_str()),
            actor: agent,
            goal: &cfg.goal,
            focus: session.as_ref().and_then(|s| s.focus.as_deref()),
            rules: &rules,
            checkpoint: checkpoint.as_deref(),
            safe,
        };
        let card = match cfg.card_key.as_deref() {
            Some(k) => Card::build_signed(&input, k),
            None => Card::build_unsigned(&input),
        }
        .or_else(|_| Card::build_unsigned(&input));
        let prev: Vec<Value> = cfg
            .prev_keys
            .iter()
            .map(|(kid, pubkey)| json!({"kid": kid, "pubkey": pubkey}))
            .collect();
        json!({
            "card": card.map_or(Value::Null, |c| c.to_value()),
            "kid": cfg.card_key.as_deref().map(|k| k.kid()),
            "pubkey": cfg.card_key.as_deref().map(|k| k.public_key_b64()),
            "prev": prev,
        })
    }

    /// `resources/read flynn://orientation/card[?session=<handle>]`: the
    /// same document as `get @card`, as JSON text.
    pub fn read_card(&self, uri: &str, who: &Ident) -> Result<String, crate::blobs::ReadErr> {
        use crate::blobs::ReadErr;
        if who.missing_scope(false).is_some() {
            return Err(ReadErr::NotPermitted);
        }
        let rest = uri.strip_prefix(CARD_URI).ok_or(ReadErr::NotFound)?;
        let handle = match rest {
            "" => None,
            q => {
                let h = q
                    .strip_prefix("?session=")
                    .filter(|h| {
                        !h.is_empty()
                            && h.len() <= 48
                            && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    .ok_or(ReadErr::NotFound)?;
                Some(h)
            }
        };
        Ok(self.card_doc(who, handle).to_string())
    }
}

/// How many waiting rules the line names.
const WAITING_NAMED: usize = 5;

/// The line for the rules that wait for the owner's yes.
fn waiting_line(rules: &[WaitingRule]) -> String {
    if let [one] = rules {
        return format!(
            "{} was in force; {} changed it and it now waits for Flynn's yes. It is not in force here.",
            one.id, one.by
        );
    }
    let named: Vec<String> = rules
        .iter()
        .take(WAITING_NAMED)
        .map(|r| format!("{} (changed by {})", r.id, r.by))
        .collect();
    let more = match rules.len().saturating_sub(WAITING_NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "{} rules were in force and now wait for Flynn's yes: {}{more}. They are not in force here.",
        rules.len(),
        named.join(", ")
    )
}

/// The session's cursor for counting events: `BEFORE_FIRST` when its last
/// brief was on an empty ledger (no cursor, but `last_brief_ms` set).
fn effective_cursor(s: &flynnos_sextant::Session) -> Option<u64> {
    s.cursor.or_else(|| s.last_brief_ms.map(|_| BEFORE_FIRST))
}

/// What the answer says became of a gated call.
#[derive(Clone, Copy)]
enum Wrote {
    /// A plan: a dry run.
    DryRun,
    /// The call did not succeed.
    Failed,
    /// A write that this call applied.
    Applied,
    /// Anything else, such as a replay or a write that changed nothing.
    Unsaid,
}

fn wrote(name: &str, r: &CallToolResult) -> Wrote {
    let mws = r.structured_content.as_ref().and_then(|v| v.get("mws"));
    let applied =
        mws.is_some_and(|m| m["outcome"] == "applied" && m["replayed"].as_bool() != Some(true));
    match (r.is_error == Some(true), name) {
        (true, _) => Wrote::Failed,
        (false, "plan") => Wrote::DryRun,
        (false, _) if applied => Wrote::Applied,
        _ => Wrote::Unsaid,
    }
}

/// What a footer that asks for something was worked out from.
struct Means<'a> {
    wrote: Wrote,
    /// A session handle came with the call, good or not.
    handle_sent: bool,
    has_session: bool,
    session_capable: bool,
    acks: &'a [Retraction],
    gate: Option<&'a GateOutcome>,
    /// The footer shows its drift part.
    drift: bool,
    changes: u64,
    changed: Option<&'a [String]>,
    brief_due: bool,
}

/// The footer's short marks in plain words (FT-336): what happened and
/// whether the caller has to do anything. `None` when nothing is asked.
fn footer_means(m: &Means<'_>) -> Option<String> {
    let mut say: Vec<String> = Vec::new();
    match m.gate.map(|g| (g.verdict, g.reason_names().join(","))) {
        Some((Verdict::Warn, why)) => {
            let what = match m.wrote {
                Wrote::DryRun => {
                    "a dry run, nothing was written; the server only warns. Call brief before apply."
                }
                Wrote::Failed => {
                    "this call failed: see the error for what was written. Call brief before trying again."
                }
                Wrote::Applied => {
                    "this write went through; the server only warns. Call brief before the next one."
                }
                Wrote::Unsaid => {
                    "the server only warns; the answer says what was written. Call brief before the next write."
                }
            };
            say.push(format!("gate:warn({why}): {what}"));
        }
        Some((Verdict::Refuse, why)) => {
            say.push(format!("gate:refused({why}): nothing was written."));
        }
        _ => {}
    }
    if !m.has_session {
        if m.session_capable {
            say.push(if m.handle_sent {
                "The session handle sent is unknown or not yours: call brief and pass the session it gives.".into()
            } else {
                "No session came with this call: call brief and pass its session.".into()
            });
        }
    } else {
        let ids: Vec<&str> = m
            .acks
            .iter()
            .filter(|r| r.class.ack_required())
            .take(3)
            .map(|r| r.id.as_str())
            .collect();
        if !ids.is_empty() {
            say.push(format!(
                "Acknowledge {}: call brief with reconcile.ack.",
                ids.join(", ")
            ));
        }
        if m.drift {
            match m.changed.and_then(|c| c.split_first()) {
                Some((id, rest)) => {
                    let more = match rest.len() {
                        0 => String::new(),
                        n => format!(" and {n} more"),
                    };
                    say.push(format!(
                        "{id}{more}, which you read, changed since your last brief: get before relying on it."
                    ));
                }
                None => say.push(format!(
                    "{} changes by others since your last brief.",
                    m.changes
                )),
            }
        }
        if m.brief_due {
            say.push("A rule, decision or retraction is new: call brief to see it.".into());
        }
    }
    (!say.is_empty()).then(|| say.join(" "))
}

/// Does a footer say something to act on, beyond the plain counts (FT-977)?
fn footer_acts(text: &str) -> bool {
    [
        " · drift:",
        " · changed:",
        " · ack:",
        " · gate:",
        " · wake:",
        "call brief",
    ]
    .iter()
    .any(|k| text.contains(k))
}

#[cfg(test)]
mod footer_means_tests {
    use super::{Means, Wrote, footer_means};

    fn base() -> Means<'static> {
        Means {
            wrote: Wrote::Unsaid,
            handle_sent: false,
            has_session: true,
            session_capable: true,
            acks: &[],
            gate: None,
            drift: false,
            changes: 0,
            changed: None,
            brief_due: false,
        }
    }

    #[test]
    fn says_nothing_when_nothing_is_asked() {
        assert_eq!(footer_means(&base()), None);
    }

    #[test]
    fn names_what_changed_and_what_to_do() {
        let ids = vec!["FT-4".to_owned(), "FT-9".to_owned()];
        let said = footer_means(&Means {
            drift: true,
            changes: 30,
            changed: Some(&ids),
            ..base()
        })
        .unwrap();
        assert!(
            said.starts_with("FT-4 and 1 more, which you read"),
            "{said}"
        );
    }

    #[test]
    fn a_call_without_a_session_is_told_to_brief() {
        let said = footer_means(&Means {
            has_session: false,
            ..base()
        })
        .unwrap();
        assert!(said.contains("call brief"), "{said}");
    }
}
