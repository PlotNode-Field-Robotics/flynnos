//! A standing yes (FT-1913): a rule the owner confirmed that lets one kind of
//! action go ahead without asking him, until a date.
//!
//! What may be covered is decided from the action itself (tool, op, target),
//! never from the wording of a question, and is a named set of one:
//! [`CLOSE_DONE`], closing a finished ticket as done. A question is never
//! covered. Everything not recognised here is asked, so power equipment, keys
//! and sign-ins, wiping, money, anything public, rules and standing yeses
//! themselves are outside by construction. Adding a kind of action is a code
//! change that needs its own review.
//!
//! Nothing here writes and nothing calls it. It is off unless [`Setting::on`]
//! **and** the owner has confirmed the rule [`SWITCH_TEXT`] with owner proof
//! (RL-55): neither an agent nor a settings line can turn it on alone. No new
//! record kind and no format change.
//!
//! A kind is an action and its ticket's category. The rule says both and both
//! dates in its `text`, which is hashed: an agent cannot move them without
//! taking the rule out of `live`. `review_on` is not hashed, so it may only
//! ever end a rule sooner.

use flynnos_items::model::{Comment, Event, ItemState, View};
use flynnos_platform::HomeZone;
use flynnos_tron::said::{DISPUTED, OWNER_CONFIRMED, owner_labels};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The process's half of the switch. Off by default; the other half is the
/// owner's [`SWITCH_TEXT`] rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Setting {
    pub on: bool,
}

/// The whole text of the rule the owner confirms to switch the feature on.
pub const SWITCH_TEXT: &str = "Standing yes is switched on.";
/// The one action that may be covered.
pub const CLOSE_DONE: &str = "close_done";
/// The ticket kinds whose closing may be covered.
const TICKETS: [&str; 4] = ["task", "bug", "chore", "build"];
/// The `gate` of the questions whose confirmed answers are evidence for
/// [`CLOSE_DONE`]. It never decides what is covered.
const EVIDENCE_GATE: &str = "close_as";

/// The label of an answer nobody was asked for.
pub const STANDING: &str = "standing";
/// Fewest confirmed yes answers before a kind is proposed.
pub const MIN_YES: usize = 8;
/// Fewest days between the first and the last of them.
pub const MIN_DAYS: i64 = 14;
/// The longest a standing yes runs, in days.
pub const MAX_DAYS: i64 = 90;
/// One covered question in this many goes to him anyway.
pub const SPOT_EVERY: u64 = 10;
/// What a standing-yes rule's `applies_to` is, exactly.
pub const APPLIES_TO: &str = "op:close";

/// The labels that count: only the owner sets them.
const CONFIRMED: [&str; 2] = [OWNER_CONFIRMED, "owner"];
const DAY_MS: i64 = 86_400_000;

/// The days from 1970-01-01 to `YYYY-MM-DD`, or `None` for no such date.
fn day(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    let shaped = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let n = |r: std::ops::Range<usize>| date[r].parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if d < 1 || d > days {
        return None;
    }
    // days from civil, years counted from March
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// A kind of action on a kind of ticket.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Kind {
    pub category: String,
    pub action: String,
}

/// The one wording of a standing-yes rule.
pub fn rule_text(kind: &Kind, from: &str, until: &str) -> String {
    format!(
        "Standing yes for {} on {} tickets, from {from} until {until}.",
        kind.action, kind.category
    )
}

fn category_ok(c: &str) -> bool {
    !c.is_empty()
        && c != "unsorted"
        && c.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

/// The kind and dates of a text that is exactly [`rule_text`].
fn parse_rule(text: &str) -> Option<(Kind, String, String)> {
    let rest = text.strip_prefix("Standing yes for ")?;
    let (action, rest) = rest.split_once(" on ")?;
    let (category, rest) = rest.split_once(" tickets, from ")?;
    let (from, until) = rest.strip_suffix('.')?.split_once(" until ")?;
    let kind = Kind {
        category: category.to_owned(),
        action: action.to_owned(),
    };
    let length = day(until)? - day(from)?;
    (action == CLOSE_DONE && category_ok(category) && (0..=MAX_DAYS).contains(&length))
        .then(|| (kind, from.to_owned(), until.to_owned()))
}

/// A standing-yes rule the owner confirmed. It may have lapsed or be
/// suspended: see [`State`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub rule: u64,
    pub kind: Kind,
    pub from: String,
    /// The last day it covers.
    pub until: String,
}

