//! Computed fields (tickets-spec §4.3, §11.1): worked out on every read,
//! never stored. `group`, `lane`, `ready`, `overdue`, `due_soon`, `urgency`.
//!
//! Dates: a bare date (`"2026-12-08"`) is an all-day date in the home time
//! zone (F-013), compared with today's home date, which the service hands
//! in as a [`DayFn`]; a date-time carries its own offset and is compared as
//! an instant. No time zone database is needed here.

use crate::kinds::{self, Group};
use flynnos_items::model::{ItemState, View};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// Today's date in the home zone (`"2026-12-05"`) for an instant (ms since
/// 1970 UTC). The service builds it from its home zone setting.
pub type DayFn = Arc<dyn Fn(i64) -> String + Send + Sync>;

/// The day of an instant in UTC: the default when no home zone is set.
pub fn utc_day() -> DayFn {
    Arc::new(|ms: i64| {
        let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
        format!("{y:04}-{m:02}-{d:02}")
    })
}

pub const DAY_MS: i64 = 86_400_000;

/// The urgency weights (§4.3, Taskwarrior style). Kept together so a config
/// can tune them later.
#[derive(Clone, Debug, PartialEq)]
pub struct Weights {
    /// Overdue. A due date ahead scales down linearly to `due_far` at
    /// `due_window_days` out, and adds nothing beyond.
    pub overdue: f64,
    pub due_far: f64,
    pub due_window_days: f64,
    pub urgent: f64,
    pub high: f64,
    pub normal: f64,
    /// Blocks at least one open ticket.
    pub blocking: f64,
    /// Has an open blocker (negative).
    pub blocked: f64,
    /// In the active group.
    pub active: f64,
    /// Age, reached at `age_days`.
    pub age: f64,
    pub age_days: f64,
    /// An idea (negative).
    pub idea: f64,
    /// The `due_soon` window.
    pub warn_days: f64,
}

impl Default for Weights {
    fn default() -> Self {
        Weights {
            overdue: 12.0,
            due_far: 6.0,
            due_window_days: 14.0,
            // FT-888: priority dominates: an urgent ticket outranks a normal
            // one that blocks another and is active; blocking only breaks
            // ties within a priority
            urgent: 15.0,
            high: 9.0,
            normal: 3.0,
            blocking: 4.0,
            blocked: -5.0,
            active: 4.0,
            age: 2.0,
            age_days: 365.0,
            idea: -3.0,
            warn_days: 3.0,
        }
    }
}

/// The lanes of the tickets view (§11.1), in precedence order.
pub const LANES: &[&str] = &[
    "needs_flynn",
    "blocked_waiting",
    "ideas",
    "todo",
    "in_progress",
    "done",
];

/// The names of the computed fields, as `find` and `get` show them.
pub const NAMES: &[&str] = &["group", "lane", "ready", "overdue", "due_soon", "urgency"];

// ------------------------------------------------------------------ dates

/// Days since 1970-01-01 of a proleptic Gregorian date.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day number (inverse of [`days_from_civil`]).
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A date as a day number (`"2026-12-08"`).
pub fn day_number(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: u32 = s.get(5..7)?.parse().ok()?;
    let d: u32 = s.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// A `When` value: an all-day date or an exact instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Day(i64),
    At(i64),
}

/// Parse a `When` (the store has already checked its shape).
pub fn parse_when(s: &str) -> Option<When> {
    if s.len() == 10 {
        return day_number(s).map(When::Day);
    }
    let (date, rest) = s.split_once('T')?;
    let day = day_number(date)?;
    let rest = rest.split('[').next()?;
    let (time, off_min) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0i64)
    } else {
        let i = rest.rfind(['+', '-'])?;
        let (t, o) = (&rest[..i], &rest[i..]);
        let sign = if o.starts_with('-') { -1 } else { 1 };
        let (h, m) = o[1..].split_once(':')?;
        (
            t,
            sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?),
        )
    };
    let time = time.split('.').next()?;
    let mut parts = time.split(':');
    let h: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let sec: i64 = parts.next().map_or(Some(0), |x| x.parse().ok())?;
    let local = day * DAY_MS + ((h * 60 + m) * 60 + sec) * 1000;
    Some(When::At(local - off_min * 60_000))
}

/// Days from now until `w` (negative when past). A bare date counts whole
/// days from today's home date; its deadline is the end of that day, so it
/// is overdue only from the next day.
fn days_until(w: When, today: i64, now: i64) -> f64 {
    match w {
        When::Day(d) => (d - today) as f64,
        When::At(t) => (t - now) as f64 / DAY_MS as f64,
    }
}

fn is_past(w: When, today: i64, now: i64) -> bool {
    match w {
        When::Day(d) => d < today,
        When::At(t) => t < now,
    }
}

fn has_begun(w: When, today: i64, now: i64) -> bool {
    match w {
        When::Day(d) => d <= today,
        When::At(t) => t <= now,
    }
}

// ----------------------------------------------------------------- fields

