//! A small in-memory tickets service behind `fake-arcade`, with the real
//! tools' reply shapes (as probed from `flynnos-mcp`): `find` rows as
//! objects, `get view=full` items with `fields` and `computed`, `plan` with a
//! `preview`, `apply` with `data.ledger.receipt`, inline `capture` and
//! `mark_seen`. Synthetic data only. With `read_only` every write is refused
//! `read_only`, as the forced command `--read-only true` does.

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub struct Fake {
    pub read_only: bool,
    items: BTreeMap<u32, Item>,
    next: u32,
    receipts: u32,
    plans: BTreeMap<String, Vec<Value>>,
    seen: BTreeMap<String, u32>,
    pub comments: Vec<(String, String)>,
}

struct Item {
    v: u32,
    kind: String,
    fields: Map<String, Value>,
    closed: bool,
}

impl Item {
    fn lane(&self) -> &'static str {
        if self.closed {
            return "done";
        }
        match self.fields["status"].as_str().unwrap_or("") {
            "asked" => "needs_flynn",
            "new" => "ideas",
            "doing" => "in_progress",
            "waiting" => "blocked_waiting",
            _ => "todo",
        }
    }
}

fn id(n: u32) -> String {
    format!("FT-{n}")
}

fn num(id: &str) -> Option<u32> {
    id.strip_prefix("FT-")?.parse().ok()
}