/// The earliest `review_on` the rule has ever held, so that moving the field
/// later does nothing. `Err` when one of them is not a date.
fn earliest_review(it: &ItemState) -> Result<Option<String>, ()> {
    let mut first: Option<String> = None;
    let past = it.history.iter().filter_map(|h| match &h.ev {
        Event::Created { fields, .. } => fields.get("review_on"),
        Event::Patched { set, .. } => set.get("review_on"),
        _ => None,
    });
    for v in past.chain(it.fields.get("review_on")) {
        if v.is_null() {
            continue;
        }
        let date = v.as_str().and_then(|s| s.get(..10)).ok_or(())?;
        day(date).ok_or(())?;
        if first.as_deref().is_none_or(|f| date < f) {
            first = Some(date.to_owned());
        }
    }
    Ok(first)
}

/// The text of a rule that may be read as a switch or a standing yes: live,
/// under a hash of its present content that the owner wrote.
fn owners_text<'a>(v: &View, it: &'a ItemState) -> Option<&'a str> {
    flynnos_records::source::row_of(v, it)?;
    let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
    // an `on_switch` rule is taken live by an agent
    let usable = text("strength") != Some("safety")
        && text("goes_live") != Some("on_switch")
        && it.fields.get("applies_to") == Some(&json!([APPLIES_TO]));
    usable.then(|| text("text")).flatten()
}

/// Both halves of the switch.
pub fn enabled(setting: Setting, v: &View) -> bool {
    setting.on
        && v.items
            .values()
            .any(|i| owners_text(v, i) == Some(SWITCH_TEXT))
}

fn standing_of(v: &View, it: &ItemState) -> Option<Standing> {
    let (kind, from, mut until) = parse_rule(owners_text(v, it)?)?;
    if let Some(review) = earliest_review(it).ok()? {
        until = until.min(review);
    }
    Some(Standing {
        rule: it.id,
        kind,
        from,
        until,
    })
}

/// The standing-yes rules, oldest first.
pub fn rules(v: &View) -> Vec<Standing> {
    v.items.values().filter_map(|i| standing_of(v, i)).collect()
}

/// The ticket's category as it stood after write `rc`.
fn category_at(it: &ItemState, rc: u64) -> Option<String> {
    let mut category: Option<String> = None;
    for h in it.history.iter().filter(|h| h.meta.rc <= rc) {
        let set = match &h.ev {
            Event::Created { fields, .. } => fields,
            Event::Patched { set, unset, .. } => {
                if unset.iter().any(|u| u == "category") {
                    category = None;
                }
                set
            }
            _ => continue,
        };
        if let Some(c) = set.get("category") {
            category = c.as_str().map(str::to_owned);
        }
    }
    category.filter(|c| category_ok(c))
}

/// One answered question, read back from the receipts.
struct Answered {
    /// The ask comment and the question's number: one question.
    key: (u64, u64),
    comment: u64,
    /// Set for an [`EVIDENCE_GATE`] question only.
    kind: Option<Kind>,
    label: String,
    /// It was written as a standing answer, whatever it was labelled since.
    standing: bool,
    yes: bool,
    no: bool,
    /// Whether he chose what was recommended; `None` when nothing was.
    followed: Option<bool>,
    recommended_yes: bool,
    spot: bool,
    voided: bool,
    /// When it was answered.
    t: i64,
}

fn entry(blob: &Value, key: &str, at: u64) -> Option<Value> {
    blob.get(key)?
        .as_array()?
        .iter()
        .find(|e| e["at"].as_u64() == Some(at))
        .cloned()
}