/// The status a ticket is in: its own, or its kind's first when unset.
pub fn status_of(it: &ItemState) -> Option<&str> {
    let def = kinds::def(&it.kind)?;
    Some(
        it.fields
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or(def.first()),
    )
}

/// A ticket's group. A closed ticket whose status is not finished (data
/// from before this plugin) is done, or canceled by its resolution.
pub fn group_of(it: &ItemState) -> Option<Group> {
    let def = kinds::def(&it.kind)?;
    let g = status_of(it).and_then(|s| def.group_of(s));
    match (&it.closed, g) {
        (Some(c), _) if !g.is_some_and(Group::finished) => Some(match c.resolution.as_deref() {
            Some(r) if r != "done" && kinds::RESOLUTIONS.contains(&r) => Group::Canceled,
            Some(r) if flynnos_tron::clu::CANCELED_RESOLUTIONS.contains(&r) => Group::Canceled,
            _ => Group::Done,
        }),
        (_, Some(g)) => Some(g),
        (_, None) => Some(Group::Backlog),
    }
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

/// Does the ticket wait on the owner? `waiting_on` is `owner` or `flynn`,
/// alone or followed by a note (`owner: three picks`, `Flynn - BAT1`), in
/// any case (FT-975): agents write the note form, and an exact match let
/// those tickets fall out of `needs_flynn`.
pub fn waits_on_owner(it: &ItemState) -> bool {
    text(it, "waiting_on").is_some_and(names_owner)
}

/// Does a `waiting_on` value name the owner? Its first word (letters only)
/// is `owner` or `flynn`, whatever the case; `owners-guide` or `flynnos`
/// are other words and do not count.
pub fn names_owner(w: &str) -> bool {
    let w = w.trim_start();
    let end = w
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(w.len());
    let (word, rest) = w.split_at(end);
    // `flynn-bot` or `owner_x` is one longer word; `flynn - note` is not
    let joined =
        (rest.starts_with('-') && !rest.starts_with("- ") && rest != "-") || rest.starts_with('_');
    (word.eq_ignore_ascii_case("owner") || word.eq_ignore_ascii_case("flynn")) && !joined
}

/// Is the ticket set aside by its status (`backlog`, or a `parked` idea)? Its
/// `waiting_on` then says what would bring it back, not that there is
/// something for the owner to do now.
fn is_set_aside(it: &ItemState) -> bool {
    matches!(status_of(it), Some("backlog" | "parked"))
}

/// A `due` further ahead than this many days puts a wait on the owner off; it
/// is back once the date is this close, so a deadline is never hidden.
const DUE_BACK_DAYS: f64 = 3.0;

/// Is the ticket's `due` still far ahead?
fn due_later(it: &ItemState, today: i64, now: i64) -> bool {
    text(it, "due")
        .and_then(parse_when)
        .is_some_and(|d| days_until(d, today, now) > DUE_BACK_DAYS)
}

/// Is the ticket put off to a later day or time (`start` not yet reached)?
pub fn starts_later(it: &ItemState, today: i64, now: i64) -> bool {
    text(it, "start")
        .and_then(parse_when)
        .is_some_and(|s| !has_begun(s, today, now))
}

/// A ticket an `ask` set waiting (`waiting_on` is the bare owner word) while
/// the question still waits for him: the question is the one thing to do, so
/// one decision is counted once (FT-2022). A note of its own keeps the ticket
/// listed.
fn waits_on_his_question(view: &View, it: &ItemState) -> bool {
    text(it, "waiting_on") == Some(flynnos_items::plan::WAITING_OWNER)
        && view.open_blockers(it.id).iter().any(|b| {
            view.items.get(b).is_some_and(|q| {
                q.kind == "question" && (status_of(q) == Some("asked") || waits_on_owner(q))
            })
        })
}

/// The lane of a ticket (§11.1), `None` for a voided ticket or a non-ticket.
/// It reads no clock, so it cannot see that a date put a ticket off; where the
/// time is known use [`lane_on`].
pub fn lane_of(view: &View, it: &ItemState) -> Option<&'static str> {
    lane(view, it, None)
}

/// The lane at a time: a ticket put off with a future `start` does not wait
/// on the owner until then (FT-2022, the bell's "Not now"), and a `waiting_on`
/// that names him is not yet his while `due` is far ahead. An asked question
/// is only put off by its `start`: its `due` is when the answer is needed.
pub fn lane_on(view: &View, it: &ItemState, today: i64, now: i64) -> Option<&'static str> {
    lane(view, it, Some((today, now)))
}

