//! The tool catalog: names, descriptions with usage examples, strict input
//! schemas and honest annotations. Core profile, deterministic order.

use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: String,
    pub schema: Value,
    pub read_only: bool,
    pub destructive: bool,
    pub idempotent: bool,
    /// true for the tools that change the ledger
    pub write: bool,
}

/// Deferred tools (tickets-spec §8.1): listed by `tools/list` and callable
/// like any other, but marked with [`DEFERRED_META_KEY`] so a client with
/// tool search loads them on demand instead of up front. They do not count
/// toward the always-loaded tool budget.
pub const DEFERRED: &[&str] = &["system.status"];

/// The `_meta` key on a deferred tool's listing (value `true`).
pub const DEFERRED_META_KEY: &str = "io.flynnos/deferred";

impl ToolDef {
    /// Loaded on demand through tool search rather than always.
    pub fn deferred(&self) -> bool {
        DEFERRED.contains(&self.name)
    }

    pub fn to_tool(&self) -> Tool {
        let schema = match &self.schema {
            Value::Object(m) => Arc::new(m.clone()),
            _ => Arc::new(Default::default()),
        };
        let ann = ToolAnnotations::with_title(self.title)
            .read_only(self.read_only)
            .destructive(self.destructive)
            .idempotent(self.idempotent)
            .open_world(false);
        let tool = Tool::new(self.name, self.description.clone(), schema)
            .with_title(self.title)
            .with_annotations(ann);
        if self.deferred() {
            let mut meta = serde_json::Map::new();
            meta.insert(DEFERRED_META_KEY.into(), Value::Bool(true));
            tool.with_meta(meta.into())
        } else {
            tool
        }
    }
}

