//! The log feed (I/O TOWER) read through the existing tools (F-023):
//! `find {view:"logs", filter:{source, level, since, unacked, text}}` is the
//! tail, `get {ids:["@logs"]}` the summary. Read-only. Messages and fields
//! were masked when they entered the feed; they are masked again here
//! (secret-looking keys and text, and any field named like a Sensitive item
//! field), so no token or secret leaves.

use crate::core::{Core, size_of};
use crate::validate::ArgError;
use iotower::{Entry, Filter, Kind, Level, MASK, redact};
use serde_json::{Map, Value, json};

/// The registry id `get` answers with the log summary.
pub const REGISTRY: &str = "@logs";

const NARROW_HINT: &str = "lower limit, filter by source or level, or raise max_bytes";

/// The find view name.
pub const VIEW: &str = "logs";

/// The filter keys `find {view:"logs"}` takes.
const FILTER_KEYS: &[&str] = &["source", "level", "since", "unacked", "text"];
/// The find arguments that mean nothing for logs.
const ITEM_ONLY: &[&str] = &["kinds", "state", "fields", "order", "cursor"];

/// A refused logs query: code, message, argument errors.
pub(crate) type LogsErr = (&'static str, String, Vec<ArgError>);

fn aerr(p: &str, m: impl Into<String>) -> ArgError {
    ArgError {
        argument: p.into(),
        code: "invalid_argument",
        message: m.into(),
    }
}

/// Cut a row's message by at least `over` bytes (at a char boundary).
fn shorten(row: &mut Value, over: usize) {
    let Some(m) = row["message"].as_str() else {
        return;
    };
    let keep = m.len().saturating_sub(over + 4);
    let mut i = keep;
    while i > 0 && !m.is_char_boundary(i) {
        i -= 1;
    }
    let cut = format!("{}\u{2026}", &m[..i]);
    row["message"] = json!(cut);
    row["message_cut"] = json!(true);
}

fn levels_obj(l: &[u64; 5]) -> Value {
    let mut m = Map::new();
    for (lv, n) in Level::ALL.iter().zip(l) {
        if *n > 0 {
            m.insert(lv.as_str().into(), json!(n));
        }
    }
    Value::Object(m)
}

/// The filter of a logs query, checked.
fn filter_of(args: &Value) -> Result<(Filter, Option<u64>), Vec<ArgError>> {
    let mut errs = Vec::new();
    for k in ITEM_ONLY {
        if args.get(*k).is_some() {
            errs.push(aerr(
                &format!("/{k}"),
                format!("{k} is for items; view logs takes filter {{source, level, since, unacked, text}} and limit"),
            ));
        }
    }
    let empty = Map::new();
    let f = match args.get("filter") {
        None => &empty,
        Some(Value::Object(m)) => m,
        Some(_) => {
            errs.push(aerr("/filter", "filter must be an object"));
            &empty
        }
    };
    for k in f.keys() {
        if !FILTER_KEYS.contains(&k.as_str()) {
            errs.push(aerr(
                &format!("/filter/{k}"),
                format!("view logs filters by {}", FILTER_KEYS.join(", ")),
            ));
        }
    }
    let mut sources = Vec::new();
    match f.get("source") {
        None => {}
        Some(Value::String(s)) => sources.push(s.clone()),
        Some(Value::Array(a)) if a.len() <= 20 => {
            for (i, s) in a.iter().enumerate() {
                match s.as_str() {
                    Some(s) => sources.push(s.to_owned()),
                    None => errs.push(aerr(
                        &format!("/filter/source/{i}"),
                        "a source name is a string",
                    )),
                }
            }
        }
        Some(_) => errs.push(aerr(
            "/filter/source",
            "source is a name like arcade.power, or a list of up to 20",
        )),
    }
    for (i, s) in sources.iter().enumerate() {
        if iotower::Source::new(s).is_err() {
            errs.push(aerr(
                &format!("/filter/source/{i}"),
                format!("{s:?} is not a source name; use dot-separated segments of a-z, 0-9, _ and -, like arcade.power"),
            ));
        }
    }
    let min_level = match f.get("level") {
        None => None,
        Some(v) => match v.as_str().and_then(Level::parse) {
            Some(l) => Some(l),
            None => {
                errs.push(aerr(
                    "/filter/level",
                    "level is one of trace, debug, info, warn, error",
                ));
                None
            }
        },
    };
    let since = match f.get("since") {
        None => None,
        Some(v) => match v.as_u64() {
            Some(n) => Some(n),
            None => {
                errs.push(aerr(
                    "/filter/since",
                    "since is the cursor (an integer) an earlier answer returned, or a row's touched (else seq)",
                ));
                None
            }
        },
    };
    let unacked_only = match f.get("unacked") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            errs.push(aerr("/filter/unacked", "unacked is true or false"));
            false
        }
    };
    let text = match (f.get("text"), args.get("text")) {
        (Some(Value::String(s)), _) | (None, Some(Value::String(s))) => Some(s.clone()),
        (Some(_), _) => {
            errs.push(aerr("/filter/text", "text is a string"));
            None
        }
        _ => None,
    };
    if errs.is_empty() {
        Ok((
            Filter {
                sources,
                min_level,
                unacked_only,
                text,
            },
            since,
        ))
    } else {
        Err(errs)
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// A field value as it may be shown.
    fn log_field(&self, k: &str, v: &str) -> Value {
        if redact::is_secret_key(k) || self.is_sensitive_name(k) {
            json!(MASK)
        } else {
            json!(redact::redact_message(v))
        }
    }

    fn log_entry(&self, e: &Entry) -> Value {
        let fields: Map<String, Value> = e
            .fields
            .iter()
            .map(|(k, v)| (k.clone(), self.log_field(k, v)))
            .collect();
        let mut o = json!({
            "seq": e.seq,
            "t": e.ts_ms,
            "t_local": self.local(e.ts_ms),
            "source": e.source.as_str(),
            "level": e.level.as_str(),
            "message": redact::redact_message(&e.message),
        });
        // filter.since follows `touched`, which a repeat or an ack moves past
        // `seq`: show it when it differs so a row's own number can be sent (FT-648)
        if e.touched != e.seq {
            o["touched"] = json!(e.touched);
        }
        if !fields.is_empty() {
            o["fields"] = Value::Object(fields);
        }
        if e.count > 1 {
            o["count"] = json!(e.count);
            o["last_t"] = json!(e.last_ms);
        }
        if let Kind::Dropped { lines } = e.kind {
            o["dropped"] = json!(lines);
        }
        if e.pinned {
            o["pinned"] = json!(true);
        }
        if e.acked {
            o["acked"] = json!(true);
        }
        o
    }

    /// `find {view:"logs"}`: without filter.since the newest entries, oldest
    /// first; with it, what changed after that cursor, in change order.
    pub(crate) fn logs_find(&self, args: &Value, max_bytes: usize) -> Result<Value, LogsErr> {
        let (filter, since) = filter_of(args).map_err(|errs| {
            let msg = if errs.len() == 1 {
                errs[0].message.clone()
            } else {
                format!("{} problems with the arguments", errs.len())
            };
            ("invalid_argument", msg, errs)
        })?;
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
        let t = self.logs.tail(&filter, since, limit);
        if args.get("count_only").and_then(Value::as_bool) == Some(true) {
            let n = self.logs.count(&filter, since);
            return Ok(json!({"view": VIEW, "count": n, "cursor": t.cursor}));
        }
        let mut rows: Vec<Value> = t.entries.iter().map(|e| self.log_entry(e)).collect();
        let mut cursor = t.cursor;
        let mut truncated = false;
        // fit the budget: following (since) keeps the oldest changes and moves
        // the cursor back to the last one kept; a plain tail keeps the newest
        // what the answer costs besides its rows (at its biggest)
        let skeleton = size_of(&json!({
            "view": VIEW, "feed": iotower::NAME, "entries": [], "cursor": u64::MAX,
            "more": true, "next_since": u64::MAX, "floor": "debug", "truncated": true,
            "narrow": {"argument": "filter", "hint": NARROW_HINT},
        }));
        let room = max_bytes.saturating_sub(skeleton + 16);
        let mut used: usize = rows.iter().map(|r| size_of(r) + 1).sum();
        while used > room && rows.len() > 1 {
            truncated = true;
            let gone = if since.is_some() {
                rows.pop()
            } else {
                Some(rows.remove(0))
            };
            used -= gone.map_or(0, |r| size_of(&r) + 1);
        }
        // one row still too big: drop its fields first, then shorten its message
        if used > room
            && let Some(row) = rows.first_mut()
        {
            truncated = true;
            if let Some(o) = row.as_object_mut()
                && o.remove("fields").is_some()
            {
                o.insert("fields_cut".into(), json!(true));
            }
            used = size_of(row) + 1;
            if used > room {
                // room for the "message_cut" flag and the ellipsis too
                shorten(row, used - room + 24);
                used = size_of(row) + 1;
            }
            if used > room {
                return Err((
                    "payload_too_large",
                    format!(
                        "max_bytes {max_bytes} cannot hold one log entry; send at least {}",
                        used + skeleton + 16
                    ),
                    vec![aerr(
                        "/max_bytes",
                        format!("at least {}", used + skeleton + 16),
                    )],
                ));
            }
        }
        if truncated && since.is_some() && !rows.is_empty() {
            cursor = t.entries[rows.len() - 1].touched;
        }
        let more = t.more || (truncated && since.is_some());
        let mut out = json!({
            "view": VIEW,
            "feed": iotower::NAME,
            "entries": rows,
            "cursor": cursor,
            "more": more,
            "floor": self.logs.floor().as_str(),
        });
        if more && since.is_some() {
            // FT-360: the value to send as filter.since for the next page
            // (a plain tail's `more` means older rows, which `since` cannot reach)
            out["next_since"] = json!(cursor);
        }
        if truncated {
            out["truncated"] = json!(true);
            out["narrow"] = json!({"argument": "filter", "hint": NARROW_HINT});
        }
        Ok(out)
    }

    /// `get {ids:["@logs"]}`: counts per source and level since the service
    /// started, unacked pinned errors, and the cursor to follow from.
    pub(crate) fn logs_registry(&self) -> Value {
        let s = self.logs.summary();
        let sources: Vec<Value> = s
            .sources
            .iter()
            .map(|x| {
                json!({
                    "source": x.source,
                    "lines": levels_obj(&x.lines),
                    "dropped": x.dropped,
                    "below_floor": x.below_floor,
                    "unacked": x.unacked,
                    "last_t": x.last_ms,
                })
            })
            .collect();
        json!({"id": REGISTRY, "kind": "registry", "fields": {
            "feed": iotower::NAME,
            "cursor": s.cursor,
            "floor": s.floor.as_str(),
            "retained": s.retained,
            "unacked": s.unacked,
            "lines": levels_obj(&s.lines),
            // FT-953: lines counts every line kept since the start; retained
            // is what is in the ring now, so retained is lines less evicted
            "lines_note": "lines counts every line kept since the start; retained is the entries still held (lines less evicted)",
            "dropped": s.dropped,
            "evicted": s.evicted,
            "pins_lost": s.pins_lost,
            "sources": sources,
        }})
    }
}
