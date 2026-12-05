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
        Tool::new(self.name, self.description.clone(), schema)
            .with_title(self.title)
            .with_annotations(ann)
    }
}

fn key_prop() -> Value {
    json!({"type":"string","minLength":8,"maxLength":128,
        "description":"Your own unique key for this call, 8-128 characters (a uuid is fine). Send the same key to retry safely; a different request under the same key is refused."})
}
fn max_bytes() -> Value {
    json!({"type":"integer","minimum":500,"maximum":200000,"description":"Response budget in bytes (default 24000). A cut result says truncated and names the argument that narrows it."})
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
            description: "Search items. Returns compact rows with counts and a cursor. Every row carries v, the version token to send back as expected_version. Examples: {\"text\":\"login\"}; {\"kinds\":[\"task\"],\"filter\":{\"status\":\"doing\"},\"fields\":[\"title\",\"priority\"]}; {\"filter\":{\"priority\":{\"lte\":1},\"blocked\":false},\"limit\":10}; {\"count_only\":true}. Filter keys are item fields or kind, parent, closed, claimed, blocked, has_children; operators are eq, ne, in, lt, lte, gt, gte, exists, contains. state defaults to open. Read-only.".into(),
            schema: obj(json!({
                "kinds":{"type":"array","items":{"type":"string"},"maxItems":10},
                "state":{"type":"string","enum":["open","closed","any"],"description":"Default open."},
                "filter":{"type":"object","description":"field -> value, or field -> {op: value}."},
                "text":{"type":"string","maxLength":200,"description":"Every word must appear (case-insensitive) in the id or a text field."},
                "fields":{"type":"array","items":{"type":"string"},"maxItems":20,"description":"Fields to return per row. Default: the summary fields."},
                "order":{"type":"string","enum":["id","-id","updated","-updated"]},
                "limit":{"type":"integer","minimum":1,"maximum":200,"description":"Rows per page (default 25)."},
                "cursor":{"type":"string","description":"next_cursor from the previous page of the same query."},
                "count_only":{"type":"boolean","description":"Return only the counts."},
                "max_bytes": max_bytes(),
                "cost_hint":{"type":"boolean","description":"Add what this result cost and cheaper ways to ask."}
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "get",
            title: "Get items by id (several at once)",
            description: "Read up to 50 items. views: summary (default, small), work (what you need to act: links, blockers, children, live claim, last comment), full (every field and stamp), history (recent changes). Every item returns v. Examples: {\"ids\":[\"T-12\"]}; {\"ids\":[\"E-1\",\"T-2\",\"T-3\"],\"view\":\"work\"}; {\"ids\":[\"T-12\"],\"view\":\"full\",\"fields\":[\"title\",\"status\"]}. Read-only.".into(),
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
            description: "Who changed what and when. With id: that item's changes, newest first. With since: every change after a marker, oldest first (a feed you can follow). Examples: {\"id\":\"T-12\"}; {\"since\":\"m:120\",\"limit\":50}. Read-only.".into(),
            schema: obj(json!({
                "id":{"type":"string"},
                "since":{"type":"string","description":"A marker like \"m:120\"."},
                "limit":{"type":"integer","minimum":1,"maximum":100},
                "max_bytes": max_bytes()
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false,
        },
        ToolDef {
            name: "plan",
            title: "Plan a batch of changes (preview, nothing is written)",
            description: "INTERIM until the shared write engine lands. Answers 'what happens if I do this' for an ordered batch, with no change made. ops: create, update, move, link, unlink, close, reopen, for_each. Items made in the batch get handles ($e1) usable later in the same batch; for_each repeats a template per value ({i}, {value}, {prev}). Every problem comes back at once with its location. A good plan returns plan_id (single use, yours only, expires) and the exact apply call; a refused batch gets no plan_id. Example: {\"ops\":[{\"op\":\"create\",\"kind\":\"epic\",\"as\":\"$e\",\"fields\":{\"title\":\"Ship\"}},{\"op\":\"for_each\",\"values\":[\"a\",\"b\"],\"template\":{\"op\":\"create\",\"kind\":\"task\",\"parent\":\"$e\",\"fields\":{\"title\":\"Do {value}\"}}},{\"op\":\"update\",\"id\":\"T-5\",\"expected_version\":\"v:2\",\"set\":{\"status\":\"doing\"}}]}. Updates, moves, closes and unlinks need expected_version from a read. Read-only (writes nothing).".into(),
            schema: obj(json!({
                "ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},
                "claim":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}},"description":"A claim you hold, when the items are claimed."}
            }), vec!["ops"]),
            read_only: true, destructive: false, idempotent: false, write: false,
        },
        ToolDef {
            name: "apply",
            title: "Apply a plan (all or nothing)",
            description: "INTERIM until the shared write engine lands. Commits a plan_id from plan, all or nothing, in one ledger batch. If anything the plan read changed since, nothing is written and you get a conflict with the current state as JSON, who changed it, and a ready re-plan when it is safe. Retries are safe with the same idempotency_key. Example: {\"plan_id\":\"pl-4101\",\"idempotency_key\":\"k-3f9c2a77\"}.".into(),
            schema: obj(json!({"plan_id":{"type":"string"},"idempotency_key": key_prop()}), vec!["plan_id","idempotency_key"]),
            read_only: false, destructive: true, idempotent: true, write: true,
        },
        ToolDef {
            name: "claim",
            title: "Claim items (a lease) or renew one",
            description: "Take a lease on items so others cannot change them until it expires. Returns claim id, a token (keep it) and a generation per item. Repeating the same call with the same idempotency_key returns the same token while the lease is live and the server has not restarted (the token is held in memory only, never in the ledger or logs). Writes to claimed items must present the claim; a lease that ran out and was taken by someone else is refused as stale_generation. Examples: {\"ids\":[\"T-12\"],\"ttl_s\":600,\"idempotency_key\":\"k-1a2b3c4d\"}; renew: {\"renew\":{\"id\":\"cl-3\",\"token\":\"...\"},\"ttl_s\":600,\"idempotency_key\":\"k-5e6f7a8b\"}. Comments are never locked.".into(),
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
            title: "Release a claim",
            description: "Give a lease back. Needs the claim id and its token; if the token is lost (for example after a server restart) the agent that took the claim may release it without the token. Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"idempotency_key\":\"k-9d8c7b6a\"}; tokenless: {\"claim\":\"cl-3\",\"idempotency_key\":\"k-9d8c7b6b\"}. Identity is self-asserted until per-agent auth, so that fallback is only as strong as the agent name.".into(),
            schema: obj(json!({"claim":{"type":"string"},"token":{"type":"string"},"idempotency_key": key_prop()}), vec!["claim","idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true,
        },
        ToolDef {
            name: "comment",
            title: "Add a comment (append-only)",
            description: "Append a note to an item. Never locked, never edits anything, merges with any other writer. Example: {\"id\":\"T-12\",\"body\":\"Blocked on the schema; see E-1.\",\"idempotency_key\":\"k-aa11bb22\"}.".into(),
            schema: obj(json!({"id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000},"idempotency_key": key_prop()}), vec!["id","body","idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true,
        },
    ]
}
