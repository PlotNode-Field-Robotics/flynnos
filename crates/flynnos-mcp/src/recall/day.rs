//! `recall` with `intent: "timeline"` (FT-2023): a day, or a range of days,
//! in order: the decision records, Flynn's words quoted in comments, the
//! status updates, tickets closed and opened, and what was merged and went
//! live. Read-only, one pass over the ledger's view.

use super::index::private_kind;
use super::parts::{PARTS, part_of};
use super::{CHARS_PER_TOKEN, aerr};
use crate::core::Core;
use crate::result::{error, read_ok};
use flynnos_items::ids::display;
use flynnos_items::model::{Comment, ItemState, View};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The token budget when the call names none: a day is long.
const DAY_BUDGET: usize = 4000;
/// The longest quote or title of one entry, in characters.
const TEXT_MAX: usize = 300;
/// How far into a comment after a date a quote of Flynn's is looked for.
const QUOTE_WINDOW: usize = 700;
/// How near the name the date of his words stands, in bytes.
const DATE_REACH: usize = 60;
/// The longest text of one part of an update, in characters.
const PART_MAX: usize = 1200;
/// The queries that keep every entry.
const EVERYTHING: [&str; 3] = ["*", "all", "day"];
/// Said with every day that reads comments.
const SHAPE_NOTE: &str = "said entries are read from comments by their shape (Flynn, a date and time, a quoted string) and can be missed; a decision record is the firmer source";

/// The kinds of entry, in the order a day lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Decision,
    Said,
    Update,
    Closed,
    Opened,
    Merged,
    Live,
}

impl What {
    fn word(self) -> &'static str {
        match self {
            What::Decision => "decision",
            What::Said => "said",
            What::Update => "update",
            What::Closed => "closed",
            What::Opened => "opened",
            What::Merged => "merged",
            What::Live => "live",
        }
    }
}

struct Entry {
    date: String,
    what: What,
    /// `HH:MM`, or empty when only the day is known.
    time: String,
    id: u64,
    text: String,
    /// further keys of this entry
    more: Map<String, Value>,
}

impl Entry {
    fn to_json(&self) -> Value {
        let mut m = Map::new();
        let at = if self.time.is_empty() {
            self.date.clone()
        } else {
            format!("{} {}", self.date, self.time)
        };
        m.insert("at".into(), json!(at));
        m.insert("type".into(), json!(self.what.word()));
        m.insert("id".into(), json!(display(self.id)));
        m.insert("text".into(), json!(self.text));
        m.extend(self.more.clone());
        Value::Object(m)
    }
}

fn cut(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= TEXT_MAX {
        return s;
    }
    let mut out: String = s.chars().take(TEXT_MAX - 1).collect();
    out.push('…');
    out
}

/// `2026-12-30` at the start of `s`.
fn full_date(s: &str) -> bool {
    s.len() >= 10
        && s.bytes().take(10).enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// `15:43` at the start of `s`.
fn clock(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    (b.len() >= 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit()))
        .then(|| &s[..5])
}

/// The first date in `s`, as `(where it starts, date, time, where it ends)`:
/// `2026-12-30 15:43`, `2026-12-30`, or `12-30 15:43` in the year `year`.
fn date_in(s: &str, year: &str) -> Option<(usize, String, String, usize)> {
    for (i, c) in s.char_indices() {
        if !c.is_ascii_digit() || s[..i].ends_with(|p: char| p.is_ascii_digit() || p == '-') {
            continue;
        }
        let rest = &s[i..];
        let short = |d: &str| full_date(&format!("0000-{d}"));
        let (date, len) = if full_date(rest) {
            (rest[..10].to_owned(), 10)
        } else if rest.get(..5).is_some_and(short) {
            (format!("{year}-{}", &rest[..5]), 5)
        } else {
            continue;
        };
        let after = rest[len..].trim_start_matches([' ', ',', 'T']);
        let time = clock(after).map(str::to_owned);
        // a day with no year is a date only with its time
        if len == 5 && time.is_none() {
            continue;
        }
        let end = match &time {
            Some(_) => s.len() - after.len() + 5,
            None => i + len,
        };
        return Some((i, date, time.unwrap_or_default(), end));
    }
    None
}

