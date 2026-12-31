//! Work orders (lane 1A): a `create` of a `handoff` that names a ticket
//! (`item`) is a work order. The server fills what the issuer left out
//! (`established`, `constraints`, `remaining`, `receiver`, `parent`,
//! `cursor`) before the planner reads it, and the apply that wrote it
//! answers with the order's id, what it overlaps and the prompt to hand on.
//! A handoff with no `item` passes through unchanged.
//!
//! The issuer of a work order sets only the [`ISSUING`] fields: who issued it
//! and how it ended are written by the steps that own them.
//!
//! The kernel hashes the ops it is given, which here are the filled ones, and
//! what is filled moves with the ledger. So the receipt also keeps the hash
//! of the ops as sent (`wo_sent`), and a key used before is settled on that
//! hash, before anything is filled.

use crate::brief::read_periscope_state;
use crate::core::{Core, id_str, vtok};
use crate::result::write_refused;
use crate::scope::paths_overlap;
use flynnos_items::model::{Actor, ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// The receipt key that keeps the hash of the ops as sent.
const SENT: &str = "wo_sent";
/// The longest entry of `established` and `constraints`, in characters.
const LINE: usize = 200;
/// The most entries of those lists.
const LINES: usize = 20;

/// The fields the issuer of a work order may set.
const ISSUING: [&str; 13] = [
    "item",
    "role",
    "objective",
    "model",
    "paths",
    "devices",
    "orders",
    "remaining",
    "established",
    "constraints",
    "receiver",
    "worktree",
    "branch",
];
/// The keys of a create op that are not fields.
const OP_KEYS: [&str; 8] = [
    "op",
    "kind",
    "fields",
    "as",
    "links",
    "resolution",
    "reason",
    "note",
];

/// The first field of a work order that its issuer may not set, with the path
/// of its op. A `for_each` template is read too, and one whose op or kind is
/// a placeholder counts, since it can become a work order.
fn forged(list: &[Value]) -> Option<(String, String)> {
    list.iter().enumerate().find_map(|(i, op)| {
        let (op, at) = match op["op"].as_str() {
            Some("for_each") => (&op["template"], format!("/ops/{i}/template")),
            _ => (op, format!("/ops/{i}")),
        };
        let may_be =
            |k: &str, want: &str| op[k].as_str().is_some_and(|s| s == want || s.contains('{'));
        if !may_be("op", "create")
            || !may_be("kind", "handoff")
            || field(op, "item").is_none_or(Value::is_null)
        {
            return None;
        }
        // at the top level `parent` is the op's own key, the parent item
        let top = op
            .as_object()?
            .keys()
            .filter(|k| !OP_KEYS.contains(&k.as_str()) && *k != "parent");
        let inner = op["fields"].as_object().into_iter().flat_map(|f| f.keys());
        let bad = top.chain(inner).find(|k| !ISSUING.contains(&k.as_str()))?;
        Some((format!("{at}/{bad}"), bad.clone()))
    })
}

fn refused(key: Option<&str>, path: &str, message: String) -> Box<CallToolResult> {
    let op = if key.is_some() { "apply" } else { "plan" };
    Box::new(write_refused(
        op,
        "invalid_argument",
        message.clone(),
        json!({"problems": [{"path": path, "code": "invalid_argument", "message": message}]}),
        json!({}),
    ))
}

/// Is `op` a `create` of a handoff that names its ticket?
fn is_order(op: &Value) -> bool {
    op["op"] == "create"
        && op["kind"] == "handoff"
        && field(op, "item").is_some_and(Value::is_string)
}

/// A field of a create op, at the top level or in `fields`.
fn field<'a>(op: &'a Value, name: &str) -> Option<&'a Value> {
    op.get(name)
        .or_else(|| op.get("fields").and_then(|f| f.get(name)))
}