fn cm(v: &Value) -> Option<u64> {
    v.as_str()?.strip_prefix("cm-")?.parse().ok()
}

/// Every answer the receipts hold, oldest comment first.
fn answered(v: &View) -> Vec<Answered> {
    // only what a person signed in on the Portal wrote
    let labels = owner_labels(v);
    let mut all: Vec<&Comment> = v.comments.values().flatten().collect();
    all.sort_by_key(|c| c.no);
    // comment number -> (the comment, its place in its batch)
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    let mut places: BTreeMap<u64, (&Comment, u64)> = BTreeMap::new();
    for c in all {
        let start = *first.entry(c.meta.rc).or_insert(c.no);
        places.insert(c.no, (c, c.no - start));
    }
    let receipt = |c: &Comment| {
        let j = v.journal.get(&c.meta.rc)?;
        (j.blob.has("said") || j.blob.has("ask")).then(|| j.blob.parse())
    };
    let mut out = Vec::new();
    for (c, at) in places.values() {
        let Some(said) = receipt(c).and_then(|b| entry(&b, "said", *at)) else {
            continue;
        };
        // the ask is beside the answer, or in the comment `to` names
        let (ask_at, ask_place) = match cm(&said["to"]).and_then(|n| places.get(&n)) {
            Some((a, p)) => (*a, *p),
            None => (*c, *at),
        };
        let Some(ask) = receipt(ask_at).and_then(|b| entry(&b, "ask", ask_place)) else {
            continue;
        };
        let Some(item) = v.items.get(&ask_at.item) else {
            continue;
        };
        let own = said["label"].as_str().unwrap_or("");
        let label = labels.get(&c.no).map_or(own, String::as_str);
        for a in said["answers"].as_array().into_iter().flatten() {
            let Some(q) = ask["qs"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|q| q["n"] == a["n"])
            else {
                continue;
            };
            let Some(n) = q["n"].as_u64() else {
                continue;
            };
            let kind = category_at(item, ask_at.meta.rc)
                .filter(|_| q["gate"] == EVIDENCE_GATE)
                .map(|category| Kind {
                    category,
                    action: CLOSE_DONE.to_owned(),
                });
            let plain = q.get("choices") == Some(&json!(["yes", "no"]));
            let yes = plain && a["choice"] == "yes";
            out.push(Answered {
                key: (ask_at.no, n),
                comment: c.no,
                kind,
                label: label.to_owned(),
                standing: own == STANDING,
                yes,
                no: plain && a["choice"] == "no",
                followed: (q["rec"] != "none").then(|| a["choice"] == q["rec"]),
                recommended_yes: q["rec"] == "yes",
                spot: q.get("spot").is_some(),
                voided: item.voided,
                t: c.meta.t,
            });
        }
    }
    out
}

/// The kinds he has overruled, each with the day of the latest answer he went
/// against: a spot check not answered yes, or a standing answer he disputed.
/// Relayed words count here, as they only ever take a yes away.
fn overruled(all: &[Answered], zone: &HomeZone) -> BTreeMap<Kind, String> {
    let standing: BTreeSet<(u64, u64)> = all.iter().filter(|a| a.standing).map(|a| a.key).collect();
    let mut out: BTreeMap<Kind, String> = BTreeMap::new();
    for a in all {
        let disputed = a.label == DISPUTED;
        let against = (a.spot && (!a.yes || disputed)) || (standing.contains(&a.key) && disputed);
        if let (true, Some(kind)) = (against, &a.kind) {
            let date = zone.date(a.t);
            let last = out.entry(kind.clone()).or_default();
            if *last < date {
                *last = date;
            }
        }
    }
    out
}

/// Where a rule stands today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NotYet,
    Live,
    Lapsed,
    /// He overruled it on or after its `from` day.
    Suspended,
}