fn lane(view: &View, it: &ItemState, clock: Option<(i64, i64)>) -> Option<&'static str> {
    if it.voided {
        return None;
    }
    let g = group_of(it)?;
    if it.closed.is_some() || g.finished() {
        return Some("done");
    }
    // what is set aside is put off (RL-23, FT-2022)
    let asked = it.kind == "question" && status_of(it) == Some("asked");
    let waits = waits_on_owner(it)
        && !is_set_aside(it)
        && !waits_on_his_question(view, it)
        && !(it.kind != "question" && clock.is_some_and(|(today, now)| due_later(it, today, now)));
    let not_yet = clock.is_some_and(|(today, now)| starts_later(it, today, now));
    if (asked || waits) && !not_yet {
        return Some("needs_flynn");
    }
    if !view.open_blockers(it.id).is_empty() || g == Group::Waiting {
        return Some("blocked_waiting");
    }
    Some(match effective_group(view, it, g) {
        Group::Backlog => "ideas",
        Group::Todo => "todo",
        _ => "in_progress",
    })
}

/// The group a ticket works as (FT-1073): a new bug that holds up an open
/// ticket is work to do, not an idea in the backlog.
fn effective_group(view: &View, it: &ItemState, g: Group) -> Group {
    if g == Group::Backlog && it.kind == "bug" && blocks_open(view, it) {
        Group::Todo
    } else {
        g
    }
}

/// Does the ticket block an open one?
fn blocks_open(view: &View, it: &ItemState) -> bool {
    it.links
        .iter()
        .any(|l| l.ty == "blocks" && view.is_open(l.to))
}

/// The computed fields of one ticket.
pub fn computed(
    view: &View,
    it: &ItemState,
    now: i64,
    day: &DayFn,
    w: &Weights,
) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(g) = group_of(it) else {
        return out;
    };
    let today = day_number(&day(now)).unwrap_or(now.div_euclid(DAY_MS));
    let finished = it.closed.is_some() || g.finished();
    let when = |f: &str| text(it, f).and_then(parse_when);
    let due = when("due");
    let start = when("start");
    let blocked = !view.open_blockers(it.id).is_empty();
    let overdue = !finished && due.is_some_and(|d| is_past(d, today, now));
    let due_soon =
        !finished && !overdue && due.is_some_and(|d| days_until(d, today, now) <= w.warn_days);
    let ready = !finished
        && !it.voided
        && effective_group(view, it, g) == Group::Todo
        && !blocked
        && start.is_none_or(|s| has_begun(s, today, now))
        && view.live_claim(it.id, now).is_none();
    let mut u = 0.0;
    if !finished {
        if overdue {
            u += w.overdue;
        } else if let Some(d) = due {
            let left = days_until(d, today, now).max(0.0);
            if left <= w.due_window_days {
                u += w.overdue - (w.overdue - w.due_far) * left / w.due_window_days;
            }
        }
        u += match text(it, "priority") {
            Some("urgent") => w.urgent,
            Some("high") => w.high,
            Some("normal") => w.normal,
            _ => 0.0,
        };
        if blocks_open(view, it) {
            u += w.blocking;
        }
        if blocked {
            u += w.blocked;
        }
        if g == Group::Active {
            u += w.active;
        }
        let age_days = ((now - it.created.t).max(0) as f64) / DAY_MS as f64;
        u += w.age * (age_days / w.age_days).min(1.0);
        if it.kind == kinds::IDEA {
            u += w.idea;
        }
    }
    out.insert("group".into(), json!(g.as_str()));
    out.insert("lane".into(), json!(lane_on(view, it, today, now)));
    out.insert("ready".into(), json!(ready));
    out.insert("overdue".into(), json!(overdue));
    out.insert("due_soon".into(), json!(due_soon));
    out.insert("urgency".into(), json!((u * 100.0).round() / 100.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2026, 12, 8), (2100, 3, 1)] {
            let n = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(n), (y, m, d));
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn when_values() {
        assert_eq!(
            parse_when("2026-12-08"),
            Some(When::Day(days_from_civil(2026, 12, 8)))
        );
        let at = parse_when("2026-12-08T09:00-07:00[America/Phoenix]").unwrap();
        let utc = parse_when("2026-12-08T16:00Z").unwrap();
        assert_eq!(at, utc);
        assert_eq!(
            parse_when("2026-12-08T16:00:30.5+00:00"),
            Some(When::At(days_from_civil(2026, 12, 8) * DAY_MS + 57_630_000))
        );
    }

    #[test]
    fn owner_words() {
        for w in [
            "owner",
            " Owner ",
            "OWNER",
            "flynn",
            "Flynn",
            "owner: three yes/no picks",
            "owner:BAT1 reseat",
            "flynn: said wait",
            "Flynn - his call",
            "flynn's OK",
            "owner (picks)",
        ] {
            assert!(names_owner(w), "{w:?} names the owner");
        }
        for w in [
            "",
            "part",
            "agent:desk-a",
            "owners-guide",
            "flynnos",
            "flynn-bot",
            "owner_x",
            "weather",
            "the owner",
        ] {
            assert!(!names_owner(w), "{w:?} does not name the owner");
        }
    }

    #[test]
    fn utc_day_formats() {
        let f = utc_day();
        assert_eq!(f(0), "1970-01-01");
        assert_eq!(f(days_from_civil(2026, 12, 5) * DAY_MS + 5), "2026-12-05");
    }
}
