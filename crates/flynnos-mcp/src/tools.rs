//! The tool catalog: names, descriptions with usage examples, strict input
//! schemas and honest annotations. Core profile, deterministic order.

use rmcp::model::{MetaObject, Tool, ToolAnnotations};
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
    /// Marked `anthropic/alwaysLoad`: the client loads it up front instead of
    /// through tool search (F-023).
    pub always_load: bool,
}

impl ToolDef {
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
        if self.always_load {
            let mut m = serde_json::Map::new();
            m.insert("anthropic/alwaysLoad".into(), Value::Bool(true));
            tool.with_meta(MetaObject(m))
        } else {
            tool
        }
    }
}

fn key_prop() -> Value {
    json!({"type":"string","minLength":8,"maxLength":128,
        "description":"Your own unique key for this call, 8-128 characters (a uuid is fine). Send the same key to retry safely."})
}
fn max_bytes() -> Value {
    json!({"type":"integer","minimum":500,"maximum":200000,"description":"Response byte budget (default 24000); queries share it."})
}

/// The properties of one find query (the same whether it stands alone or is
/// one of `queries`).
fn find_query_props() -> Value {
    json!({
        "view":{"enum":["logs"]},
        "kinds":{"type":"array","items":{"type":"string"},"maxItems":10},
        "state":{"type":"string","enum":["open","closed","any"]},
        "filter":{"type":"object","description":"field -> value, or field -> {op: value}."},
        "text":{"type":"string","maxLength":200,"description":"All words must match."},
        "fields":{"type":"array","items":{"type":"string"},"maxItems":20},
        "order":{"type":"string","enum":["id","-id","updated","-updated","urgency","-urgency"]},
        "limit":{"type":"integer","minimum":1,"maximum":200},
        "cursor":{"type":"string"},
        "count_only":{"type":"boolean"},
        "seen":{"type":"boolean"}
    })
}