fn ver(v: &Value) -> u32 {
    v.as_str()
        .and_then(|s| s.strip_prefix("v:"))
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn refused(code: &str, message: &str) -> (bool, Value) {
    (true, json!({"error": {"code": code, "message": message}}))
}

impl Fake {
    pub fn new(read_only: bool) -> Fake {
        let mut f = Fake {
            read_only,
            items: BTreeMap::new(),
            next: 1,
            receipts: 0,
            plans: BTreeMap::new(),
            seen: BTreeMap::new(),
            comments: Vec::new(),
        };
        f.add("task", json!({"subject": "wire the shed", "status": "todo", "priority": "high", "due": "2026-12-08", "tags": ["solar"], "body": "run the conduit"}));
        f.add(
            "question",
            json!({"subject": "which breaker?", "status": "asked", "choices": ["20A", "30A"], "recommendation": "30A"}),
        );
        f.add(
            "bug",
            json!({"subject": "gauge reads zero", "status": "doing", "priority": "urgent"}),
        );
        f.add(
            "idea",
            json!({"subject": "weather station", "status": "new"}),
        );
        f
    }

    fn add(&mut self, kind: &str, fields: Value) -> String {
        let mut m = fields.as_object().cloned().unwrap_or_default();
        m.entry("category").or_insert(json!("unsorted"));
        let n = self.next;
        self.next += 1;
        self.items.insert(
            n,
            Item {
                v: 1,
                kind: kind.into(),
                fields: m,
                closed: false,
            },
        );
        id(n)
    }

    fn row(&self, n: u32, it: &Item) -> Value {
        let mut o = Map::new();
        o.insert("id".into(), json!(id(n)));
        o.insert("v".into(), json!(format!("v:{}", it.v)));
        o.insert("kind".into(), json!(it.kind));
        for k in [
            "subject",
            "status",
            "priority",
            "due",
            "tags",
            "category",
            "choices",
            "recommendation",
            "waiting_on",
        ] {
            if let Some(v) = it.fields.get(k) {
                o.insert(k.into(), v.clone());
            }
        }
        o.insert("lane".into(), json!(it.lane()));
        o.insert(
            "group".into(),
            json!(if it.closed { "done" } else { "todo" }),
        );
        o.insert(
            "urgency".into(),
            json!(if it.fields.get("priority") == Some(&json!("urgent")) {
                14.0
            } else {
                1.0
            }),
        );
        let seen = self.seen.get(&id(n)).copied().unwrap_or(0);
        o.insert("unseen".into(), json!(seen < it.v));
        o.insert("overdue".into(), json!(false));
        Value::Object(o)
    }

    fn full(&self, n: u32, it: &Item) -> Value {
        let seen = self.seen.get(&id(n)).copied().unwrap_or(0);
        let last = self.comments.iter().rev().find(|(i, _)| *i == id(n));
        let count = self.comments.iter().filter(|(i, _)| *i == id(n)).count();
        json!({
            "id": id(n), "v": format!("v:{}", it.v), "kind": it.kind, "state": if it.closed {"closed"} else {"open"},
            "fields": it.fields, "blocked_by": [], "children": [], "claim": null,
            "computed": {"group": if it.closed {"done"} else {"todo"}, "lane": it.lane(), "overdue": false, "ready": true, "urgency": 1.0},
            "comments": {"count": count, "last": last.map(|(_, b)| json!({"comment": format!("cm-{count}"), "agent": "portal", "t_local": "2026-12-06T15:30:00.000-07:00", "body": b}))},
            "created": {"agent": "claude", "t_local": "2026-12-06T09:00:00.000-07:00"},
            "updated": {"agent": "claude", "t_local": "2026-12-06T09:00:00.000-07:00"},
            "links": [], "linked_from": [],
            "seen": if seen == 0 { Value::Null } else { json!(format!("v:{seen}")) },
            "unseen": seen < it.v,
        })
    }

    pub fn find(&self, q: &Value) -> Value {
        let state = q["state"].as_str().unwrap_or("open");
        let text = q["text"].as_str().unwrap_or("").to_lowercase();
        let rows: Vec<Value> = self
            .items
            .iter()
            .filter(|(_, it)| match state {
                "open" => !it.closed,
                "closed" => it.closed,
                _ => true,
            })
            .filter(|(_, it)| {
                q["filter"]
                    .as_object()
                    .is_none_or(|f| f.iter().all(|(k, v)| k != "lane" || v == &json!(it.lane())))
            })
            .filter(|(_, it)| {
                q["kinds"]
                    .as_array()
                    .is_none_or(|k| k.iter().any(|x| x == &json!(it.kind)))
            })
            .filter(|(_, it)| {
                text.is_empty()
                    || it.fields["subject"]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(&text)
            })
            .map(|(n, it)| self.row(*n, it))
            .collect();
        json!({"queries": 1, "results": [{"query": 0, "state": state, "counts": {"total": rows.len()}, "shown": rows.len(), "rows": rows}]})
    }

    pub fn get(&self, args: &Value) -> Value {
        let items: Vec<Value> = args["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| {
                let n = num(i.as_str()?)?;
                Some(self.full(n, self.items.get(&n)?))
            })
            .collect();
        json!({"items": items, "view": "full"})
    }

    pub fn plan(&mut self, args: &Value) -> (bool, Value) {
        let ops = args["ops"].as_array().cloned().unwrap_or_default();
        let mut preview = Vec::new();
        for (i, op) in ops.iter().enumerate() {
            match op["op"].as_str().unwrap_or("") {
                "update" | "close" | "reopen" => {
                    let Some(it) = op["id"]
                        .as_str()
                        .and_then(num)
                        .and_then(|n| self.items.get(&n))
                    else {
                        return refused("not_found", "no such ticket");
                    };
                    if ver(&op["expected_version"]) != it.v {
                        return (
                            true,
                            json!({"error": {"code": "conflict", "message": "changed since you read it",
                                "conflicts": [{"at": format!("/ops/{i}"), "overlap": [{"field": "priority", "by": "claude"}],
                                    "changed_by": {"agent": "claude", "t_local": "2026-12-06T15:40:00.000-07:00"},
                                    "current_state": {"fields": {"priority": "urgent"}}}]}}),
                        );
                    }
                    let mut p = json!({"i": i, "op": op["op"], "id": op["id"]});
                    if op["op"] == "update" {
                        let ch: Vec<Value> = op["set"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .map(|(k, v)| json!({"field": k, "from": it.fields.get(k), "to": v}))
                            .collect();
                        p["changes"] = json!(ch);
                    }
                    if op["op"] == "close" {
                        p["status"] = json!({"from": it.fields["status"], "to": "done"});
                        p["unblocks"] = json!([]);
                    }
                    preview.push(p);
                }
                "create" => preview.push(
                    json!({"i": i, "op": "create", "kind": op["kind"], "fields": op["fields"]}),
                ),
                other => preview.push(json!({"i": i, "op": other})),
            }
        }
        let id = format!("pl-{}", self.plans.len() + 1);
        self.plans.insert(id.clone(), ops);
        (
            false,
            json!({"plan_id": id, "expires_in_s": 600, "counts": {"update": 1}, "preview": preview, "warnings": [], "replanned": []}),
        )
    }

    fn run(&mut self, ops: &[Value]) -> Vec<String> {
        let mut created = Vec::new();
        for op in ops {
            match op["op"].as_str().unwrap_or("") {
                "update" => {
                    if let Some(it) = op["id"]
                        .as_str()
                        .and_then(num)
                        .and_then(|n| self.items.get_mut(&n))
                    {
                        for (k, v) in op["set"].as_object().into_iter().flatten() {
                            it.fields.insert(k.clone(), v.clone());
                        }
                        it.v += 1;
                    }
                }
                "close" | "reopen" => {
                    if let Some(it) = op["id"]
                        .as_str()
                        .and_then(num)
                        .and_then(|n| self.items.get_mut(&n))
                    {
                        it.closed = op["op"] == "close";
                        it.v += 1;
                    }
                }
                "create" => {
                    let k = op["kind"].as_str().unwrap_or("task").to_string();
                    created.push(self.add(&k, op["fields"].clone()));
                }
                "capture" => {
                    created
                        .push(self.add("idea", json!({"subject": op["subject"], "status": "new"})));
                }
                _ => {}
            }
        }
        created
    }

    fn write_result(&mut self, created: Vec<String>, applied: usize) -> (bool, Value) {
        self.receipts += 1;
        (
            false,
            json!({"data": {"created_ids": created, "ledger": {"receipt": format!("rc-{}", self.receipts)}, "undo": {"op": "undo"}},
                   "mws": {"applied_count": applied, "outcome": "applied"}}),
        )
    }

    pub fn apply(&mut self, args: &Value) -> (bool, Value) {
        if self.read_only {
            return refused("read_only", "the server is read-only");
        }
        if let Some(pid) = args["plan_id"].as_str() {
            let Some(ops) = self.plans.remove(pid) else {
                return refused("plan_not_found", "no such plan");
            };
            let c = self.run(&ops);
            return self.write_result(c, ops.len());
        }
        let ops = args["ops"].as_array().cloned().unwrap_or_default();
        if ops.first().is_some_and(|o| o["op"] == "mark_seen") {
            let mut moved = 0;
            if let Some(m) = ops[0]["items"].as_object() {
                for (k, v) in m {
                    self.seen.insert(k.clone(), ver(v));
                    moved += 1;
                }
            } else if ops[0]["all"] == true {
                for (n, it) in &self.items {
                    self.seen.insert(id(*n), it.v);
                    moved += 1;
                }
            }
            return (
                false,
                json!({"data": {"moved": moved}, "mws": {"applied_count": 1}}),
            );
        }
        let c = self.run(&ops);
        self.write_result(c, ops.len())
    }

    pub fn comment(&mut self, args: &Value) -> (bool, Value) {
        if self.read_only {
            return refused("read_only", "the server is read-only");
        }
        for c in args["comments"].as_array().into_iter().flatten() {
            self.comments.push((
                c["id"].as_str().unwrap_or("").to_string(),
                c["body"].as_str().unwrap_or("").to_string(),
            ));
        }
        self.write_result(Vec::new(), 1)
    }

    pub fn release(&mut self, _args: &Value) -> (bool, Value) {
        if self.read_only {
            return refused("read_only", "the server is read-only");
        }
        refused(
            "not_permitted",
            "only the owner may release without a token",
        )
    }
}