/// The quoted strings of the first paragraph of `s`.
fn quotes(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find(['"', '“']) {
        // a blank line after the first quote ends his words
        if !out.is_empty() && rest[..open].contains("\n\n") {
            break;
        }
        let quote = rest[open..].chars().next().map_or(1, char::len_utf8);
        let inner = &rest[open + quote..];
        let Some(close) = inner.find(['"', '”']) else {
            break;
        };
        let words = &inner[..close];
        if words.trim().chars().count() > 1 {
            out.push(words);
        }
        let end = inner[close..].chars().next().map_or(1, char::len_utf8);
        rest = &inner[close + end..];
    }
    out
}

/// The words of Flynn a comment quotes: after "Flynn", a date near by, then
/// the quoted strings, up to the next such place. `year` is the comment's
/// own, for a date written without one.
fn said(body: &str, year: &str) -> Vec<(String, String, String)> {
    // (where the name stands, date, time, where the date ends)
    let marks: Vec<(usize, String, String, usize)> = body
        .match_indices("Flynn")
        .filter_map(|(at, name)| {
            let from = at + name.len();
            let line = body[from..].split('\n').next().unwrap_or("");
            let (start, date, time, end) = date_in(line, year)?;
            (start <= DATE_REACH).then_some((at, date, time, from + end))
        })
        .collect();
    marks
        .iter()
        .enumerate()
        .filter_map(|(i, (_, date, time, end))| {
            let stop = marks.get(i + 1).map_or(body.len(), |m| m.0.max(*end));
            let window: String = body[*end..stop].chars().take(QUOTE_WINDOW).collect();
            let found = quotes(&window);
            (!found.is_empty()).then(|| {
                let words: Vec<String> = found.iter().map(|q| format!("\"{q}\"")).collect();
                (date.clone(), time.clone(), cut(&words.join(" / ")))
            })
        })
        .collect()
}

struct Range {
    from: String,
    to: String,
}