pub fn catalog() -> Vec<ToolDef> {
    let obj = |props: Value, required: Vec<&str>| json!({"type":"object","additionalProperties":false,"properties":props,"required":required});
    vec![
        ToolDef {
            name: "brief",
            title: "Orient: what changed, who holds what, what is blocked",
            description: "Start here: orient with a summary of state, what changed, who holds what, what is in progress and blocked, and suggested next work. Returns what changed since your marker, what is in progress and who holds it, what is blocked, and suggested next work, as ids and short rows (no bodies). Example: {} for the first look; then {\"since\":\"m:120\"} with the marker the last brief returned. Read-only.".into(),
            schema: obj(json!({
                "since":{"type":"string","description":"A marker from an earlier brief, like \"m:120\". Omit for the latest changes."},
                "limit":{"type":"integer","minimum":1,"maximum":50,"description":"Rows per section (default 10)."}
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false, always_load: true,
        },
        ToolDef {
            name: "find",
            title: "Find items: filters plus text, compact rows",
            description: "Search (look up, locate), list and count items (tasks, epics, tickets) by kind, status, tag, text or filter. queries: 1 to 10 (one is a list too). Returns results[]: compact rows, cursor, v per row (expected_version). Example: {\"queries\":[{\"text\":\"login\"},{\"filter\":{\"status\":\"doing\"},\"count_only\":true}]}. Filter keys: item fields, computed (lane, ready, urgency), kind, parent, closed, claimed, blocked, has_children; ops: eq ne in lt lte gt gte exists contains. Queries share max_bytes (see next_cursor, skipped_queries). view:logs = log feed. Read-only.".into(),
            schema: {
                // Everything is a batch: one query is a one-item list. The
                // Query schema is inline (it is used once; no $ref needed).
                let mut q = find_query_props();
                if let Some(m) = q.as_object_mut() {
                    m.insert("label".into(), json!({"type":"string","maxLength":80}));
                }
                json!({
                    "type":"object","additionalProperties":false,
                    "properties":{
                        "queries":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"object","additionalProperties":false,"properties":q}},
                        "max_bytes": max_bytes(),
                        "cost_hint":{"type":"boolean","description":"Add the cost."}
                    },
                    "required":["queries"]
                })
            },
            read_only: true, destructive: false, idempotent: true, write: false, always_load: true,
        },
        ToolDef {
            name: "get",
            title: "Get items by id (several at once)",
            description: "Get (read, open, load) up to 50 items by id at once: details, current version. views: summary (default, small), work (what you need to act: links, blockers, children, live claim, last comment), full (every field and stamp), history (recent changes). Every item returns v. Examples: {\"ids\":[\"FT-12\"]}; {\"ids\":[\"FT-1\",\"FT-2\",\"FT-3\"],\"view\":\"work\"}; {\"ids\":[\"FT-12\"],\"view\":\"full\",\"fields\":[\"title\",\"status\"]}. Registry @system: this machine's CPU, memory, disk, temperature, power and links ({\"ids\":[\"@system\"]}; view full adds sparklines). @logs: log counts. Also @kinds, @categories, @tags. Read-only.".into(),
            schema: obj(json!({
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50},
                "view":{"type":"string","enum":["summary","work","full","history"]},
                "fields":{"type":"array","items":{"type":"string"},"maxItems":20,"description":"Limit the fields object to these names."},
                "seen":{"type":"boolean"},
                "max_bytes": max_bytes(),
                "cost_hint":{"type":"boolean"}
            }), vec!["ids"]),
            read_only: true, destructive: false, idempotent: true, write: false, always_load: true,
        },
        ToolDef {
            name: "history",
            title: "Change history of one item, or the change feed",
            description: "Change history (timeline, edits, changelog, audit trail): who changed what and when. With id: that item's changes, newest first. With ids (up to 50): each item's changes, newest first, in one response with one shared byte budget (limit applies per item; a cut item says truncated; items the budget cannot afford are listed in omitted_ids). With since: every change after a marker, oldest first (a feed you can follow). Examples: {\"id\":\"FT-12\"}; {\"ids\":[\"FT-12\",\"FT-13\",\"FT-1\"],\"limit\":5}; {\"since\":\"m:120\",\"limit\":50}. Read-only.".into(),
            schema: obj(json!({
                "id":{"type":"string"},
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50,"description":"Many items at once; instead of id and since."},
                "since":{"type":"string","description":"A marker like \"m:120\". With neither id, ids nor since: the whole feed from the start."},
                "limit":{"type":"integer","minimum":1,"maximum":100,"description":"Entries per item (with ids) or in total."},
                "max_bytes": max_bytes()
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false, always_load: false,
        },
        ToolDef {
            name: "plan",
            title: "Plan a batch of changes (preview, nothing is written)",
            description: "INTERIM until the shared write engine lands. Answers 'what happens if I do this' for an ordered batch of up to 200 ops, with nothing written; many edits, closes and tags are one plan and one apply, all or nothing. ops: create, capture, update (set kind to change kind), move, link, unlink, close, reopen, void, tag, untag, for_each, undo ({\"op\":\"undo\",\"receipt\":\"rc-12\"}, within 15 min). Instead of id, an op may take targets {\"FT-12\":\"v:3\"} or where {...} (\"all\":true selects everything; over 200 is too_many). Items made in the batch get handles ($e1) usable later in it; for_each repeats a template per value ({i}, {value}, {prev}). Every problem comes back at once with its location. A good plan returns plan_id (single use, yours only, expires) and the exact apply call. Example: {\"ops\":[{\"op\":\"create\",\"kind\":\"epic\",\"as\":\"$e\",\"fields\":{\"subject\":\"Ship\"}},{\"op\":\"update\",\"id\":\"FT-5\",\"expected_version\":\"v:2\",\"set\":{\"status\":\"doing\"}},{\"op\":\"close\",\"id\":\"FT-7\",\"expected_version\":\"v:3\",\"resolution\":\"done\"}]}. Updates, moves, closes and unlinks need expected_version from a read; tag, untag and link do not. Read-only (writes nothing).".into(),
            schema: obj(json!({
                "ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},
                "claim":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}},"description":"A claim you hold, when the items are claimed."}
            }), vec!["ops"]),
            read_only: true, destructive: false, idempotent: false, write: false, always_load: true,
        },
        ToolDef {
            name: "apply",
            title: "Apply a plan (all or nothing)",
            description: "INTERIM until the shared write engine lands. Commits a plan_id from plan, every op in it (up to 200, many items) all or nothing, in one ledger batch under one idempotency_key. If anything the plan read changed since, nothing is written and you get a conflict with the current state as JSON, who changed it, and a ready re-plan when it is safe. Retries are safe with the same idempotency_key. Example: {\"plan_id\":\"pl-4101\",\"idempotency_key\":\"k-3f9c2a77\"}. Capture without a plan: ops (merge-safe: capture, tag/untag by id, only comments, or only mark_seen; up to 200) instead of plan_id: {\"ops\":[{\"op\":\"capture\",\"subject\":\"Shed light\"}],\"idempotency_key\":\"k-cap-7a1e\"}.".into(),
            schema: obj(json!({"plan_id":{"type":"string"},"ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},"idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: true, idempotent: true, write: true, always_load: true,
        },
        ToolDef {
            name: "claim",
            title: "Claim items (a lease) or renew one",
            description: "Claim (lock, reserve, take, assign, own) items with a lease so others cannot change them until it expires. Returns claim id, a token (keep it) and a generation per item. Repeating the same call with the same idempotency_key returns the same token while the lease is live and the server has not restarted (the token is held in memory only, never in the ledger or logs). Writes to claimed items must present the claim; a lease that ran out and was taken by someone else is refused as stale_generation. Examples: {\"ids\":[\"FT-12\"],\"ttl_s\":600,\"idempotency_key\":\"k-1a2b3c4d\"}; renew: {\"renew\":{\"id\":\"cl-3\",\"token\":\"...\"},\"ttl_s\":600,\"idempotency_key\":\"k-5e6f7a8b\"}. Comments are never locked.".into(),
            schema: obj(json!({
                "ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":50},
                "ttl_s":{"type":"integer","minimum":1,"maximum":3600,"description":"Lease length (default 900)."},
                "note":{"type":"string","maxLength":200},
                "renew":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}}},
                "idempotency_key": key_prop()
            }), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: false, write: true, always_load: false,
        },
        ToolDef {
            name: "release",
            title: "Release claims (one or many, all or nothing)",
            description: "Release (unlock, free, return, unassign, drop) a lease you hold, one claim or up to 50 at once, with each claim's token (claim returned it once). Only the owner may release a claim without its token; over MCP the token is always needed. Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"reason\":\"done for now\",\"idempotency_key\":\"k-9d8c7b6a\"}. Batch, all or nothing in one ledger batch under one key (a claim that cannot be released, or a duplicate, refuses all and names each problem): {\"claims\":[{\"claim\":\"cl-3\",\"token\":\"...\"},{\"claim\":\"cl-4\",\"token\":\"...\"}],\"idempotency_key\":\"k-9d8c7b6c\"}.".into(),
            schema: obj(json!({
                "claim":{"type":"string"},"token":{"type":"string"},
                "claims":{"type":"array","minItems":1,"maxItems":50,"description":"Many claims at once; instead of claim and token.","items":{"type":"object","additionalProperties":false,"required":["claim"],"properties":{"claim":{"type":"string"},"token":{"type":"string"}}}},
                "reason":{"type":"string","minLength":1,"maxLength":500,"description":"Why, kept with the release in history."},
                "idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true, always_load: false,
        },
        ToolDef {
            name: "comment",
            title: "Add comments (append-only, one or many)",
            description: "Append a note to an item, or up to 50 notes to many items in one call. Never locked, never edits anything, merges with any other writer. Example: {\"id\":\"FT-12\",\"body\":\"Blocked on the schema; see FT-1.\",\"idempotency_key\":\"k-aa11bb22\"}. Batch, all or nothing in one ledger batch under one key (one bad id or body refuses all and names each problem; the same item may appear more than once): {\"comments\":[{\"id\":\"FT-12\",\"body\":\"Blocked on the schema.\"},{\"id\":\"FT-13\",\"body\":\"Done in PR 7.\"}],\"idempotency_key\":\"k-aa11bb23\"}.".into(),
            schema: obj(json!({
                "id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000},
                "comments":{"type":"array","minItems":1,"maxItems":50,"description":"Many comments at once; instead of id and body.","items":{"type":"object","additionalProperties":false,"required":["id","body"],"properties":{"id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000}}}},
                "idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true, always_load: false,
        },
    ]
}
