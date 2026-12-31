//! find, get, history.

use crate::core::{
    BEFORE_FIRST, Core, DEFAULT_MAX_BYTES, Ident, first_unseen, head_marker, id_str, marker_text,
    parse_marker, qhash, size_of, title_of, vtok,
};
use crate::result::{error, read_ok};
use crate::validate::ArgError;
use flynnos_items::model::{Comment, ItemState, View};
use flynnos_items::query::{LINK_KEYS, LinkWant};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

fn aerr(p: &str, m: impl Into<String>) -> ArgError {
    ArgError {
        argument: p.into(),
        code: "invalid_argument",
        message: m.into(),
    }
}

fn strs(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// FT-803: a `touched` filter names "me": the calling actor. Rewritten to
/// the caller's agent name before the query runs; with no known caller it
/// stays "me" and the query says so.
/// FT-1053: `"session"` is this call's own session, rewritten to its handle.
pub(crate) fn resolve_me(args: &Value, who: &Ident, session: Option<&str>) -> Value {
    let agent = who.actor.as_ref().map(|a| a.agent.clone());
    let mut out = args.clone();
    let swap = |s: &str| -> Option<String> {
        match s {
            "me" => agent.clone(),
            "session" => session.map(str::to_owned),
            _ => None,
        }
    };
    if let Some(qs) = out.get_mut("queries").and_then(Value::as_array_mut) {
        for q in qs {
            let Some(t) = q.pointer_mut("/filter/touched") else {
                continue;
            };
            match t {
                Value::String(s) => {
                    if let Some(n) = swap(s) {
                        *t = json!(n);
                    }
                }
                Value::Object(o) => {
                    // only an absent or text `by`: anything else is refused later
                    let by = match o.get("by") {
                        None => Some("me".to_owned()),
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(_) => None,
                    };
                    if let Some(n) = by.as_deref().and_then(swap) {
                        o.insert("by".into(), json!(n));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Is this shaped like a session handle, `s-<n>-<word>`?
fn is_session_handle(s: &str) -> bool {
    let mut p = s.splitn(3, '-');
    p.next() == Some("s")
        && p.next()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && p.next().is_some_and(|w| !w.is_empty())
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// FT-949: a query whose filter names `unseen` gets the caller's unseen
    /// item ids (never seen, or changed by someone else since their marker)
    /// as the reader's own `__unseen`; with no known caller it gets none
    /// and the query says so.
    pub(crate) fn resolve_unseen(&self, args: Value, who: &Ident) -> Value {
        let mut out = args;
        let Some(qs) = out.get_mut("queries").and_then(Value::as_array_mut) else {
            return out;
        };
        // the reader's own key: never taken from a caller
        for q in qs.iter_mut() {
            if let Some(o) = q.as_object_mut() {
                o.remove("__unseen");
            }
        }
        if !qs.iter().any(|q| q.pointer("/filter/unseen").is_some()) {
            return out;
        }
        let Some(user) = who.actor.as_ref().map(|a| a.agent.clone()) else {
            return out;
        };
        let marks = self.tron.seen(&user);
        let ids: Vec<u64> = self.store.read(|v, _| {
            v.items
                .values()
                .filter(|it| match marks.get(&it.id) {
                    None => true,
                    Some(m) => it
                        .history
                        .iter()
                        .any(|h| h.version > *m && h.meta.agent != user),
                })
                .map(|it| it.id)
                .collect()
        });
        for q in qs {
            if q.pointer("/filter/unseen").is_some() {
                q["__unseen"] = json!(ids);
            }
        }
        out
    }
}

/// FT-803: who a `touched` filter asks about, and the window (ms, both
/// ends in).
struct Touched {
    by: String,
    from: i64,
    to: i64,
    /// a window was named; a bare name looks only at today
    since_given: bool,
}

impl Touched {
    /// `"agent"` (since today) or `{"by", "since", "until"}`; since and
    /// until take today, yesterday, a home-zone date or time, or ms.
    fn parse(w: &Value, zone: &flynnos_platform::HomeZone, now: i64) -> Result<Touched, String> {
        let since_given = w.get("since").is_some() || w.get("until").is_some();
        let (by, since, until) = match w {
            Value::String(s) => (s.clone(), json!("today"), None),
            Value::Object(o) => {
                if let Some(k) = o
                    .keys()
                    .find(|k| !["by", "since", "until"].contains(&k.as_str()))
                {
                    return Err(format!("touched takes by, since and until, not {k}"));
                }
                let by = match o.get("by") {
                    None => "me".to_owned(),
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => return Err("touched.by is an agent name or \"me\"".into()),
                };
                (
                    by,
                    o.get("since").cloned().unwrap_or(json!("today")),
                    o.get("until").cloned(),
                )
            }
            _ => {
                return Err("touched is \"me\" or {\"by\":\"me\",\"since\":\"today\"}".into());
            }
        };
        if by == "me" {
            return Err("touched by me needs a known caller; name the agent in by".into());
        }
        if by == "session" {
            return Err("touched by session needs a session: send the one brief gave you".into());
        }
        let day = |v: &Value| match v.as_str() {
            Some("today") => json!(zone.date(now)),
            Some("yesterday") => json!(zone.date(now - 86_400_000)),
            _ => v.clone(),
        };
        let ms = |key: &str, v: &Value, end: bool| -> Result<i64, String> {
            time_ms(key, &day(v), zone, end)?
                .as_i64()
                .ok_or_else(|| format!("{key} must be a whole number of ms"))
        };
        let from = ms("touched.since", &since, false)?;
        let to = match until {
            None => i64::MAX,
            Some(u) => ms("touched.until", &u, true)?,
        };
        Ok(Touched {
            by,
            from,
            to,
            since_given,
        })
    }

    /// Does this history entry belong to `by`? A session handle matches the
    /// session that wrote it, anything else the agent (FT-1053).
    fn is_by(&self, agent: &str, session: &str) -> bool {
        if is_session_handle(&self.by) {
            session == self.by
        } else {
            agent == self.by
        }
    }

    /// What `by` did to each item in the window: created, updated, moved,
    /// closed, reopened, voided, commented, linked, unlinked, attached,
    /// detached.
    fn acts(&self, v: &View) -> BTreeMap<u64, std::collections::BTreeSet<&'static str>> {
        let mut out: BTreeMap<u64, std::collections::BTreeSet<&'static str>> = BTreeMap::new();
        // a link record names no session: a session handle never matches it
        let inw = |agent: &str, session: &str, t: i64| {
            self.is_by(agent, session) && t >= self.from && t <= self.to
        };
        for it in v.items.values() {
            for h in it
                .history
                .iter()
                .filter(|h| inw(&h.meta.agent, &h.meta.session, h.meta.t))
            {
                let a = match h.ev.name() {
                    "create" => "created",
                    "update" | "tag" | "untag" => "updated",
                    "move" => "moved",
                    "close" => "closed",
                    "reopen" => "reopened",
                    "void" => "voided",
                    "unvoid" => "unvoided",
                    "link" => "linked",
                    "unlink" => "unlinked",
                    "comment" => "commented",
                    _ => continue,
                };
                out.entry(it.id).or_default().insert(a);
            }
        }
        for (item, list) in &v.comments {
            if list
                .iter()
                .any(|c| inw(&c.meta.agent, &c.meta.session, c.meta.t))
            {
                out.entry(*item).or_default().insert("commented");
            }
        }
        for r in v.links.records() {
            let attach = r.ty == "attachment";
            let mut mark = |word: &'static str| {
                for end in [&r.from, &r.to] {
                    if let Some(id) = flynnos_items::model::id_of_ref(end)
                        && v.items.contains_key(&id)
                    {
                        out.entry(id).or_default().insert(word);
                    }
                }
            };
            if inw(&r.by, "", r.at) {
                mark(if attach { "attached" } else { "linked" });
            }
            if let Some(rm) = &r.removed
                && inw(&rm.by, "", rm.at)
            {
                mark(if attach { "detached" } else { "unlinked" });
            }
        }
        out
    }
}

/// The smallest share of the byte budget one query of a batch gets.
const MIN_QUERY_BYTES: usize = 500;
/// The smallest share of a history budget one item gets.
const MIN_ITEM_BYTES: usize = 300;
/// The smallest remaining budget worth running another query for.
const MIN_RESULT_BYTES: usize = 150;
const FIND_HINT: &str =
    "send cut or skipped queries again alone (cut ones with next_cursor), or raise max_bytes";
const FIND_HINT_ONE: &str =
    "raise max_bytes, select fewer fields, lower limit, or go on with next_cursor";
/// [`FIND_HINT_ONE`] for a cut query with no next page (FT-778).
const FIND_HINT_ONE_LAST: &str = "raise max_bytes, select fewer fields or lower limit";
/// How much of a comment's body the whole feed (`history` with `since` or
/// nothing) shows; `history {id}` shows it in full (FT-580).
const FEED_COMMENT_CHARS: usize = 300;

/// What a `since` argument takes (FT-962).
pub(crate) const SINCE_SHAPES: &str = "a marker like \"m:120\", a date like 2026-12-16 or a time like 2026-12-16T09:00 (home zone; an offset like -07:00 is allowed)";

/// Kinds a history digest leaves out: mechanical records (FT-947, RL-93).
const DIGEST_SKIP: &[&str] = &["checkpoint"];
const HISTORY_HINT: &str =
    "ask for omitted or truncated ids again alone, lower limit, or raise max_bytes";

/// A refused query: one query of a batch fails alone, with its own errors.
struct FindErr {
    code: &'static str,
    message: String,
    errs: Vec<ArgError>,
}

impl FindErr {
    fn new(code: &'static str, message: String, errs: Vec<ArgError>) -> Self {
        FindErr {
            code,
            message,
            errs,
        }
    }
    fn to_value(&self) -> Value {
        let mut err = json!({"code": self.code, "message": self.message,
            "argument_errors": self.errs.iter().map(|a| json!({"argument": a.argument, "code": a.code, "message": a.message})).collect::<Vec<_>>()});
        err["legal_next"] = if self.code == "invalid_argument" {
            // the argument errors say what to fix: not again here (FT-573)
            json!([{"tool": "find", "why": "fix what argument_errors names and send the query again"}])
        } else {
            json!(crate::result::legal_next_for("find", &[], &err))
        };
        json!({"error": err})
    }
}

/// The longest cursor (`cur:<sort key>_<tie key>:<hash>`), for the budget.
const CURSOR_MAX: &str =
    "cur:-170141183460469231731687303715884105728_-18446744073709551615:xxxxxxxx";

/// A row's place in a find order: ascending in the order the rows go.
type SortKey = (i128, i128);

/// An f64 as an integer of the same total order (as `f64::total_cmp`).
fn f64_key(x: f64) -> i128 {
    let b = x.to_bits() as i64;
    i128::from(if b < 0 { b ^ i64::MAX } else { b })
}

/// The per-query hint when the byte budget cut a page.
const QUERY_HINT: &str =
    "use next_cursor for the rest, select fewer fields, add a filter or text, or raise max_bytes";

/// The batch cost: what the whole answer cost, and two cheaper ways to ask.
/// `names` is the name field of the kinds in the answer (FT-574).
fn cost_value(bytes: u64, shown_rows: u64, names: &[String]) -> Value {
    json!({"bytes": bytes, "approx_tokens": bytes / 4,
        "cheaper": [{"argument": "fields", "value": names, "approx_tokens": shown_rows * 15},
                    {"argument": "count_only", "value": true, "approx_tokens": 40}]})
}

/// The least room worth cutting an item down to; below it a later item is
/// omitted instead (the first is always sent).
const MIN_FIT: usize = 300;

/// The lists of an answer item that may be shortened to fit a budget, as
/// (path, list): a registry's lists under `fields` (FT-577).
fn cut_lists(j: &Value) -> Vec<(Vec<&'static str>, String)> {
    let mut out = Vec::new();
    if j["kind"] == "registry"
        && let Some(f) = j["fields"].as_object()
    {
        for (k, x) in f {
            if x.as_array().is_some_and(|a| !a.is_empty()) {
                out.push((vec!["fields"], k.clone()));
            }
        }
        // a registry's grouped lists, such as @codex's needs (FT-898)
        for group in ["needs"] {
            if let Some(g) = f.get(group).and_then(Value::as_object) {
                for (k, x) in g {
                    if x.as_array().is_some_and(|a| !a.is_empty()) {
                        out.push((vec!["fields", group], k.clone()));
                    }
                }
            }
        }
    }
    // an item's children and links (FT-630), its files (FT-1050)
    for k in ["children", "linked_from", "links", "attachments"] {
        if j[k].as_array().is_some_and(|a| !a.is_empty()) {
            out.push((vec![], k.to_owned()));
        }
    }
    // an article's file versions, links and claims (FT-1050): cut and
    // counted like the other lists, before the body
    for (path, k) in [
        (vec!["computed"], "files"),
        (vec!["computed"], "links"),
        (vec!["fields"], "claims"),
    ] {
        let at = path.iter().fold(j, |a, s| &a[*s]);
        if j["kind"] != "registry" && at[k].as_array().is_some_and(|a| !a.is_empty()) {
            out.push((path, k.to_owned()));
        }
    }
    out
}

/// What only the work and full views show of an item (FT-590).
const WORK_ONLY: &[&str] = &[
    "links",
    "linked_from",
    "claim",
    "children",
    "blocked_by",
    "blocker_lanes",
    "blocks_open",
    "comments",
    "attachments",
];

/// The most children the work view lists (FT-630): open ones first.
const WORK_CHILDREN: usize = 20;

/// Cap an item's children in the work view at [`WORK_CHILDREN`], open
/// ones first, with the total and the find that lists them all (FT-630).
fn cap_children(j: &mut Value, id: &str, kinds: &[&str]) {
    let Some(kids) = j.get_mut("children").and_then(Value::as_array_mut) else {
        return;
    };
    let total = kids.len();
    if total <= WORK_CHILDREN {
        return;
    }
    // open first, each group in id order as before
    kids.sort_by_key(|c| c["state"] != "open");
    kids.truncate(WORK_CHILDREN);
    j["children_total"] = json!(total);
    j["children_more"] = json!({"tool": "find",
        // the children's kinds, so a child of a kind find leaves out by
        // default is listed too (FT-778)
        "arguments": {"queries": [{"filter": {"parent": id}, "state": "any", "kinds": kinds}]},
        "why": format!("the work view lists {WORK_CHILDREN} of {total} children, open first")});
}

/// The long texts of an answer item that may be shortened to fit a budget,
/// as (path, key): its fields' strings and the last comment's body (FT-556).
fn cut_texts(j: &Value) -> Vec<(Vec<&'static str>, String)> {
    let mut out = Vec::new();
    if let Some(f) = j["fields"].as_object() {
        for (k, x) in f {
            if x.as_str()
                .is_some_and(|t| t.len() > MIN_TEXT && !is_name(k, t) && !is_call(t))
            {
                out.push((vec!["fields"], k.clone()));
            }
        }
    }
    if j["comments"]["last"]["body"]
        .as_str()
        .is_some_and(|t| t.len() > MIN_TEXT)
    {
        out.push((vec!["comments", "last"], "body".to_owned()));
    }
    out
}

/// A usage example (`get {...}`, `apply {...}`): cut, it is broken JSON
/// that cannot be sent, so it stays whole and lists go first (FT-898).
fn is_call(text: &str) -> bool {
    const TOOLS: &[&str] = &[
        "get", "find", "plan", "apply", "history", "brief", "upload", "claim", "release",
        "comment", "recall", "device",
    ];
    text.starts_with("{\"op\"")
        || text
            .split_once(' ')
            .is_some_and(|(w, rest)| TOOLS.contains(&w) && rest.starts_with('{'))
}

/// An id, address or file name: cut short it still looks real and opens
/// nothing, so it is never cut (FT-1051).
fn is_name(key: &str, text: &str) -> bool {
    const KEYS: &[&str] = &[
        "blob", "bytes", "filename", "page", "uri", "url", "id", "media",
    ];
    // id-shaped only: one word, not a long text that starts with a link
    let one_word = text.len() <= 300 && !text.contains(char::is_whitespace);
    one_word
        && (KEYS.contains(&key)
            || [
                "blob:", "sha256:", "flynn://", "http://", "https://", "@view/",
            ]
            .iter()
            .any(|p| text.starts_with(p)))
}

/// A text is never cut shorter than this many bytes.
const MIN_TEXT: usize = 40;

/// How long a text in a `view: history` entry stays when the answer is over
/// its budget.
const HISTORY_TEXT: usize = 300;

/// Shorten every text in a history entry to `cap` bytes, noting each under
/// `notes` by its path. Ids, addresses and who wrote it stay whole.
fn shorten_texts(x: &mut Value, path: &str, cap: usize, notes: &mut Map<String, Value>) {
    let under = |k: &str| {
        if path.is_empty() {
            k.to_owned()
        } else {
            format!("{path}.{k}")
        }
    };
    match x {
        Value::Object(o) => {
            for (k, v) in o.iter_mut() {
                let kept = matches!(k.as_str(), "cut" | "agent" | "session" | "t_local")
                    || v.as_str().is_some_and(|t| is_name(k, t));
                if !kept {
                    shorten_texts(v, &under(k), cap, notes);
                }
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter_mut().enumerate() {
                shorten_texts(v, &under(&i.to_string()), cap, notes);
            }
        }
        Value::String(t) if t.len() > cap => {
            // a second, shorter cut keeps the first total
            let total = notes
                .get(path)
                .and_then(|n| n["total_chars"].as_u64())
                .unwrap_or_else(|| t.chars().count() as u64);
            let mut keep = cap;
            while !t.is_char_boundary(keep) {
                keep -= 1;
            }
            t.truncate(keep);
            notes.insert(
                path.to_owned(),
                json!({"shown_chars": t.chars().count(), "total_chars": total}),
            );
        }
        _ => {}
    }
}

/// Fit a `view: history` item into `room` bytes (FT-1464): long texts in its
/// entries are shortened, then the oldest entries dropped. `cut.history` and
/// `history_omitted` count what is left out and `history_more` reads it.
fn fit_history(j: &mut Value, room: usize) -> bool {
    if size_of(j) <= room {
        return false;
    }
    // a folded run of links is one row for `count` entries
    let entries = |a: &Vec<Value>| -> usize {
        a.iter()
            .map(|e| e["count"].as_u64().unwrap_or(1) as usize)
            .sum()
    };
    let Some(shown) = j["history"].as_array().map(entries) else {
        return false;
    };
    let total = shown + j["history_omitted"].as_u64().unwrap_or(0) as usize;
    // said first, so the sizes below count these keys
    j["cut"]["history"] = json!({"shown": shown, "total": total});
    j["history_omitted"] = json!(total);
    j["history_more"] =
        json!({"tool": "history", "arguments": {"id": j["id"].clone(), "full": true}});
    let shorten = |j: &mut Value, cap: usize| {
        for e in j["history"].as_array_mut().into_iter().flatten() {
            let mut notes = e["cut"].as_object().cloned().unwrap_or_default();
            shorten_texts(e, "", cap, &mut notes);
            if !notes.is_empty() {
                e["cut"] = Value::Object(notes);
            }
        }
    };
    shorten(j, HISTORY_TEXT);
    // newest first, so the oldest go first
    while size_of(j) > room && j["history"].as_array().is_some_and(|a| a.len() > 1) {
        j["history"].as_array_mut().and_then(Vec::pop);
    }
    if size_of(j) > room {
        shorten(j, MIN_TEXT);
    }
    if size_of(j) > room {
        j["history"] = json!([]);
    }
    let shown = j["history"].as_array().map_or(0, entries);
    j["cut"]["history"]["shown"] = json!(shown);
    if total > shown {
        j["history_omitted"] = json!(total - shown);
    } else if let Some(o) = j.as_object_mut() {
        o.remove("history_omitted");
    }
    true
}

/// Cut one answer item down to `room` bytes: a registry's history first,
/// then whatever list (children, links, a registry's pages) or text (a
/// body) is longest, lists from their end and texts to a shorter start.
/// Each cut is named under the item's `cut`, by its key, with what was shown
/// and the total (FT-577, FT-630, FT-556). Returns whether anything was cut.
fn fit_item(j: &mut Value, room: usize) -> bool {
    let mut any = fit_history(j, room);
    if size_of(j) > room
        && j["kind"] == "registry"
        && let Some(f) = j["fields"].as_object_mut()
        && f.remove("history").is_some()
    {
        j["cut"]["history"] = json!({"shown": 0});
        any = true;
    }
    // the cut note itself costs bytes: keep some back for it
    const NOTE: usize = 60;
    fn at<'a>(j: &'a Value, path: &[&str]) -> &'a Value {
        path.iter().fold(j, |a, s| &a[*s])
    }
    loop {
        let size = size_of(j);
        if size <= room {
            break;
        }
        // the longest list or text left
        let lists = cut_lists(j).into_iter().map(|c| (true, c));
        let texts = cut_texts(j).into_iter().map(|c| (false, c));
        let Some((is_list, (path, name))) = lists
            .chain(texts)
            .max_by_key(|(_, (p, n))| size_of(&at(j, p)[n]))
        else {
            break;
        };
        let excess = (size + NOTE).saturating_sub(room);
        let j_total = j["children_total"].as_u64();
        let mut node = &mut *j;
        for s in &path {
            node = &mut node[*s];
        }
        let note = if is_list {
            let Some(list) = node[&name].as_array_mut() else {
                break;
            };
            let total = list.len();
            let mut excess = excess as isize;
            while excess > 0
                && let Some(x) = list.pop()
            {
                excess -= (size_of(&x) + 1) as isize;
            }
            // the children list was capped before: its total is the real
            // count, as children_total says (FT-778)
            let total = match (path.is_empty() && name == "children", j_total) {
                (true, Some(t)) => t,
                _ => total as u64,
            };
            json!({"shown": list.len(), "total": total})
        } else {
            let Some(t) = node[&name].as_str() else {
                break;
            };
            let total = t.chars().count();
            let mut keep = t
                .len()
                .saturating_sub(excess)
                .max(MIN_TEXT)
                .min(t.len() - 1);
            while !t.is_char_boundary(keep) {
                keep -= 1;
            }
            let short = t[..keep].to_owned();
            let shown = short.chars().count();
            node[&name] = json!(short);
            json!({"shown_chars": shown, "total_chars": total})
        };
        // a second cut of the same key keeps the first total
        let key = if path.first() == Some(&"comments") {
            "comments.last.body".to_owned()
        } else if path.first() == Some(&"computed") {
            // not the item's own links (FT-1050)
            format!("computed.{name}")
        } else {
            name
        };
        let mut note = note;
        for t in ["total", "total_chars"] {
            if let Some(n) = j["cut"][&key].get(t).cloned() {
                note[t] = n;
            }
        }
        j["cut"][&key] = note;
        any = true;
    }
    any
}

/// What a row of a cut page keeps when its long texts alone are not enough.
const ROW_CORE: &[&str] = &[
    "id",
    "cursor",
    "device",
    "playbook",
    "urgency",
    "received",
    "received_ms",
    "escalated",
    "seen_count",
    "issue",
    "score",
    "shortened",
];

/// Shorten the texts of a row to `cap` bytes and its lists to `items`. The
/// id and the cursor stay whole. Returns whether anything was cut.
fn shorten_row(x: &mut Value, cap: usize, items: usize) -> bool {
    let mut any = false;
    match x {
        Value::Object(o) => {
            for (k, v) in o.iter_mut() {
                if !matches!(k.as_str(), "id" | "cursor" | "shortened") {
                    any |= shorten_row(v, cap, items);
                }
            }
        }
        Value::Array(a) => {
            if a.len() > items {
                a.truncate(items);
                any = true;
            }
            for v in a {
                any |= shorten_row(v, cap, items);
            }
        }
        Value::String(t) if t.len() > cap => {
            let mut keep = cap;
            while !t.is_char_boundary(keep) {
                keep -= 1;
            }
            t.truncate(keep);
            t.push('\u{2026}');
            any = true;
        }
        _ => {}
    }
    any
}

/// Drop rows off the end of a page of two or more until it fits `room` or one
/// is left. Each row is measured once: this runs with the store's read side
/// held, and a page has up to 500 rows.
fn drop_rows(j: &mut Value, room: usize) {
    let mut rows = match j["fields"]["would_haves"].as_array_mut() {
        Some(a) => std::mem::take(a),
        None => return,
    };
    let total = rows.len();
    // the page without its rows, with stand-ins for what changes with them
    j["fields"]["next_cursor"] = Value::Null;
    j["cut"]["would_haves"] = json!({"shown": 0, "total": total});
    let empty = size_of(j) - size_of(&Value::Null) - 1;
    let sizes: Vec<usize> = rows.iter().map(size_of).collect();
    let mut sum: usize = sizes.iter().sum();
    let mut shown = total;
    while shown > 1 {
        shown -= 1;
        sum -= sizes[shown];
        let next = &rows[shown - 1]["cursor"];
        // the rows and the commas between them, the cursor, the count
        let size = empty + sum + (shown - 1) + size_of(next) + shown.to_string().len();
        if size <= room {
            break;
        }
    }
    rows.truncate(shown);
    j["fields"]["next_cursor"] = rows[shown - 1]["cursor"].clone();
    j["cut"]["would_haves"]["shown"] = json!(shown);
    j["fields"]["would_haves"] = Value::Array(rows);
}

/// Cut a page of `@kora/would-haves` to `room` bytes (FT-1439): rows come off
/// the end, then the last one left has its texts shortened. One row always
/// stays, even past `room`, and `next_cursor` is after the last row shown, so
/// a walk always moves on. Without a `next_cursor` there are no more rows.
fn fit_page(j: &mut Value, room: usize) -> bool {
    let total = j["fields"]["would_haves"].as_array().map_or(0, Vec::len);
    if total == 0 || size_of(j) <= room {
        return false;
    }
    j["fields"]["page_cut"] =
        json!("cut to fit max_bytes: add cursor=<next_cursor> to the id for the next rows");
    if total > 1 && size_of(j) > room {
        drop_rows(j, room);
    }
    // how to ask and what this is are said elsewhere too: the row comes first
    if size_of(j) > room
        && let Some(f) = j["fields"].as_object_mut()
    {
        f.remove("more");
        f.remove("note");
    }
    for (cap, items) in [(2000, 20), (400, 8), (120, 3), (40, 1)] {
        if size_of(j) <= room {
            break;
        }
        if shorten_row(&mut j["fields"]["would_haves"][0], cap, items) {
            j["fields"]["would_haves"][0]["shortened"] =
                json!("long texts cut: ask again with a larger max_bytes");
        }
    }
    if size_of(j) > room
        && let Some(row) = j["fields"]["would_haves"][0].as_object_mut()
    {
        row.retain(|k, _| ROW_CORE.contains(&k.as_str()));
        row.insert(
            "shortened".into(),
            json!("long texts cut: ask again with a larger max_bytes"),
        );
    }
    true
}

/// The Codex's article kind.
const ARTICLE: &str = "article";

const PSEUDO: &[&str] = &[
    "kind",
    "id",
    "parent",
    "closed",
    "claimed",
    "blocked",
    "has_children",
    "children_done",
    "children_total",
    "updated",
    "created",
    "created_by",
    "updated_by",
    "prov",
];

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// What a comment (`cm-n`), link (`LK-n`), receipt (`rc-n`) or claim
    /// (`cl-n`) id says, as one row (FT-998). `None` when no such record.
    fn resolve_other(&self, v: &View, raw: &str, now: i64) -> Option<Value> {
        let (p, n) = raw.trim().split_once('-')?;
        let n: u64 = n.parse().ok()?;
        let ids = |m: &dyn Fn(&mut Vec<Value>)| {
            let mut l = Vec::new();
            m(&mut l);
            l
        };
        match p.to_ascii_lowercase().as_str() {
            "lk" => {
                let r = v.links.get(n)?;
                let mut j = json!({"id": r.display(), "what": "link", "type": r.ty,
                    "from": r.from.to_string(), "to": r.to.to_string(),
                    "agent": r.by, "t": r.at, "t_local": self.local(r.at), "live": r.live()});
                if let Some(x) = &r.note {
                    j["note"] = json!(x);
                }
                Some(j)
            }
            "cm" => {
                let c = v.comments.values().flatten().find(|c| c.no == n)?;
                Some(
                    json!({"id": format!("cm-{n}"), "what": "comment", "item": id_str(self, v, c.item),
                    "agent": c.meta.agent, "t": c.meta.t, "t_local": self.local(c.meta.t), "body": c.body}),
                )
            }
            "rc" => {
                let j = v.journal.get(&n)?;
                let items = ids(&|l| {
                    for id in j.touched.keys() {
                        l.push(json!(id_str(self, v, *id)));
                    }
                });
                let mut row = json!({"id": format!("rc-{n}"), "what": "receipt", "agent": j.meta.agent,
                    "session": j.meta.session, "t": j.meta.t, "t_local": self.local(j.meta.t),
                    "items": items});
                // RL-77: what the writer said it was, when it said
                if let Some(x) = j.blob.get("model") {
                    row["model"] = x;
                }
                Some(row)
            }
            "cl" => {
                let c = v.claims.get(&n)?;
                let items: Vec<Value> = c
                    .items
                    .keys()
                    .map(|id| json!(id_str(self, v, *id)))
                    .collect();
                Some(
                    json!({"id": format!("cl-{n}"), "what": "claim", "holder": c.holder.agent,
                    "session": c.holder.session, "items": items, "released": c.released,
                    "live": c.live(now), "t": c.acquired_ms, "t_local": self.local(c.acquired_ms)}),
                )
            }
            _ => None,
        }
    }

    fn live_children<'a>(&self, v: &'a View, id: u64) -> impl Iterator<Item = &'a ItemState> {
        v.children
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|c| v.items.get(c))
            .filter(|c| !c.voided)
    }

    fn pseudo(&self, v: &View, it: &ItemState, key: &str, now: i64) -> Value {
        match key {
            "kind" => json!(it.kind),
            "id" => json!(id_str(self, v, it.id)),
            "parent" => it
                .parent
                .map(|p| json!(id_str(self, v, p)))
                .unwrap_or(Value::Null),
            "closed" => json!(it.closed.is_some() || self.store.schema().settled(v, it)),
            "claimed" => json!(v.live_claim(it.id, now).is_some()),
            "blocked" => json!(
                it.closed.is_none()
                    && !self.store.schema().settled(v, it)
                    && !v.open_blockers(it.id).is_empty()
            ),
            "has_children" => json!(v.children.get(&it.id).is_some_and(|c| !c.is_empty())),
            // how far an epic is, counted over its live children (FT-1012)
            "children_done" => json!(
                self.live_children(v, it.id)
                    .filter(|c| c.closed.is_some())
                    .count()
            ),
            "children_total" => json!(self.live_children(v, it.id).count()),
            "updated" => json!(it.updated.t),
            "created" => json!(it.created.t),
            // who wrote it (FT-1071): the writer of the first and last
            // change, and the provenance label get and the brief show
            "created_by" => json!(it.created.agent),
            "updated_by" => json!(it.updated.agent),
            "prov" => json!(self.item_prov(v, it)),
            _ => Value::Null,
        }
    }

    /// One filter key against one item; the language is shared with a
    /// plan's `where` ([`flynnos_items::query::op_holds`]).
    pub(crate) fn cond(
        have: Option<&Value>,
        want: &Value,
        rank: Option<&[String]>,
        path: &str,
        errs: &mut Vec<ArgError>,
    ) -> bool {
        use flynnos_items::query::{op_holds, value_eq};
        let Some(ops) = want.as_object() else {
            return value_eq(have, want);
        };
        let mut ok = true;
        for (op, w) in ops {
            if op == "in" && !w.is_array() {
                errs.push(aerr(path, "in needs a list"));
                ok = false;
                continue;
            }
            // the reader's own `in` over date bounds: any one holds (FT-937)
            if op == "_any" {
                let alts = w.as_array().map(Vec::as_slice).unwrap_or_default();
                ok &= alts
                    .iter()
                    .any(|a| Self::cond(have, a, rank, path, &mut Vec::new()));
                continue;
            }
            match op_holds(op, have, w, rank) {
                Some(r) => ok &= r,
                None => {
                    errs.push(aerr(&format!("{path}/{op}"), format!("unknown operator {op}; use eq, ne, in, lt, lte, gt, gte, exists, contains, len_gt, len_lt")));
                    ok = false;
                }
            }
        }
        ok
    }

    /// The filter keys a query on `kinds` can name: the pseudo and computed
    /// fields plus the fields of those kinds, or of every listed (ticket)
    /// kind when no kind is given. Used for the "keys:" hint of an error.
    fn scoped_filter_keys(&self, kinds: Option<&[String]>) -> Vec<String> {
        let mut k: Vec<String> = PSEUDO.iter().map(|s| (*s).to_owned()).collect();
        k.extend(LINK_KEYS.iter().map(|s| (*s).to_owned()));
        let schema = self.store.schema();
        // a computed name belongs to the kinds that compute it (FT-1018): a
        // task is not offered a stage's steps or an asset's meters
        k.extend(
            schema
                .computed_fields()
                .into_iter()
                .filter(|f| match kinds {
                    Some(ks) if !ks.is_empty() => ks.iter().any(|kd| schema.computes(kd, f)),
                    _ => true,
                }),
        );
        for kind in schema.kinds() {
            let in_scope = match kinds {
                Some(ks) if !ks.is_empty() => ks.contains(&kind.name),
                _ => schema.listed(&kind.name),
            };
            if !in_scope {
                continue;
            }
            for f in &kind.fields {
                if !k.contains(&f.name) {
                    k.push(f.name.clone());
                }
            }
        }
        k
    }

    /// The field that names an item of each of `kinds` (title, subject or
    /// name, whichever the kind has), once each; every listed kind when
    /// `None` or none (FT-574).
    fn name_fields(&self, kinds: Option<&[String]>) -> Vec<String> {
        let schema = self.store.schema();
        let mut out: Vec<String> = Vec::new();
        for kind in schema.kinds() {
            let in_scope = match kinds {
                Some(ks) if !ks.is_empty() => ks.contains(&kind.name),
                _ => schema.listed(&kind.name),
            };
            if !in_scope {
                continue;
            }
            if let Some(n) = ["title", "subject", "name"]
                .into_iter()
                .find(|n| kind.field(n).is_some())
                && !out.iter().any(|o| o == n)
            {
                out.push(n.to_owned());
            }
        }
        if out.is_empty() {
            out.push("id".to_owned());
        }
        out
    }

    /// A warning for each name in `sel` that no item of `kinds` (every
    /// listed kind when `None`) can return: the near or usual name when there
    /// is one, else the names those kinds have. `extra` are names the
    /// caller also returns (FT-571).
    fn field_warnings(
        &self,
        sel: &[String],
        kinds: Option<&[String]>,
        extra: &[&str],
    ) -> Vec<String> {
        let mut known = self.scoped_filter_keys(kinds);
        known.extend(extra.iter().map(|s| (*s).to_owned()));
        // `extra` holds a changed kind's old values and is readable (FT-1018);
        // each name is listed once
        known.push("extra".to_owned());
        // every row carries its version, so asking for it is no mistake
        known.push("v".to_owned());
        let mut seen = std::collections::BTreeSet::new();
        known.retain(|k| seen.insert(k.clone()));
        let mut out = Vec::new();
        for f in sel.iter().filter(|f| !known.contains(f)) {
            // FT-336: the words of a close are a comment, not a field
            if f == "closed_note" {
                out.push(format!(
                    "unknown field {f}: ignored; a closing note is a comment: read history {{ids}}"
                ));
                continue;
            }
            out.push(match near_field(f, &known) {
                Some(n) => format!("unknown field {f}: ignored; did you mean {n}?"),
                // FT-953: several kinds are listed one by one, so a field is
                // not claimed for a kind that lacks it
                None if kinds.is_some_and(|k| k.len() > 1) => {
                    let per: Vec<String> = kinds
                        .unwrap_or_default()
                        .iter()
                        .map(|kd| {
                            let own = self.scoped_filter_keys(Some(std::slice::from_ref(kd)));
                            let own: Vec<String> =
                                own.into_iter().filter(|n| known.contains(n)).collect();
                            format!("fields of {kd}: {}", own.join(", "))
                        })
                        .collect();
                    format!("unknown field {f}: ignored; {}", per.join("; "))
                }
                None => match kinds {
                    Some(k) if !k.is_empty() => format!(
                        "unknown field {f}: ignored; fields of {}: {}",
                        k.join(", "),
                        known.join(", ")
                    ),
                    // every field of every kind is over a kilobyte of text
                    // that answers nothing (FT-336)
                    _ => format!(
                        "unknown field {f}: ignored; get @kinds lists each kind's fields, or name kinds"
                    ),
                },
            });
        }
        out
    }

    /// The keys of `filter` that are a date field (`due`, `start`,
    /// `planned`) in every kind in scope that has them (FT-937).
    pub(crate) fn when_keys(
        &self,
        kinds: Option<&[String]>,
        filter: &Map<String, Value>,
    ) -> Vec<String> {
        use flynnos_items::schema::FieldType;
        let schema = self.store.schema();
        let computed = schema.computed_fields();
        filter
            .keys()
            .filter(|k| {
                !PSEUDO.contains(&k.as_str())
                    && !LINK_KEYS.contains(&k.as_str())
                    && !computed.contains(k)
                    // text operators keep reading the date as text
                    && !filter[k.as_str()].as_object().is_some_and(|o| {
                        ["contains", "len_gt", "len_lt"]
                            .iter()
                            .any(|t| o.contains_key(*t))
                    })
            })
            .filter(|k| {
                let mut types = schema
                    .kinds()
                    .iter()
                    .filter(|kd| match kinds {
                        Some(ks) if !ks.is_empty() => ks.contains(&kd.name),
                        _ => schema.listed(&kd.name),
                    })
                    .filter_map(|kd| kd.field(k))
                    .map(|f| {
                        let mut t = &f.ty;
                        while let FieldType::Sensitive(inner) = t {
                            t = inner;
                        }
                        matches!(t, FieldType::When)
                    })
                    .peekable();
                types.peek().is_some() && types.all(|w| w)
            })
            .cloned()
            .collect()
    }

    /// Does every word of `text` (lower case) appear in the item: its id
    /// and text fields (never sensitive ones), its comments, its links out
    /// (a url or pull request) and its attachment file names (FT-944,
    /// FT-990)? `None` when not; otherwise where, besides the fields, a
    /// word was found (`comment`, `link`, `file`).
    fn text_match(&self, v: &View, it: &ItemState, text: &[String]) -> Option<Vec<&'static str>> {
        let mut hay = id_str(self, v, it.id).to_lowercase();
        for (name, x) in &it.fields {
            if self.is_sensitive_name(name) {
                continue;
            }
            match x {
                Value::String(s) => {
                    hay.push(' ');
                    hay.push_str(&s.to_lowercase());
                }
                Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(|s| {
                    hay.push(' ');
                    hay.push_str(&s.to_lowercase());
                }),
                _ => {}
            }
        }
        if text.iter().all(|t| hay.contains(t)) {
            return Some(Vec::new());
        }
        let comments: String = v
            .comments
            .get(&it.id)
            .map(|cs| {
                cs.iter()
                    .map(|c| c.body.to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let mut links = String::new();
        let mut files = String::new();
        for r in v.links_out(it.id) {
            match &r.to {
                flynnos_links::Ref::Url(_) | flynnos_links::Ref::Gh { .. } => {
                    links.push(' ');
                    links.push_str(&r.to.to_string().to_lowercase());
                }
                flynnos_links::Ref::Blob(_) => {
                    if let Some(n) = r
                        .meta
                        .as_ref()
                        .and_then(|m| m.get("filename"))
                        .and_then(Value::as_str)
                    {
                        files.push(' ');
                        files.push_str(&n.to_lowercase());
                    }
                }
                _ => {}
            }
        }
        let all = format!("{hay} {comments} {links} {files}");
        if !text.iter().all(|t| all.contains(t)) {
            return None;
        }
        let mut found = Vec::new();
        for (part, name) in [(&comments, "comment"), (&links, "link"), (&files, "file")] {
            if text.iter().any(|t| !hay.contains(t) && part.contains(t)) {
                found.push(name);
            }
        }
        Some(found)
    }

    fn known_filter_keys(&self) -> Vec<String> {
        let mut k: Vec<String> = PSEUDO.iter().map(|s| (*s).to_owned()).collect();
        k.extend(LINK_KEYS.iter().map(|s| (*s).to_owned()));
        k.extend(self.store.schema().computed_fields());
        for kind in self.store.schema().kinds() {
            for f in &kind.fields {
                if !k.contains(&f.name) {
                    k.push(f.name.clone());
                }
            }
        }
        k
    }

    /// Every find is a batch: the schema requires `queries` (one query is a
    /// one-item list).
    pub(crate) fn find(&self, args: &Value) -> CallToolResult {
        self.find_many(args)
    }

    /// Many queries in one call and one byte budget. The budget is shared:
    /// each query gets an equal share of what is left, so a small query
    /// leaves its unused bytes to the ones after it.
    fn find_many(&self, args: &Value) -> CallToolResult {
        // first as if nothing will be cut: the wrapper at its real size, so
        // a small answer fits a small budget (FT-575); only if the answer is
        // over the budget, again with room kept for every note of a cut
        let total_budget = Self::max_bytes(args);
        match self.find_pass(args, false) {
            Ok(o) if size_of(&o) <= total_budget => read_ok(o),
            _ => match self.find_pass(args, true) {
                Ok(o) => read_ok(o),
                Err(e) => e,
            },
        }
    }

    /// One pass of [`Self::find_many`]. `worst` keeps room for the
    /// wrapper at its largest (every query skipped, the narrow hint).
    fn find_pass(&self, args: &Value, worst: bool) -> Result<Value, CallToolResult> {
        let queries = args["queries"].as_array().cloned().unwrap_or_default();
        let cost = args
            .get("cost_hint")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let total_budget = Self::max_bytes(args);
        let n = queries.len();
        // Everything the wrapper can hold, at its largest: what is left is the
        // budget for the results themselves.
        let skeleton = {
            let mut o = if worst {
                json!({"results": [], "queries": n, "failed": n,
                "skipped_queries": (0..n).collect::<Vec<_>>(), "truncated": true,
                "narrow": {"argument": "max_bytes", "hint": FIND_HINT}})
            } else {
                json!({"results": [], "queries": n})
            };
            if cost {
                o["cost"] = cost_value(99_999_999, 99_999_999, &self.name_fields(None));
            }
            size_of(&o)
        };
        if skeleton > total_budget {
            return Err(error(
                "invalid_argument",
                format!(
                    "max_bytes {total_budget} is too small for {n} queries; the minimum is {skeleton}"
                ),
                json!({"minimum_max_bytes": skeleton}),
                &[aerr(
                    "/max_bytes",
                    format!("use at least {skeleton} for {n} queries, or send fewer queries"),
                )],
            ));
        }
        let mut remaining = total_budget - skeleton;
        let mut results = Vec::new();
        let mut any_cut = false;
        let mut failed = 0;
        let mut skipped = Vec::new();
        for (i, q) in queries.iter().enumerate() {
            if remaining < MIN_RESULT_BYTES {
                // the budget cannot afford another result: name the query, send no rows
                any_cut = true;
                skipped.push(json!(i));
                continue;
            }
            let share = (remaining / (n - i))
                .max(MIN_QUERY_BYTES.min(remaining))
                .min(remaining);
            // what the batch adds to this query's result after it is built
            let mut extra = json!({"next_cursor": CURSOR_MAX, "truncated": true, "query": 99});
            if let Some(l) = q.get("label") {
                extra["label"] = l.clone();
            }
            let reserve = size_of(&extra) + 2;
            let mut failed_here = false;
            let mut r = match self.find_one(q, share, reserve) {
                Ok(o) => o,
                Err(mut e) => {
                    failed_here = true;
                    for a in &mut e.errs {
                        a.argument = format!("/queries/{i}{}", a.argument);
                    }
                    e.to_value()
                }
            };
            r["query"] = json!(i);
            if let Some(l) = q.get("label") {
                r["label"] = l.clone();
            }
            if failed_here && size_of(&r) + 1 > remaining {
                // a refusal with a long message: keep the code, drop the detail
                let code = r["error"]["code"].clone();
                r = json!({"error": {"code": code}, "query": i});
            }
            if !failed_here && size_of(&r) + 1 > remaining {
                // no row fits: still send the counts, so the query says
                // how much there is (FT-575)
                let mut c = json!({"counts": r["counts"], "state": r["state"], "rows": [],
                    "shown": 0, "truncated": true, "query": i});
                if let Some(l) = q.get("label") {
                    c["label"] = l.clone();
                }
                r = c;
            }
            if size_of(&r) + 1 > remaining {
                any_cut = true;
                skipped.push(json!(i));
                continue;
            }
            if failed_here {
                failed += 1;
            }
            any_cut |= r.get("truncated").is_some();
            remaining -= size_of(&r) + 1;
            results.push(r);
        }
        let mut o = json!({"results": results, "queries": n});
        if failed > 0 {
            o["failed"] = json!(failed);
        }
        if !skipped.is_empty() {
            o["skipped_queries"] = json!(skipped);
        }
        if any_cut {
            o["truncated"] = json!(true);
            // one query cannot be sent again alone: say what helps (FT-575)
            // ... and never points at a next_cursor there is not (FT-778)
            let hint = match results.first() {
                _ if n > 1 => FIND_HINT,
                Some(r) if r.get("next_cursor").is_some() => FIND_HINT_ONE,
                _ => FIND_HINT_ONE_LAST,
            };
            o["narrow"] = json!({"argument": "max_bytes", "hint": hint});
        }
        if cost {
            let shown: u64 = results.iter().filter_map(|r| r["shown"].as_u64()).sum();
            // the name field of the kinds these rows are (FT-574)
            let kinds: Vec<String> = results
                .iter()
                .filter_map(|r| r["counts"]["by_kind"].as_object())
                .flat_map(|m| m.keys().cloned())
                .collect();
            let names = self.name_fields(Some(&kinds));
            let full = size_of(&o) + size_of(&cost_value(99_999_999, 99_999_999, &names));
            o["cost"] = cost_value(full as u64, shown, &names);
        }
        Ok(o)
    }

    /// One query of a batch. `max_bytes` is its share of the budget;
    /// `reserve` bytes are kept back for the fields the batch adds (cursor,
    /// truncated, query, label). Its first row is always sent so a
    /// caller can make progress; the batch skips the query if even that does
    /// not fit what is left.
    fn find_one(&self, args: &Value, max_bytes: usize, reserve: usize) -> Result<Value, FindErr> {
        if args.get("view").and_then(Value::as_str) == Some(crate::logs::VIEW) {
            return self
                .logs_find(args, max_bytes.saturating_sub(reserve))
                .map_err(|(code, msg, errs)| FindErr::new(code, msg, errs));
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
        // FT-803: "what I touched" includes what I closed: any state unless asked
        let touched_given = args.pointer("/filter/touched").is_some();
        let state = args
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or(if touched_given { "any" } else { "open" });
        let kinds = strs(args.get("kinds"));
        let sel = strs(args.get("fields"));
        let order = args.get("order").and_then(Value::as_str).unwrap_or("id");
        let count_only = args
            .get("count_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text: Vec<String> = args
            .get("text")
            .and_then(Value::as_str)
            .map(|t| {
                t.to_lowercase()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let qh = qhash(
            args,
            &[
                "cursor",
                "limit",
                "fields",
                "max_bytes",
                "cost_hint",
                "count_only",
                "label",
                "seen",
                "__unseen",
            ],
        );
        let mut errs = Vec::new();
        if let Some(k) = &kinds {
            // the kinds list is printed once per answer, with the first bad kind
            let mut listed = false;
            for (i, x) in k.iter().enumerate() {
                if self.store.schema().kind(x).is_none() {
                    let msg = if listed {
                        format!("unknown kind {x:?}; kinds are listed above")
                    } else {
                        let names: Vec<&str> = self
                            .store
                            .schema()
                            .kinds()
                            .iter()
                            .map(|k| k.name.as_str())
                            .collect();
                        format!(
                            "unknown kind {x:?}{}; kinds: {}",
                            flynnos_items::query::kind_hint(&**self.store.schema(), x),
                            names.join(", ")
                        )
                    };
                    listed = true;
                    errs.push(aerr(&format!("/kinds/{i}"), msg));
                }
            }
        }
        let filter = args
            .get("filter")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut filter = filter;
        // FT-1652: the tool text says `tag`; the field is `tags`
        if let Some(t) = filter.remove("tag")
            && filter.insert("tags".into(), t).is_some()
        {
            errs.push(aerr("/filter/tag", "tag means tags: send one of the two"));
        }
        // ids and codes in any case, as get takes them (FT-940)
        flynnos_items::query::normalize_filter(&**self.store.schema(), &mut filter);
        // FT-861: notes. `about` is an about link out of the item (the notes
        // about FT-5); `author` takes mine (Flynn's) and agents beside a name
        let about = filter.remove("about");
        if let Some(a) = filter.get_mut("author") {
            match a.as_str() {
                Some("mine") => *a = json!("flynn"),
                Some("agents") => *a = json!({"exists": true, "ne": "flynn"}),
                _ => {}
            }
        }
        // FT-803: touched is the reader's own key, read from the history
        let touched = match filter.remove("touched") {
            None => None,
            Some(t) => {
                let now = self.store.read(|_, now| now);
                match Touched::parse(&t, &self.cfg.time_zone, now) {
                    Ok(t) => Some(t),
                    Err(m) => {
                        errs.push(aerr("/filter/touched", m));
                        None
                    }
                }
            }
        };
        // FT-949: unseen is the reader's own key, from the caller's markers
        let unseen: Option<(bool, std::collections::BTreeSet<u64>)> = match filter.remove("unseen")
        {
            None => None,
            Some(w) => match (w.as_bool(), args.get("__unseen").and_then(Value::as_array)) {
                (None, _) => {
                    errs.push(aerr("/filter/unseen", "unseen takes true or false"));
                    None
                }
                (Some(_), None) => {
                    errs.push(aerr(
                        "/filter/unseen",
                        "unseen needs a known caller: send the session from brief",
                    ));
                    None
                }
                (Some(b), Some(l)) => Some((b, l.iter().filter_map(Value::as_u64).collect())),
            },
        };
        // `_within` and `_outside` are the reader's own (a whole day)
        for (k, w) in &filter {
            for op in w.as_object().into_iter().flat_map(|o| o.keys()) {
                if op.starts_with('_') {
                    errs.push(aerr(
                        &format!("/filter/{k}/{op}"),
                        format!("unknown operator {op}; use eq, ne, in, lt, lte, gt, gte, exists, contains, len_gt, len_lt"),
                    ));
                }
            }
        }
        // no operator would hold for every item (FT-1585). An empty object on
        // a link key is different: it asks for such a link
        for (k, w) in &filter {
            if !LINK_KEYS.contains(&k.as_str()) && w.as_object().is_some_and(Map::is_empty) {
                errs.push(aerr(
                    &format!("/filter/{k}"),
                    format!("{k} has an empty object, which would match every item: name an operator or a value, or leave {k} out"),
                ));
            }
        }
        for key in ["updated", "created"] {
            if let Some(u) = filter.get(key).cloned() {
                match norm_time(key, &u, &self.cfg.time_zone) {
                    Ok(n) => {
                        filter.insert(key.into(), n);
                    }
                    Err(m) => errs.push(aerr(&format!("/filter/{key}"), m)),
                }
            }
        }
        let null_keys: Vec<String> = filter
            .iter()
            .filter(|(_, w)| w.is_null())
            .map(|(k, _)| k.clone())
            .collect();
        let known = self.known_filter_keys();
        let scoped = self.scoped_filter_keys(kinds.as_deref());
        let link_table = self.store.schema().link_table();
        let link_types = link_table.names();
        // FT-1651: a plain text search looks in tickets, not Codex articles
        let skip_articles = !text.is_empty() && kinds.is_none() && filter.is_empty();
        let mut links: Vec<LinkWant> = Vec::new();
        if let Some(a) = about {
            // an item id in any case, as get takes it (FT-940)
            let id = |s: &str| {
                let s = s.trim();
                if s.contains(':') {
                    s.to_owned()
                } else {
                    s.to_ascii_uppercase()
                }
            };
            let w = match a {
                Value::String(s) => Ok(json!({"type": "about", "to": id(&s)})),
                Value::Object(mut o) if !o.contains_key("type") => {
                    if let Some(Value::String(s)) = o.get_mut("to") {
                        *s = id(s);
                    }
                    o.insert("type".into(), json!("about"));
                    Ok(Value::Object(o))
                }
                _ => Err(()),
            };
            match w.map(|w| LinkWant::parse("link", &w, &link_table)) {
                Ok(Ok(l)) => links.push(l),
                Ok(Err(m)) => errs.push(aerr("/filter/about", m)),
                Err(()) => errs.push(aerr(
                    "/filter/about",
                    "about takes an id such as \"FT-5\" (the notes about it), or {\"exists\":true}",
                )),
            }
        }
        for k in filter.keys() {
            if self.is_sensitive_name(k) {
                return Err(FindErr::new(
                    "not_permitted",
                    format!("{k} is sensitive and cannot be used in a filter"),
                    vec![aerr(
                        &format!("/filter/{k}"),
                        "filter on a field that is not sensitive",
                    )],
                ));
            }
            if LINK_KEYS.contains(&k.as_str()) {
                match LinkWant::parse(k, &filter[k], &link_table) {
                    Ok(l) => links.push(l),
                    Err(m) => errs.push(aerr(&format!("/filter/{k}"), m)),
                }
                continue;
            }
            if !known.contains(k) {
                // a link type is a link filter (FT-646); a near name is
                // named alone, without the whole key list (FT-573)
                let msg = if link_types.contains(&k.as_str()) {
                    format!(
                        "unknown filter key {k}; {k} is a link type: filter {{\"link\":{{\"type\":\"{k}\"}}}} (links out) or {{\"linked_from\":{{\"type\":\"{k}\"}}}} (links in)"
                    )
                } else if let Some(n) = near_field(k, &scoped).or_else(|| near_field(k, &known)) {
                    format!("unknown filter key {k}; did you mean {n}?")
                } else if matches!(
                    k.as_str(),
                    "seen" | "unseen" | "text" | "state" | "kinds" | "order"
                ) {
                    // a query argument put in the filter (FT-890)
                    let arg = if k == "unseen" { "seen" } else { k.as_str() };
                    format!(
                        "unknown filter key {k}; {arg} is an argument of the query, next to filter, not inside it"
                    )
                } else if scoped.len() > 60 {
                    // never hundreds of names (FT-890)
                    format!(
                        "unknown filter key {k}; keys are the fields of the kinds asked for (get @kinds), name kinds to narrow them"
                    )
                } else {
                    format!("unknown filter key {k}; keys: {}", scoped.join(", "))
                };
                errs.push(aerr(&format!("/filter/{k}"), msg));
            }
        }
        if errs.is_empty() {
            // a value that cannot match its field's type is refused (FT-645)
            let fields: Map<String, Value> = filter
                .iter()
                .filter(|(k, _)| !LINK_KEYS.contains(&k.as_str()))
                .map(|(k, w)| (k.clone(), w.clone()))
                .collect();
            for p in flynnos_items::query::check_values(
                &**self.store.schema(),
                kinds.as_deref(),
                &fields,
                "",
            ) {
                let msg = match &p.fix {
                    Some(f) => format!("{}; {f}", p.message),
                    None => p.message.clone(),
                };
                errs.push(aerr(&p.path, msg));
            }
        }
        // date fields (due, start, planned) compare as instants, not as the
        // text they were written in: a bound and every stored value become ms
        // (FT-937)
        let when_keys: Vec<String> = if errs.is_empty() {
            self.when_keys(kinds.as_deref(), &filter)
        } else {
            Vec::new()
        };
        for key in &when_keys {
            if let Some(u) = filter.get(key).cloned() {
                match norm_when(key, &u, &self.cfg.time_zone) {
                    Ok(n) => {
                        filter.insert(key.clone(), n);
                    }
                    Err(m) => errs.push(aerr(&format!("/filter/{key}"), m)),
                }
            }
        }
        // a cursor holds the sort key of the last row sent (FT-620). Under id
        // and created order a row's key never changes, so a write between
        // pages neither repeats nor skips rows; under updated and urgency a
        // row that changes can move across the cursor (FT-1466)
        let after: Option<SortKey> = match args.get("cursor").and_then(Value::as_str) {
            None => None,
            Some(c) => match c
                .strip_prefix("cur:")
                .and_then(|r| r.split_once(':'))
                .filter(|(_, h)| *h == qh)
                .and_then(|(k, _)| k.split_once('_'))
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
            {
                Some(k) => Some(k),
                None => {
                    return Err(FindErr::new(
                        "cursor_invalid",
                        "this cursor is from a different query or is not a cursor".into(),
                        vec![aerr(
                            "/cursor",
                            "pass next_cursor unchanged, with the same other arguments",
                        )],
                    ));
                }
            },
        };
        if !errs.is_empty() {
            return Err(FindErr::new(
                "invalid_argument",
                format!("{} problem(s) with the query", errs.len()),
                errs,
            ));
        }
        let schema = self.store.schema().clone();
        let computed_names = schema.computed_fields();
        // the computed fields this query reads (filter, fields, order)
        let needs_computed = filter.keys().any(|k| computed_names.contains(k))
            || sel
                .as_ref()
                .is_some_and(|l| l.iter().any(|f| computed_names.contains(f)))
            || order.ends_with("urgency");
        let out = self.store.read(|v, now| {
            // a link counts only when find could show its far end (FT-780):
            // not an item hidden until the query names its field (an
            // unconfirmed import), nor a quiet kind (a mark) kinds leaves out
            let seen = |far: u64| {
                v.items.get(&far).is_none_or(|f| {
                    schema.hidden_unless(f).is_none_or(|h| filter.contains_key(&h))
                        && (!schema.quiet(&f.kind)
                            || kinds.as_ref().is_some_and(|k| k.contains(&f.kind)))
                })
            };
            let acts = touched.as_ref().map(|t| t.acts(v));
            let mut hits: Vec<&ItemState> = Vec::new();
            let mut ferrs = Vec::new();
            let mut comp: BTreeMap<u64, Map<String, Value>> = BTreeMap::new();
            // items the query would show but hides until it names the
            // field that hides them (an unconfirmed import): FT-576
            let mut hidden: BTreeMap<String, usize> = BTreeMap::new();
            // FT-990: where a text match was found besides the fields
            let mut matched_in: BTreeMap<u64, Vec<&'static str>> = BTreeMap::new();
            // FT-944: text matches in kinds a query without kinds leaves out
            let mut others: BTreeMap<String, usize> = BTreeMap::new();
            // FT-336: items named by id that the default state leaves out
            let by_id = args.get("state").is_none() && filter.contains_key("id");
            let mut closed_named: Vec<u64> = Vec::new();
            let id_only = text.is_empty()
                && filter.len() == 1
                && filter.contains_key("id")
                && links.is_empty()
                && touched.is_none();
            for it in v.items.values().filter(|i| !i.voided) {
                // registry kinds (categories) are read through get @categories
                let skipped = skip_articles
                    && links.is_empty()
                    && touched.is_none()
                    && it.kind == ARTICLE;
                if kinds.is_none() && (!schema.listed(&it.kind) || skipped) {
                    // a text search says how many records it left out (FT-944)
                    let closed = it.closed.is_some() || schema.settled(v, it);
                    let state_ok = match state {
                        "open" => !closed,
                        "closed" => closed,
                        _ => true,
                    };
                    // only a plain text search: a filter would narrow them
                    if !text.is_empty()
                        && filter.is_empty()
                        && links.is_empty()
                        && touched.is_none()
                        && state_ok
                        && !schema.quiet(&it.kind)
                        && schema.hidden_unless(it).is_none()
                        && self.text_match(v, it, &text).is_some()
                    {
                        *others.entry(it.kind.clone()).or_default() += 1;
                    }
                    // FT-1053: an id filter alone that names ids of these
                    // kinds (DV-, SU-, RL-) says so too
                    if id_only && state_ok {
                        let have = Some(self.pseudo(v, it, "id", now));
                        let rank = flynnos_items::query::rank_of(&*schema, &it.kind, "id");
                        let mut sink = Vec::new();
                        if Self::cond(have.as_ref(), &filter["id"], rank, "/filter/id", &mut sink)
                            && sink.is_empty()
                        {
                            *others.entry(it.kind.clone()).or_default() += 1;
                        }
                    }
                    continue;
                }
                // hidden until the query filters on the field that hides it
                // (an unconfirmed import: filter confirm); counted below
                let hidden_by = schema
                    .hidden_unless(it)
                    .filter(|f| !filter.contains_key(f));
                // a stage done by its status is closed for state (FT-904)
                let closed = it.closed.is_some() || schema.settled(v, it);
                let out_of_state = match state {
                    "open" => closed,
                    "closed" => !closed,
                    _ => false,
                };
                // an id query still checks these, to say which ids the
                // default state alone left out
                if out_of_state && !by_id {
                    continue;
                }
                if kinds.as_ref().is_some_and(|k| !k.contains(&it.kind)) {
                    continue;
                }
                if acts.as_ref().is_some_and(|a| !a.contains_key(&it.id)) {
                    continue;
                }
                if unseen.as_ref().is_some_and(|(b, s)| s.contains(&it.id) != *b) {
                    continue;
                }
                // links out, links in, a pull request (FT-646, FT-661)
                let mut ok = links.iter().all(|l| l.holds_seen(v, it.id, &seen));
                let c = if needs_computed {
                    schema.computed(v, it, now)
                } else {
                    Map::new()
                };
                for (k, w) in &filter {
                    if LINK_KEYS.contains(&k.as_str()) {
                        continue;
                    }
                    // a name one plugin computes may be a stored field of
                    // another kind (a stage's waiting_on, a ticket's): FT-560
                    let have = if PSEUDO.contains(&k.as_str()) {
                        Some(self.pseudo(v, it, k, now))
                    } else if computed_names.contains(k) && schema.computes(&it.kind, k) {
                        c.get(k).cloned()
                    } else if when_keys.contains(k) {
                        it.fields
                            .get(k)
                            .and_then(|x| stored_when_ms(x, &self.cfg.time_zone))
                    } else {
                        it.fields.get(k).cloned()
                    };
                    let rank = flynnos_items::query::rank_of(&*schema, &it.kind, k);
                    let have = flynnos_items::query::absent_as_none(have, rank, w);
                    ok &= Self::cond(have.as_ref(), w, rank, &format!("/filter/{k}"), &mut ferrs);
                }
                if ok && !text.is_empty() {
                    match self.text_match(v, it, &text) {
                        None => ok = false,
                        Some(m) if !m.is_empty() => {
                            matched_in.insert(it.id, m);
                        }
                        Some(_) => {}
                    }
                }
                if ok && out_of_state {
                    // only what state any would show
                    if hidden_by.is_none() {
                        closed_named.push(it.id);
                    }
                    continue;
                }
                if ok && let Some(f) = hidden_by {
                    *hidden.entry(f).or_default() += 1;
                    continue;
                }
                if ok {
                    if needs_computed {
                        comp.insert(it.id, c);
                    }
                    hits.push(it);
                }
            }
            if !ferrs.is_empty() {
                // one bad operator is met once per item: report it once
                let mut seen: Vec<ArgError> = Vec::new();
                for e in ferrs {
                    if !seen.contains(&e) {
                        seen.push(e);
                    }
                }
                return Err(seen);
            }
            match order {
                "-id" => hits.reverse(),
                "updated" => hits.sort_by_key(|i| (i.updated.t, i.id)),
                "-updated" => hits.sort_by_key(|i| std::cmp::Reverse((i.updated.t, i.id))),
                "created" => hits.sort_by_key(|i| (i.created.t, i.id)),
                "-created" => hits.sort_by_key(|i| std::cmp::Reverse((i.created.t, i.id))),
                "urgency" | "-urgency" => {
                    let u = |i: &ItemState| {
                        comp.get(&i.id)
                            .and_then(|c| c.get("urgency"))
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0)
                    };
                    if order == "-urgency" {
                        hits.sort_by(|a, b| u(b).total_cmp(&u(a)).then(a.id.cmp(&b.id)));
                    } else {
                        hits.sort_by(|a, b| u(a).total_cmp(&u(b)).then(a.id.cmp(&b.id)));
                    }
                }
                _ => {}
            }
            // every row's place in this order, ascending as the rows are
            let urg = |i: &ItemState| {
                comp.get(&i.id)
                    .and_then(|c| c.get("urgency"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
            };
            let key = |i: &ItemState| -> SortKey {
                let id = i128::from(i.id);
                match order {
                    "-id" => (0, -id),
                    "updated" => (i128::from(i.updated.t), id),
                    "-updated" => (-i128::from(i.updated.t), -id),
                    "created" => (i128::from(i.created.t), id),
                    "-created" => (-i128::from(i.created.t), -id),
                    "urgency" => (f64_key(urg(i)), id),
                    "-urgency" => (-f64_key(urg(i)), id),
                    _ => (0, id),
                }
            };
            let offset = after.map_or(0, |a| hits.partition_point(|h| key(h) <= a));
            let total = hits.len();
            let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
            for h in &hits {
                *by_kind.entry(h.kind.as_str()).or_default() += 1;
            }
            let mut o = json!({"counts": {"total": total, "by_kind": by_kind}, "state": state});
            if !hidden.is_empty() {
                let n: usize = hidden.values().sum();
                let show: Map<String, Value> = hidden
                    .keys()
                    .map(|f| (f.clone(), json!({"exists": true})))
                    .collect();
                o["hidden"] = json!({"count": n, "why": "unconfirmed imports, hidden until the filter names the field",
                    "show": {"filter": show}});
            }
            if (!text.is_empty() || id_only) && kinds.is_none() {
                // what a text search looked in, and what it left out (FT-944)
                let searched: Vec<&str> = schema
                    .kinds()
                    .iter()
                    .filter(|k| schema.listed(&k.name))
                    .filter(|k| {
                        !(skip_articles
                            && links.is_empty()
                            && touched.is_none()
                            && k.name == ARTICLE)
                    })
                    .map(|k| k.name.as_str())
                    .collect();
                o["searched_kinds"] = json!(searched);
                if !others.is_empty() {
                    o["other_kinds"] = json!(others);
                    o["other_hint"] = json!("name them in kinds to see those rows");
                }
            }
            // touched found nothing: say why, so a typo or a day window does
            // not read as "they wrote nothing" (FT-1071)
            if total == 0
                && filter.is_empty()
                && links.is_empty()
                && text.is_empty()
                && let Some(t) = &touched
            {
                // the same evidence as acts, over all time
                let ever = Touched {
                    by: t.by.clone(),
                    from: i64::MIN,
                    to: i64::MAX,
                    since_given: true,
                };
                let known = !ever.acts(v).is_empty();
                o["touched_note"] = json!(if !known {
                    format!("no change by {} is recorded; check the name (created_by and prov list writers); by also takes \"me\", \"session\" (this chat) or a session id such as \"s-12-ab3d\"", t.by)
                } else if !t.since_given {
                    format!("touched looks from today unless since is given; {{\"created_by\":\"{}\"}} finds what they made", t.by)
                } else {
                    "nothing in that window".to_owned()
                });
            }
            if !null_keys.is_empty() {
                o["note"] = json!(format!(
                    "{}: null means not set; use {{exists:true}} for items that have a value",
                    null_keys.join(", ")
                ));
            }
            // only an exact list of ids can miss one; `lt` or `ne` would
            // name every closed item
            if !closed_named.is_empty()
                && state == "open"
                && filter.get("id").is_some_and(|w| {
                    w.is_string()
                        || w.is_array()
                        || w.as_object()
                            .is_some_and(|m| m.keys().all(|k| k == "in" || k == "eq"))
                })
            {
                let ids: Vec<String> = closed_named
                    .iter()
                    .take(20)
                    .map(|i| id_str(self, v, *i))
                    .collect();
                o["closed_left_out"] = json!({"count": closed_named.len(), "ids": ids,
                    "why": "state is open unless sent; send state any to see them"});
            }
            if count_only {
                return Ok(o);
            }
            let row = |it: &ItemState| -> Value {
                let mut r = Map::new();
                r.insert("id".into(), json!(id_str(self, v, it.id)));
                r.insert("kind".into(), json!(it.kind));
                r.insert("v".into(), json!(vtok(it.version)));
                let names: Vec<String> = match &sel {
                    Some(s) => s.clone(),
                    None => self.store.schema().summary_fields_of(&it.kind),
                };
                for f in names {
                    let val = if f == "updated" || f == "created" {
                        // a time a reader can read and send back as a filter,
                        // as every other tool gives it (FT-605)
                        let t = if f == "updated" { it.updated.t } else { it.created.t };
                        json!(self.local(t))
                    } else if PSEUDO.contains(&f.as_str()) {
                        self.pseudo(v, it, &f, now)
                    } else if computed_names.contains(&f) && schema.computes(&it.kind, &f) {
                        comp.get(&it.id)
                            .and_then(|c| c.get(&f))
                            .cloned()
                            .unwrap_or(Value::Null)
                    } else if f == "resolution" && !it.fields.contains_key(&f) {
                        // FT-336: how a closed item ended, as get shows it
                        it.closed
                            .as_ref()
                            .map_or(Value::Null, |c| json!(c.resolution))
                    } else {
                        self.shown(&f, it.fields.get(&f).cloned().unwrap_or(Value::Null))
                    };
                    if !val.is_null() || PSEUDO.contains(&f.as_str()) {
                        r.insert(f, val);
                    }
                }
                // who wrote a note is on every row (FT-861): flynn or the agent
                if sel.is_none() && it.kind == flynnos_records::kinds::NOTE {
                    r.insert(
                        "author".into(),
                        json!(flynnos_records::note_author(v, it)),
                    );
                }
                if let Some(a) = acts.as_ref().and_then(|a| a.get(&it.id)) {
                    r.insert("touched".into(), json!(a));
                }
                if let Some(m) = matched_in.get(&it.id) {
                    r.insert("matched_in".into(), json!(m));
                }
                if sel.is_none() && v.live_claim(it.id, now).is_some() {
                    r.insert(
                        "held_by".into(),
                        json!(v.live_claim(it.id, now).map(|c| c.holder.agent.clone())),
                    );
                }
                Value::Object(r)
            };
            let mut rows = Vec::new();
            let mut used = size_of(&o) + size_of(&json!({"rows": [], "shown": 99999})) + reserve;
            let mut cut = false;
            let mut taken = 0;
            for it in hits.iter().skip(offset).take(limit) {
                let r = row(it);
                let n = size_of(&r) + 1;
                if used + n > max_bytes && !rows.is_empty() {
                    cut = true;
                    break;
                }
                used += n;
                rows.push(r);
                taken += 1;
            }
            // the first row is always sent, so progress is possible; say so when it alone is over
            cut |= used > max_bytes;
            // a cut page carries the narrow hint: give up rows (never the
            // first) until it fits
            let narrow = json!({"argument": "limit", "hint": QUERY_HINT});
            let narrow_len = size_of(&narrow) + 10;
            while cut && used + narrow_len > max_bytes && rows.len() > 1 {
                if let Some(r) = rows.pop() {
                    used -= size_of(&r) + 1;
                    taken -= 1;
                }
            }
            let end = offset + taken;
            // a computed name that none of the rows' kinds has is said, not
            // left out in silence (FT-1012)
            if let Some(l) = &sel {
                let shown: Vec<&ItemState> = hits.iter().skip(offset).take(limit).copied().collect();
                let mut late: Vec<String> = Vec::new();
                for f in l {
                    if computed_names.contains(f)
                        && !PSEUDO.contains(&f.as_str())
                        && !shown.is_empty()
                        && !shown.iter().any(|it| schema.computes(&it.kind, f))
                        // a name one kind computes can be a stored field of
                        // another (waiting_on): these rows do carry it
                        && !shown
                            .iter()
                            .any(|it| schema.kind(&it.kind).is_some_and(|k| k.field(f).is_some()))
                    {
                        let mut m = format!(
                            "{f} is computed for other kinds, not for these rows: left out"
                        );
                        if shown.iter().any(|it| v.children.get(&it.id).is_some_and(|c| !c.is_empty())) {
                            m.push_str("; an item with children has children_done and children_total");
                        }
                        late.push(m);
                    }
                }
                // any other field a row's kind does not have is said too: the
                // kinds it does not apply to, not a silent gap (FT-1012)
                let known = self.scoped_filter_keys(kinds.as_deref());
                // without kinds the caller did not pick the mix, so a field
                // some rows lack is not a warning (FT-1651)
                for f in l.iter().filter(|_| kinds.is_some()) {
                    if computed_names.contains(f)
                        || PSEUDO.contains(&f.as_str())
                        || LINK_KEYS.contains(&f.as_str())
                        || !known.contains(f)
                    {
                        continue;
                    }
                    let lacking: std::collections::BTreeSet<&str> = shown
                        .iter()
                        .filter(|it| schema.kind(&it.kind).is_some_and(|k| k.field(f).is_none()))
                        .map(|it| it.kind.as_str())
                        .collect();
                    if !lacking.is_empty() {
                        late.push(format!(
                            "{f} does not apply to {}: those rows leave it out",
                            lacking.into_iter().collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
                if !late.is_empty() {
                    o["warnings"] = json!(late);
                }
            }
            o["rows"] = json!(rows);
            o["shown"] = json!(taken);
            if end < total
                && let Some(last) = end.checked_sub(1).and_then(|i| hits.get(i))
            {
                let (a, b) = key(last);
                o["next_cursor"] = json!(format!("cur:{a}_{b}:{qh}"));
            }
            if cut {
                o["truncated"] = json!(true);
                // with one row left and still no room, the batch-level hint says it
                if used + narrow_len <= max_bytes {
                    o["narrow"] = narrow;
                }
            }
            Ok(o)
        });
        // names in fields that the rows cannot have are named, as get
        // names them (FT-571)
        let warnings = match &sel {
            Some(l) if !count_only => self.field_warnings(l, kinds.as_deref(), &["resolution"]),
            _ => Vec::new(),
        };
        // what open means for a decision, which is never closed (FT-904)
        let decisions = state != "any"
            && kinds
                .as_ref()
                .is_some_and(|k| k.iter().any(|k| k == "decision"));
        out.map(|mut o| {
            if !warnings.is_empty() {
                let mut all: Vec<Value> = warnings.iter().map(|w| json!(w)).collect();
                if let Some(Value::Array(late)) = o.get("warnings") {
                    all.extend(late.iter().cloned());
                }
                o["warnings"] = json!(all);
            }
            if decisions {
                o["state_note"] = json!(
                    "a decision is open until rejected or withdrawn; a decided one is in force and counts as open (filter status to narrow)"
                );
            }
            o
        })
        .map_err(|e| {
            FindErr::new(
                "invalid_argument",
                format!("{} problem(s) with the filter", e.len()),
                e,
            )
        })
    }

    pub(crate) fn get(&self, args: &Value, who: &Ident) -> CallToolResult {
        let view = args
            .get("view")
            .and_then(Value::as_str)
            .unwrap_or("summary");
        let sel = strs(args.get("fields"));
        let max_bytes = Self::max_bytes(args);
        let cost = args
            .get("cost_hint")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // "Show me" (FT-283): one item id, never a registry or a list
        let show = args.get("show").and_then(Value::as_bool).unwrap_or(false);
        if show {
            let ids = args["ids"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            if ids.len() != 1 || ids[0].as_str().is_some_and(|i| i.starts_with('@')) {
                return error(
                    "invalid_argument",
                    "show puts one item on Flynn's screen: give exactly one item id",
                    json!({}),
                    &[aerr(
                        "/show",
                        "use show with a single item id, not a list or an @registry",
                    )],
                );
            }
        }
        // Item ids, or registry ids (`@system`), in the order asked.
        enum Target {
            Item(u64),
            Registry(String),
            // a comment, link, receipt or claim id a write handed out (FT-998)
            Other(String),
        }
        let mut targets = Vec::new();
        let mut errs = Vec::new();
        for (i, x) in args["ids"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match x.as_str().map(str::trim) {
                Some(r) if r.starts_with('@') => targets.push(Target::Registry(r.to_owned())),
                // the guide's resource address reads as its get id (FT-988)
                Some(crate::wake::GUIDE_URI) => {
                    targets.push(Target::Registry(crate::wake::GUIDE_ID.to_owned()))
                }
                Some(r) if is_other_id(r) => targets.push(Target::Other(r.to_owned())),
                _ => match self.id_arg(x, &format!("/ids/{i}")) {
                    Ok(n) => targets.push(Target::Item(n)),
                    Err(mut e) => {
                        // an id another tool handed out: say where it is read (FT-998)
                        if let Some(h) = x.as_str().and_then(other_id_pointer) {
                            e.message = h.into();
                        }
                        errs.push((x.clone(), e))
                    }
                },
            }
        }
        // the same item or registry asked twice (`FT-1`, `ft-1`, ` FT-1 `,
        // `F-58` and `F-058`) is answered once, where it was first asked (FT-1080)
        let mut seen_items = std::collections::BTreeSet::new();
        let mut seen_regs = std::collections::BTreeSet::new();
        targets.retain(|t| match t {
            Target::Item(n) => seen_items.insert(*n),
            Target::Registry(r) => seen_regs.insert(r.clone()),
            Target::Other(r) => seen_regs.insert(r.to_ascii_lowercase()),
        });
        // a comment, link, receipt or claim id that names no record is told
        // where such ids are read, as an id not understood
        let others: Vec<String> = targets
            .iter()
            .filter_map(|t| match t {
                Target::Other(r) => Some(r.clone()),
                _ => None,
            })
            .collect();
        if !others.is_empty() {
            let gone: Vec<String> = self.store.read(|v, now| {
                others
                    .iter()
                    .filter(|r| self.resolve_other(v, r, now).is_none())
                    .cloned()
                    .collect()
            });
            for r in gone {
                targets.retain(|t| !matches!(t, Target::Other(x) if *x == r));
                let hint = other_id_pointer(&r).unwrap_or_default();
                errs.push((
                    json!(r),
                    ArgError {
                        argument: "/ids".into(),
                        code: "invalid_argument",
                        message: format!("no such record; {hint}"),
                    },
                ));
            }
        }
        // Registries are read before the store, so a slow collector never
        // holds the store's read side.
        // The viewer's reads can start a worker each: at most
        // VIEW_IDS_PER_GET of them per call, the rest answer "busy".
        let mut views = 0usize;
        let registries: BTreeMap<String, Option<Value>> = targets
            .iter()
            .filter_map(|t| match t {
                Target::Registry(r) if r.starts_with("@view/") => {
                    views += 1;
                    Some((
                        r.clone(),
                        if views > crate::view::VIEW_IDS_PER_GET {
                            Some(crate::view::busy_item(r))
                        } else {
                            self.registry_item(r, view, &sel, who, max_bytes)
                        },
                    ))
                }
                Target::Registry(r) => {
                    Some((r.clone(), self.registry_item(r, view, &sel, who, max_bytes)))
                }
                Target::Item(_) | Target::Other(_) => None,
            })
            .collect();
        // a registry that could not answer its query (`@kora/would-haves?..`,
        // FT-1439) is an id not understood
        let refused: Vec<String> = registries
            .iter()
            .filter_map(|(r, j)| {
                let why = j.as_ref()?["fields"]["bad_query"].as_str()?;
                errs.push((
                    json!(r),
                    ArgError {
                        argument: "/ids".into(),
                        code: "invalid_argument",
                        message: why.to_string(),
                    },
                ));
                Some(r.clone())
            })
            .collect();
        targets.retain(|t| !matches!(t, Target::Registry(r) if refused.contains(r)));
        // one id that is not understood no longer refuses the whole batch
        // (FT-579): the others are answered and it is listed under
        // invalid_ids; only a call with nothing understood is refused
        if !errs.is_empty() && targets.is_empty() {
            let errs: Vec<ArgError> = errs.into_iter().map(|(_, e)| e).collect();
            return error(
                "invalid_argument",
                format!("{} id(s) not understood", errs.len()),
                json!({}),
                &errs,
            );
        }
        let invalid: Vec<Value> = errs
            .iter()
            .map(|(x, e)| json!({"id": x, "argument": e.argument, "message": e.message}))
            .collect();
        let mut warnings: Vec<String> = Vec::new();
        if let Some(l) = &sel
            && view == "summary"
        {
            for f in l.iter().filter(|f| WORK_ONLY.contains(&f.as_str())) {
                warnings.push(format!("{f} comes with view work, not summary"));
            }
        }
        let out = self.store.read(|v, now| {
            // unknown names, judged by the kinds of the items asked for (FT-571)
            if let Some(l) = &sel {
                let mut kinds: Vec<String> = Vec::new();
                for t in &targets {
                    if let Target::Item(id) = t
                        && let Some(it) = v.items.get(id)
                        && !kinds.contains(&it.kind)
                    {
                        kinds.push(it.kind.clone());
                    }
                }
                if !kinds.is_empty() {
                    let extra: Vec<&str> = ["state", "held_by"].iter().chain(WORK_ONLY).copied().collect();
                    warnings.extend(self.field_warnings(l, Some(&kinds), &extra));
                }
            }
            let mut items = Vec::new();
            let mut missing = Vec::new();
            let mut voided = Vec::new();
            let mut omitted = Vec::new();
            let mut partial = Vec::new();
            // a history read keeps more back for the notes around the items,
            // so the whole answer stays within max_bytes (FT-1464)
            let mut used = if view == "history" { 400usize } else { 200 };
            let mut cut = false;
            let mut sizes: BTreeMap<&str, usize> = BTreeMap::new();
            let mut scan: Option<Vec<crate::gem_marks::MarkRec>> = None;
            for (k, t) in targets.iter().enumerate() {
                let (label, j) = match t {
                    Target::Registry(r) => match registries.get(r.as_str()).cloned().flatten() {
                        None => {
                            missing.push(json!(r));
                            continue;
                        }
                        Some(mut j) => {
                            // the pages Flynn starred, only when asked for by name
                            if r == crate::gem_pages::INDEX
                                && sel.as_ref().is_some_and(|l| l.iter().any(|f| f == "favourites"))
                            {
                                let all = scan.get_or_insert_with(|| crate::gem_marks::scan(self, v));
                                j["fields"]["favourites"] = json!(crate::gem_marks::favourites(all));
                            }
                            // FT-942: version rows say when in the home zone too
                            if r.starts_with("@codex/versions/")
                                && let Some(rows) = j
                                    .get_mut("fields")
                                    .and_then(|f| f.get_mut("versions"))
                                    .and_then(Value::as_array_mut)
                            {
                                for row in rows {
                                    if let Some(t) = row["at"].as_i64() {
                                        row["t_local"] = json!(self.local(t));
                                    }
                                }
                            }
                            // FT-961: the landing's recent rows say when in the home
                            // zone too (their `at` stays epoch ms)
                            if r == "@codex"
                                && let Some(rows) = j
                                    .get_mut("fields")
                                    .and_then(|f| f.get_mut("recent"))
                                    .and_then(Value::as_array_mut)
                            {
                                for row in rows {
                                    if let Some(t) = row["at"].as_i64() {
                                        row["t_local"] = json!(self.local(t));
                                    }
                                }
                            }
                            // Flynn's marks on a manual page come after it, in their
                            // own part, within what is left of the budget (FT-717)
                            if r.starts_with(crate::gem_pages::PAGE_PREFIX) {
                                // (the key and its comma take 16 bytes more)
                                let room = max_bytes.saturating_sub(used + size_of(&j) + 1 + 16);
                                // one scan of the ledger for the whole call
                                let all = scan.get_or_insert_with(|| crate::gem_marks::scan(self, v));
                                if let Some(m) = crate::gem_marks::marks_on(all, r, room) {
                                    j["flynn_marks"] = m;
                                }
                            }
                            (r.clone(), j)
                        }
                    },
                    Target::Other(raw) => match self.resolve_other(v, raw, now) {
                        Some(j) => (raw.clone(), j),
                        None => {
                            missing.push(json!(raw));
                            continue;
                        }
                    },
                    Target::Item(id) => match v.items.get(id) {
                        None => {
                            missing.push(json!(id_label(self, v, *id)));
                            continue;
                        }
                        // a voided item is not one that never was (FT-631)
                        Some(it) if it.voided => {
                            voided.push(self.voided_row(v, it));
                            continue;
                        }
                        Some(it) => {
                            if cost {
                                for vw in ["summary", "work", "full"] {
                                    *sizes.entry(vw).or_default() += size_of(&self.item_json(v, it, vw, &sel, now));
                                }
                            }
                            let mut j = self.item_json(v, it, view, &sel, now);
                            // who wrote the item's text (FT-168): computed, never stored
                            j["prov"] = json!(self.item_prov(v, it));
                            let label = id_str(self, v, *id);
                            if view == "work" {
                                // the kinds its children are, so the find
                                // that lists them misses none (FT-778)
                                let kinds: std::collections::BTreeSet<&str> = v
                                    .children
                                    .get(&it.id)
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|c| v.items.get(c))
                                    .filter(|c| !c.voided)
                                    .map(|c| c.kind.as_str())
                                    .collect();
                                cap_children(&mut j, &label, &kinds.into_iter().collect::<Vec<_>>());
                            }
                            // computed names asked for by fields come back in
                            // the summary view too, as in work (FT-590)
                            if view == "summary"
                                && let Some(l) = &sel
                            {
                                let schema = self.store.schema();
                                let mut c = Map::new();
                                let mut all: Option<Map<String, Value>> = None;
                                for f in l {
                                    if schema.computes(&it.kind, f) {
                                        let m = all.get_or_insert_with(|| schema.computed(v, it, now));
                                        if let Some(x) = m.get(f) {
                                            c.insert(f.clone(), x.clone());
                                        }
                                    } else if PSEUDO.contains(&f.as_str())
                                        && !["id", "kind", "parent"].contains(&f.as_str())
                                    {
                                        c.insert(f.clone(), self.pseudo(v, it, f, now));
                                    }
                                }
                                if !c.is_empty() {
                                    j["computed"] = Value::Object(c);
                                }
                            }
                            // permanent Portal address (FT-284), only when configured
                            // (the work view says it once for the answer, FT-1014)
                            if view != "work"
                                && view != "full"
                                && let Some(u) = self.portal_url(&label)
                            {
                                j["url"] = json!(u);
                            }
                            (label, j)
                        }
                    },
                };
                let mut j = j;
                if used + size_of(&j) + 1 > max_bytes {
                    // over budget: an item is cut down to what is left (its
                    // body shortened, its lists trimmed) rather than left
                    // out (FT-577, FT-556); the first always, so one call
                    // makes progress. With too little left, a later one is
                    // omitted, to be asked for alone.
                    let room = max_bytes.saturating_sub(used + 1);
                    // a cut item gets its share of what is left, so the
                    // ones after it are not starved (as find shares)
                    let share = room / (targets.len() - k).max(1);
                    if !items.is_empty() && room < MIN_FIT {
                        cut = true;
                        omitted.push(json!(label));
                        continue;
                    }
                    let mut small = j.clone();
                    let fit = share.max(MIN_FIT).min(room.max(MIN_FIT));
                    // a page of rows is cut its own way: it never loses its
                    // place (FT-1439)
                    let cut_one = if small["fields"]["would_haves"].is_array() {
                        fit_page(&mut small, fit)
                    } else {
                        fit_item(&mut small, fit)
                    };
                    if cut_one {
                        if !items.is_empty() && size_of(&small) + 1 > room {
                            // nothing more to cut and still too big
                            cut = true;
                            omitted.push(json!(label));
                            continue;
                        }
                        j = small;
                        cut = true;
                        partial.push(json!(label));
                    } else if !items.is_empty() {
                        cut = true;
                        omitted.push(json!(label));
                        continue;
                    }
                }
                used += size_of(&j) + 1;
                items.push(j);
            }
            cut |= used > max_bytes;
            let any_items = !items.is_empty();
            let mut o = json!({"view": view, "items": items});
            // FT-1014: an item's address is the pattern with its id put in
            if (view == "work" || view == "full")
                && any_items
                && let Some(u) = self.portal_url("{id}")
            {
                o["url_pattern"] = json!(u);
            }
            if !warnings.is_empty() {
                o["warnings"] = json!(warnings);
            }
            if !missing.is_empty() {
                o["not_found"] = json!(missing);
            }
            if !voided.is_empty() {
                o["voided"] = json!(voided);
            }
            if !invalid.is_empty() {
                o["invalid_ids"] = json!(invalid);
            }
            if cut {
                o["truncated"] = json!(true);
                o["omitted_ids"] = json!(omitted);
                if !partial.is_empty() {
                    o["partial_ids"] = json!(partial);
                }
                let mut hint = format!("the byte budget ({max_bytes}) was reached;");
                if !omitted.is_empty() {
                    hint.push_str(" ask for the omitted_ids in a second call;");
                }
                if !partial.is_empty() {
                    hint.push_str(" the partial_ids were cut to fit (each item's cut says what was left out): ask for one alone;");
                }
                hint.push_str(" select fields, use view summary, or raise max_bytes");
                o["narrow"] = json!({"argument": if omitted.is_empty() { "max_bytes" } else { "ids" }, "hint": hint});
            }
            if cost {
                o["cost"] = json!({"view": view, "bytes": size_of(&o), "approx_tokens": size_of(&o) / 4,
                    "by_view_approx_tokens": sizes.iter().map(|(k, n)| (k.to_string(), json!(n / 4))).collect::<Map<_, _>>()});
            }
            o
        });
        if out["items"].as_array().is_some_and(Vec::is_empty)
            && let Some(gone) = out["voided"].as_array().filter(|l| !l.is_empty())
        {
            // every item asked for was voided (or never was): say so, and
            // point at its history and at what it duplicated (FT-631)
            let first = &gone[0];
            let id = first["id"].as_str().unwrap_or_default();
            let mut why = format!("{id} was voided");
            if let Some(r) = first["receipt"].as_str() {
                why.push_str(&format!(" ({r})"));
            }
            if let Some(r) = first["reasons"][0].as_str() {
                why.push_str(&format!(": {r}"));
            }
            if gone.len() > 1 {
                why.push_str(&format!("; {} more voided", gone.len() - 1));
            }
            let mut next = vec![json!({"tool": "history", "arguments": {"id": id},
                "why": "a voided item's history still reads: who voided it, when and why"})];
            if let Some(d) = first["duplicate_of"].as_str() {
                next.push(json!({"tool": "get", "arguments": {"ids": [d]},
                    "why": format!("{id} was marked a duplicate of {d}")}));
            }
            let mut extra = json!({"voided": out["voided"], "legal_next": next});
            if let Some(nf) = out.get("not_found") {
                extra["not_found"] = nf.clone();
            }
            return error("not_found", why, extra, &[]);
        }
        if out["items"].as_array().is_some_and(Vec::is_empty) && out.get("not_found").is_some() {
            let mut extra = json!({"not_found": out["not_found"]});
            if let Some(inv) = out.get("invalid_ids") {
                extra["invalid_ids"] = inv.clone();
            }
            return error("not_found", "none of those items exist", extra, &[]);
        }
        let mut out = out;
        if show && let Some(it) = out["items"].as_array().and_then(|l| l.first()) {
            let id = it["id"].as_str().unwrap_or_default().to_owned();
            let label = ["subject", "title", "name"]
                .iter()
                .find_map(|k| it["fields"][k].as_str())
                .unwrap_or_default()
                .to_owned();
            let (agent, session) = who
                .actor
                .as_ref()
                .map(|a| (a.agent.as_str(), a.session.as_str()))
                .unwrap_or(("", ""));
            out["show"] = match self
                .show
                .as_ref()
                .map(|d| d.request(&id, &label, agent, session))
            {
                Some(crate::show::Outcome::Sent { path }) => json!({"sent": true, "path": path}),
                Some(crate::show::Outcome::Skipped { why }) => json!({"sent": false, "note": why}),
                None => {
                    json!({"sent": false, "note": "this server has no Portal beside it; nothing was sent"})
                }
            };
        }
        let mut r = read_ok(out);
        crate::blobs::add_resource_links(&mut r);
        r
    }

    /// `before`: a marker from an earlier answer's `next_before` (FT-581);
    /// entries older than it are read.
    fn before_arg(args: &Value) -> Result<Option<u64>, CallToolResult> {
        match args.get("before") {
            None => Ok(None),
            Some(b) => match b.as_str().and_then(parse_marker) {
                Some(n) => Ok(Some(n)),
                None => Err(error(
                    "invalid_argument",
                    format!("{b} is not a marker"),
                    json!({}),
                    &[aerr(
                        "/before",
                        "markers look like \"m:120\"; use next_before from the last answer",
                    )],
                )),
            },
        }
    }

    /// The history of many items in one call and one shared byte budget.
    fn history_many(&self, args: &Value) -> CallToolResult {
        if args.get("id").is_some() || args.get("since").is_some() {
            return error(
                "invalid_argument",
                "ids cannot be combined with id or since",
                json!({}),
                &[aerr("", "give ids alone, or one id with since")],
            );
        }
        let before = match Self::before_arg(args) {
            Ok(b) => b,
            Err(e) => return e,
        };
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
        // every text whole, not the diff of a long one (FT-989)
        let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
        let max_bytes = Self::max_bytes(args);
        let mut ids = Vec::new();
        let mut errs = Vec::new();
        for (i, x) in args["ids"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match self.id_arg(x, &format!("/ids/{i}")) {
                Ok(n) if !ids.contains(&n) => ids.push(n),
                Ok(_) => {} // the same item twice is answered once
                Err(e) => errs.push(e),
            }
        }
        if !errs.is_empty() {
            return error(
                "invalid_argument",
                format!("{} id(s) not understood", errs.len()),
                json!({}),
                &errs,
            );
        }
        let out = self.store.read(|v, _| {
            // a voided item's history reads here as it does by id (FT-632)
            let (known, missing): (Vec<u64>, Vec<u64>) =
                ids.iter().partition(|i| v.items.contains_key(i));
            let missing: Vec<Value> = missing.iter().map(|i| json!(id_label(self, v, *i))).collect();
            if known.is_empty() {
                return Ok(json!({"items": [], "not_found": missing}));
            }
            let labels: Vec<String> = known.iter().map(|i| id_str(self, v, *i)).collect();
            // everything the wrapper can hold, at its largest: what is left is
            // the budget for the items themselves
            let skeleton = size_of(&json!({"items": [], "marker": marker_text(head_marker(v)),
                "not_found": missing, "omitted_ids": labels, "truncated": true,
                "narrow": {"argument": "ids", "hint": HISTORY_HINT}}));
            if skeleton > max_bytes {
                return Err(skeleton);
            }
            let mut remaining = max_bytes - skeleton;
            let mut items = Vec::new();
            let mut omitted = Vec::new();
            let mut cut = false;
            let n = known.len();
            for (k, id) in known.iter().enumerate() {
                let it = &v.items[id];
                // newest first, as for one item
                let mut all = self.item_entries(v, it);
                // older than a cursor from an earlier answer (FT-581)
                all.retain(|(s, _)| before.is_none_or(|b| *s < b));
                all.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
                if full {
                    all.iter_mut().for_each(|(_, j)| self.expand_full(v, j));
                }
                let total = all.len();
                // an item with no entries at all, at its largest
                let base = size_of(&json!({"id": labels[k], "total": 99_999, "shown": 99_999, "entries": [], "truncated": true, "voided": true, "next_before": "m:18446744073709551615"})) + 1;
                if remaining < base {
                    // the budget cannot afford this item: name it, ask for it alone
                    cut = true;
                    omitted.push(json!(labels[k]));
                    continue;
                }
                let share = (remaining / (n - k))
                    .max(MIN_ITEM_BYTES.min(remaining))
                    .min(remaining);
                let mut rows = Vec::new();
                let mut used = base;
                let mut item_cut = false;
                for (_, j) in all.into_iter().take(limit) {
                    let sz = size_of(&j) + 1;
                    if used + sz > share {
                        item_cut = true;
                        break;
                    }
                    used += sz;
                    rows.push(j);
                }
                // not even the newest row fits: with no cursor to go on from,
                // the item is asked for again (FT-1466)
                if rows.is_empty() && total > 0 {
                    cut = true;
                    omitted.push(json!(labels[k]));
                    continue;
                }
                item_cut |= total > rows.len();
                let oldest = rows.iter().filter_map(|r| r["seq"].as_u64()).min();
                let mut o = json!({"id": labels[k], "total": total, "shown": rows.len(), "entries": rows});
                if it.voided {
                    o["voided"] = json!(true);
                }
                if item_cut {
                    o["truncated"] = json!(true);
                    // the cursor to the older entries of this item (FT-581)
                    if let Some(s) = oldest {
                        o["next_before"] = json!(format!("m:{s}"));
                    }
                    cut = true;
                }
                remaining = remaining.saturating_sub(size_of(&o) + 1);
                items.push(o);
            }
            let mut o = json!({"items": items, "marker": marker_text(head_marker(v))});
            if !missing.is_empty() {
                o["not_found"] = json!(missing);
            }
            if !omitted.is_empty() {
                o["omitted_ids"] = json!(omitted);
            }
            if cut {
                o["truncated"] = json!(true);
                o["narrow"] = json!({"argument": "ids", "hint": HISTORY_HINT});
            }
            Ok(o)
        });
        let out = match out {
            Ok(o) => o,
            Err(min) => {
                return error(
                    "invalid_argument",
                    format!(
                        "max_bytes {max_bytes} is too small for {} ids; the minimum is {min}",
                        ids.len()
                    ),
                    json!({"minimum_max_bytes": min}),
                    &[aerr(
                        "/max_bytes",
                        format!("use at least {min} for these ids, or send fewer"),
                    )],
                );
            }
        };
        if out["items"].as_array().is_some_and(Vec::is_empty) && out.get("omitted_ids").is_none() {
            return error(
                "not_found",
                "none of those items exist",
                json!({"not_found": out["not_found"]}),
                &[],
            );
        }
        read_ok(out)
    }

    pub(crate) fn history(&self, args: &Value) -> CallToolResult {
        if args.get("digest").and_then(Value::as_bool) == Some(true)
            && ["id", "ids", "before"]
                .iter()
                .any(|k| args.get(*k).is_some())
        {
            return error(
                "invalid_argument",
                "digest sums up the feed; it does not take id, ids or before",
                json!({}),
                &[aerr(
                    "/digest",
                    "send digest with since (or alone), without id, ids or before",
                )],
            );
        }
        if args.get("ids").is_some() {
            return self.history_many(args);
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
        // every text whole, not the diff of a long one (FT-989)
        let full = args.get("full").and_then(Value::as_bool).unwrap_or(false);
        let max_bytes = args
            .get("max_bytes")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_MAX_BYTES);
        // a stored file's own history: who sent it, when, where it is attached
        // (FT-1005)
        if let Some(h) = args
            .get("id")
            .and_then(Value::as_str)
            .and_then(blob_hash_of)
        {
            return self.blob_history(&h, limit);
        }
        let id = match args.get("id") {
            None => None,
            Some(x) => match self.id_arg(x, "/id") {
                Ok(n) => Some(n),
                Err(e) => return error("invalid_argument", e.message.clone(), json!({}), &[e]),
            },
        };
        let since = match args.get("since").and_then(Value::as_str) {
            None => None,
            Some(s) => match self.since_arg(s) {
                Some(n) => Some(n),
                None => {
                    return error(
                        "invalid_argument",
                        format!("{s:?} is not a marker or a time"),
                        json!({}),
                        &[aerr("/since", SINCE_SHAPES)],
                    );
                }
            },
        };
        // a marker past the head was never handed out: refused as brief
        // refuses it, not answered with an empty feed (FT-885)
        if let Some(n) = since {
            let head = self.store.read(|v, _| head_marker(v));
            let ahead = if head == BEFORE_FIRST {
                n > 0
            } else {
                n > head
            };
            if n != BEFORE_FIRST && ahead {
                let head_text = marker_text(head);
                return error(
                    "invalid_argument",
                    format!(
                        "marker {} is ahead of the head {head_text}; use a marker a brief or history returned",
                        marker_text(n)
                    ),
                    json!({"head": head_text}),
                    &[aerr("/since", "use a marker a brief or history returned")],
                );
            }
        }
        let digest = args.get("digest").and_then(Value::as_bool).unwrap_or(false);
        if digest {
            return self.history_digest(since, limit, max_bytes);
        }
        let before = match Self::before_arg(args) {
            Ok(b) => b,
            Err(e) => return e,
        };
        if before.is_some() && (id.is_none() || since.is_some()) {
            return error(
                "invalid_argument",
                "before pages back through one item (id or ids); since walks forward: pass one",
                json!({}),
                &[aerr("/before", "send before with id or ids, without since")],
            );
        }
        let in_range =
            |s: u64| since.is_none_or(|m| s >= first_unseen(m)) && before.is_none_or(|b| s < b);
        let schema = self.store.schema().clone();
        let out = self.store.read(|v, _| {
            let mut all: Vec<(u64, Value)> = Vec::new();
            let mut consider = |it: &ItemState| {
                for h in &it.history {
                    if in_range(h.seq) {
                        all.push((h.seq, self.hist_json_pub(v, it.id, h)));
                    }
                }
            };
            match id {
                Some(i) => match v.items.get(&i) {
                    Some(it) => consider(it),
                    None => return Err(()),
                },
                // the whole feed leaves out a quiet kind (a mark, FT-715);
                // its own history is read by id
                None => v
                    .items
                    .values()
                    .filter(|it| !schema.quiet(&it.kind))
                    .for_each(&mut consider),
            }
            // links others made to it are its history too (FT-897)
            if let Some(i) = id {
                all.extend(
                    self.inbound_link_rows(v, i)
                        .into_iter()
                        .filter(|(s, _)| in_range(*s)),
                );
            }
            // comments are entries too, as brief shows them (FT-580): in full
            // for one item, cut short in the whole feed
            let comments: Vec<&Comment> = match id {
                Some(i) => v.comments.get(&i).into_iter().flatten().collect(),
                None => v
                    .comments
                    .values()
                    .flatten()
                    .filter(|c| v.items.get(&c.item).is_none_or(|it| !schema.quiet(&it.kind)))
                    .collect(),
            };
            // claims and releases are entries too (FT-767)
            for (seq, item, j) in self.claim_rows(v, id) {
                if in_range(seq) && v.items.get(&item).is_some_and(|it| id.is_some() || !schema.quiet(&it.kind)) {
                    all.push((seq, j));
                }
            }
            // an upload is an entry of the whole feed too (FT-1005)
            if id.is_none() {
                for (seq, row) in self.upload_rows(v, None) {
                    if in_range(seq) {
                        all.push((seq, row));
                    }
                }
            }
            let cut_to = id.is_none().then_some(FEED_COMMENT_CHARS);
            for c in comments {
                if in_range(c.seq) {
                    all.push((c.seq, self.comment_row(v, c, cut_to)));
                }
            }
            // one item without since: newest first; a feed (from the start or since): oldest first
            let newest_first = id.is_some() && since.is_none();
            if newest_first {
                all.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
            } else {
                all.sort_by_key(|(s, _)| *s);
            }
            if full {
                all.iter_mut().for_each(|(_, j)| self.expand_full(v, j));
            }
            let total = all.len();
            let mut rows = Vec::new();
            let mut used = 200;
            let mut cut = false;
            // rows of one write share a seq (a claim on many items has a row
            // per item) and the cursor is a seq, so they go out together or
            // not at all; the first group of a page always goes whole (FT-1463)
            let mut page = all.into_iter().peekable();
            while rows.len() < limit
                && let Some((seq, j)) = page.next()
            {
                let mut group = vec![j];
                while let Some((_, j)) = page.next_if(|(s, _)| *s == seq) {
                    group.push(j);
                }
                let n: usize = group.iter().map(|j| size_of(j) + 1).sum();
                let too_big = used + n > max_bytes;
                if !rows.is_empty() && (too_big || rows.len() + group.len() > limit) {
                    cut |= too_big;
                    break;
                }
                used += n;
                rows.extend(group);
            }
            cut |= used > max_bytes;
            let last = rows.iter().filter_map(|r| r["seq"].as_u64()).max();
            let first = rows.iter().filter_map(|r| r["seq"].as_u64()).min();
            let mut o = json!({"total": total, "shown": rows.len(), "entries": rows, "marker": marker_text(head_marker(v))});
            // the cursor follows the order (FT-581): oldest first walks on
            // with next_since, one item newest first walks back with next_before
            if !newest_first && let Some(l) = last {
                o["next_since"] = json!(format!("m:{l}"));
            }
            if cut || total > rows.len() {
                o["truncated"] = json!(true);
                o["narrow"] = if newest_first {
                    if let Some(f) = first {
                        o["next_before"] = json!(format!("m:{f}"));
                    }
                    json!({"argument": "before", "hint": "ask with before set to next_before for older entries, or raise limit"})
                } else if id.is_some() {
                    json!({"argument": "since", "hint": "ask with since set to next_since for the following entries, or raise limit"})
                } else {
                    json!({"argument": "since", "hint": "ask with since set to next_since for the following entries, or pass id for one item"})
                };
            }
            Ok(o)
        });
        match out {
            Ok(o) => read_ok(o),
            Err(()) => error("not_found", "that item does not exist", json!({}), &[]),
        }
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The feed row of one stored file (FT-1005).
    fn upload_row(&self, b: &flynnos_items::model::BlobState) -> Value {
        json!({"seq": b.seq, "op": "upload", "blob": format!("blob:sha256:{}", b.hash),
            "size": b.size, "mime": b.mime, "agent": b.meta.agent, "session": b.meta.session,
            "t": b.meta.t, "t_local": self.local(b.meta.t), "receipt": format!("rc-{}", b.meta.rc)})
    }

    /// Every upload as feed rows (FT-1005): one row per file per upload
    /// call, with the name it was sent under, so a second upload of the same
    /// bytes under a new name leaves its own row (`reupload`). `only` keeps
    /// the rows of one file. A file recorded without such a call keeps its
    /// own row.
    fn upload_rows(&self, v: &View, only: Option<&str>) -> Vec<(u64, Value)> {
        let mut rows = Vec::new();
        let mut covered = std::collections::BTreeSet::new();
        for j in v.journal.values() {
            if j.blob.str("op").as_deref() != Some("upload") {
                continue;
            }
            let mut seen = std::collections::BTreeSet::new();
            for uri in j
                .blob
                .at("blobs")
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let hash = uri.strip_prefix("blob:sha256:").unwrap_or(uri);
                if only.is_some_and(|h| h != hash) || !seen.insert(hash.to_owned()) {
                    continue;
                }
                let Some(b) = v.blobs.get(hash) else { continue };
                covered.insert(hash.to_owned());
                let new_here = b.meta.rc == j.no;
                let mut row = self.upload_row(b);
                row["seq"] = json!(if new_here { b.seq } else { j.first_seq });
                if let Some(n) = j.blob.get("names").and_then(|m| m.get(uri).cloned()) {
                    row["filename"] = n;
                }
                if !new_here {
                    row["reupload"] = json!(true);
                    row["agent"] = json!(j.meta.agent);
                    row["session"] = json!(j.meta.session);
                    row["t"] = json!(j.meta.t);
                    row["t_local"] = json!(self.local(j.meta.t));
                    row["receipt"] = json!(format!("rc-{}", j.no));
                }
                let seq = row["seq"].as_u64().unwrap_or(0);
                rows.push((seq, row));
            }
        }
        for b in v.blobs.values().filter(|b| !covered.contains(&b.hash)) {
            if only.is_none_or(|h| h == b.hash) {
                rows.push((b.seq, self.upload_row(b)));
            }
        }
        for (_, row) in &mut rows {
            let hash = row["blob"]
                .as_str()
                .and_then(|b| b.strip_prefix("blob:sha256:"));
            if let Some(t) = hash.and_then(|h| v.forgotten_at(h)) {
                row["forgotten"] = json!({"at": t});
            }
        }
        rows
    }

    /// `history {id:"blob:sha256:<hex>"}`: the upload, then each attach and
    /// detach of that file, oldest first (FT-1005).
    fn blob_history(&self, hash: &str, limit: usize) -> CallToolResult {
        let out = self.store.read(|v, _| {
            v.blobs.get(hash)?;
            let mut rows: Vec<(u64, Value)> = self.upload_rows(v, Some(hash));
            for r in v.links.records().filter(|r| {
                r.ty == flynnos_items::model::ATTACHMENT
                    && matches!(&r.to, flynnos_links::Ref::Blob(h) if h == hash)
            }) {
                let name = r
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("filename"))
                    .cloned()
                    .unwrap_or(Value::Null);
                rows.push((r.seq, json!({"seq": r.seq, "op": "attach", "item": r.from.to_string(),
                    "filename": name, "lk": r.display(), "agent": r.by, "session": r.session,
                    "t": r.at, "t_local": self.local(r.at)})));
                if let Some(x) = &r.removed {
                    rows.push((x.seq, json!({"seq": x.seq, "op": "detach", "item": r.from.to_string(),
                        "filename": name, "lk": r.display(), "agent": x.by,
                        "t": x.at, "t_local": self.local(x.at)})));
                }
            }
            rows.sort_by_key(|(s, _)| *s);
            let total = rows.len();
            let entries: Vec<Value> = rows.into_iter().take(limit).map(|(_, j)| j).collect();
            let mut out = json!({"blob": format!("blob:sha256:{hash}"), "total": total, "shown": entries.len(), "entries": entries});
            if let Some(t) = v.forgotten_at(hash) {
                out["forgotten"] = json!({"at": t, "at_local": self.local(t)});
            }
            Some(out)
        });
        match out {
            Some(o) => read_ok(o),
            None => error(
                "not_found",
                "no file with that hash was ever uploaded",
                json!({}),
                &[],
            ),
        }
    }

    /// `history {digest:true}` (FT-947): what changed since a marker,
    /// one row per item (subject, how many entries, which ops, status from
    /// and to, closed or created), newest change last. Checkpoints and
    /// quiet kinds are left out.
    fn history_digest(&self, since: Option<u64>, limit: usize, max_bytes: usize) -> CallToolResult {
        use flynnos_items::model::Event;
        let schema = self.store.schema().clone();
        let in_range = |s: u64| since.is_none_or(|m| s >= first_unseen(m));
        let o = self.store.read(|v, _| {
            // item -> (last seq, row)
            let mut rows: BTreeMap<u64, (u64, Map<String, Value>)> = BTreeMap::new();
            let skip = |it: &ItemState| schema.quiet(&it.kind) || DIGEST_SKIP.contains(&it.kind.as_str());
            fn bump<'a>(
                rows: &'a mut BTreeMap<u64, (u64, Map<String, Value>)>,
                id: u64,
                seq: u64,
                op: &str,
                init: impl FnOnce() -> Map<String, Value>,
            ) -> &'a mut Map<String, Value> {
                let (last, r) = rows.entry(id).or_insert_with(|| (seq, init()));
                *last = (*last).max(seq);
                r["n"] = json!(r.get("n").and_then(Value::as_u64).unwrap_or(0) + 1);
                let c = r["ops"][op].as_u64().unwrap_or(0) + 1;
                r["ops"][op] = json!(c);
                r
            }
            let init = |it: &ItemState| {
                let mut m = Map::new();
                m.insert("id".into(), json!(id_str(self, v, it.id)));
                m.insert("kind".into(), json!(it.kind));
                m.insert("subject".into(), title_of(it));
                m.insert("n".into(), json!(0));
                m.insert("ops".into(), json!({}));
                m
            };
            for it in v.items.values().filter(|it| !skip(it)) {
                for h in it.history.iter().filter(|h| in_range(h.seq)) {
                    let r = bump(&mut rows, it.id, h.seq, h.ev.name(), || init(it));
                    match &h.ev {
                        Event::Created { fields, .. } => {
                            r.insert("created".into(), json!(true));
                            if let Some(st) = fields.get("status") {
                                r.insert("status".into(), json!({"to": st}));
                            }
                        }
                        Event::Patched { set, before, .. } => {
                            if let Some(to) = set.get("status") {
                                // an item made in the window had no status
                                // before it: only `to`
                                let from = if r.contains_key("created") {
                                    None
                                } else {
                                    Some(
                                        r.get("status")
                                            .and_then(|x| x.get("from").cloned())
                                            .or_else(|| before.get("status").cloned())
                                            .unwrap_or(Value::Null),
                                    )
                                };
                                let st = match from {
                                    Some(f) => json!({"from": f, "to": to}),
                                    None => json!({"to": to}),
                                };
                                r.insert("status".into(), st);
                            }
                        }
                        Event::Closed { resolution } => {
                            r.remove("reopened");
                            r.insert(
                                "closed".into(),
                                json!(resolution.clone().unwrap_or_else(|| "closed".into())),
                            );
                        }
                        Event::Voided {} => {
                            r.insert("voided".into(), json!(true));
                        }
                        Event::Unvoided {} => {
                            r.remove("voided");
                            r.insert("unvoided".into(), json!(true));
                        }
                        Event::Reopened { .. } => {
                            r.remove("closed");
                            r.insert("reopened".into(), json!(true));
                        }
                        _ => {}
                    }
                }
            }
            for c in v.comments.values().flatten().filter(|c| in_range(c.seq)) {
                if let Some(it) = v.items.get(&c.item).filter(|it| !skip(it)) {
                    bump(&mut rows, it.id, c.seq, "comment", || init(it));
                }
            }
            let mut all: Vec<(u64, Map<String, Value>)> = rows.into_values().collect();
            all.sort_by_key(|(s, _)| *s);
            let total = all.len();
            let mut out = Vec::new();
            let mut used = 300;
            let mut cut = false;
            for (_, r) in all.into_iter().take(limit) {
                let j = Value::Object(r);
                let n = size_of(&j) + 1;
                if used + n > max_bytes && !out.is_empty() {
                    cut = true;
                    break;
                }
                used += n;
                out.push(j);
            }
            let mut o = json!({"digest": true, "total": total, "shown": out.len(), "items": out,
                "marker": marker_text(head_marker(v))});
            if let Some(m) = since {
                o["since"] = json!(marker_text(m));
            }
            if cut || total > out.len() {
                // a later since would leave out the earlier entries of the
                // items not shown, so the way on is a bigger answer
                o["truncated"] = json!(true);
                o["narrow"] = json!({"argument": "limit", "hint": "rows are oldest change first; raise limit or max_bytes for the rest"});
            }
            o
        });
        read_ok(o)
    }

    /// A `since` argument as a marker (FT-962): a marker (`m:120`), or a
    /// home-zone date (`2026-12-16`, from its start) or time
    /// (`2026-12-16T09:00`, an offset allowed), read as the marker just
    /// before the first write at or after it.
    pub(crate) fn since_arg(&self, s: &str) -> Option<u64> {
        if let Some(m) = parse_marker(s) {
            return Some(m);
        }
        let ms = time_ms("since", &json!(s), &self.cfg.time_zone, false)
            .ok()?
            .as_i64()?;
        Some(
            self.store
                .read(|v, _| match v.journal.values().find(|j| j.meta.t >= ms) {
                    Some(j) if j.first_seq == 0 => BEFORE_FIRST,
                    Some(j) => j.first_seq - 1,
                    None => head_marker(v),
                }),
        )
    }

    /// A row shown as a diff, with every text whole again (FT-989).
    fn expand_full(&self, v: &View, row: &mut Value) {
        // only a row compact_long_text cut: text is an object and full is set
        // (a comment row's text is a string)
        if !row["text"].is_object() || row.get("full").is_none() || row["inbound"] == true {
            return;
        }
        let Ok(id) = self.id_arg(&row["id"], "") else {
            return;
        };
        let seq = row["seq"].as_u64();
        let Some(h) = v
            .items
            .get(&id)
            .and_then(|it| it.history.iter().find(|h| Some(h.seq) == seq))
        else {
            return;
        };
        // put back only the whole texts; every other key stays as shown
        let whole = self.hist_json_raw(v, id, h);
        for side in ["from", "to"] {
            if let Some(x) = whole.get(side) {
                row[side] = x.clone();
            }
        }
        if let Some(o) = row.as_object_mut() {
            o.remove("text");
            o.remove("full");
        }
    }

    /// One item's whole timeline, unsorted: its own events, its comments
    /// (FT-580) and its claims and releases (FT-767). `history` by id or
    /// ids and `get` view history read the same entries (FT-896).
    pub(crate) fn item_entries(&self, v: &View, it: &ItemState) -> Vec<(u64, Value)> {
        let mut all: Vec<(u64, Value)> = it
            .history
            .iter()
            .map(|h| (h.seq, self.hist_json_pub(v, it.id, h)))
            .collect();
        all.extend(
            v.comments
                .get(&it.id)
                .into_iter()
                .flatten()
                .map(|c| (c.seq, self.comment_row(v, c, None))),
        );
        all.extend(
            self.claim_rows(v, Some(it.id))
                .into_iter()
                .map(|(s, _, j)| (s, j)),
        );
        all.extend(self.inbound_link_rows(v, it.id));
        all
    }

    /// Links made or removed on another item that point at `id` (FT-897):
    /// the source's entry, told from this end (`id` is this item, `from`
    /// the item the link starts at). A link from an item to itself is in
    /// its own history already.
    pub(crate) fn inbound_link_rows(&self, v: &View, id: u64) -> Vec<(u64, Value)> {
        use flynnos_items::model::id_of_ref;
        let mut out = Vec::new();
        for r in v.links.records() {
            if id_of_ref(&r.to) != Some(id) {
                continue;
            }
            let Some(from) = id_of_ref(&r.from).filter(|f| *f != id) else {
                continue;
            };
            let Some(src) = v.items.get(&from) else {
                continue;
            };
            let seqs = [Some(r.seq), r.removed.as_ref().map(|x| x.seq)];
            // each ledger record has its own seq; the event kind is checked
            // too, so no other entry of the source is ever relabelled
            for h in src.history.iter().filter(|h| {
                seqs.contains(&Some(h.seq))
                    && matches!(
                        h.ev,
                        flynnos_items::model::Event::LinkAdded { .. }
                            | flynnos_items::model::Event::LinkRemoved { .. }
                    )
            }) {
                let mut j = self.hist_json_pub(v, from, h);
                j["id"] = json!(id_str(self, v, id));
                j["from"] = json!(id_str(self, v, from));
                j["inbound"] = json!(true);
                if let Some(o) = j.as_object_mut() {
                    // the version is the source item's, not this one's
                    o.remove("v");
                }
                out.push((h.seq, j));
            }
        }
        out
    }

    /// A comment as a history entry (FT-580): the same shape brief's
    /// changes show, with its number and receipt; `cut` shortens the body.
    fn comment_row(&self, v: &View, c: &Comment, cut: Option<usize>) -> Value {
        let mut o = json!({"seq": c.seq, "op": "comment", "comment": format!("cm-{}", c.no), "t": c.meta.t,
            "t_local": self.local(c.meta.t), "agent": c.meta.agent, "session": c.meta.session,
            "receipt": format!("rc-{}", c.meta.rc), "id": id_str(self, v, c.item), "body": c.body});
        if let Some(n) = cut
            && c.body.chars().count() > n
        {
            o["body"] = json!(c.body.chars().take(n).collect::<String>());
            o["body_cut"] = json!(true);
        }
        o
    }

    /// Claims and their releases as history entries (FT-767): a row per
    /// item a claim held, with its note, and one for a holder's release,
    /// with its reason. Engine holds are internal and left out; the owner
    /// ending a claim is already in each item's own history.
    fn claim_rows(&self, v: &View, only: Option<u64>) -> Vec<(u64, u64, Value)> {
        let mut out = Vec::new();
        for c in v.claims.values() {
            if flynnos_items::store::is_engine_hold(c) {
                continue;
            }
            for &item in c.items.keys() {
                if only.is_some_and(|o| o != item) || !v.items.contains_key(&item) {
                    continue;
                }
                let claim = format!("cl-{}", c.no);
                let mut o = json!({"seq": c.seq, "op": "claim", "t": c.acquired_ms,
                    "t_local": self.local(c.acquired_ms), "agent": c.holder.agent,
                    "session": c.holder.session, "receipt": format!("rc-{}", c.rc),
                    "id": id_str(self, v, item), "claim": claim});
                if let Some(n) = &c.note {
                    o["note"] = json!(n);
                }
                out.push((c.seq, item, o));
                if let Some(e) = &c.ended
                    && !e.owner
                {
                    let mut r = json!({"seq": e.seq, "op": "release", "t": e.meta.t,
                        "t_local": self.local(e.meta.t), "agent": e.meta.agent,
                        "session": e.meta.session, "receipt": format!("rc-{}", e.meta.rc),
                        "id": id_str(self, v, item), "claim": claim});
                    if let Some(x) = &e.reason {
                        r["reasons"] = json!([x]);
                    }
                    out.push((e.seq, item, r));
                }
            }
        }
        out
    }

    /// What `get` says about a voided item (FT-631): when, by whom, with
    /// what receipt and reasons, and what it duplicated if a link says so.
    fn voided_row(&self, v: &View, it: &ItemState) -> Value {
        let mut o = json!({"id": id_str(self, v, it.id)});
        if let Some(h) = it
            .history
            .iter()
            .rev()
            .find(|h| matches!(h.ev, flynnos_items::model::Event::Voided {}))
        {
            let j = self.hist_json_pub(v, it.id, h);
            for k in ["receipt", "t_local", "agent", "reasons"] {
                if let Some(x) = j.get(k) {
                    o[k] = x.clone();
                }
            }
        }
        if let Some(l) = it
            .links
            .iter()
            .find(|l| l.ty == "duplicates" && v.items.contains_key(&l.to))
        {
            o["duplicate_of"] = json!(id_str(self, v, l.to));
        }
        o
    }
}

/// The hash of a file id, `blob:sha256:<64 hex>` or the bare hex (FT-1005).
fn blob_hash_of(s: &str) -> Option<String> {
    let h = s.trim().strip_prefix("blob:sha256:").unwrap_or(s.trim());
    (h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| h.to_ascii_lowercase())
}

/// `cm-n`, `LK-n`, `rc-n` or `cl-n`: an id a write hands out (FT-998).
fn is_other_id(raw: &str) -> bool {
    raw.trim().split_once('-').is_some_and(|(p, n)| {
        !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && ["cm", "lk", "rc", "cl"].contains(&p.to_ascii_lowercase().as_str())
    })
}

fn id_label<S: disc::Store>(core: &Core<S>, v: &View, id: u64) -> String
where
    S::Error: std::fmt::Debug,
{
    if v.items.contains_key(&id) {
        id_str(core, v, id)
    } else {
        format!("{} (no such item)", flynnos_items::ids::display(id))
    }
}

/// Where an id that the tools hand out, but `get` does not read, is read
/// (FT-998): a comment, link, receipt, claim or device job.
pub(crate) fn other_id_pointer(raw: &str) -> Option<&'static str> {
    let (p, n) = raw.trim().split_once('-')?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(match p.to_ascii_lowercase().as_str() {
        "cm" => {
            "a cm- id is a comment, not an item: read it in the history of its item (history {\"id\":\"FT-n\"}, op comment, no = the number) or in get view work (comments.last)"
        }
        "lk" => {
            "an LK- id is a link, not an item: it shows in links and linked_from of both ends (get view work) and in their history (op link, link.lk)"
        }
        "rc" => {
            "an rc- id is a write receipt, not an item: history entries carry it as receipt; the write's answer listed the items it touched"
        }
        "cl" => {
            "a cl- id is a claim, not an item: get view work shows it as claim on each item it holds, and history shows op claim"
        }
        "j" => {
            "a J- id is a device job, not an item: read it with device {\"do\":\"check\",\"job\":\"J-n\"}"
        }
        _ => return None,
    })
}

/// Days since 1970-01-01 for a civil date (proleptic Gregorian).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Home-zone wall-clock `y-m-d h:mi:s` as ms since 1970 UTC.
fn zoned_ms(
    zone: &flynnos_platform::HomeZone,
    civil: (i64, i64, i64),
    hms: (i64, i64, i64),
) -> i64 {
    let wall =
        (days_from_civil(civil.0, civil.1, civil.2) * 86_400 + hms.0 * 3600 + hms.1 * 60 + hms.2)
            * 1000;
    // the offset at the wall time read as UTC, then once more at the result
    let first = wall - i64::from(zone.offset_seconds(wall)) * 1000;
    wall - i64::from(zone.offset_seconds(first)) * 1000
}

/// One `updated` or `created` bound as ms: a number (ms since 1970 UTC), a home-zone date
/// (`2026-12-01`, the whole day), a home-zone `2026-12-01T09:30[:00]`, or a
/// time with its offset as find rows give it (`2026-12-01T09:30:00.250-07:00`).
/// `end` makes a bare date mean the last ms of that day (for lte and gt).
pub(crate) fn time_ms(
    key: &str,
    w: &Value,
    zone: &flynnos_platform::HomeZone,
    end: bool,
) -> Result<Value, String> {
    let bad = || {
        format!(
            "{key} takes ms since 1970, a date like 2026-12-01 or a time like 2026-12-01T09:30-07:00 (home zone {}), got {w}",
            zone.name()
        )
    };
    let Some(s) = w.as_str() else {
        return if w.is_number() {
            Ok(w.clone())
        } else {
            Err(bad())
        };
    };
    // digits only: no sign, so `--5:00` or `+2026` is refused (FT-780)
    let num = |t: &str| {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse::<i64>().ok())
            .flatten()
    };
    let (date, time) = match s.split_once(['T', ' ']) {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut dp = date.split('-');
    let (Some(y), Some(m), Some(d), None) = (
        dp.next().and_then(num),
        dp.next().and_then(num),
        dp.next().and_then(num),
        dp.next(),
    ) else {
        return Err(bad());
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1970..=9999).contains(&y) {
        return Err(bad());
    }
    // no 31 November or 29 February in a common year (FT-937)
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d > month_days {
        return Err(format!(
            "{key}: {s:?} is not a date: that month has {month_days} days"
        ));
    }
    let ms = match time {
        None => {
            let day = zoned_ms(zone, (y, m, d), (0, 0, 0));
            if end {
                zoned_ms(zone, (y, m, d + 1), (0, 0, 0)) - 1
            } else {
                day
            }
        }
        Some(t) => {
            // an offset (`Z`, `-07:00`) as find rows and t_local give it
            // (FT-605); without one the time is the home zone's
            let (t, off) = match t.find(['Z', 'z', '+', '-']) {
                Some(i) => (&t[..i], Some(&t[i..])),
                None => (t, None),
            };
            let off_min = match off {
                None => None,
                Some("Z" | "z") => Some(0),
                Some(o) => {
                    let sign = if o.starts_with('-') { -1 } else { 1 };
                    let (oh, om) = o[1..].split_once(':').unwrap_or((&o[1..], "00"));
                    match (num(oh), num(om)) {
                        (Some(h), Some(mi))
                            if oh.len() <= 2 && om.len() == 2 && h <= 23 && mi <= 59 =>
                        {
                            Some(sign * (h * 60 + mi))
                        }
                        _ => {
                            return Err(format!(
                                "{key}: the offset {o:?} in {s:?} is not one like -07:00, +05:30 or Z"
                            ));
                        }
                    }
                }
            };
            let mut tp = t.split(':');
            let (Some(h), Some(mi)) = (tp.next().and_then(num), tp.next().and_then(num)) else {
                return Err(bad());
            };
            // seconds may carry a fraction: milliseconds
            let (sec, frac) = match tp.next() {
                None => (Some(0), 0),
                Some(x) => match x.split_once('.') {
                    None => (num(x), 0),
                    Some((s, f))
                        if !f.is_empty()
                            && f.len() <= 9
                            && f.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        let ms = format!("{f:0<3}")[..3].parse::<i64>().unwrap_or(0);
                        (num(s), ms)
                    }
                    Some(_) => return Err(bad()),
                },
            };
            let sec = sec.ok_or_else(bad)?;
            if tp.next().is_some() || h > 23 || mi > 59 || sec > 59 {
                return Err(bad());
            }
            let base = match off_min {
                Some(o) => {
                    (days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60 + sec - o * 60) * 1000
                }
                None => zoned_ms(zone, (y, m, d), (h, mi, sec)),
            };
            base + frac
        }
    };
    Ok(json!(ms))
}

/// Is `w` a bare date (`2026-12-01`, no time): a whole day?
fn is_day(w: &Value) -> bool {
    w.as_str().is_some_and(|s| !s.contains(['T', ' ']))
}

/// Rewrite an `updated` or `created` filter so every bound is ms. A bare
/// date with eq (or alone) means that whole home-zone day, ne any other day
/// (FT-570): they become the reader's own `_within` / `_outside`.
pub(crate) fn norm_time(
    key: &str,
    f: &Value,
    zone: &flynnos_platform::HomeZone,
) -> Result<Value, String> {
    let day = |w: &Value| -> Result<Value, String> {
        Ok(json!([
            time_ms(key, w, zone, false)?,
            time_ms(key, w, zone, true)?
        ]))
    };
    let Some(ops) = f.as_object() else {
        return if is_day(f) {
            Ok(json!({"_within": day(f)?}))
        } else {
            time_ms(key, f, zone, false)
        };
    };
    let mut o = Map::new();
    for (op, w) in ops {
        let (op, v) = match op.as_str() {
            "eq" if is_day(w) => ("_within", day(w)?),
            "ne" if is_day(w) => ("_outside", day(w)?),
            "gt" | "lte" => (op.as_str(), time_ms(key, w, zone, true)?),
            "gte" | "lt" | "eq" | "ne" => (op.as_str(), time_ms(key, w, zone, false)?),
            "exists" => (op.as_str(), w.clone()),
            other => {
                return Err(format!(
                    "{key} takes gt, gte, lt, lte, eq, ne or exists, not {other}"
                ));
            }
        };
        o.insert(op.to_owned(), v);
    }
    Ok(Value::Object(o))
}

/// A stored date field value (`2026-12-08`, `2026-12-08T09:00-05:00`,
/// optionally with a `[zone]`) as ms since 1970 UTC: a bare date is the start
/// of that home-zone day (FT-937).
pub(crate) fn stored_when_ms(x: &Value, zone: &flynnos_platform::HomeZone) -> Option<Value> {
    let s = x.as_str()?;
    let s = s.split('[').next().unwrap_or(s);
    time_ms("date", &json!(s), zone, false).ok()
}

/// Rewrite a date-field filter (`due`, `start`, `planned`) so every bound is
/// ms, as [`norm_time`] does for `updated`; null and exists pass as they are.
pub(crate) fn norm_when(
    key: &str,
    f: &Value,
    zone: &flynnos_platform::HomeZone,
) -> Result<Value, String> {
    if f.is_null() {
        return Ok(Value::Null);
    }
    if let Some(ops) = f.as_object() {
        let mut keep = Map::new();
        let mut rest = Map::new();
        for (op, w) in ops {
            if w.is_null() && (op == "eq" || op == "ne") {
                keep.insert(op.clone(), Value::Null);
            } else if op == "in" {
                // each listed value as an instant or a whole day
                let Some(l) = w.as_array() else {
                    return Err(format!("{key}: in needs a list"));
                };
                let mut alts = Vec::new();
                for x in l {
                    alts.push(if x.is_null() {
                        Value::Null
                    } else {
                        norm_time(key, x, zone)?
                    });
                }
                keep.insert("_any".into(), json!(alts));
            } else {
                rest.insert(op.clone(), w.clone());
            }
        }
        let mut o = match norm_time(key, &Value::Object(rest), zone)? {
            Value::Object(o) => o,
            _ => Map::new(),
        };
        o.extend(keep);
        return Ok(Value::Object(o));
    }
    norm_time(key, f, zone)
}

/// The field name closest to an unknown one: a common alias first, then a
/// name within two edits.
fn near_field(bad: &str, known: &[String]) -> Option<String> {
    const ALIASES: &[(&str, &[&str])] = &[
        ("title", &["subject", "name"]),
        ("name", &["subject", "title"]),
        ("summary", &["subject", "title"]),
        ("desc", &["description"]),
        ("body", &["description"]),
        ("text", &["description"]),
    ];
    let low = bad.to_lowercase();
    for (a, to) in ALIASES {
        if *a == low
            && let Some(t) = to.iter().find(|t| known.iter().any(|k| k == *t))
        {
            return Some((*t).to_owned());
        }
    }
    // a misspelt usual name the kinds do not have (titel on a ticket):
    // its alias, before a far edit-distance guess (FT-571)
    for (a, to) in ALIASES {
        if low.chars().count() >= 4
            && flynnos_items::query::edit_distance(&low, a) <= 2
            && !known.iter().any(|k| k == a)
            && let Some(t) = to.iter().find(|t| known.iter().any(|k| k == *t))
        {
            return Some((*t).to_owned());
        }
    }
    known
        .iter()
        .map(|k| {
            (
                flynnos_items::query::edit_distance(&low, &k.to_lowercase()),
                k,
            )
        })
        // FT-953: two edits is a guess only for a longer word (status is not
        // a misspelt stages)
        .filter(|(d, _)| {
            let n = low.chars().count();
            *d <= if n >= 7 { 2 } else { 1 } && *d < n.max(3)
        })
        .min_by_key(|(d, k)| (*d, (*k).clone()))
        .map(|(_, k)| k.clone())
}

#[cfg(test)]
mod b8_near_field_tests {
    use super::near_field;

    fn known(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    /// FT-953: a short name is not guessed at two edits; a long one is.
    #[test]
    fn status_is_not_a_misspelt_stages_but_a_long_typo_is_suggested() {
        let k = known(&["stages", "name", "description"]);
        assert_eq!(near_field("status", &k), None);
        assert_eq!(near_field("descripton", &k).as_deref(), Some("description"));
        assert_eq!(
            near_field("descriptoin", &k).as_deref(),
            Some("description")
        );
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;

    /// How rows were dropped before they were measured once each.
    fn old_way(j: &mut Value, room: usize) {
        let total = j["fields"]["would_haves"].as_array().map_or(0, Vec::len);
        let mut shown = total;
        while shown > 1 && size_of(j) > room {
            if let Some(rows) = j["fields"]["would_haves"].as_array_mut() {
                rows.pop();
                shown = rows.len();
                let next = rows.last().map(|r| r["cursor"].clone());
                j["fields"]["next_cursor"] = next.unwrap_or(Value::Null);
            }
            j["cut"]["would_haves"] = json!({"shown": shown, "total": total});
        }
    }

    #[test]
    fn a_page_of_500_rows_keeps_what_dropping_one_by_one_would() {
        // rows and cursors of many lengths, with bytes JSON escapes
        let rows: Vec<Value> = (0..500usize)
            .map(|i| {
                json!({"id": format!("wh-{i}"), "cursor": "c".repeat(1 + i % 37),
                    "issue": "\"\u{e9}\n".repeat(i % 11)})
            })
            .collect();
        for next in [None, Some("w1.r.1.1.0123456789abcdef")] {
            let mut page = json!({"id": "@kora/would-haves", "kind": "registry",
                "fields": {"total": 500, "would_haves": rows.clone(), "page_cut": "cut"}});
            if let Some(c) = next {
                page["fields"]["next_cursor"] = json!(c);
            }
            let whole = size_of(&page);
            // from a page that nearly fits down to one with a row or a few
            let near = (0..120).map(|n| whole - 1 - n);
            let spread = (400..whole).step_by(3989);
            for room in near.chain(spread) {
                let (mut new, mut old) = (page.clone(), page.clone());
                drop_rows(&mut new, room);
                old_way(&mut old, room);
                assert_eq!(new, old, "room {room}");
            }
        }
    }
}
