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
        "description":"Unique per call, 8-128 chars; resend the same key to retry."})
}
fn max_bytes() -> Value {
    json!({"type":"integer","minimum":500,"maximum":200000})
}

/// The properties of one find query (the same whether it stands alone or is
/// one of `queries`).
fn find_query_props() -> Value {
    json!({
        "view":{"enum":["logs"]},
        "kinds":{"type":"array","items":{"type":"string"},"maxItems":10},
        "state":{"enum":["open","closed","any"]},
        "filter":{"type":"object"},
        "text":{"type":"string","maxLength":200},
        "fields":{"type":"array","items":{"type":"string"},"maxItems":20},
        "order":{"enum":["id","-id","updated","-updated","urgency","-urgency"]},
        "limit":{"type":"integer","minimum":1,"maximum":200},
        "cursor":{"type":"string"},
        "count_only":{"type":"boolean"},
        "seen":{"type":"boolean"}
    })
}

pub fn catalog() -> Vec<ToolDef> {
    // every tool takes the session its caller got from brief (no description:
    // the per-tool token cap is tight; brief and the server instructions say it)
    let with_session = |mut schema: Value| {
        if let Some(p) = schema["properties"].as_object_mut() {
            p.insert("session".into(), json!({"type":"string"}));
        }
        schema
    };
    let obj = |props: Value, required: Vec<&str>| {
        with_session(
            json!({"type":"object","additionalProperties":false,"properties":props,"required":required}),
        )
    };
    vec![
        ToolDef {
            name: "brief",
            title: "Orient: what changed, who holds what, what is blocked",
            description: "Start here: orient with state, changes since your last brief, who holds what, blocked work, open retractions (ack them) and suggested next work, as ids and short rows. The first call mints your session; pass it as session on every call (writes without it are warned or refused). Example: {} first; then {\"session\":\"s-1-ab12\",\"reconcile\":{\"ack\":[\"r:12:FT-3\"]}}. focus names a project or item id; budget caps tokens. Read-only.".into(),
            schema: obj(json!({
                "since":{"type":"string","description":"A marker from an earlier brief, like \"m:120\". Omit for what changed since your last brief."},
                "focus":{"type":"string"},
                "budget":{"type":"integer","minimum":500,"maximum":50000},
                "reconcile":{"type":"object","additionalProperties":false,"properties":{
                    "ack":{"type":"array","items":{"type":"string"}},
                    "check":{"type":"array","items":{"type":"string"}},
                    "wake":{"type":"string"}}}
            }), vec![]),
            read_only: true, destructive: false, idempotent: true, write: false, always_load: true,
        },
        ToolDef {
            name: "find",
            title: "Find items: filters plus text, compact rows",
            description: "Search (look up, locate), list and count items (tasks, epics, tickets) by kind, status, tag, text, blocked, closed or filter. Returns compact rows (v = expected_version) and cursor. Examples: {\"queries\":[{\"text\":\"login\"}]}; {\"queries\":[{\"filter\":{\"updated\":{\"gte\":\"2026-12-01\"}}}]} (updated: ms or home-zone date). Queries share max_bytes (see next_cursor, skipped_queries). view:logs = log feed.".into(),
            schema: {
                // Everything is a batch: one query is a one-item list. The
                // Query schema is inline (it is used once; no $ref needed).
                let mut q = find_query_props();
                if let Some(m) = q.as_object_mut() {
                    m.insert("label".into(), json!({"type":"string","maxLength":80}));
                }
                with_session(json!({
                    "type":"object","additionalProperties":false,
                    "properties":{
                        "queries":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"object","additionalProperties":false,"properties":q}},
                        "max_bytes": max_bytes(),
                        "cost_hint":{"type":"boolean"}
                    },
                    "required":["queries"]
                }))
            },
            read_only: true, destructive: false, idempotent: true, write: false, always_load: true,
        },
        ToolDef {
            name: "get",
            title: "Get items by id (several at once)",
            description: "Get (read, open, load) up to 50 items by id at once: details, current version. views: summary (default, small), work (what you need to act: links, blockers, children, live claim, last comment), full (every field and stamp), history (recent changes). Every item returns v. Examples: {\"ids\":[\"FT-12\"]}; {\"ids\":[\"FT-1\",\"FT-2\",\"FT-3\"],\"view\":\"work\"}; {\"ids\":[\"FT-12\"],\"view\":\"full\",\"fields\":[\"title\",\"status\"]}. Registry @system: this machine's CPU, memory, disk, power and links (view full adds sparklines). @logs: log counts. @devices: device list; @device/<id>: its ops. @view/sha256:<hex>: a stored file in the viewer (/page/N, /text). Also @kinds, @categories, @tags, @sessions. Read-only.".into(),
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
            description: "Preview (dry run) up to 200 ops; nothing is written, all or nothing. ops: create, capture, update (set kind changes kind), move, link, unlink, close, reopen, void, tag, untag, for_each, undo, device ({\"op\":\"device\",\"device\",\"action\",\"args\",\"why\"}; alone, see @devices). Examples: {\"op\":\"create\",\"kind\":\"task\",\"fields\":{...},\"as\":\"$e1\"}; {\"op\":\"update\",\"id\":\"FT-5\",\"expected_version\":\"v:2\",\"set\":{...}}; {\"op\":\"link\",\"from\":\"FT-5\",\"type\":\"blocks\",\"to\":\"FT-6\"}; {\"op\":\"close\",\"where\":{\"filter\":{...}}} (where selects items instead of id). Returns plan_id (single use, expires) and the exact apply call. Updates, moves, closes, unlinks need expected_version from a read; tag, untag, link do not.".into(),
            schema: obj(json!({
                "ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},
                "claim":{"type":"object","additionalProperties":false,"required":["id","token"],"properties":{"id":{"type":"string"},"token":{"type":"string"}},"description":"Claim you hold, if the items are claimed."}
            }), vec!["ops"]),
            read_only: true, destructive: false, idempotent: false, write: false, always_load: true,
        },
        ToolDef {
            name: "apply",
            title: "Apply a plan (all or nothing)",
            description: "Commits a plan_id from plan, every op in it (up to 200, many items) all or nothing, in one ledger batch under one idempotency_key. If anything the plan read changed since, nothing is written and you get a conflict with the current state as JSON, who changed it, and a ready re-plan when it is safe. Retries are safe with the same idempotency_key. Example: {\"plan_id\":\"pl-4101\",\"idempotency_key\":\"k-3f9c2a77\"}. Capture without a plan: ops (merge-safe: capture, tag/untag by id, only comments, or only mark_seen; read-only device ops; up to 200) instead of plan_id: {\"ops\":[{\"op\":\"capture\",\"subject\":\"Shed light\"}],\"idempotency_key\":\"k-cap-7a1e\"}.".into(),
            schema: obj(json!({"plan_id":{"type":"string"},"ops":{"type":"array","items":{"type":"object"},"minItems":1,"maxItems":200},"idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: true, idempotent: true, write: true, always_load: true,
        },
        ToolDef {
            name: "claim",
            title: "Claim items (a lease) or renew one",
            description: "Claim (lock, reserve, take, assign, own) items with a lease so others cannot change them until it expires. Returns claim id, a token (keep it) and a generation per item. Same idempotency_key: same token while the lease lives (memory only; lost on restart). Writes to claimed items must present the claim; a lapsed lease someone else took is refused as stale_generation. Example: {\"ids\":[\"FT-12\"],\"idempotency_key\":\"k-1a2b3c4d\"}; renew: {\"renew\":{\"id\":\"cl-3\",\"token\":\"...\"},\"idempotency_key\":\"k-5e6f7a8b\"}.".into(),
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
            description: "Release (unlock, free, return, hand back, done) a lease you hold: one claim, or up to 50 at once, each with its token (over MCP the token is always needed). Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"reason\":\"done\",\"idempotency_key\":\"k-9d8c7b6a\"}. Batch, all or nothing under one key (one bad or duplicate claim refuses all and names each problem): {\"claims\":[{\"claim\":\"cl-3\",\"token\":\"...\"},{\"claim\":\"cl-4\",\"token\":\"...\"}],\"idempotency_key\":\"k-9d8c7b6c\"}.".into(),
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
            description: "Append a note to an item, or up to 50 notes to many items in one call. Never locked, never edits anything, merges with any other writer. Example: {\"id\":\"FT-12\",\"body\":\"Blocked on the schema; see FT-1.\",\"idempotency_key\":\"k-aa11bb22\"}. Batch, all or nothing under one key (one bad id or body refuses all and names each problem; the same item may appear more than once): {\"comments\":[{\"id\":\"FT-12\",\"body\":\"Blocked on the schema.\"},{\"id\":\"FT-13\",\"body\":\"Done in PR 7.\"}],\"idempotency_key\":\"k-aa11bb23\"}.".into(),
            schema: obj(json!({
                "id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000},
                "comments":{"type":"array","minItems":1,"maxItems":50,"description":"Many comments at once; instead of id and body.","items":{"type":"object","additionalProperties":false,"required":["id","body"],"properties":{"id":{"type":"string"},"body":{"type":"string","minLength":1,"maxLength":4000}}}},
                "idempotency_key": key_prop()}), vec!["idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true, always_load: false,
        },
        ToolDef {
            name: "upload",
            title: "Upload files (store attachments)",
            description: "Upload (store, add) files as blobs to attach to tickets or other items; returns each blob id, size and sniffed type. Same bytes are stored once. Example, then attach with plan: {\"op\":\"attach\",\"id\":\"FT-12\",\"blob\":\"blob:sha256:...\",\"filename\":\"wiring.jpg\"}. A local file under the server's upload roots: {\"files\":[{\"path\":\"/home/me/scan.pdf\"}],\"idempotency_key\":\"k-up00001\"}. Inline, at most 1 MiB: {\"files\":[{\"base64\":\"iVBORw0...\",\"filename\":\"pic.png\"}],\"idempotency_key\":\"k-up00002\"}. Up to 20 files per call.".into(),
            schema: obj(json!({
                "files":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","additionalProperties":false,"properties":{
                    "path":{"type":"string","maxLength":4096,"description":"Absolute path under an upload root."},
                    "base64":{"type":"string","maxLength":1398104},
                    "filename":{"type":"string","minLength":1,"maxLength":255,"description":"With base64."}}}},
                "idempotency_key": key_prop()}), vec!["files","idempotency_key"]),
            read_only: false, destructive: false, idempotent: true, write: true, always_load: false,
        },
    ]
}