impl Range {
    fn has(&self, date: &str) -> bool {
        date >= self.from.as_str() && date <= self.to.as_str()
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The day view. `since` alone runs to today, `until` alone is that one
    /// day, neither is today.
    pub(super) fn day_view(
        &self,
        args: &Value,
        query: &str,
        since: Option<String>,
        until: Option<String>,
        offset: usize,
    ) -> CallToolResult {
        let budget = args["budget_tokens"]
            .as_u64()
            .map_or(DAY_BUDGET, |n| n as usize);
        let limit = args["limit"].as_u64().map_or(usize::MAX, |n| n as usize);
        let lower = query.to_lowercase();
        // `part:blocked` asks for that part of every status update, exactly
        let (asked, mut words): (Vec<&str>, Vec<&str>) = lower
            .split_whitespace()
            .partition(|w| w.starts_with("part:"));
        let part = match asked.as_slice() {
            [] => None,
            [one] => PARTS.into_iter().find(|p| one[5..] == **p),
            _ => None,
        };
        if part.is_none() && !asked.is_empty() {
            return error(
                "invalid_argument",
                "a query takes one part: of done, decided, next, blocked, loops",
                json!({}),
                &[aerr("/query", "like \"part:blocked\"")],
            );
        }
        if words.len() == 1 && EVERYTHING.contains(&words[0]) {
            words.clear();
        }
        let (range, mut entries) = self.store.read(|v, now| {
            let today = self.cfg.time_zone.date(now);
            let from = since.clone().or_else(|| until.clone());
            let range = Range {
                from: from.unwrap_or_else(|| today.clone()),
                to: until.clone().unwrap_or(today),
            };
            let entries = self.day_entries(v, &range);
            (range, entries)
        });
        if range.from > range.to {
            return error(
                "invalid_argument",
                format!("since {} is after until {}", range.from, range.to),
                json!({}),
                &[aerr("/since", "send since on or before until")],
            );
        }
        let had = part.map(|p| self.keep_part(&mut entries, p));
        entries.retain(|e| {
            let text = format!("{} {}", display(e.id), e.text).to_lowercase();
            words.iter().all(|w| text.contains(w))
        });
        entries.sort_by(|a, b| {
            (&a.date, a.what, &a.time, a.id).cmp(&(&b.date, b.what, &b.time, b.id))
        });
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &entries {
            *counts.entry(e.what.word()).or_default() += 1;
        }
        let total = entries.len();
        let mut shown = Vec::new();
        let mut used = 0usize;
        for e in entries.iter().skip(offset).take(limit) {
            let j = e.to_json();
            let cost = j.to_string().chars().count().div_ceil(CHARS_PER_TOKEN);
            if !shown.is_empty() && used + cost > budget {
                break;
            }
            used += cost;
            shown.push(j);
        }
        let end = offset + shown.len();
        let mut out = Map::new();
        out.insert("intent".into(), json!("timeline"));
        out.insert("from".into(), json!(range.from));
        out.insert("to".into(), json!(range.to));
        out.insert("counts".into(), json!(counts));
        if let (Some(p), Some((updates, had))) = (part, had) {
            out.insert(
                "part".into(),
                json!({"name": p, "updates": updates, "had": had}),
            );
        }
        out.insert("entries".into(), Value::Array(shown));
        out.insert("note".into(), json!(SHAPE_NOTE));
        out.insert("truncated".into(), json!(end < total));
        if end < total {
            out.insert("next_cursor".into(), json!(format!("rc:{end}")));
        }
        read_ok(Value::Object(out))
    }

    /// Keep only the status updates, each with the text of `part` in place
    /// of its title and `had` saying whether a heading named it. Returns how
    /// many updates there are and how many had it.
    fn keep_part(&self, entries: &mut Vec<Entry>, part: &str) -> (usize, usize) {
        entries.retain(|e| e.what == What::Update);
        let mut had = 0;
        self.store.read(|v, _| {
            for e in entries.iter_mut() {
                let body = v
                    .items
                    .get(&e.id)
                    .and_then(|it| it.fields.get("body"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let found = part_of(body, part);
                had += usize::from(found.is_some());
                e.more.insert("title".into(), json!(e.text));
                e.more.insert("had".into(), json!(found.is_some()));
                let mut text = found.unwrap_or_default();
                if let Some((at, _)) = text.char_indices().nth(PART_MAX) {
                    text.truncate(at);
                    text.push('…');
                }
                e.text = text;
            }
        });
        (entries.len(), had)
    }

    fn day_entries(&self, v: &View, range: &Range) -> Vec<Entry> {
        let zone = &self.cfg.time_zone;
        let when = |ms: i64| {
            let local = zone.format(ms);
            (local[..10].to_owned(), local[11..16].to_owned())
        };
        let mut out = Vec::new();
        for it in v.items.values().filter(|it| !it.voided) {
            item_entries(it, range, &when, &mut out);
        }
        for c in v.comments.values().flatten() {
            let item = v.items.get(&c.item);
            if item.is_none_or(|it| it.voided || private_kind(&it.kind)) {
                continue;
            }
            self.comment_entries(v, c, range, &when, &mut out);
        }
        out
    }

    fn comment_entries(
        &self,
        v: &View,
        c: &Comment,
        range: &Range,
        when: &impl Fn(i64) -> (String, String),
        out: &mut Vec<Entry>,
    ) {
        let (date, time) = when(c.meta.t);
        let blob = v.journal.get(&c.meta.rc).map(|j| &j.blob);
        let role = blob.and_then(|b| b.str("role"));
        let role = role.as_deref();
        // PERISCOPE's own lines: the pull request's title in them is GitHub's
        if c.meta.agent == "periscope" {
            let what = if c.body.starts_with("merged in ") {
                What::Merged
            } else if c.body.starts_with("live on ARCADE") {
                What::Live
            } else {
                return;
            };
            if range.has(&date) {
                let more = Map::from_iter([("outside_data".into(), json!(true))]);
                out.push(Entry {
                    date,
                    what,
                    time,
                    id: c.item,
                    text: cut(&c.body),
                    more,
                });
            }
            return;
        }
        // text from outside can name him; it is not his word
        if self.brief_cfg.prov_of(role, &c.meta.agent) == "outside" {
            return;
        }
        let year = date.get(..4).unwrap_or("");
        for (date, time, text) in said(&c.body, year) {
            if range.has(&date) {
                let more = Map::from_iter([("source".into(), json!("from a comment"))]);
                out.push(Entry {
                    date,
                    what: What::Said,
                    time,
                    id: c.item,
                    text,
                    more,
                });
            }
        }
    }
}

/// What one item adds to the days: a decision record, a status update, or a
/// ticket opened or closed.
fn item_entries(
    it: &ItemState,
    range: &Range,
    when: &impl Fn(i64) -> (String, String),
    out: &mut Vec<Entry>,
) {
    let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
    let title = || cut(text("title").or_else(|| text("subject")).unwrap_or(""));
    let (made, made_at) = when(it.created.t);
    let mut push = |date: String, what, time, text, more| {
        if range.has(&date) {
            out.push(Entry {
                date,
                what,
                time,
                id: it.id,
                text,
                more,
            });
        }
    };
    match it.kind.as_str() {
        "decision" | "legacy_decision" => {
            // the day it was decided, else the day it was written down
            let decided = text("decided_at").and_then(|d| d.get(..10));
            let date = decided.map_or_else(|| made.clone(), str::to_owned);
            let time = if date == made { made_at } else { String::new() };
            let mut more = Map::new();
            more.insert("source".into(), json!("decision record"));
            for (key, field) in [
                ("status", "status"),
                ("words", "words"),
                ("words_label", "words_label"),
            ] {
                if let Some(s) = text(field) {
                    more.insert(key.into(), json!(cut(s)));
                }
            }
            push(date, What::Decision, time, title(), more);
        }
        "status_update" => {
            let mut more = Map::new();
            if let Some(h) = text("health") {
                more.insert("health".into(), json!(h));
            }
            push(made, What::Update, made_at, title(), more);
        }
        k if flynnos_tickets::kinds::is_ticket(k) => {
            push(made, What::Opened, made_at, title(), Map::new());
            if let Some(c) = &it.closed {
                let (date, time) = when(c.t);
                let mut more = Map::new();
                if let Some(r) = &c.resolution {
                    more.insert("resolution".into(), json!(r));
                }
                push(date, What::Closed, time, title(), more);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(date: &str, time: &str, words: &str) -> (String, String, String) {
        (date.to_owned(), time.to_owned(), words.to_owned())
    }

    #[test]
    fn his_words_are_found_after_his_name_and_a_date() {
        assert_eq!(
            said("Flynn 2026-12-30 15:43: \"keep it blue\". Noted.", "2026"),
            [one("2026-12-30", "15:43", "\"keep it blue\"")]
        );
        let list = "Flynn's decisions, 2026-12-30 14:38 (his exact words):\n\n\
                    1. “yes”\n2. \"no its fine\"\n\n\"not his\"";
        assert_eq!(
            said(list, "2026"),
            [one("2026-12-30", "14:38", "\"yes\" / \"no its fine\"")]
        );
        assert_eq!(
            said(
                "é Flynn, 12-30 12:34: \"go é\"\nFlynn 12-31 09:00: \"stop\"",
                "2026"
            ),
            [
                one("2026-12-30", "12:34", "\"go é\""),
                one("2026-12-31", "09:00", "\"stop\"")
            ]
        );
    }

    #[test]
    fn other_shapes_quote_nothing_of_his() {
        for body in [
            "Flynn said \"yes\"",
            "Flynn 12-30: \"yes\"",
            "Flynn 2026-12-30 15:43: yes",
            "The button reads \"Flynn\" since 2026-12-30",
            "Flynn has much more to say than fits before this very late date of the day, which is 2026-12-30 \"x y\"",
        ] {
            assert!(said(body, "2026").is_empty(), "{body}");
        }
    }
}
