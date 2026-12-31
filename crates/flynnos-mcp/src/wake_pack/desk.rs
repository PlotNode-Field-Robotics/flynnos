//! The pack's `desk` part (lane 2E): for the lead, one line for each work
//! order it has out, with its state and what it waits for. The lines that need
//! someone come first.
//!
//! The state, wait and red of a line are the board's (`now::board_of`, which
//! reads only the view it is given, so it may run under the store's lock).

use super::PackCx;
use crate::core::Core;
// needs lane 3B
use crate::now::board_of;
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::parse_id;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The most rows: twelve helpers are about 420 tokens.
const ROWS: usize = 12;

/// The PM parts are for a session whose order has the role `pm`.
pub(super) fn is_pm(cx: &PackCx<'_>) -> bool {
    cx.scope.role.as_deref() == Some("pm")
}

pub(super) fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

/// The first `max` characters of `s` on one line, marked when cut.
pub(super) fn first_words(s: &str, max: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let kept: String = line.chars().take(max).collect();
    format!("{}…", kept.trim_end())
}

fn age(ms: i64) -> String {
    let min = ms.max(0) / 60_000;
    match min {
        0..=89 => format!("{min}m"),
        90..=2879 => format!("{}h", min / 60),
        _ => format!("{}d", min / 1440),
    }
}

/// `claude-sonnet-5-6` reads as `sonnet`; any other name is kept short.
fn family(model: &str) -> String {
    match model.strip_prefix("claude-") {
        Some(rest) => rest.split('-').next().unwrap_or(rest).to_owned(),
        None => first_words(model, 16),
    }
}

struct Row {
    /// 0 needs someone, 1 running, 2 not taken yet.
    rank: u8,
    id: u64,
    text: String,
}

/// The line of one order. `board` is its row on the board; an order the board
/// leaves out (a finished or unnamed ticket) is shown only for an unmet line.
fn row(it: &ItemState, ticket: Option<u64>, board: Option<&Value>, now: i64) -> Option<Row> {
    let mut text = flynnos_items::ids::display(it.id);
    if let Some(t) = ticket {
        text = format!("{text} {}", flynnos_items::ids::display(t));
    }
    if let Some(role) = field(it, "role") {
        text = format!("{text} {role}");
    }
    if let Some(model) = field(it, "model") {
        text = format!("{text} {}", family(model));
    }
    let state = field(it, "state").unwrap_or("open");
    let unmet: Vec<String> = it
        .fields
        .get("returned")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|l| l["met"] == false)
        .map(|l| l["n"].to_string())
        .collect();
    let needs_him = state == "returned" && !unmet.is_empty();
    if board.is_none() && !needs_him {
        return None;
    }
    // a returned order says so: the board's state is its session's
    let word = board
        .and_then(|b| b["state"].as_str())
        .filter(|_| state != "returned")
        .unwrap_or(state);
    text = format!("{text}: {word}");
    if state == "returned" {
        text = format!("{text} {}", field(it, "result").unwrap_or("done"));
    }
    if needs_him {
        text = format!("{text}, line {} unmet: needs Flynn", unmet.join(","));
    }
    let red = board.is_some_and(|b| b["red"] == true);
    match board.map(|b| &b["wait"]).filter(|w| w.is_object()) {
        Some(w) => {
            let note = match w["met"].as_bool() {
                Some(true) => " MET",
                Some(false) => "",
                // nobody can tell
                None => " (unknown)",
            };
            text = format!(
                "{text}, wait {} {}{note} {}",
                w["on"].as_str().unwrap_or("other"),
                first_words(w["ref"].as_str().unwrap_or(""), 20),
                age(now - w["since_ms"].as_i64().unwrap_or(now))
            );
        }
        None if red => text.push_str(", wait NONE"),
        None => {}
    }
    if red {
        text.push_str(" [red]");
    }
    let rank = if red || needs_him {
        0
    } else if state == "open" {
        2
    } else {
        1
    };
    Some(Row {
        rank,
        id: it.id,
        text,
    })
}

/// The work orders this lead has out: those this session issued, and those on
/// a ticket under the lead's own (so a lead that took over sees them too).
fn orders<'a, S: disc::Store>(
    core: &Core<S>,
    v: &'a View,
    cx: &PackCx<'_>,
) -> Vec<(&'a ItemState, Option<u64>)>
where
    S::Error: std::fmt::Debug,
{
    let ticket_of =
        |it: &ItemState| field(it, "item").and_then(|r| parse_id(&**core.store.schema(), r).ok());
    let under: BTreeSet<u64> = cx
        .order
        .and_then(ticket_of)
        .into_iter()
        .flat_map(|t| v.descendants(t))
        .collect();
    let own = cx.order.map(|o| o.id);
    v.items
        .values()
        .filter(|it| it.kind == "handoff" && !it.voided && it.closed.is_none())
        .filter(|it| Some(it.id) != own && field(it, "role") != Some("pm"))
        .filter(|it| !matches!(field(it, "state"), Some("closed" | "expired")))
        .map(|it| (it, ticket_of(it)))
        .filter(|(it, ticket)| {
            field(it, "parent") == Some(cx.session.id.as_str())
                || ticket.is_some_and(|t| under.contains(&t))
        })
        .collect()
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !is_pm(cx) {
        return None;
    }
    let orders = orders(core, cx.v, cx);
    if orders.is_empty() {
        return None;
    }
    // needs lane 3B
    let board = board_of(core, cx.v, cx.now, cx.marks);
    let by_work: BTreeMap<&str, &Value> = board["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["work"].as_str()?, r)))
        .collect();
    let mut rows: Vec<Row> = orders
        .into_iter()
        .filter_map(|(it, ticket)| {
            let on_board = by_work.get(flynnos_items::ids::display(it.id).as_str());
            row(it, ticket, on_board.copied(), cx.now)
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|r| (r.rank, r.id));
    let more = rows.len().saturating_sub(ROWS);
    let lines: Vec<String> = rows.into_iter().take(ROWS).map(|r| r.text).collect();
    let mut out = json!({"rows": lines});
    if more > 0 {
        out["more"] = json!(more);
    }
    Some(out)
}
