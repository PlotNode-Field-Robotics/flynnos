//! Standing (A6): how a "done" is known. Read from the fields and from who
//! wrote them, never from the word alone: an agent's close or tick is `said`
//! whatever was typed, Flynn's is `confirmed`, and `ran` and `seen` count
//! only when FlynnOS (role `connector`) wrote them. A close from before
//! `known` existed is `unknown`: nothing is made up backwards.

use flynnos_items::model::{Event, FieldMap, HistEntry, ItemState, View};
use serde_json::Value;

/// A close with no `known` record.
pub const UNKNOWN: &str = "unknown";

/// How one done close or one ticked line is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    /// `said`, `ran`, `seen`, `confirmed` or [`UNKNOWN`].
    pub how: String,
    /// What shows it (`ref`).
    pub reff: Option<String>,
}

/// Whose write it was, as TRON recorded it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Flynn,
    FlynnOs,
    Agent,
}

/// A ticked acceptance line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tick {
    /// The line, from 1.
    pub n: usize,
    pub standing: Standing,
    pub by: By,
    /// The session that ticked it also held a claim on the item: it did the
    /// work, so its tick only says so.
    pub doer: bool,
}

fn by_of(view: &View, h: &HistEntry) -> By {
    let blob = view.journal.get(&h.meta.rc).map(|j| &j.blob);
    let get = |k: &str| blob.and_then(|b| b.str(k));
    let (role, channel) = (get("role"), get("channel"));
    match (role.as_deref(), channel.as_deref()) {
        (Some("owner"), _) | (Some("human"), Some("web")) => By::Flynn,
        (Some("connector"), _) => By::FlynnOs,
        // a write with no recorded role is trusted no further than an agent's
        _ => By::Agent,
    }
}