/// Tool search: the tools whose name, title or description contains every
/// word of `query` (case-insensitive; dots and underscores count as spaces),
/// in catalog order. How a deferred tool is found.
pub fn search<'a>(catalog: &'a [ToolDef], query: &str) -> Vec<&'a ToolDef> {
    let norm = |s: &str| s.to_lowercase().replace(['.', '_'], " ");
    let words: Vec<String> = norm(query).split_whitespace().map(str::to_owned).collect();
    catalog
        .iter()
        .filter(|d| {
            let hay = norm(&format!("{} {} {}", d.name, d.title, d.description));
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

fn key_prop() -> Value {
    json!({"type":"string","minLength":8,"maxLength":128,
        "description":"Your own unique key for this call, 8-128 characters (a uuid is fine). Send the same key to retry safely; a different request under the same key is refused."})
}
fn max_bytes() -> Value {
    json!({"type":"integer","minimum":500,"maximum":200000,"description":"Response budget in bytes (default 24000). A cut result says truncated and names the argument that narrows it."})
}

/// The properties of one find query (the same whether it stands alone or is
/// one of `queries`).
fn find_query_props() -> Value {
    json!({
        "kinds":{"type":"array","items":{"type":"string"},"maxItems":10},
        "state":{"type":"string","enum":["open","closed","any"],"description":"Default open."},
        "filter":{"type":"object","description":"field -> value, or field -> {op: value}."},
        "text":{"type":"string","maxLength":200,"description":"Every word must appear (case-insensitive) in the id or a text field."},
        "fields":{"type":"array","items":{"type":"string"},"maxItems":20,"description":"Fields to return per row. Default: the summary fields."},
        "order":{"type":"string","enum":["id","-id","updated","-updated"]},
        "limit":{"type":"integer","minimum":1,"maximum":200,"description":"Rows per page (default 25)."},
        "cursor":{"type":"string","description":"next_cursor from the previous page of the same query."},
        "count_only":{"type":"boolean","description":"Return only the counts."}
    })
}

pub fn catalog() -> Vec<ToolDef> {
    let obj = |props: Value, required: Vec<&str>| json!({"type":"object","additionalProperties":false,"properties":props,"required":required});
    vec![
        ToolDef {
            name: "brief",
            title: "Orient: what changed, who holds what, what is blocked",
            description: "Start here. Returns what changed since your marker, what is in progress and who holds it, what is blocked, and suggested next work, as ids and short rows (no bodies). Example: {} for the first look; then {\"since\":\"m:120\"} with the marker the last brief returned. Read-only.".into(),
            schema: obj(json!({
                "since":{"type":"string","description":"A marker from an earlier brief, like \"m:120\". Omit for the latest changes."},
                "limit":{"type":"integer","minimum":1,"maximum":50,"description":"Rows per section (default 10)."}
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "find",
            title: "Find items: filters plus text, compact rows",
            description: "Search items, one query or up to 10 in one call. Returns compact rows with counts and a cursor. Every row carries v, the version token to send back as expected_version. Examples: {\"text\":\"login\"}; {\"kinds\":[\"task\"],\"filter\":{\"status\":\"doing\"},\"fields\":[\"title\",\"priority\"]}; {\"filter\":{\"priority\":{\"lte\":1},\"blocked\":false},\"limit\":10}; {\"count_only\":true}. Filter keys are item fields or kind, parent, closed, claimed, blocked, has_children; operators are eq, ne, in, lt, lte, gt, gte, exists, contains. state defaults to open. Batch (up to 10 queries, each with its own kinds, state, filter, text, fields, order, limit, cursor, count_only and an optional label, answered per query in one response that shares one max_bytes budget): {\"queries\":[{\"label\":\"mine\",\"filter\":{\"claimed\":true},\"limit\":5},{\"kinds\":[\"epic\"],\"fields\":[\"title\"]},{\"text\":\"login\",\"count_only\":true}],\"max_bytes\":12000}; a query that is refused fails alone, the others still answer; a query cut by the budget reports truncated and its next_cursor; queries the budget cannot afford are listed in skipped_queries (send them again alone); the whole response stays within max_bytes, and a max_bytes too small for the list is refused with the minimum; cost_hint gives one total cost in batch. Read-only.".into(),
            schema: {
                let mut q = find_query_props();
                let single = q.clone();
                q.as_object_mut().map(|m| m.insert("label".into(), json!({"type":"string","maxLength":80,"description":"Echoed on this query's result."})));
                let mut props = single;
                if let Some(m) = props.as_object_mut() {
                    m.insert("queries".into(), json!({"type":"array","minItems":1,"maxItems":10,"description":"Up to 10 queries answered in one call; put kinds, filter, text and the rest inside each query, not beside this list.",
                        "items":{"type":"object","additionalProperties":false,"properties":q}}));
                    m.insert("max_bytes".into(), max_bytes());
                    m.insert("cost_hint".into(), json!({"type":"boolean","description":"Add what this result cost and cheaper ways to ask."}));
                }
                obj(props, vec![])
            },
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "get",
            title: "Get items by id (several at once)",
            description: "Read up to 50 items. views: summary (default, small), work (what you need to act: links, blockers, children, live claim, last comment), full (every field and stamp), history (recent changes). Every item returns v. Examples: {\"ids\":[\"FT-12\"]}; {\"ids\":[\"FT-1\",\"FT-2\",\"FT-3\"],\"view\":\"work\"}; {\"ids\":[\"FT-12\"],\"view\":\"full\",\"fields\":[\"title\",\"status\"]}. Read-only.".into(),
            schema: obj(json!({
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50},
                "view":{"type":"string","enum":["summary","work","full","history"]},
                "fields":{"type":"array","items":{"type":"string"},"maxItems":20,"description":"Limit the fields object to these names."},
                "max_bytes": max_bytes(),
                "cost_hint":{"type":"boolean"}
            }), vec!["ids"]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "history",
            title: "Change history of one item, or the change feed",
            description: "Who changed what and when. With id: that item's changes, newest first. With ids (up to 50): each item's changes, newest first, in one response with one shared byte budget (limit applies per item; a cut item says truncated; items the budget cannot afford are listed in omitted_ids). With since: every change after a marker, oldest first (a feed you can follow). Examples: {\"id\":\"FT-12\"}; {\"ids\":[\"FT-12\",\"FT-13\",\"FT-1\"],\"limit\":5}; {\"since\":\"m:120\",\"limit\":50}. Read-only.".into(),
            schema: obj(json!({
                "id":{"type":"string"},
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50,"description":"Many items at once; instead of id and since."},
                "since":{"type":"string","description":"A marker like \"m:120\". With neither id, ids nor since: the whole feed from the start."},
                "limit":{"type":"integer","minimum":1,"maximum":100,"description":"Entries per item (with ids) or in total."},
                "max_bytes": max_bytes()
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "plan",
            title: "Plan a batch of changes (preview, nothing is written)",
            description: "INTERIM until the shared write engine lands. Answers 'what happens if I do this' for an ordered batch of up to 200 ops, with no change made; edits, closes and tags of many items are one plan and one apply, all or nothing. ops: create, update (set kind to change kind), move, link, unlink, close, reopen, void, tag, untag, for_each. Instead of id, an op may take targets {\"FT-12\":\"v:3\"} or where {...} (add \"all\":true to select everything; over 200 is too_many). tag, untag and link need no version. Items made in the batch get handles ($e1) usable later in the same batch; for_each repeats a template per value ({i}, {value}, {prev}). Every problem comes back at once with its location. A good plan returns plan_id (single use, yours only, expires) and the exact apply call; a refused batch gets no plan_id. Example: {\"ops\":[{\"op\":\"create\",\"kind\":\"epic\",\"as\":\"$e\",\"fields\":{\"title\":\"Ship\"}},{\"op\":\"for_each\",\"values\":[\"a\",\"b\"],\"template\":{\"op\":\"create\",\"kind\":\"task\",\"parent\":\"$e\",\"fields\":{\"title\":\"Do {value}\"}}},{\"op\":\"update\",\"id\":\"FT-5\",\"expected_version\":\"v:2\",\"set\":{\"status\":\"doing\"}}]}. Edits, tags and closes of many items are just many ops in one plan: {\"ops\":[{\"op\":\"update\",\"id\":\"FT-5\",\"expected_version\":\"v:2\",\"set\":{\"tags\":[\"ui\"]}},{\"op\":\"update\",\"id\":\"FT-6\",\"expected_version\":\"v:1\",\"set\":{\"tags\":[\"ui\"]}},{\"op\":\"close\",\"id\":\"FT-7\",\"expected_version\":\"v:3\",\"resolution\":\"done\"}]}. Updates, moves, closes and unlinks need expected_version from a read. Read-only (writes nothing).".into(),
            schema: obj(json!({
                "ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},
                "claim":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}},"description":"A claim you hold, when the items are claimed."}
            }), vec!["ops"]),
            read_only: true, destructive: false, idempotent: false, write: false,
        },
        ToolDef {
            name: "apply",
            title: "Apply a plan (all or nothing)",
            description: "INTERIM until the shared write engine lands. Commits a plan_id from plan, every op in it (up to 200, many items) all or nothing, in one ledger batch under one idempotency_key. If anything the plan read changed since, nothing is written and you get a conflict with the current state as JSON, who changed it, and a ready re-plan when it is safe. Retries are safe with the same idempotency_key. Example: {\"plan_id\":\"pl-4101\",\"idempotency_key\":\"k-3f9c2a77\"}.".into(),
            schema: obj(json!({"plan_id":{"type":"string"},"idempotency_key": key_prop()}), vec!["plan_id","idempotency_key"]),
            read_only: false, destructive: true, idempotent: true, write: true,
        },
        ToolDef {
            name: "claim",
            title: "Claim items (a lease) or renew one",
            description: "Take a lease on items so others cannot change them until it expires. Returns claim id, a token (keep it) and a generation per item. Repeating the same call with the same idempotency_key returns the same token while the lease is live and the server has not restarted (the token is held in memory only, never in the ledger or logs). Writes to claimed items must present the claim; a lease that ran out and was taken by someone else is refused as stale_generation. Examples: {\"ids\":[\"FT-12\"],\"ttl_s\":600,\"idempotency_key\":\"k-1a2b3c4d\"}; renew: {\"renew\":{\"id\":\"cl-3\",\"token\":\"...\"},\"ttl_s\":600,\"idempotency_key\":\"k-5e6f7a8b\"}. Comments are never locked.".into(),
            schema: obj(json!({
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50},
                "ttl_s":{"type":"integer","minimum":1,"maximum":3600,"description":"Lease length (default 900)."},
                "note":{"type":"string","maxLength":200},
                "renew":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}}},
                "idempotency_key": key_prop()
            }), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: false, write: true,
        },
        ToolDef {
            name: "release",
            title: "Release claims (one or many, all or nothing)",
            description: "Give a lease back, one claim or up to 50 at once. Needs the claim id and its token; if the token is lost (for example after a server restart) the agent that took the claim may release it without the token. Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"idempotency_key\":\"k-9d8c7b6a\"}; tokenless: {\"claim\":\"cl-3\",\"idempotency_key\":\"k-9d8c7b6b\"}. Batch, all or nothing in one ledger batch under one key (a claim that cannot be released, or a duplicate, refuses all and names each problem): {\"claims\":[{\"claim\":\"cl-3\",\"token\":\"...\"},{\"claim\":\"cl-4\"}],\"idempotency_key\":\"k-9d8c7b6c\"}. Identity is self-asserted until per-agent auth, so that fallback is only as strong as the agent name.".into(),
            schema: obj(json!({
                "claim":{"type":"string"},"token":{"type":"string"},
                "claims":{"type":"array","minItems":1,"maxItems":50,"description":"Many claims at once; instead of claim and token.","items":{"type":"object","additionalProperties":false,"required":["claim"],"properties":{"claim":{"type":"string"},"token":{"type":"string"}}}},
                "idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true,
        },
        ToolDef {
            name: "comment",
            title: "Add comments (append-only, one or many)",
            description: "Append a note to an item, or up to 50 notes to many items in one call. Never locked, never edits anything, merges with any other writer. Example: {\"id\":\"FT-12\",\"body\":\"Blocked on the schema; see FT-1.\",\"idempotency_key\":\"k-aa11bb22\"}. Batch, all or nothing in one ledger batch under one key (one bad id or body refuses all and names each problem; the same item may appear more than once): {\"comments\":[{\"id\":\"FT-12\",\"body\":\"Blocked on the schema.\"},{\"id\":\"FT-13\",\"body\":\"Done in PR 7.\"}],\"idempotency_key\":\"k-aa11bb23\"}.".into(),
            schema: obj(json!({
                "id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000},
                "comments":{"type":"array","minItems":1,"maxItems":50,"description":"Many comments at once; instead of id and body.","items":{"type":"object","additionalProperties":false,"required":["id","body"],"properties":{"id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000}}}},
                "idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true,
        },
        ToolDef {
            name: "system.status",
            title: "System status of this machine (RECOGNIZER)",
            description: "Deferred (tool search). The System panel's data for the machine the server runs on: CPU percent and load, memory, disk, SoC temperature, Raspberry Pi power flags (under-voltage, throttling; now and since boot), uptime, OS, network links (names and up/down only), failed systemd units and clock sync, plus sparkline history (oldest first). A value is null where the platform does not provide it or it has not been read yet; not_collected lists what this tool does not cover; collected_ms says when each value was read; history.window gives each series' sample interval and span. collector is own (this server's collector, ticked by these calls) until the server runs inside GRID, then gridd. Examples: {}; {\"history\":false} for the current values only; {\"max_bytes\":2000,\"cost_hint\":true}. Read-only; touches no items.".into(),
            schema: obj(json!({
                "history":{"type":"boolean","description":"Include the sparkline history (default true)."},
                "max_bytes": max_bytes(),
                "cost_hint":{"type":"boolean","description":"Add what this result cost and cheaper ways to ask."}
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
    ]
}
