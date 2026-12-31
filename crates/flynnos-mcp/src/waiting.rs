//! What waits on Flynn: the one list behind Home, Now, Work, the brief's
//! `needs_flynn`, the bell and Home Assistant's count (FT-2022).
//!
//! A ticket waits when it is in the tickets' `needs_flynn` lane, or was
//! released with a typed wait on him (3A) that the lane does not show, or is
//! blocked by a question nobody asked. An item
//! of another kind waits when it names him or was released so. "Not now" (a
//! later `start`) and a parked idea are not waits.
//!
//! A notice he cleared still waits: only the bell and the notifications page
//! leave it out ([`Marks`]).

pub use crate::wait::standing_ask;
use crate::wait::{typed_on_flynn, unasked_on_flynn};
use flynnos_items::ids::display;
use flynnos_items::model::{HIDDEN_KINDS, ItemState, View, WaitMark};
use flynnos_items::schema::{Schema, is_sensitive};
use flynnos_tickets::computed::waits_on_owner;
use flynnos_tickets::kinds::is_ticket;
use flynnos_tron::Tron;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The person whose clears count.
pub const OWNER: &str = "flynn";
const LANE: &str = "needs_flynn";

/// How far he had seen each item when he cleared its notice.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    versions: BTreeMap<u64, u32>,
    comments: BTreeMap<u64, u64>,
    waits: BTreeMap<u64, u64>,
}

impl Marks {
    /// Read it BEFORE the store is read: marking holds the marks while it
    /// reads the store, so the other order can lock up.
    pub fn read<S: disc::Store>(tron: &Tron<S>) -> Self
    where
        S::Error: std::fmt::Debug,
    {
        Marks {
            versions: tron.seen(OWNER),
            comments: tron.seen_comments(OWNER),
            waits: tron.seen_waits(OWNER),
        }
    }

    /// Did he clear `it` as it is now: this version, this comment, and this
    /// [`View::wait_no`]? A release or a link changes neither of the first two.
    pub fn cleared(&self, v: &View, it: &ItemState) -> bool {
        let talk = v
            .comments
            .get(&it.id)
            .and_then(|c| c.last())
            .map_or(0, |c| c.no);
        let asked = WaitMark::from(v.wait_no(it.id));
        self.versions.get(&it.id).is_some_and(|m| *m >= it.version)
            && self.comments.get(&it.id).copied().unwrap_or(0) >= talk
            && WaitMark::from(self.waits.get(&it.id).copied().unwrap_or(0)).covers(asked)
    }
}

/// Is it in the tickets' lane of what needs him? The lane is worked out only
/// for one that could be: the full computation is not cheap.
pub fn in_lane(v: &View, schema: &dyn Schema, it: &ItemState, now: i64) -> bool {
    let asked =
        it.kind == "question" && it.fields.get("status").and_then(Value::as_str) == Some("asked");
    (asked || waits_on_owner(it))
        && schema
            .computed(v, it, now)
            .get("lane")
            .and_then(Value::as_str)
            == Some(LANE)
}

fn waits(v: &View, schema: &dyn Schema, it: &ItemState, now: i64) -> bool {
    if !is_ticket(&it.kind) {
        return waits_on_owner(it) || typed_on_flynn(v, it.id);
    }
    in_lane(v, schema, it, now)
        || ((typed_on_flynn(v, it.id) || unasked_on_flynn(v, it.id)) && {
            // the lane's own rules (put off, parked) for these too
            let mut as_if = it.clone();
            as_if.fields.insert("waiting_on".into(), json!("owner"));
            in_lane(v, schema, &as_if, now)
        })
}

/// Everything that waits on him, as item numbers in id order.
pub fn on_flynn(v: &View, schema: &dyn Schema, now: i64) -> Vec<u64> {
    listed(v, schema, now, false)
}

/// [`on_flynn`] with every "Not now" set aside: for rows kept on a device,
/// which judges the day itself. A day arriving changes no item, so nothing
/// would send the row again.
pub fn on_flynn_any_day(v: &View, schema: &dyn Schema, now: i64) -> Vec<u64> {
    listed(v, schema, now, true)
}

fn listed(v: &View, schema: &dyn Schema, now: i64, any_day: bool) -> Vec<u64> {
    v.items
        .values()
        .filter(|it| !it.voided && it.closed.is_none())
        .filter(|it| {
            !HIDDEN_KINDS.contains(&it.kind.as_str()) && schema.hidden_unless(it).is_none()
        })
        .filter(|it| match it.fields.contains_key("start") && any_day {
            true => {
                let mut as_if = (*it).clone();
                as_if.fields.remove("start");
                waits(v, schema, &as_if, now)
            }
            false => waits(v, schema, it, now),
        })
        .map(|it| it.id)
        .collect()
}

/// A row as the tickets plugin writes one, for anything on the list.
fn row(schema: &dyn Schema, it: &ItemState) -> Value {
    let spec = schema.kind(&it.kind);
    let title = ["subject", "title", "name"].iter().find_map(|f| {
        if spec.is_some_and(|k| k.field(f).is_some_and(|s| is_sensitive(&s.ty))) {
            return None;
        }
        it.fields.get(*f).filter(|x| x.is_string())
    });
    let mut r = json!({"id": display(it.id), "kind": it.kind, "title": title});
    if it.kind == "question" {
        for f in ["choices", "recommendation"] {
            if let Some(x) = it.fields.get(f) {
                r[f] = x.clone();
            }
        }
    }
    r
}

/// The schema's brief sections with `needs_flynn` as [`on_flynn`] has it.
pub fn brief_sections(
    v: &View,
    schema: &dyn Schema,
    now: i64,
    limit: usize,
    since: Option<u64>,
) -> serde_json::Map<String, Value> {
    let mut m = schema.brief(v, now, limit, since);
    let on = on_flynn(v, schema, now);
    // the list only adds to the lane, so an equal count is the same list
    if m.get("needs_flynn_total").and_then(Value::as_u64) == Some(on.len() as u64) {
        return m;
    }
    let rows: Vec<Value> = on
        .iter()
        .take(limit)
        .filter_map(|id| v.items.get(id))
        .map(|it| row(schema, it))
        .collect();
    m.insert("needs_flynn_total".into(), json!(on.len()));
    m.insert("needs_flynn".into(), Value::Array(rows));
    m
}