/// The fields a history entry wrote.
fn wrote(h: &HistEntry) -> Option<&FieldMap> {
    match &h.ev {
        Event::Created { fields, .. } => Some(fields),
        Event::Patched { set, .. } | Event::KindChanged { set, .. } => Some(set),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

/// How a done close is known; `None` when `it` is not closed as done.
pub fn of_close(view: &View, it: &ItemState) -> Option<Standing> {
    if it.closed.as_ref()?.resolution.as_deref() != Some("done") {
        return None;
    }
    let unknown = Standing {
        how: UNKNOWN.into(),
        reff: None,
    };
    let Some(known) = it.fields.get("known") else {
        return Some(unknown);
    };
    // the value must be newer than the last reopen: a reopened "done" was
    // wrong, so what showed it then shows nothing now
    let since_reopen = it
        .history
        .iter()
        .rposition(|h| matches!(h.ev, Event::Reopened { .. }))
        .map_or(0, |i| i + 1);
    let closer = it
        .history
        .iter()
        .rfind(|h| matches!(h.ev, Event::Closed { .. }))
        .map(|h| by_of(view, h));
    let writer = it.history[since_reopen..]
        .iter()
        .rfind(|h| wrote(h).is_some_and(|f| f.contains_key("known")))
        .map(|h| by_of(view, h));
    let how: String = match (closer, writer) {
        // the store writes `confirmed` on his close (`confirm_his_closes`)
        (Some(By::Flynn), _) => "confirmed".into(),
        (_, Some(By::Flynn | By::FlynnOs)) => text(known.get("how"))?,
        (_, Some(By::Agent)) => "said".into(),
        (_, None) => return Some(unknown),
    };
    Some(Standing {
        how,
        reff: text(known.get("ref")),
    })
}

fn line(fields: &FieldMap, n: usize) -> Option<&Value> {
    fields.get("acceptance")?.as_array()?.get(n.checked_sub(1)?)
}

fn done(l: &Value) -> bool {
    l.get("done").and_then(Value::as_bool) == Some(true)
}

/// A typo apart: one character added, dropped or changed, or two swapped,
/// with every digit as it was.
pub fn one_edit(a: &str, b: &str) -> bool {
    let digits = |s: &str| s.chars().filter(|c| c.is_numeric()).collect::<String>();
    if digits(a) != digits(b) {
        return false;
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[head..], &b[head..]);
    let tail = a.iter().rev().zip(b.iter().rev());
    let tail = tail.take_while(|(x, y)| x == y).count();
    match (&a[..a.len() - tail], &b[..b.len() - tail]) {
        (x, y) if x.len() <= 1 && y.len() <= 1 => true,
        ([p, q], [r, s]) => p == s && q == r,
        _ => false,
    }
}

/// Each write of the acceptance list, oldest first, with the line that was
/// then `l`: found by its text, followed back through typo fixes.
pub fn line_history<'a>(it: &'a ItemState, l: &Value) -> Vec<(&'a HistEntry, Option<&'a Value>)> {
    fn text_of(v: &Value) -> Option<&str> {
        v.get("text").and_then(Value::as_str)
    }
    let current = it.fields.get("acceptance").and_then(Value::as_array);
    // another line's text is that line's, never an older spelling of this one
    let taken = |t: &str| current.is_some_and(|c| c.iter().any(|x| text_of(x) == Some(t)));
    let same = |x: &Value, k: &str| x.get(k) == l.get(k);
    let settled = l.get("how").is_some() || l.get("check").is_some();
    let mut name = text_of(l);
    let mut out = Vec::new();
    for h in it.history.iter().rev() {
        let Some(list) = wrote(h)
            .and_then(|f| f.get("acceptance"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        let found = list.iter().find(|x| text_of(x) == name).or_else(|| {
            list.iter().find(|x| {
                settled
                    && same(x, "how")
                    && same(x, "check")
                    && text_of(x)
                        .zip(name)
                        .is_some_and(|(a, b)| !taken(a) && one_edit(a, b))
            })
        });
        if let Some(x) = found {
            name = text_of(x);
        }
        out.push((h, found));
    }
    out.reverse();
    out
}

/// The entries since the last reopen.
fn since_reopen(it: &ItemState) -> &[HistEntry] {
    let n = it
        .history
        .iter()
        .rposition(|h| matches!(h.ev, Event::Reopened { .. }))
        .map_or(0, |i| i + 1);
    &it.history[n..]
}

/// Whether Flynn or FlynnOS wrote the `known` the item holds, since its last
/// reopen.
pub(crate) fn vouched_known(view: &View, it: &ItemState) -> bool {
    since_reopen(it).iter().any(|h| {
        by_of(view, h) != By::Agent
            && wrote(h).and_then(|f| f.get("known")) == it.fields.get("known")
    })
}

/// Two lines alike in everything but their text.
pub(crate) fn same_but_text(a: &Value, b: &Value) -> bool {
    let rest = |v: &Value| {
        let mut v = v.as_object().cloned().unwrap_or_default();
        v.remove("text");
        v
    };
    rest(a) == rest(b)
}

/// The texts under which Flynn or FlynnOS wrote this line as it stands (all
/// but its text), since the last reopen.
pub(crate) fn vouched_texts<'a>(view: &View, it: &'a ItemState, l: &Value) -> Vec<&'a str> {
    since_reopen(it)
        .iter()
        .filter(|h| by_of(view, h) != By::Agent)
        .filter_map(|h| wrote(h)?.get("acceptance")?.as_array())
        .flatten()
        .filter(|x| same_but_text(x, l))
        .filter_map(|x| x.get("text")?.as_str())
        .collect()
}

/// Whether `session` of `agent` ever held a claim on the item.
fn held(view: &View, id: u64, agent: &str, session: &str) -> bool {
    view.claims.values().any(|c| {
        c.holder.agent == agent && c.holder.session == session && c.items.contains_key(&id)
    })
}

/// Every ticked acceptance line of `it`, with who ticked it: the write that
/// last took the line (found by its text) from open to done, or that wrote
/// FlynnOS's word on it.
pub fn ticks(view: &View, it: &ItemState) -> Vec<Tick> {
    let Some(lines) = it.fields.get("acceptance").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| done(l)) {
        let mut ticked: Option<&HistEntry> = None;
        let mut settled: Option<String> = None;
        let mut was = false;
        for (h, now) in line_history(it, l) {
            let is = now.is_some_and(done);
            if is && !was {
                ticked = Some(h);
                settled = None;
            }
            // only FlynnOS's word counts for ran and seen
            if is && by_of(view, h) == By::FlynnOs {
                settled = text(now.and_then(|x| x.get("how")));
            }
            was = is;
        }
        let Some(h) = ticked else {
            continue;
        };
        let by = by_of(view, h);
        let how = match (by, settled) {
            (By::Flynn, _) => "confirmed".to_owned(),
            (_, Some(how)) => how,
            _ => "said".to_owned(),
        };
        out.push(Tick {
            n: i + 1,
            standing: Standing {
                how,
                reff: text(line(&it.fields, i + 1).and_then(|x| x.get("ref"))),
            },
            by,
            doer: held(view, it.id, &h.meta.agent, &h.meta.session),
        });
    }
    out
}
