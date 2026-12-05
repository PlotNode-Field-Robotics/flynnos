//! `logs.tail` and `logs.summary`: read tools over I/O TOWER, the unified log
//! feed. Read-only. Messages and fields were masked when they entered the
//! feed; they are masked again here (secret-looking keys and text, and any
//! field named like a Sensitive item field), so no token or secret leaves.

use crate::core::{Core, size_of};
use crate::result::{error, read_ok};
use crate::tools::ToolDef;
use crate::validate::ArgError;
use iotower::{Entry, Filter, Kind, Level, MASK, redact};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};

/// The tool definitions, appended to the catalog.
pub fn defs() -> Vec<ToolDef> {
    let obj = |props: Value| json!({"type":"object","additionalProperties":false,"properties":props,"required":[]});
    let levels = json!(["trace", "debug", "info", "warn", "error"]);
    vec![
        ToolDef {
            name: "logs.tail",
            title: "Read the log feed",
            description: "The log feed (I/O TOWER), info and up by default. Repeats show count; a rate-limited source shows one dropped line; errors stay pinned until acked. since (a cursor from an earlier answer) returns only what changed. Example: {\"sources\":[\"usb\",\"arcade\"],\"level\":\"warn\"}. Read-only.".into(),
            schema: obj(json!({
                "sources":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":20,"description":"Source prefixes."},
                "level":{"type":"string","enum":levels},
                "unacked":{"type":"boolean"},
                "text":{"type":"string","maxLength":200},
                "since":{"type":"integer","minimum":0},
                "limit":{"type":"integer","minimum":1,"maximum":500},
                "max_bytes":{"type":"integer","minimum":500,"maximum":200000}
            })),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "logs.summary",
            title: "Log feed counts",
            description: "Log feed counts per source and level, drops, pinned errors not acked, and the cursor. Example: {}. Read-only.".into(),
            schema: obj(json!({})),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
    ]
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

    /// `logs.tail` and `logs.summary`.
    pub(crate) fn logs_call(&self, name: &str, args: &Value) -> CallToolResult {
        match name {
            "logs.tail" => self.logs_tail(args),
            "logs.summary" => self.logs_summary(),
            _ => error("internal_error", "tool has no handler", json!({}), &[]),
        }
    }

    fn logs_tail(&self, args: &Value) -> CallToolResult {
        let sources: Vec<String> = args
            .get("sources")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if let Some((i, bad)) = sources
            .iter()
            .enumerate()
            .find(|(_, s)| iotower::Source::new(s).is_err())
        {
            return error(
                "invalid_argument",
                format!("{bad:?} is not a source name"),
                json!({}),
                &[ArgError {
                    argument: format!("/sources/{i}"),
                    code: "invalid_argument",
                    message: "use dot-separated segments of a-z, 0-9, _ and -, like arcade.power"
                        .into(),
                }],
            );
        }
        let filter = Filter {
            sources,
            min_level: args
                .get("level")
                .and_then(Value::as_str)
                .and_then(Level::parse),
            unacked_only: args
                .get("unacked")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            text: args.get("text").and_then(Value::as_str).map(str::to_owned),
        };
        let since = args.get("since").and_then(Value::as_u64);
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
        let budget = Core::<S>::max_bytes(args).max(500);
        let t = self.logs.tail(&filter, since, limit);
        let mut rows: Vec<Value> = t.entries.iter().map(|e| self.log_entry(e)).collect();
        let mut cursor = t.cursor;
        let mut truncated = false;
        // fit the budget: following (since) keeps the oldest changes and moves
        // the cursor back to the last one kept; a plain tail keeps the newest
        let room = budget.saturating_sub(300);
        let mut used: usize = rows.iter().map(|r| size_of(r) + 1).sum();
        while used > room && !rows.is_empty() {
            truncated = true;
            let gone = if since.is_some() {
                rows.pop()
            } else {
                Some(rows.remove(0))
            };
            used -= gone.map_or(0, |r| size_of(&r) + 1);
        }
        if truncated && since.is_some() {
            let kept = rows.len();
            cursor = if kept == 0 {
                since.unwrap_or(0)
            } else {
                t.entries[kept - 1].touched
            };
        }
        let mut out = json!({
            "feed": iotower::NAME,
            "entries": rows,
            "cursor": cursor,
            "more": t.more || (truncated && since.is_some()),
            "floor": self.logs.floor().as_str(),
        });
        if truncated {
            out["truncated"] = json!(true);
            out["hint"] = json!("lower limit, narrow sources or level, or raise max_bytes");
        }
        read_ok(out)
    }

    fn logs_summary(&self) -> CallToolResult {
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
        read_ok(json!({
            "feed": iotower::NAME,
            "cursor": s.cursor,
            "floor": s.floor.as_str(),
            "retained": s.retained,
            "unacked": s.unacked,
            "lines": levels_obj(&s.lines),
            "dropped": s.dropped,
            "evicted": s.evicted,
            "pins_lost": s.pins_lost,
            "sources": sources,
        }))
    }
}