fn sent_hash(ops: &Value) -> String {
    disc_sha256::sha256(ops.to_string().as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One line of a list field: no control characters, cut to [`LINE`], and a
/// cut one says so.
fn line(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if out.chars().count() > LINE {
        out = out.chars().take(LINE - 1).chain(['…']).collect();
    }
    out
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The scope of the rules written for a role.
fn rule_scope(role: &str) -> Option<&'static str> {
    match role {
        "pm" => Some("pm"),
        "builder" | "reviewer" => Some("code"),
        "research" => Some("research"),
        _ => None,
    }
}

/// What an order (or a ticket and paths about to become one) shares with the
/// other work under way.
struct Overlap {
    /// `CP-n` of another order, or `cl-n` of a claim.
    with: String,
    who: String,
    same_ticket: bool,
    paths: Vec<(String, String)>,
    devices: Vec<String>,
}

impl Overlap {
    fn words(&self, ticket: &str) -> String {
        let mut parts = Vec::new();
        if self.same_ticket {
            parts.push(format!("is on {ticket} too"));
        }
        if let Some((a, b)) = self.paths.first() {
            let more = self.paths.len() - 1;
            let more = if more == 0 {
                String::new()
            } else {
                format!(" and {more} more")
            };
            parts.push(format!("shares files: {a} / {b}{more}"));
        }
        if !self.devices.is_empty() {
            parts.push(format!("shares devices: {}", self.devices.join(", ")));
        }
        format!("{} ({}) {}", self.with, self.who, parts.join("; "))
    }

    fn to_json(&self) -> Value {
        let mut out = json!({"with": self.with, "who": self.who});
        if self.same_ticket {
            out["same_ticket"] = json!(true);
        }
        if !self.paths.is_empty() {
            out["paths"] = json!(self.paths);
        }
        if !self.devices.is_empty() {
            out["devices"] = json!(self.devices);
        }
        out
    }
}

/// What the order in hand covers.
struct Mine<'a> {
    /// The order's own item number; `None` before it exists.
    order: Option<u64>,
    ticket: u64,
    paths: &'a [String],
    devices: &'a [String],
    /// The session that issues it: its own claims are not an overlap.
    parent: &'a str,
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    fn order_overlaps(&self, v: &View, now: i64, mine: &Mine<'_>) -> Vec<Overlap> {
        let schema = self.store.schema().clone();
        let expire_ms = i64::try_from(self.brief_cfg.handoff_expire_h)
            .unwrap_or(i64::MAX)
            .saturating_mul(3_600_000);
        let mut out = Vec::new();
        let common = |theirs: &[String]| -> Vec<String> {
            mine.devices
                .iter()
                .filter(|d| theirs.contains(d))
                .cloned()
                .collect()
        };
        for it in v.items.values() {
            if it.kind != "handoff" || it.voided || Some(it.id) == mine.order {
                continue;
            }
            let f = |k: &str| it.fields.get(k).and_then(Value::as_str);
            let under_way = match f("state").unwrap_or("open") {
                "open" => now.saturating_sub(it.created.t) < expire_ms,
                "accepted" => true,
                _ => false,
            };
            let Some(their_ticket) = f("item").filter(|_| under_way) else {
                continue;
            };
            let same_ticket = parse_id(&*schema, their_ticket).ok() == Some(mine.ticket);
            let paths = paths_overlap(mine.paths, &strings(it.fields.get("paths")));
            let devices = common(&strings(it.fields.get("devices")));
            if same_ticket || !paths.is_empty() || !devices.is_empty() {
                out.push(Overlap {
                    with: id_str(self, v, it.id),
                    who: format!("{}, {their_ticket}", f("role").unwrap_or("work order")),
                    same_ticket,
                    paths,
                    devices,
                });
            }
        }
        for (c, items) in crate::overview::live_claims(v, now) {
            if c.holder.session == mine.parent {
                continue;
            }
            let asked = |k: &str| strings(v.journal.get(&c.rc).and_then(|j| j.blob.get(k)));
            let same_ticket = items.contains(&mine.ticket);
            let paths = paths_overlap(mine.paths, &asked("paths"));
            let devices = common(&asked("devices"));
            if same_ticket || !paths.is_empty() || !devices.is_empty() {
                out.push(Overlap {
                    with: format!("cl-{}", c.no),
                    who: format!("claim of {} {}", c.holder.agent, c.holder.session),
                    same_ticket,
                    paths,
                    devices,
                });
            }
        }
        out
    }

    /// The ticket's pull requests with what PERISCOPE last saw of them.
    fn order_prs(&self, ticket: &str, it: &ItemState, now: i64) -> Vec<String> {
        let mut out = Vec::new();
        let seen = self
            .brief_cfg
            .periscope_state
            .as_deref()
            .and_then(read_periscope_state)
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map(|v| flynnos_periscope::Periscope::from_saved(&v));
        for (repo, st) in seen.iter().flat_map(|p| p.state.iter()) {
            let repo = repo.rsplit('/').next().unwrap_or(repo);
            for pr in st.open.iter().chain(&st.closed) {
                if !pr.refs.iter().any(|r| r == ticket) {
                    continue;
                }
                let mut text = format!("PR {repo}#{} {}", pr.number, pr.state);
                if pr.state == "open" {
                    // the newest run of each workflow on the branch
                    let mut newest = std::collections::BTreeMap::new();
                    for r in st
                        .runs
                        .iter()
                        .filter(|r| r.branch == pr.branch && r.event == "pull_request")
                    {
                        let slot = newest
                            .entry((r.workflow_id, r.workflow.as_str()))
                            .or_insert(r);
                        if r.created_ms > slot.created_ms {
                            *slot = r;
                        }
                    }
                    let failed = |c: Option<&str>| {
                        matches!(c, Some("failure" | "timed_out" | "startup_failure"))
                    };
                    let ci = if newest.values().any(|r| failed(r.conclusion.as_deref())) {
                        "red"
                    } else if newest.values().any(|r| r.status != "completed") {
                        "running"
                    } else if newest
                        .values()
                        .any(|r| r.conclusion.as_deref() == Some("success"))
                    {
                        "green"
                    } else {
                        "not seen"
                    };
                    text.push_str(&format!(", CI {ci}"));
                }
                if let Some(at) = st.polled_ms {
                    text.push_str(&format!(" (seen {} s ago)", (now - at).max(0) / 1000));
                }
                out.push(text);
            }
        }
        for named in strings(it.fields.get("prs")) {
            let number: String = named
                .chars()
                .rev()
                .take_while(char::is_ascii_digit)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let covered =
                !number.is_empty() && out.iter().any(|l| l.contains(&format!("#{number} ")));
            if !covered {
                out.push(format!("PR on the ticket: {named}"));
            }
        }
        out
    }

    /// A ticket with more acceptance lines than a card holds, when the card
    /// would copy them: the ticket and its count.
    fn too_many_lines(&self, v: &View, op: &Value) -> Option<(String, usize)> {
        if field(op, "remaining").is_some() {
            return None;
        }
        let schema = self.store.schema().clone();
        let id = parse_id(&*schema, field(op, "item")?.as_str()?).ok()?;
        let it = v
            .items
            .get(&id)
            .filter(|it| !it.voided && schema.hidden_unless(it).is_none())?;
        let lines = it.fields.get("acceptance").and_then(Value::as_array)?.len();
        (lines > LINES).then(|| (id_str(self, v, id), lines))
    }

    /// Fill the empty fields of one work order. Unchanged when the ticket it
    /// names does not exist: the planner says what is wrong with it.
    fn fill_order(&self, v: &View, now: i64, actor: &Actor, op: &mut Value) -> bool {
        let schema = self.store.schema().clone();
        let Some(label) = field(op, "item").and_then(Value::as_str).map(str::to_owned) else {
            return false;
        };
        let Some(it) = parse_id(&*schema, &label)
            .ok()
            .and_then(|id| v.items.get(&id))
            .filter(|it| !it.voided)
        else {
            return false;
        };
        let ticket = id_str(self, v, it.id);
        let role = field(op, "role").and_then(Value::as_str).unwrap_or("");
        let parent: String = actor.session.chars().take(48).collect();
        // a ticket whose text is hidden gives its id and nothing else
        let open = schema.hidden_unless(it).is_none();

        let mut established = vec![match it.fields.get("status").and_then(Value::as_str) {
            Some(s) => format!("{ticket} at {}, status {s}", vtok(it.version)),
            None => format!("{ticket} at {}", vtok(it.version)),
        }];
        if open {
            established.extend(self.order_prs(&ticket, it, now));
        }
        let linked: Vec<String> = it
            .links
            .iter()
            .map(|l| l.to)
            .chain(
                v.inbound
                    .get(&it.id)
                    .into_iter()
                    .flatten()
                    .map(|(_, from)| *from),
            )
            .filter(|i| {
                v.items
                    .get(i)
                    .is_some_and(|x| x.kind == "decision" && !x.voided)
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|i| id_str(self, v, i))
            .collect();
        if !linked.is_empty() {
            established.push(format!("linked decisions: {}", linked.join(", ")));
        }

        let paths = strings(field(op, "paths"));
        let devices = strings(field(op, "devices"));
        let mine = Mine {
            order: None,
            ticket: it.id,
            paths: &paths,
            devices: &devices,
            parent: &parent,
        };
        let mut constraints: Vec<String> = self
            .order_overlaps(v, now, &mine)
            .iter()
            .map(|o| o.words(&ticket))
            .collect();
        constraints.truncate(LINES - 1);
        if let Some(scope) = rule_scope(role) {
            let ids: Vec<String> = self
                .rules_for(v, Some(&actor.agent), None)
                .iter()
                .filter(|r| r.scope() == scope)
                .map(|r| r.id().to_owned())
                .collect();
            if !ids.is_empty() {
                constraints.push(format!("rules for {role}: {}", ids.join(" ")));
            }
        }

        let mut remaining: Vec<String> = it
            .fields
            .get("acceptance")
            .filter(|_| open)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| a["text"].as_str())
            .map(line)
            .collect();
        if remaining.is_empty() {
            remaining.push(if open {
                "Done as the objective says (the ticket has no acceptance lines)".to_owned()
            } else {
                format!("The acceptance lines of {ticket} are hidden here: read them there")
            });
        }

        let list =
            |l: Vec<String>| json!(l.iter().take(LINES).map(|s| line(s)).collect::<Vec<_>>());
        let receiver = if role.is_empty() { "helper" } else { role }.to_owned();
        let mut filled: Vec<(&str, Value)> = vec![
            ("established", list(established)),
            ("remaining", json!(remaining)),
            ("receiver", json!(receiver)),
            ("parent", json!(parent)),
            ("cursor", json!(v.last_seq)),
        ];
        if !constraints.is_empty() {
            filled.push(("constraints", list(constraints)));
        }
        // always under `fields`: at the top level `parent` is the op's own
        // key, the parent item
        filled.retain(|(k, _)| {
            op["fields"].get(k).is_none() && (*k == "parent" || op.get(k).is_none())
        });
        let changed = !filled.is_empty();
        if let Some(op) = op.as_object_mut()
            && let Some(into) = op
                .entry("fields")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        {
            for (k, x) in filled {
                into.insert(k.to_owned(), x);
            }
        }
        changed
    }
}

/// Before `plan`, or an inline `apply` (which gives its `key`). `Ok(Some)`:
/// the ops to use instead. `Err`: the whole answer of the call (a replay or
/// a refusal). `by` is the principal the call writes as.
pub(crate) fn fill<S: disc::Store>(
    core: &Core<S>,
    ops: &Value,
    actor: &Actor,
    key: Option<&str>,
    by: &mut Principal,
) -> Result<Option<Value>, Box<CallToolResult>>
where
    S::Error: std::fmt::Debug,
{
    let Some(list) = ops.as_array() else {
        return Ok(None);
    };
    if let Some((path, name)) = forged(list) {
        let message = format!(
            "{name} is not set by the issuer of a work order; an issuer may set {}",
            ISSUING.join(", ")
        );
        return Err(refused(key, &path, message));
    }
    if !list.iter().any(is_order) {
        return Ok(None);
    }
    let sent = sent_hash(ops);
    if let Some(key) = key
        && let Some(rc) = core.tron.key_used(&actor.agent, key)
    {
        let first = core.store.read(|v, _| {
            v.journal
                .get(&rc)
                .and_then(|j| j.blob.get(SENT))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        return match first {
            Some(h) if h == sent => Err(Box::new(core.replay("apply", rc, None))),
            Some(_) => Err(Box::new(core.reused("apply", key, rc))),
            // the first call filled nothing: the kernel compares the ops
            None => Ok(None),
        };
    }
    // after the replay check: a ticket that grew since must still replay
    let long = core.store.read(|v, _| {
        list.iter().enumerate().find_map(|(i, op)| {
            is_order(op)
                .then(|| core.too_many_lines(v, op))
                .flatten()
                .map(|x| (i, x))
        })
    });
    if let Some((i, (ticket, lines))) = long {
        let message = format!(
            "{ticket} has {lines} acceptance lines and a work order holds {LINES}, so none was issued: send remaining yourself, or split the ticket"
        );
        return Err(refused(key, &format!("/ops/{i}/item"), message));
    }
    let mut out = list.clone();
    let changed = core.store.read(|v, now| {
        let mut changed = false;
        for op in out.iter_mut().filter(|o| is_order(o)) {
            changed |= core.fill_order(v, now, actor, op);
        }
        changed
    });
    if !changed {
        return Ok(None);
    }
    *by = by.clone().with_server(SENT, json!(sent));
    Ok(Some(Value::Array(out)))
}

/// After an apply, or a replay of one, that wrote receipt `rc`: add to the
/// answer's `data`. Called with no store lock held.
pub(crate) fn answer<S: disc::Store>(core: &Core<S>, rc: u64, data: &mut Value)
where
    S::Error: std::fmt::Debug,
{
    let orders: Vec<Value> = core.store.read(|v, now| {
        let Some(j) = v.journal.get(&rc) else {
            return Vec::new();
        };
        let schema = core.store.schema().clone();
        j.touched
            .keys()
            .filter_map(|i| v.items.get(i))
            .filter(|it| it.kind == "handoff" && it.created.rc == rc)
            .filter_map(|it| {
                let f = |k: &str| it.fields.get(k).and_then(Value::as_str);
                let ticket = parse_id(&*schema, f("item")?).ok()?;
                let id = id_str(core, v, it.id);
                let paths = strings(it.fields.get("paths"));
                let devices = strings(it.fields.get("devices"));
                let mine = Mine {
                    order: Some(it.id),
                    ticket,
                    paths: &paths,
                    devices: &devices,
                    parent: f("parent").unwrap_or(""),
                };
                let overlap: Vec<Value> = core
                    .order_overlaps(v, now, &mine)
                    .iter()
                    .map(Overlap::to_json)
                    .collect();
                let prompt = format!(
                    "FlynnOS work order {id}. Call brief {{\"work\":\"{id}\"}} first and work from it. Take your own session: never pass or reuse another agent's."
                );
                Some(json!({"id": id, "item": id_str(core, v, ticket),
                    "overlap": overlap, "prompt": prompt}))
            })
            .collect()
    });
    if !orders.is_empty() {
        data["work_orders"] = json!(orders);
    }
}