fn state(s: &Standing, overruled: &BTreeMap<Kind, String>, today: &str) -> State {
    if overruled.get(&s.kind).is_some_and(|d| *d >= s.from) {
        State::Suspended
    } else if today > s.until.as_str() {
        State::Lapsed
    } else if today < s.from.as_str() {
        State::NotYet
    } else {
        State::Live
    }
}

/// What is about to be done, or asked.
#[derive(Clone, Copy, Debug)]
pub enum Request<'a> {
    /// Words for him. Never covered, whatever they say.
    Question(&'a str),
    /// A call an agent is about to make: the tool and the one op.
    Action { tool: &'a str, op: &'a Value },
}

/// What happens to one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// It goes to him as usual.
    Ask,
    /// Covered: recorded with label [`STANDING`].
    Covered { rule: u64, until: String },
    /// Covered, but this one goes to him, marked "spot check".
    SpotCheck { rule: u64, until: String },
}

/// The kind of an action, or `None` when nothing may cover it. The only way
/// in: `apply` of `close` with resolution `done`, of an open ticket an agent
/// made, with every acceptance line done and no open child.
pub fn kind_of(v: &View, tool: &str, op: &Value) -> Option<Kind> {
    const KEYS: [&str; 4] = ["op", "id", "expected_version", "resolution"];
    let o = op.as_object()?;
    if tool != "apply"
        || op["op"] != "close"
        || op["resolution"] != "done"
        || !o.keys().all(|k| KEYS.contains(&k.as_str()))
    {
        return None;
    }
    let number = op["id"].as_str()?.strip_prefix("FT-")?.parse().ok()?;
    let item = v.items.get(&flynnos_items::ids::make_id("FT", number)?)?;
    if !TICKETS.contains(&item.kind.as_str()) || item.voided || item.closed.is_some() {
        return None;
    }
    // a ticket he wrote is his to close
    let made = v.journal.get(&item.created.rc)?.blob.parse();
    if made["role"] == "human" || flynnos_tron::clu::written_by_owner(&made) {
        return None;
    }
    let met = item.fields.get("acceptance").is_none_or(|a| {
        a.as_array()
            .is_some_and(|l| l.iter().all(|e| e["done"] == true))
    });
    let open_child = v.children.get(&item.id).is_some_and(|c| {
        c.iter().any(|c| {
            v.items
                .get(c)
                .is_some_and(|i| !i.voided && i.closed.is_none())
        })
    });
    if !met || open_child {
        return None;
    }
    Some(Kind {
        category: category_at(item, u64::MAX)?,
        action: CLOSE_DONE.to_owned(),
    })
}

/// Whether write `rc` makes question `n` a spot check. The receipt number is
/// the server's, so no caller names it.
pub fn spot_check(rc: u64, n: u64) -> bool {
    rc.wrapping_add(n).is_multiple_of(SPOT_EVERY)
}

/// What to do with `request`, number `n` of the write that gets receipt
/// number `rc`.
// needs a hook in the writer: nothing calls this yet
pub fn decide(
    setting: Setting,
    v: &View,
    zone: &HomeZone,
    now: i64,
    rc: u64,
    n: u64,
    request: Request<'_>,
) -> Decision {
    let Request::Action { tool, op } = request else {
        return Decision::Ask;
    };
    if !enabled(setting, v) {
        return Decision::Ask;
    }
    let Some(kind) = kind_of(v, tool, op) else {
        return Decision::Ask;
    };
    let overruled = overruled(&answered(v), zone);
    let today = zone.date(now);
    let Some(s) = rules(v)
        .into_iter()
        .find(|s| s.kind == kind && state(s, &overruled, &today) == State::Live)
    else {
        return Decision::Ask;
    };
    let (rule, until) = (s.rule, s.until);
    if spot_check(rc, n) {
        Decision::SpotCheck { rule, until }
    } else {
        Decision::Covered { rule, until }
    }
}

/// The `said` entry of a covered round: every `(n, rule)` answered yes.
// needs a hook in the writer: written beside an `ask` of gate `close_as`
pub fn standing_said(covered: &[(u64, u64)]) -> Value {
    let answers: Vec<Value> = covered
        .iter()
        .map(|(n, rule)| {
            json!({"n": n, "choice": "yes", "followed": true,
                "rule": flynnos_items::ids::display(*rule)})
        })
        .collect();
    json!({"label": STANDING, "answers": answers})
}

#[derive(Default)]
struct Group {
    /// question -> when he confirmed yes
    yes: BTreeMap<(u64, u64), (i64, u64)>,
    /// a no, a dispute, or a confirmed answer against the recommendation
    against: bool,
    confirmed: BTreeSet<(u64, u64)>,
    not_followed: BTreeSet<(u64, u64)>,
}

/// The report for the owner: kinds to propose, kinds where he often says
/// otherwise, and the standing yeses with where each stands. It changes
/// nothing. `None` when the feature is off.
pub fn report(setting: Setting, v: &View, zone: &HomeZone, now: i64) -> Option<Value> {
    if !enabled(setting, v) {
        return None;
    }
    let all = answered(v);
    let overruled = overruled(&all, zone);
    let today = zone.date(now);
    let mut groups: BTreeMap<Kind, Group> = BTreeMap::new();
    for a in &all {
        let Some(kind) = &a.kind else { continue };
        if a.standing {
            continue;
        }
        let g = groups.entry(kind.clone()).or_default();
        let confirmed = CONFIRMED.contains(&a.label.as_str());
        // a no or a dispute counts against under any label; a yes counts for
        // only when the label is his
        if a.no || a.label == DISPUTED {
            g.against = true;
        }
        if confirmed {
            g.confirmed.insert(a.key);
            if a.followed == Some(false) {
                g.against = true;
                g.not_followed.insert(a.key);
            } else if a.yes && a.recommended_yes && !a.voided {
                g.yes.insert(a.key, (a.t, a.comment));
            }
        }
    }
    let standing = rules(v);
    let until = day(&today).map(|d| civil(d + MAX_DAYS));
    let mut propose = Vec::new();
    let mut keep_asking = Vec::new();
    for (kind, g) in &groups {
        if g.not_followed.len() >= 3 && g.not_followed.len() * 4 >= g.confirmed.len() {
            keep_asking.push(json!({"category": kind.category, "action": kind.action,
                "confirmed": g.confirmed.len(), "not_followed": g.not_followed.len()}));
        }
        let times = g.yes.values().map(|(t, _)| *t);
        let span = times.clone().max().unwrap_or(0) - times.min().unwrap_or(0);
        let has_one = standing.iter().any(|s| {
            s.kind == *kind && matches!(state(s, &overruled, &today), State::Live | State::NotYet)
        });
        if g.against || g.yes.len() < MIN_YES || span < MIN_DAYS * DAY_MS || has_one {
            continue;
        }
        let evidence: BTreeSet<u64> = g.yes.values().map(|(_, c)| *c).collect();
        let Some(until) = &until else { continue };
        propose.push(json!({"category": kind.category, "action": kind.action,
            "yes": g.yes.len(),
            "evidence": evidence.iter().map(|c| format!("cm-{c}")).collect::<Vec<_>>(),
            "rule": {"text": rule_text(kind, &today, until), "applies_to": [APPLIES_TO],
                "review_on": until, "group": "W", "strength": "should", "scope": "pm"}}));
    }
    let rows: Vec<Value> = standing
        .iter()
        .map(|s| {
            let state = match state(s, &overruled, &today) {
                State::NotYet => "not_yet",
                State::Live => "live",
                State::Lapsed => "lapsed",
                State::Suspended => "suspended",
            };
            json!({"rule": flynnos_items::ids::display(s.rule), "category": s.kind.category,
                "action": s.kind.action, "until": s.until, "state": state})
        })
        .collect();
    Some(json!({"propose": propose, "keep_asking": keep_asking, "standing": rows}))
}

/// The date `days` after 1970-01-01.
fn civil(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}
