//! claim, release, comment, and the INTERIM plan/apply tools.

use crate::core::{Core, Ident, arg_refused, id_str, vtok};
use crate::result::{CODES, error, with_fresh_plan, write_done, write_refused};
use flynnos_items::model::{Actor, Event};
use flynnos_items::plan::{Conflict, Presented, Refused};
use flynnos_items::query::{State, Where};
use flynnos_items::store::{Committed, Failure};
use flynnos_tron::{ApplyErr, Done, Principal};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// How a holder leaves work when it releases a claim (FT-1129).
pub const RELEASE_DISPOSITIONS: [&str; 4] = ["done", "waiting", "blocked", "yielded"];

/// Whether `open` pull requests are over a cap of `cap` (0 is off) (FT-1130).
pub(crate) fn over_cap(cap: u64, open: u64) -> bool {
    cap > 0 && open > cap
}

fn code_of(c: &'static str) -> &'static str {
    if CODES.contains(&c) {
        c
    } else {
        "internal_error"
    }
}

fn parse_prefixed(s: &str, prefix: &str) -> Option<u64> {
    s.strip_prefix(prefix)?.parse().ok()
}

/// A handle `add_asset` made up for itself: the caller never named it, so the
/// answer leaves it out (`created_ids` still has the id).
fn unnamed(handle: &str) -> bool {
    handle.starts_with("$addasset")
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Identity and read-only checks shared by the write tools.
    pub(crate) fn writer(
        &self,
        op: &str,
        who: &Ident,
        needs_write: bool,
    ) -> Result<Actor, CallToolResult> {
        if let Some(need) = who.missing_scope(needs_write) {
            return Err(write_refused(
                op,
                if need == flynnos_auth::scope::WRITE {
                    "read_only"
                } else {
                    "not_permitted"
                },
                format!("this connection's grant does not include {need}; nothing was written"),
                json!({}),
                json!({}),
            ));
        }
        if needs_write && self.cfg.read_only {
            return Err(write_refused(
                op,
                "read_only",
                "the server is in read-only mode; nothing was written".into(),
                json!({}),
                json!({}),
            ));
        }
        who.actor.clone().ok_or_else(|| {
            write_refused(op, "not_permitted", "no agent identity on this connection; send the x-flynnos-agent header (HTTP) or start the server with --agent".into(), json!({}), json!({}))
        })
    }

    /// An MCP caller, as TRON sees it: an agent (F-007, F-015 #6), or, on a
    /// connection the server itself configured with `--human`, the owner as a
    /// person: role `human`, still never the owner. The name alone is not
    /// enough: it must also be the configured connection.
    pub(crate) fn principal(&self, a: &Actor) -> Principal {
        let p = if self.cfg.human && flynnos_auth::client::is_human_name(&a.agent) {
            Principal::human(a.agent.clone(), a.session.clone())
        } else {
            Principal::mcp(a.agent.clone(), a.session.clone())
        };
        crate::session_card::dress(self, a, p.with_model(self.claimed_model(a)))
    }

    fn ledger(c: &Committed) -> Value {
        json!({"receipt": format!("rc-{}", c.no), "first_seq": c.first_seq, "records": c.count, "head": crate::result::short_head(&c.head)})
    }

    /// The write receipt block (FT-204) of a fresh write: seqs, full record
    /// hash, tree size, checkpoint reference.
    fn receipt(c: &Committed) -> Value {
        lean_receipt(
            flynnos_items::receipt::WriteReceipt::new(c.first_seq, c.count, &c.head).to_json(),
        )
    }

    /// The same block for a replayed write, rebuilt from the ledger.
    pub(crate) fn receipt_of(&self, rc: u64) -> Value {
        self.store
            .receipt_for(rc)
            .map_or(Value::Null, |r| lean_receipt(r.to_json()))
    }

    fn key_of(args: &Value) -> String {
        args["idempotency_key"].as_str().unwrap_or("").to_owned()
    }

    /// A plan applied before, sent again under a new key (the first answer
    /// was lost): what it wrote, and no "plan again" first (FT-1059).
    fn plan_already_applied(&self, op: &str, pid: &str, rc: Option<u64>) -> CallToolResult {
        let found = rc
            .filter(|r| *r != flynnos_tron::NOTHING_RC)
            .and_then(|rc| {
                self.store.read(|v, _| {
                    v.journal.get(&rc).map(|j| {
                        let ids: Vec<String> =
                            j.touched.keys().map(|i| id_str(self, v, *i)).collect();
                        (rc, j.first_seq, j.count, ids)
                    })
                })
            });
        let mut next = Vec::new();
        let mut extra = json!({"cause": "applied"});
        let message = match &found {
            Some((rc, first, count, ids)) => {
                extra["first_receipt"] = json!(format!("rc-{rc}"));
                let since = match first.checked_sub(1) {
                    Some(m) => json!({"since": format!("m:{m}"), "limit": count}),
                    None => json!({"limit": count}),
                };
                next.push(json!({"tool": "history", "args": since,
                    "why": format!("see what the first apply (rc-{rc}) wrote")}));
                if !ids.is_empty() {
                    next.push(json!({"tool": "get", "args": {"ids": ids.iter().take(50).collect::<Vec<_>>(), "view": "work"},
                        "why": "read the items it wrote"}));
                }
                format!(
                    "{pid} was already applied (receipt rc-{rc}); a plan is single use. Nothing was written. Its writes stand: do not plan the same ops again unless you want a second copy"
                )
            }
            None => format!(
                "{pid} was already applied; a plan is single use. Nothing was written. Do not plan the same ops again unless you want a second copy"
            ),
        };
        next.push(json!({"tool": "plan", "args": {"ops": "<the same ops>"},
            "why": "only if a second copy of everything is wanted"}));
        extra["legal_next"] = json!(next);
        write_refused(op, "plan_not_found", message, extra, json!({}))
    }

    pub(crate) fn reused(&self, op: &str, key: &str, rc: u64) -> CallToolResult {
        // the first use changed nothing, so it has no receipt (FT-597)
        if rc == flynnos_tron::NOTHING_RC {
            return write_refused(
                op,
                "idempotency_key_reused",
                format!(
                    "idempotency_key {key:?} was already used for a different request (one that changed nothing); nothing was written. Use a new key for a new request."
                ),
                json!({"legal_next": [{"tool": op, "args": {"idempotency_key": "k-<8 to 128 characters, new for each call>"},
                    "why": "if this is a new request, send it again with a new idempotency_key"}]}),
                json!({"repeat": "no"}),
            );
        }
        // what the first use wrote: its ledger rows, and the items (FT-585)
        let (rows, ids) = self.store.read(|v, _| {
            let j = v.journal.get(&rc);
            let rows = j.map(|j| (j.first_seq, j.count));
            let ids: Vec<String> = j
                .map(|j| j.touched.keys().map(|i| id_str(self, v, *i)).collect())
                .unwrap_or_default();
            (rows, ids)
        });
        let mut next = Vec::new();
        if let Some((first, count)) = rows {
            // `since` is exclusive: the marker just before the first row
            let since = match first.checked_sub(1) {
                Some(m) => json!({"since": format!("m:{m}"), "limit": count}),
                None => json!({"limit": count}),
            };
            next.push(json!({"tool": "history", "args": since,
                "why": format!("see what the first use of that key (rc-{rc}) did")}));
        }
        if !ids.is_empty() {
            next.push(json!({"tool": "get", "args": {"ids": ids.iter().take(50).collect::<Vec<_>>(), "view": "work"},
                "why": "read the items the first use of that key wrote"}));
        }
        next.push(json!({"tool": op, "args": {"idempotency_key": "k-<8 to 128 characters, new for each call>"},
            "why": "if this is a new request, send it again with a new idempotency_key"}));
        write_refused(
            op,
            "idempotency_key_reused",
            format!(
                "idempotency_key {key:?} was already used for a different request (receipt rc-{rc}); nothing was written. Use a new key for a new request."
            ),
            json!({"first_receipt": format!("rc-{rc}"), "legal_next": next}),
            json!({"repeat": "no"}),
        )
    }

    fn failure(
        &self,
        op: &str,
        f: Failure,
        ops: Option<&Value>,
        presented: Option<&Presented>,
    ) -> CallToolResult {
        self.failure_as(op, f, ops, presented, None)
    }

    /// [`Core::failure`] for a known caller: a lock the caller holds itself
    /// gets the "pass your claim" advice (FT-596).
    fn failure_as(
        &self,
        op: &str,
        f: Failure,
        ops: Option<&Value>,
        presented: Option<&Presented>,
        caller: Option<&Actor>,
    ) -> CallToolResult {
        let code = code_of(f.code);
        let now = self.store.read(|_, now| now);
        let mut problems: Vec<Value> = f.problems.iter().map(|p| p.to_json()).collect();
        self.humanize_lock_times(&mut problems, now);
        let own = self.own_lock_next(&mut problems, caller, false);
        if f.unknown {
            let mws = json!({"shape": "write-result/0.2", "outcome": "unknown", "repeat": "same_key", "operation": op, "code": code, "message": f.message,
                "read_with": {"tool": "history", "arguments": {"limit": 20}}});
            return write_done(
                mws,
                json!({}),
                &format!("Outcome unknown: {}", f.message),
                true,
            );
        }
        // what the plan would do now, when it differs from the preview: the
        // problems say to look at it, so every such reply carries it, in the
        // text too, also when nothing the plan read moved (FT-1666)
        let fresh = f.details.get("fresh_plan").cloned();
        if !f.conflicts.is_empty() {
            let r = self.conflict_result(op, &f.message, &f.conflicts, &problems, ops, presented);
            return with_fresh_plan(r, fresh);
        }
        let mut extra = json!({"problems": problems});
        if !f.details.is_null() {
            // a rule refusal lists its rule ids under `rules`, not `held_by`
            if let Some(r) = f.details.get("rules") {
                extra["rules"] = r.clone();
            }
            let mut held = f.details.clone();
            // a lock says when it ends in the home zone and in seconds, not
            // in epoch milliseconds alone
            if let Some(ms) = held.get("expires_ms").and_then(Value::as_i64)
                && let Some(o) = held.as_object_mut()
            {
                o.insert("t_local".into(), json!(self.local(ms)));
                o.insert("seconds_left".into(), json!(((ms - now) / 1000).max(0)));
            }
            if f.code == "locked" {
                extra["held_by"] = held;
            }
        }
        if let Some(next) = own {
            extra["legal_next"] = next;
        } else if let Some(next) = locked_comment_next(&problems, ops) {
            extra["legal_next"] = next;
        }
        // the problems are in `error.problems` once; `mws` repeats only the
        // argument errors its shape names
        let argument_errors: Vec<Value> = f
            .problems
            .iter()
            .filter(|p| p.code == "invalid_argument")
            .map(|p| json!({"argument": p.path, "code": p.code, "message": p.message}))
            .collect();
        let mws_extra = if argument_errors.is_empty() {
            json!({})
        } else {
            json!({"argument_errors": argument_errors})
        };
        // the message says a lock's end in the home zone too (FT-945)
        let message = humanize_until(&f.message, now, |ms| self.local(ms)).unwrap_or(f.message);
        with_fresh_plan(write_refused(op, code, message, extra, mws_extra), fresh)
    }

    /// Replace the value of every Sensitive field in the ops' `set` and
    /// `fields` objects (and in a for_each `template`), so a re-plan never
    /// echoes a secret back. Returns JSON pointers to every masked value (the
    /// caller must supply them again) and whether a template feeds a
    /// Sensitive field from `{value}`/`{prev}` (then no re-plan is safe).
    fn mask_sensitive_sets(&self, ops: &mut Value) -> (Vec<String>, bool) {
        let mut at = Vec::new();
        let mut leaky = false;
        let Some(list) = ops.as_array_mut() else {
            return (at, leaky);
        };
        for (i, o) in list.iter_mut().enumerate() {
            let i = i.to_string();
            self.mask_one(o, &["ops".into(), i.clone()], false, &mut at, &mut leaky);
            if let Some(t) = o.get_mut("template") {
                self.mask_one(
                    t,
                    &["ops".into(), i, "template".into()],
                    true,
                    &mut at,
                    &mut leaky,
                );
            }
        }
        (at, leaky)
    }

    fn mask_one(
        &self,
        op: &mut Value,
        base: &[String],
        template: bool,
        at: &mut Vec<String>,
        leaky: &mut bool,
    ) {
        // add_asset's `ids` is `external_ids`, masked whole: left unfilled,
        // the text is refused as no object rather than stored
        if op["op"] == "add_asset"
            && let Some(ids) = op.get_mut("ids")
        {
            *ids = json!(SENSITIVE_PLACEHOLDER);
            let mut parts = base.to_vec();
            parts.push("ids".into());
            at.push(pointer(&parts));
        }
        // a field add_asset was given beside `fields`, like a create's
        if op["op"] == "add_asset"
            && let Some(m) = op.as_object_mut()
        {
            for (k, v) in m.iter_mut() {
                if k != "ids" && self.is_sensitive_name(k) {
                    *v = json!(SENSITIVE_PLACEHOLDER);
                    let mut parts = base.to_vec();
                    parts.push(k.clone());
                    at.push(pointer(&parts));
                }
            }
        }
        for key in ["set", "fields"] {
            let Some(m) = op.get_mut(key).and_then(Value::as_object_mut) else {
                continue;
            };
            for (k, v) in m.iter_mut() {
                if self.is_sensitive_name(k) {
                    if template && uses_substitution(v) {
                        *leaky = true;
                    }
                    *v = json!(SENSITIVE_PLACEHOLDER);
                    let mut parts = base.to_vec();
                    parts.push(key.into());
                    parts.push(k.clone());
                    at.push(pointer(&parts));
                }
            }
        }
    }

    /// A stale write: current state as JSON, who changed it, the read to run,
    /// and a ready re-plan only when it cannot overwrite the other change.
    fn conflict_result(
        &self,
        op: &str,
        msg: &str,
        conflicts: &[Conflict],
        problems: &[Value],
        ops: Option<&Value>,
        presented: Option<&Presented>,
    ) -> CallToolResult {
        // current_state once per item, trimmed to what the stale ops wanted
        // plus id, kind, v and status; the whole item is one `get` away
        let mut hints: Vec<Value> = Vec::new();
        let (list, ids, items) = self.store.read(|v, now| {
            let mut ids: Vec<String> = Vec::new();
            let mut items: Vec<Value> = Vec::new();
            let mut list: Vec<Value> = Vec::new();
            for c in conflicts {
                let label = id_str(self, v, c.id);
                let first = !ids.contains(&label);
                let state = match (first, v.items.get(&c.id)) {
                    (true, Some(it)) => {
                        let mut names: Vec<String> = Vec::new();
                        for k in conflicts.iter().filter(|k| k.id == c.id) {
                            names.extend(k.wanted.iter().map(|w| flynnos_items::plan::field_name(w)));
                        }
                        names.push("status".into());
                        names.sort();
                        names.dedup();
                        let mut j = self.item_json(v, it, "summary", &Some(names), now);
                        if let Some(o) = j.as_object_mut() {
                            for k in ["state", "parent", "held_by"] {
                                o.remove(k);
                            }
                        }
                        Some(j)
                    }
                    _ => None,
                };
                // an overlapping field's value is in current_state.fields
                let overlap: Vec<Value> = c
                    .overlap
                    .iter()
                    .map(|o| {
                        let mut o = o.clone();
                        let shown = state
                            .as_ref()
                            .is_some_and(|s| s["fields"].get(o["field"].as_str().unwrap_or("")).is_some());
                        if shown && let Some(m) = o.as_object_mut() {
                            m.remove("value");
                        }
                        o
                    })
                    .collect();
                let mut row = json!({
                    "id": label, "at": c.path, "expected_version": vtok(c.expected),
                    "changed_by": c.changed_by, "overlap": overlap
                });
                // a where sent no version: it read the item at that one
                if c.path.contains("/where/")
                    && let Some(m) = row.as_object_mut()
                {
                    m.remove("expected_version");
                    m.insert("read_at".into(), json!(vtok(c.expected)));
                }
                if let Some(st) = state {
                    row["current_state"] = st;
                }
                // FT-468: a claim generation sent as expected_version is the
                // usual mix-up; say so, and name the version to send
                if c.expected != c.current && v.item_gen.get(&c.id) == Some(&c.expected) {
                    let msg = format!(
                        "expected_version {} is out of date: the item is now at {}; send expected_version {}. (The number {} is also this item's claim generation, so if you copied it from data.generations, take the version from get instead.)",
                        vtok(c.expected), vtok(c.current), vtok(c.current), c.expected
                    );
                    row["hint"] = json!(msg);
                    hints.push(json!({"tool": "plan", "args": {"ops": format!("<the same ops with expected_version {} for {label}>", vtok(c.current))},
                        "why": format!("{label} is at {}; the {} you sent is out of date (it also equals the claim generation)", vtok(c.current), vtok(c.expected))}));
                }
                list.push(row);
                if first {
                    ids.push(label.clone());
                    items.push(json!({"id": label, "outcome": "not_applied", "code": "conflict", "version": vtok(c.current)}));
                }
            }
            (list, ids, items)
        });
        // Re-plan: bump a version only where the other writer touched none of the fields this op wants.
        let mut replan = Value::Null;
        let mut why = "no original request to rebuild a plan from".to_owned();
        if let Some(ops) = ops {
            let mut patched = ops.clone();
            let mut safe = true;
            why = "every stale version belongs to an op whose fields the other writer did not touch; the re-plan keeps both changes".into();
            for c in conflicts {
                if c.path.starts_with("/reads/") || c.path.contains("/where/") {
                    // a dependency moved, or a where read the item (no version
                    // was sent there): the same ops plan again against the
                    // new state and select it afresh (FT-901)
                    continue;
                }
                let overlap = c.wanted.is_empty() || c.wanted.iter().any(|w| c.changed.contains(w));
                let direct = c
                    .path
                    .strip_prefix("/ops/")
                    .and_then(|i| i.parse::<usize>().ok());
                match (overlap, direct) {
                    (false, Some(i)) => {
                        if let Some(o) = patched.as_array_mut().and_then(|a| a.get_mut(i)) {
                            o["expected_version"] = json!(vtok(c.current));
                        }
                    }
                    (true, _) => {
                        safe = false;
                        why = format!(
                            "{} was changed in the same fields you wanted to change; read it, decide, and plan again yourself",
                            c.path
                        );
                        break;
                    }
                    (false, None) => {
                        safe = false;
                        why = format!(
                            "{} sits inside a targets list or a template, whose versions are not rebuilt here; plan again yourself with the current versions",
                            c.path
                        );
                        break;
                    }
                }
            }
            let (needs_input, leaky) = if safe {
                self.mask_sensitive_sets(&mut patched)
            } else {
                (Vec::new(), false)
            };
            if leaky {
                // a template builds a Sensitive value from {value}/{prev}: the secret
                // would sit in values, so no re-plan is offered at all
                why = "a for_each template sets a sensitive field from {value} or {prev}; plan again yourself".into();
            }
            if safe && !leaky {
                let mut args = json!({"ops": patched});
                if let Some(p) = presented {
                    args["claim"] = json!({"id": format!("cl-{}", p.claim), "token": p.token});
                }
                // never echo the token back to the caller
                if args.get("claim").is_some() {
                    args["claim"]["token"] = json!("<your claim token>");
                }
                replan = json!({"tool": "plan", "arguments": args});
                if !needs_input.is_empty() {
                    replan["needs_input"] = json!(needs_input);
                }
            }
        }
        // an undo refused for what changed after its receipt: undo takes no
        // version, so no version advice and no re-plan (FT-1004)
        let undo_only = ops.is_some_and(|o| {
            !conflicts.is_empty()
                && conflicts.iter().all(|c| {
                    c.path
                        .strip_prefix("/ops/")
                        .and_then(|r| r.split('/').next())
                        .and_then(|n| n.parse::<usize>().ok())
                        .is_some_and(|n| o[n]["op"] == "undo")
                })
        });
        if undo_only {
            let mut list = list;
            for row in &mut list {
                if let Some(m) = row.as_object_mut() {
                    m.remove("expected_version");
                }
            }
            let first = ids.first().cloned().unwrap_or_default();
            // the parts that can still go back, as ready ops (FT-1004)
            let put_back: Vec<Value> = problems
                .iter()
                .find_map(|p| p["put_back"].as_array().cloned())
                .unwrap_or_default();
            let mut next = vec![
                json!({"tool": "history", "args": {"id": first}, "why": "see what changed after the receipt (changed_by names it)"}),
            ];
            if put_back.is_empty() {
                next.push(json!({"tool": "get", "args": {"ids": ids, "view": "full"},
                    "why": "nothing of this receipt can still be put back as it stands; read what the items hold now and plan the change you want"}));
            } else {
                next.push(json!({"tool": "plan", "args": {"ops": put_back},
                    "why": "partial undo: puts back only the parts nobody changed since the receipt; the changed parts are left as they are"}));
            }
            // links someone else made on a created item: the unlinks to send
            // (each link's own owner guard applies), then the undo again
            if let Some(ready) = problems.iter().find_map(|p| p["ready"].as_array().cloned()) {
                next.push(json!({"tool": "plan", "args": {"ops": ready},
                    "why": "unlink what was made after the receipt (links made by someone else may need their writer or the owner), then undo again"}));
            }
            let extra = json!({
                "conflicts": list, "problems": problems, "partial": !put_back.is_empty(),
                "replan_note": "undo takes only a receipt and puts back all or nothing; what changed after the receipt is not put back by undo",
                "legal_next": next
            });
            let mws_extra = json!({
                "items": items,
                "read_with": {"tool": "get", "arguments": {"ids": ids, "view": "full"}}
            });
            return write_refused(op, "conflict", msg.to_owned(), extra, mws_extra);
        }
        // write-result/0.2: the stale items and the read that fixes them are
        // in `mws`; the per-op detail and the one current_state per item are
        // in `error.conflicts`
        let mws_extra = json!({
            "items": items,
            "read_with": {"tool": "get", "arguments": {"ids": ids, "view": "full"}}, "version_argument": "expected_version"
        });
        let mut extra =
            json!({"conflicts": list, "problems": problems, "replan": replan, "replan_note": why});
        if !hints.is_empty() {
            hints.push(json!({"tool": "get", "args": {"ids": ids, "view": "full"}, "why": "read the item; its v is the expected_version to send"}));
            extra["legal_next"] = json!(hints);
        } else if replan.get("arguments").is_some() {
            // FT-901: the re-plan with the current version comes first;
            // current_state is already in conflicts, so reading again is
            // only the fallback
            let mut why = "plan again with the current version: the other writer changed none of the fields you set".to_owned();
            if problems.iter().any(|p| p["code"] != "conflict") {
                why.push_str("; fix the other problems in it first");
            }
            extra["legal_next"] = json!([
                {"tool": "plan", "args": replan["arguments"], "why": why},
                {"tool": "get", "args": {"ids": ids, "view": "full"}, "why": "read the item yourself before deciding"}
            ]);
        } else if !ids.is_empty() {
            // FT-901: their change overlaps yours, and current_state above
            // already shows it with the item's v: the retry with that v comes
            // first, the read is the fallback
            let mut pairs: Vec<String> = Vec::new();
            for (row, c) in list.iter().zip(conflicts) {
                let p = format!(
                    "{} for {}",
                    vtok(c.current),
                    row["id"].as_str().unwrap_or("")
                );
                if !pairs.contains(&p) {
                    pairs.push(p);
                }
            }
            let mut why = "current_state in conflicts shows their change and the item's v; decide, then plan again with that v (sending your value overwrites theirs)".to_owned();
            if problems.iter().any(|p| p["code"] != "conflict") {
                why.push_str("; fix the other problems first");
            }
            extra["legal_next"] = json!([
                {"tool": "plan", "args": {"ops": format!("<the same ops with expected_version {}>", pairs.join(", "))}, "why": why},
                {"tool": "get", "args": {"ids": ids, "view": "full"}, "why": "read the whole item before deciding"}
            ]);
        }
        write_refused(op, "conflict", msg.to_owned(), extra, mws_extra)
    }

    // -------------------------------------------------------------- comment

    pub(crate) fn comment(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "comment";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let by = match crate::impact::dress(self, args, self.principal(&actor)) {
            Ok(p) => p,
            Err(r) => return *r,
        };
        if args.get("comments").is_some() {
            return self.comment_batch(args, &by);
        }
        if args.get("id").is_none() || args.get("body").is_none() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "".into(),
                    code: "invalid_argument",
                    message: "pass id and body (one comment) or comments (a list of {id, body}, up to 50)".into(),
                }],
            );
        }
        let id = match self.id_arg(&args["id"], "/id") {
            Ok(i) => i,
            Err(e) => return arg_refused(self.def(op), &[e]),
        };
        let key = Self::key_of(args);
        match self
            .tron
            .comment(&by, id, args["body"].as_str().unwrap_or(""), &key)
        {
            Ok(Done::Applied(c)) => self.comment_done(&c, id, &key, false),
            Ok(Done::Replay { rc, token }) => self.replay(op, rc, token),
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Err(f) => self.failure(op, f, None, None),
        }
    }

    /// Many comments, one DISC batch, one key: all or nothing.
    fn comment_batch(&self, args: &Value, by: &Principal) -> CallToolResult {
        let op = "comment";
        if args.get("id").is_some() || args.get("body").is_some() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "".into(),
                    code: "invalid_argument",
                    message: "pass either comments or id and body, not both".into(),
                }],
            );
        }
        let mut list: Vec<(u64, String)> = Vec::new();
        let mut errs = Vec::new();
        for (i, c) in args["comments"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match self.id_arg(&c["id"], &format!("/comments/{i}/id")) {
                Ok(n) => list.push((n, c["body"].as_str().unwrap_or("").to_owned())),
                Err(e) => errs.push(e),
            }
        }
        if !errs.is_empty() {
            return arg_refused(self.def(op), &errs);
        }
        let key = Self::key_of(args);
        match self.tron.comment_many(by, &list, &key) {
            Ok(Done::Replay { rc, token }) => self.replay(op, rc, token),
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Ok(Done::Applied(c)) => {
                let (labels, nos): (Vec<String>, Vec<u64>) = self.store.read(|v, _| {
                    let labels = list.iter().map(|(i, _)| id_str(self, v, *i)).collect();
                    let nos = v
                        .journal
                        .get(&c.no)
                        .and_then(|j| j.blob.get("comments"))
                        .as_ref()
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_u64).collect())
                        .unwrap_or_default();
                    (labels, nos)
                });
                let ids: Vec<String> = nos.iter().map(|n| format!("cm-{n}")).collect();
                let mut uniq = labels.clone();
                uniq.sort();
                uniq.dedup();
                // each comment id with its item, in the order sent (FT-1063)
                let pairs: Vec<Value> = ids
                    .iter()
                    .zip(&labels)
                    .map(|(cm, l)| json!({"comment": cm, "item": l}))
                    .collect();
                let items: Vec<Value> = uniq
                    .iter()
                    .map(|l| json!({"id": l, "outcome": "applied"}))
                    .collect();
                // the same words twice on one item in one batch are both
                // written; say so (FT-995)
                let mut warnings: Vec<Value> = Vec::new();
                for (k, (item, body)) in list.iter().enumerate() {
                    if let Some(first) = list[..k]
                        .iter()
                        .position(|(i2, b2)| i2 == item && b2 == body)
                    {
                        warnings.push(json!({
                            "path": format!("/comments/{k}"),
                            "code": "duplicate_comment",
                            "message": format!(
                                "comment {k} repeats comment {first} on {}: both were written",
                                labels[k]
                            ),
                        }));
                    }
                }
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "comment",
                    "applied_count": list.len(), "changed": ["/comments"],
                    "items": items,
                    "read_with": {"tool": "get", "arguments": {"ids": uniq, "view": "work"}}});
                let mut data = json!({"ledger": Self::ledger(&c), "receipt": Self::receipt(&c), "comments": ids, "comment_items": pairs});
                let mut sentence = format!(
                    "Applied: {} comment(s) on {} item(s), all in one batch.",
                    list.len(),
                    uniq.len()
                );
                if !warnings.is_empty() {
                    sentence.push_str(&format!(
                        "\nWarning: {} comment(s) repeat an earlier one in this batch; both were written.",
                        warnings.len()
                    ));
                    data["warnings"] = json!(warnings);
                }
                if let Some(n) = self.said_note(&c) {
                    data["said"] = json!(n);
                }
                sentence.push_str(&format!(
                    "\nSend the call again only with the same idempotency_key {key:?}."
                ));
                write_done(mws, data, &sentence, false)
            }
            Err(f) => self.failure(op, f, None, None),
        }
    }

    /// What a comment call adds when the server kept Flynn's words from it
    /// (FT-1913): that it did, and the op that keeps the question too.
    fn said_note(&self, c: &Committed) -> Option<&'static str> {
        let kept = self
            .store
            .read(|v, _| v.journal.get(&c.no).is_some_and(|j| j.blob.has("said")));
        kept.then_some(
            "Kept as his words, relayed (get @said). Next time, apply op relay_answer keeps the question and your recommendation too: get @gem/plan-op/relay_answer.",
        )
    }

    fn comment_done(&self, c: &Committed, item: u64, key: &str, replayed: bool) -> CallToolResult {
        let (label, no) = self.store.read(|v, _| {
            (
                id_str(self, v, item),
                v.comments
                    .get(&item)
                    .and_then(|l| l.iter().find(|x| x.meta.rc == c.no))
                    .map(|x| x.no),
            )
        });
        let mut mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "comment",
            "object": {"type": "comment", "id": no.map(|n| format!("cm-{n}")), "parent": {"type": "item", "id": label}},
            "changed": ["/comments"], "read_with": {"tool": "get", "arguments": {"ids": [label], "view": "work"}}});
        if replayed {
            mws["replayed"] = json!(true);
        }
        let mut data = json!({"ledger": Self::ledger(c), "receipt": Self::receipt(c)});
        if let Some(n) = self.said_note(c) {
            data["said"] = json!(n);
        }
        write_done(
            mws,
            data,
            &format!(
                "Applied: commented on {label}.\nSend the call again only with the same idempotency_key {key:?}."
            ),
            false,
        )
    }

    // ---------------------------------------------------------------- claim

    pub(crate) fn claim(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "claim";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let key = Self::key_of(args);
        let ttl_ms = args.get("ttl_s").and_then(Value::as_i64).unwrap_or(900) * 1000;
        let renew = args.get("renew");
        let ids_arg = args.get("ids");
        if renew.is_some() == ids_arg.is_some() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "".into(),
                    code: "invalid_argument",
                    message:
                        "pass exactly one of ids (new claim) or renew (extend a claim you hold)"
                            .into(),
                }],
            );
        }
        let mut ids = Vec::new();
        if let Some(a) = ids_arg.and_then(Value::as_array) {
            let mut errs = Vec::new();
            for (i, x) in a.iter().enumerate() {
                match self.id_arg(x, &format!("/ids/{i}")) {
                    Ok(n) => ids.push(n),
                    Err(e) => errs.push(e),
                }
            }
            if !errs.is_empty() {
                return arg_refused(self.def(op), &errs);
            }
        }
        let renew_no = match renew {
            Some(r) => match parse_prefixed(r["id"].as_str().unwrap_or(""), "cl-") {
                Some(n) => Some(n),
                None => {
                    return arg_refused(
                        self.def(op),
                        &[crate::validate::ArgError {
                            argument: "/renew/id".into(),
                            code: "invalid_argument",
                            message: "a claim id looks like cl-3".into(),
                        }],
                    );
                }
            },
            None => None,
        };
        let who = match crate::claim_scope::dress(self, args, self.principal(&actor)) {
            Ok(p) => p,
            Err(r) => return *r,
        };
        let note = args.get("note");
        if let Some(n) = renew_no {
            return match self.tron.renew(
                &who,
                n,
                renew.unwrap()["token"].as_str().unwrap_or(""),
                ttl_ms,
                note,
                &key,
            ) {
                Ok(Done::Replay { rc, token }) => self.replay(op, rc, token),
                Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
                Ok(Done::Applied((exp, c))) => {
                    let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "claim", "object": {"type": "claim", "id": format!("cl-{n}")}, "changed": ["/expires"]});
                    write_done(
                        mws,
                        json!({"claim": format!("cl-{n}"), "expires_in_s": (exp - c.t) / 1000, "ledger": Self::ledger(&c), "receipt": Self::receipt(&c)}),
                        &format!(
                            "Applied: renewed cl-{n} for {} s.\nSend the call again only with the same idempotency_key {key:?}.",
                            (exp - c.t) / 1000
                        ),
                        false,
                    )
                }
                Err(f) => self.failure(op, f, None, None),
            };
        }
        if let Some(r) = self.open_pr_cap_refusal(&ids, &actor.agent) {
            return r;
        }
        match self.tron.claim(&who, &ids, ttl_ms, note, &key) {
            Ok(Done::Replay { rc, token }) => self.claim_replayed(args, &actor, rc, token),
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Ok(Done::Applied(g)) => {
                // The claim generation is not the item's version (FT-629):
                // `version` is the item's own current v, the one a later
                // write sends as expected_version; `generation` stays apart.
                let (gens, rows, took) = self.store.read(|v, _| {
                    let mut gens = serde_json::Map::new();
                    let mut rows = Vec::new();
                    let mut took = Vec::new();
                    for (i, n) in &g.items {
                        let label = id_str(self, v, *i);
                        let ver = v.items.get(i).map(|it| vtok(it.version));
                        rows.push(json!({"id": label, "version": ver, "generation": n, "outcome": "applied"}));
                        // FT-1074: the last claim before this one, still not
                        // released, is a lease that lapsed under another
                        // session: its holder may have left work half done
                        if let Some(prev) = v
                            .claims
                            .values()
                            .filter(|c| c.no < g.claim && c.items.contains_key(i))
                            .max_by_key(|c| c.no)
                            && !prev.released
                            && (prev.holder.agent != actor.agent
                                || prev.holder.session != actor.session)
                        {
                            took.push(json!({"item": label, "claim": format!("cl-{}", prev.no),
                                "agent": prev.holder.agent, "session": prev.holder.session,
                                "lapsed_t_local": self.local(prev.expires_ms)}));
                        }
                        gens.insert(label, json!(n));
                    }
                    (gens, rows, took)
                });
                let claimed: Vec<u64> = g.items.keys().copied().collect();
                let labels: Vec<&String> = gens.keys().collect();
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "claim",
                    "object": {"type": "claim", "id": format!("cl-{}", g.claim)},
                    "items": rows,
                    "read_with": {"tool": "get", "arguments": {"ids": labels, "view": "work"}}});
                let mut data = json!({"claim": format!("cl-{}", g.claim), "token": g.token, "token_note": "keep it: it is needed to write and renew. The same call with the same idempotency_key returns it again while the lease is live and the server has not restarted; a lost token cannot release: let the lease run out, or ask the owner to release it.", "generations": gens,
                        "ttl_s": ttl_ms / 1000, "expires_in_s": (g.expires_ms - g.committed.t) / 1000, "ledger": Self::ledger(&g.committed), "receipt": Self::receipt(&g.committed)});
                let took_text = if took.is_empty() {
                    String::new()
                } else {
                    let names: Vec<String> = took
                        .iter()
                        .filter_map(|t| {
                            Some(format!(
                                "{} from {} (session {})",
                                t["item"].as_str()?,
                                t["claim"].as_str()?,
                                t["session"].as_str()?
                            ))
                        })
                        .collect();
                    data["took_over"] = json!(took);
                    format!(
                        "\nThis took over a lapsed lease of another session: {}. Read the item (view work) for what it left.",
                        names.join(", ")
                    )
                };
                let scope_text =
                    crate::claim_scope::answer(self, args, &actor, &claimed, &mut data)
                        .map_or_else(String::new, |line| format!("\n{line}"));
                write_done(
                    mws,
                    data,
                    &format!(
                        "Applied: claimed {} as cl-{} for {} s.{took_text}{scope_text}\nKeep the token; the same call with the same idempotency_key returns it again while the lease is live.\nSend the call again only with the same idempotency_key {key:?}.",
                        gens.keys().cloned().collect::<Vec<_>>().join(", "),
                        g.claim,
                        ttl_ms / 1000
                    ),
                    false,
                )
            }
            Err(f) => self.failure(op, f, None, None),
        }
    }

    /// A repeated `claim` answers as the first did, with what `claim_scope`
    /// adds too.
    fn claim_replayed(
        &self,
        args: &Value,
        actor: &Actor,
        rc: u64,
        token: Option<String>,
    ) -> CallToolResult {
        let items: Vec<u64> = self.store.read(|v, _| {
            v.claims
                .values()
                .find(|c| c.rc == rc)
                .map_or_else(Vec::new, |c| c.items.keys().copied().collect())
        });
        let mut r = self.replay("claim", rc, token);
        if let Some(data) = r
            .structured_content
            .as_mut()
            .and_then(|s| s.get_mut("data"))
            && let Some(line) = crate::claim_scope::answer(self, args, actor, &items, data)
        {
            r.content.push(rmcp::model::ContentBlock::text(line));
        }
        r
    }

    /// The open-PR cap (FT-1130, Bosun): with `[sextant].open_pr_cap` set to N
    /// above zero, a new claim on a build ticket is refused while PERISCOPE
    /// sees more than N open pull requests, so work stops piling up
    /// unmerged. Off (0) by default, and off when PERISCOPE is not set up or
    /// its state cannot be read. Claims on other kinds and renewals pass, and
    /// so does a build `agent` already holds: it is not new work, and a retry
    /// of the claim that took it must get its token back (FT-1466).
    fn open_pr_cap_refusal(&self, ids: &[u64], agent: &str) -> Option<CallToolResult> {
        let cap = u64::from(self.brief_cfg.open_pr_cap);
        if cap == 0 {
            return None;
        }
        let state = self.brief_cfg.periscope_state.as_deref()?;
        let (build, now) = self.store.read(|v, now| {
            (
                ids.iter().any(|i| {
                    v.items.get(i).is_some_and(|it| it.kind == "build")
                        && v.live_claim(*i, now)
                            .is_none_or(|c| c.holder.agent != agent)
                }),
                now,
            )
        });
        if !build {
            return None;
        }
        let open = crate::brief::github_block(state, 0, now)?["open_prs_total"].as_u64()?;
        if !over_cap(cap, open) {
            return None;
        }
        Some(write_refused(
            "claim",
            code_of("not_permitted"),
            format!(
                "{open} pull requests are open, more than the cap of {cap}: merge or close some before claiming new build work"
            ),
            json!({"open_prs": open, "cap": cap, "legal_next": [
                {"tool": "brief", "why": "github.open_prs lists them; get the oldest ones merged or closed first"},
                {"why": "a claim on a task, bug or other kind is not capped; the owner can raise or turn off [sextant].open_pr_cap"}
            ]}),
            json!({}),
        ))
    }

    pub(crate) fn release(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "release";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let mut args = args.clone();
        let by = match crate::wait::dress(self, &mut args, self.principal(&actor)) {
            Ok(p) => p,
            Err(r) => return *r,
        };
        let args = &args;
        if args.get("claims").is_some() {
            return self.release_batch(args, &actor, &by);
        }
        if args.get("claim").is_none() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "".into(),
                    code: "invalid_argument",
                    message:
                        "pass claim (one claim) or claims (a list of {claim, token}, up to 50)"
                            .into(),
                }],
            );
        }
        let Some(n) = parse_prefixed(args["claim"].as_str().unwrap_or(""), "cl-") else {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "/claim".into(),
                    code: "invalid_argument",
                    message: "a claim id looks like cl-3".into(),
                }],
            );
        };
        let key = Self::key_of(args);
        let reason = match self.release_reason_of(args) {
            Ok(r) => r,
            Err(r) => return r,
        };
        match self
            .tron
            .release(&by, n, args["token"].as_str(), reason.as_deref(), &key)
        {
            Ok(Done::Replay { rc, token }) => self.replay(op, rc, token),
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Ok(Done::Applied(c)) => {
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "release", "object": {"type": "claim", "id": format!("cl-{n}")}, "changed": ["/released"]});
                write_done(
                    mws,
                    json!({"ledger": Self::ledger(&c), "receipt": Self::receipt(&c)}),
                    &format!(
                        "Applied: released cl-{n}.\nSend the call again only with the same idempotency_key {key:?}."
                    ),
                    false,
                )
            }
            Err(f) if f.code == "not_permitted" => {
                self.release_refused(f, &[(n, "/token".to_owned())], &actor)
            }
            // a release is safe to repeat: the claim is already gone, which
            // is what the caller asked for (FT-903). Its token was checked
            // first, so only the holder (or the owner) learns this.
            Err(f) if f.code == "illegal_state" && f.message.ends_with("is already released") => {
                let mws = json!({"shape": "write-result/0.2", "outcome": "no_change", "repeat": "same_key", "operation": "release", "object": {"type": "claim", "id": format!("cl-{n}")}, "already_released": true});
                write_done(
                    mws,
                    json!({}),
                    &format!("No change: cl-{n} was already released; nothing was written."),
                    false,
                )
            }
            Err(f) => self.failure(op, f, None, None),
        }
    }

    /// The reason a release is recorded with (FT-1129, Bosun). `disposition`
    /// says how the holder leaves the work: `done`, `waiting`, `blocked` or
    /// `yielded`. It is written in front of the reason, `[waiting] ...`, so
    /// it shows in each item's history and the scorecard can count it.
    /// `waiting` needs a wake note in the reason (`WAKE: <condition> ->
    /// <next step>`), `blocked` and `yielded` need a reason. A release that
    /// names no disposition is refused (FT-1129), with `legal_next` listing
    /// the four.
    fn release_reason_of(&self, args: &Value) -> Result<Option<String>, CallToolResult> {
        let reason = args["reason"].as_str();
        let bad = |code: &'static str, argument: &str, message: String| {
            arg_refused(
                self.def("release"),
                &[crate::validate::ArgError {
                    argument: argument.into(),
                    code,
                    message,
                }],
            )
        };
        let Some(d) = args.get("disposition") else {
            return Err(bad(
                "invalid_argument",
                "/disposition",
                "release needs a disposition: one of done, waiting, blocked, yielded. Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"disposition\":\"done\",\"idempotency_key\":\"k-<new key>\"}".into(),
            ));
        };
        let d = d.as_str().unwrap_or("");
        if !RELEASE_DISPOSITIONS.contains(&d) {
            return Err(bad(
                "invalid_argument",
                "/disposition",
                "disposition is one of done, waiting, blocked, yielded. Example: {\"claim\":\"cl-3\",\"token\":\"...\",\"disposition\":\"done\",\"idempotency_key\":\"k-<new key>\"}".into(),
            ));
        }
        let text = reason.map(str::trim).filter(|r| !r.is_empty());
        match (d, text) {
            ("waiting", Some(r)) if !r.contains("WAKE:") => Err(bad(
                "invalid_argument",
                "/reason",
                "waiting needs a wake note in the reason: WAKE: <condition> -> <next step>".into(),
            )),
            ("waiting" | "blocked" | "yielded", None) => Err(bad(
                "invalid_argument",
                "/reason",
                format!(
                    "{d} needs a reason{}",
                    if d == "waiting" {
                        ": WAKE: <condition> -> <next step>"
                    } else {
                        " that says what is left and what comes next"
                    }
                ),
            )),
            _ => {
                let tag = format!("[{d}]");
                if text.map_or(0, |r| r.chars().count()) + tag.len() + 1 > 500 {
                    return Err(bad(
                        "invalid_argument",
                        "/reason",
                        "with a disposition the reason is at most 480 characters".into(),
                    ));
                }
                Ok(Some(match text {
                    Some(r) => format!("{tag} {r}"),
                    None => tag,
                }))
            }
        }
    }

    /// A release refused for its token (FT-594). One shape for one claim and
    /// for many: each refusal is a problem with its path. When the caller
    /// itself holds a claim named (same agent and session), legal_next is
    /// what the holder can do: send the token again, get a lost token back
    /// from the claim call, or let the lease run out; the owner is the last
    /// resort, not the only one.
    fn release_refused(&self, f: Failure, at: &[(u64, String)], caller: &Actor) -> CallToolResult {
        let mut problems: Vec<Value> = f.problems.iter().map(|p| p.to_json()).collect();
        if problems.is_empty() {
            problems = at
                .iter()
                .map(|(_, path)| json!({"path": path, "code": f.code, "message": f.message}))
                .collect();
        }
        // the claims the caller holds, with their items and seconds left
        let mine: Vec<(String, Vec<String>, i64)> = self.store.read(|v, now| {
            at.iter()
                .filter_map(|(n, _)| v.claims.get(n))
                .filter(|c| {
                    !c.released
                        && c.holder.agent == caller.agent
                        && c.holder.session == caller.session
                })
                .map(|c| {
                    let ids = c.items.keys().map(|i| id_str(self, v, *i)).collect();
                    (
                        format!("cl-{}", c.no),
                        ids,
                        ((c.expires_ms - now) / 1000).max(0),
                    )
                })
                .collect()
        });
        let mut extra = json!({"problems": problems});
        if let Some((cl, ids, left)) = mine.first() {
            let mut held: Vec<&String> = mine.iter().map(|(c, _, _)| c).collect();
            held.dedup();
            extra["yours"] = json!(held);
            extra["legal_next"] = json!([
                {"tool": "release", "args": {"claim": cl, "token": "<the token claim returned>", "disposition": "done", "idempotency_key": "k-<8 to 128 characters, new for each call>"},
                    "why": format!("you hold {cl}: send it again with the token your claim call returned")},
                {"tool": "claim", "args": {"ids": ids, "idempotency_key": "<the key of your claim call>"},
                    "why": format!("lost the token? your claim call sent again with the same ids, ttl_s and idempotency_key returns it while the lease is live and the server has not restarted; or let the lease run out ({left} s left)")},
                {"owner_only": true, "why": "only if neither works: the owner can release it without the token"}
            ]);
        }
        write_refused("release", code_of(f.code), f.message, extra, json!({}))
    }

    /// Many claims, one DISC batch, one key: all or nothing.
    fn release_batch(&self, args: &Value, actor: &Actor, by: &Principal) -> CallToolResult {
        let op = "release";
        if args.get("claim").is_some() || args.get("token").is_some() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "".into(),
                    code: "invalid_argument",
                    message: "pass either claims or claim (with token), not both".into(),
                }],
            );
        }
        let mut list: Vec<(u64, Option<String>)> = Vec::new();
        let mut errs = Vec::new();
        for (i, c) in args["claims"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match parse_prefixed(c["claim"].as_str().unwrap_or(""), "cl-") {
                Some(n) => list.push((n, c["token"].as_str().map(str::to_owned))),
                None => errs.push(crate::validate::ArgError {
                    argument: format!("/claims/{i}/claim"),
                    code: "invalid_argument",
                    message: "a claim id looks like cl-3".into(),
                }),
            }
        }
        if !errs.is_empty() {
            return arg_refused(self.def(op), &errs);
        }
        let key = Self::key_of(args);
        let ids: Vec<u64> = list.iter().map(|(c, _)| *c).collect();
        let reason = match self.release_reason_of(args) {
            Ok(r) => r,
            Err(r) => return r,
        };
        // FT-1062: the claims released before this call are left out of it
        let already: Vec<u64> = self.store.read(|v, _| {
            ids.iter()
                .copied()
                .filter(|n| v.claims.get(n).is_some_and(|c| c.released))
                .collect()
        });
        match self.tron.release_many(by, &list, reason.as_deref(), &key) {
            Ok(Done::Replay { rc, token }) => self.replay(op, rc, token),
            Ok(Done::Reused { rc }) => self.reused(op, &key, rc),
            Ok(Done::Applied(c)) => {
                let labels: Vec<String> = ids.iter().map(|n| format!("cl-{n}")).collect();
                let mws = json!({"shape": "write-result/0.2", "outcome": "applied", "repeat": "same_key", "operation": "release",
                    "applied_count": ids.len() - already.len(), "changed": ["/released"],
                    "items": ids.iter().map(|n| json!({"id": format!("cl-{n}"), "outcome": if already.contains(n) {"no_change"} else {"applied"}})).collect::<Vec<_>>()});
                let note = if already.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({} was released already and was left out.)",
                        already
                            .iter()
                            .map(|n| format!("cl-{n}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                write_done(
                    mws,
                    json!({"released": labels, "already_released": already.iter().map(|n| format!("cl-{n}")).collect::<Vec<_>>(), "ledger": Self::ledger(&c), "receipt": Self::receipt(&c)}),
                    &format!(
                        "Applied: released {}, all in one batch.{note}\nSend the call again only with the same idempotency_key {key:?}.",
                        labels.join(", ")
                    ),
                    false,
                )
            }
            Err(f)
                if f.code == "illegal_state"
                    && f.message == "every claim named is already released" =>
            {
                let mws = json!({"shape": "write-result/0.2", "outcome": "no_change", "repeat": "same_key", "operation": "release", "already_released": true,
                    "items": ids.iter().map(|n| json!({"id": format!("cl-{n}"), "outcome": "no_change"})).collect::<Vec<_>>()});
                write_done(
                    mws,
                    json!({}),
                    "No change: every claim named was already released; nothing was written.",
                    false,
                )
            }
            Err(f) if f.code == "not_permitted" => {
                let at: Vec<(u64, String)> = ids
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (*n, format!("/claims/{i}")))
                    .collect();
                self.release_refused(f, &at, actor)
            }
            Err(f) => self.failure(op, f, None, None),
        }
    }

    // ---------------------------------------------------------------- replay

    /// The first answer again, rebuilt from the ledger. A claim token is
    /// never stored, so it is not repeated.
    pub(crate) fn replay(&self, op: &str, rc: u64, token: Option<String>) -> CallToolResult {
        // the first call changed nothing and committed nothing (FT-597)
        if rc == flynnos_tron::NOTHING_RC {
            let mws = json!({"shape": "write-result/0.2", "outcome": "no_change", "repeat": "same_key",
                "operation": op, "replayed": true, "items": []});
            let data = json!({"note": "this call applied nothing; the first call with this key changed nothing either, so there is no receipt."});
            return write_done(
                mws,
                data,
                "Replayed: this key was already used for a call that changed nothing; nothing was written.",
                false,
            );
        }
        // a device call can have failed: say what it came to (FT-1502)
        if let Some(o) = self.tron.device_outcome(rc) {
            return self.device_replayed(op, &o);
        }
        // built before the read below: `receipt_of` takes the store lock
        // itself, and the lock is not re-entrant
        let receipt = self.receipt_of(rc);
        let (mut mws, data, text) = self.store.read(|v, now| {
            let j = v.journal.get(&rc);
            let ledger = j.map(|j| json!({"receipt": format!("rc-{rc}"), "first_seq": j.first_seq, "records": j.count})).unwrap_or(Value::Null);
            let mut items = Vec::new();
            // the items this write created, in creation order (ledger order)
            let mut made: Vec<(u64, String)> = Vec::new();
            if let Some(j) = j {
                for (id, ver) in &j.touched {
                    let label = id_str(self, v, *id);
                    items.push(json!({"id": label, "version": vtok(*ver), "outcome": "applied"}));
                    if let Some(h) = v.items.get(id).and_then(|i| i.history.iter().find(|h| h.meta.rc == rc && matches!(h.ev, Event::Created { .. }))) {
                        made.push((h.seq, label.clone()));
                    }
                }
            }
            made.sort();
            let created_ids: Vec<String> = made.into_iter().map(|(_, l)| l).collect();
            // handle -> id, as the first call answered it (FT-584): the
            // journal keeps each handle's creation index
            let created: serde_json::Map<String, Value> = j
                .and_then(|j| j.blob.get("handles"))
                .as_ref()
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter(|(h, _)| !unnamed(h))
                        .filter_map(|(h, i)| Some((h.clone(), json!(created_ids.get(usize::try_from(i.as_u64()?).ok()?)?))))
                        .collect()
                })
                .unwrap_or_default();
            // batch forms: what the first call named is in its journal blob
            let blob = j.map(|j| j.blob.parse());
            let blob = blob.as_ref();
            let released: Vec<String> = blob.and_then(|b| b.get("claims")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|n| format!("cl-{n}")).collect()).unwrap_or_default();
            let comments: Vec<String> = blob.and_then(|b| b.get("comments")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|n| format!("cm-{n}")).collect()).unwrap_or_default();
            for l in &released {
                items.push(json!({"id": l, "outcome": "applied"}));
            }
            let mut read_ids: Vec<String> = Vec::new();
            if !comments.is_empty() {
                let mut labels: Vec<String> = blob.and_then(|b| b.get("items")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(|i| id_str(self, v, i)).collect()).unwrap_or_default();
                labels.sort();
                labels.dedup();
                items.extend(labels.iter().map(|l| json!({"id": l, "outcome": "applied"})));
                read_ids = labels;
            }
            // one comment: its id and item, as the first answer gave them (FT-593)
            let one_comment = blob.and_then(|b| b.get("item")).and_then(Value::as_u64).filter(|_| op == "comment").map(|item| {
                let no = v.comments.get(&item).and_then(|l| l.iter().find(|x| x.meta.rc == rc)).map(|x| format!("cm-{}", x.no));
                (id_str(self, v, item), no)
            });
            if let Some((label, _)) = &one_comment {
                read_ids = vec![label.clone()];
            }
            // an apply: its links and outcome, as the first answer gave them
            let (linked, nothing) = match j.filter(|_| op == "apply") {
                Some(j) => {
                    let linked = links_in(v, j.first_seq, j.count);
                    let nothing = changed_nothing(j.count, j.touched.is_empty(), linked.is_empty(), created_ids.is_empty());
                    (linked, nothing)
                }
                None => (Vec::new(), false),
            };
            let live_claim = v.claims.values().any(|c| c.rc == rc && c.live(now));
            let claim = v.claims.values().find(|c| c.rc == rc).map(|c| format!("cl-{}", c.no)).or_else(|| j.and_then(|j| j.blob.u64("claim")).map(|n| format!("cl-{n}")));
            let object = match (&one_comment, &claim) {
                (Some((label, no)), _) => json!({"type": "comment", "id": no, "parent": {"type": "item", "id": label}}),
                (None, Some(c)) => json!({"type": "claim", "id": c}),
                (None, None) => Value::Null,
            };
            let mut mws = json!({"shape": "write-result/0.2", "outcome": if nothing { "no_change" } else { "applied" }, "repeat": "same_key", "operation": op, "replayed": true, "items": items,
                "object": object});
            if one_comment.is_some() {
                mws["changed"] = json!(["/comments"]);
            }
            if op == "apply" {
                read_ids = items.iter().filter_map(|i| i["id"].as_str().map(str::to_owned)).collect();
            }
            link_answer(&mut mws, read_ids, &linked);
            let mut data = json!({"ledger": ledger, "receipt": receipt, "note": "this call applied nothing; the answer describes the first call with this key."});
            // FT-1074: keys are shared by every chat of an agent, so a replay
            // says whose call it describes
            if let Some(j) = j {
                data["first_call"] = json!({"agent": j.meta.agent, "session": j.meta.session, "t_local": self.local(j.meta.t)});
            }
            // claim fields only where a claim was written (FT-593)
            if let Some(c) = &claim {
                data["claim"] = json!(c);
            }
            if op == "claim" {
                data["note"] = json!("this call applied nothing; the answer describes the first call with this key. A claim token is repeated only while the lease is live and the server has not restarted.");
                // FT-1062: the claim of the first call may be over by now
                if let Some(c) = v.claims.values().find(|c| c.rc == rc)
                    && !c.live(now)
                {
                    let how = if c.released { "released" } else { "expired" };
                    data["claim_state"] = json!(how);
                    data["note"] = json!(format!("this call applied nothing; the claim of the first call with this key was {how} and holds nothing now. Claim again under a new idempotency_key."));
                    mws["claim_state"] = json!(how);
                }
            }
            if !created.is_empty() {
                data["created"] = json!(created);
            }
            if !created_ids.is_empty() {
                data["created_ids"] = json!(created_ids);
            }
            put_links(&mut data, &linked);
            let data = {
                let mut d = data;
                if !released.is_empty() {
                    d["released"] = json!(released);
                }
                if !comments.is_empty() {
                    d["comments"] = json!(comments);
                }
                if let (true, Some(t)) = (live_claim, token.as_ref()) {
                    d["token"] = json!(t);
                    d["token_note"] = json!("the same token as the first call; the lease is still live");
                }
                d
            };
            // FT-1074: whose call the key first belonged to is in the words too,
            // since every remote chat of an agent shares its keys
            let text = match data.get("first_call") {
                Some(f) => format!(
                    "Replayed: this key was already applied as rc-{rc} by {} (session {}) at {}; nothing new was written. If that call was not yours, the key is shared: send your own call with a new idempotency_key.",
                    f["agent"].as_str().unwrap_or(""),
                    f["session"].as_str().unwrap_or(""),
                    f["t_local"].as_str().unwrap_or("")
                ),
                None => format!("Replayed: this key was already applied as rc-{rc}; nothing new was written."),
            };
            (mws, data, text)
        });
        if mws["object"].is_null() {
            mws.as_object_mut().map(|m| m.remove("object"));
        }
        let mut data = data;
        if op == "apply" {
            crate::work_order::answer(self, rc, &mut data);
            crate::takeover::after_apply(self, rc, &mut data);
        }
        write_done(mws, data, &text, false)
    }

    /// `apply` with `ops`: merge-safe ops that need no plan (today
    /// `mark_seen`, the per-user seen marker; spec §11.4).
    fn apply_seen_inline(&self, actor: &Actor, ops: &Value, key: &str) -> CallToolResult {
        let op = "apply";
        let p = self.principal(actor);
        let (o, replayed) = match self.tron.mark_seen_inline(&p, ops, key) {
            Ok(Done::Replay { rc, .. }) => match self.tron.mark_seen_replayed(&p, ops, key, rc) {
                Ok(o) => (o, true),
                Err(f) => return self.failure(op, f, None, None),
            },
            Ok(Done::Reused { rc }) => return self.reused(op, key, rc),
            Ok(Done::Applied(o)) => (o, false),
            Err(f) => return self.failure(op, f, None, None),
        };
        let seen: serde_json::Map<String, Value> = self.store.read(|v, _| {
            o.marks
                .iter()
                .map(|(i, n)| (id_str(self, v, *i), json!(vtok(*n))))
                .collect()
        });
        let outcome = match (replayed, o.receipt) {
            (true, _) => "replayed",
            (false, Some(_)) => "applied",
            (false, None) => "no_change",
        };
        let mws = json!({"shape": "write-result/0.2", "outcome": outcome,
            "repeat": "same_key", "operation": op, "applied_count": o.moved});
        let shown = if seen.len() > 50 {
            json!({"count": seen.len()})
        } else {
            Value::Object(seen)
        };
        let mut data = json!({"seen": shown, "moved": o.moved});
        if let Some(rc) = o.receipt {
            data["ledger"] = json!({"receipt": format!("rc-{rc}")});
            data["receipt"] = self.receipt_of(rc);
        }
        write_done(
            mws,
            data,
            &format!(
                "Applied inline: {} seen marker(s) moved forward{}.",
                o.moved,
                if o.receipt.is_none() {
                    "; nothing was written"
                } else {
                    ""
                }
            ),
            false,
        )
    }

    // ------------------------------------------------------- INTERIM plan/apply

    /// What a plan's `where` may not hold: the reader's own operators, and a
    /// bound on a date field that find would refuse (FT-1586). The values are
    /// left as sent, so the selection does not change.
    fn where_refusals(&self, w: &Value, at: &str) -> Vec<crate::validate::ArgError> {
        let Some(f) = w["filter"].as_object() else {
            return Vec::new();
        };
        let kinds: Option<Vec<String>> = w["kinds"].as_array().map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
        let dates = self.when_keys(kinds.as_deref(), f);
        let mut errs = Vec::new();
        for (k, w) in f {
            let message = if w
                .as_object()
                .is_some_and(|m| m.keys().any(|op| op.starts_with('_')))
            {
                Some(
                    "unknown operator; use eq, ne, in, lt, lte, gt, gte, exists, contains, len_gt, len_lt"
                        .into(),
                )
            } else if dates.contains(k) {
                crate::reads::norm_when(k, w, &self.cfg.time_zone).err()
            } else {
                None
            };
            if let Some(message) = message {
                errs.push(crate::validate::ArgError {
                    argument: format!("{at}/{k}"),
                    code: "invalid_argument",
                    message,
                });
            }
        }
        errs
    }

    /// A `where` compares a date as find does not: the stored text, where
    /// find compares instants. When the two would pick different items the
    /// change is refused, never read one way or the other (FT-1586, F-092).
    /// `w` is the `where` as the plan will read it; `raw_times` when its
    /// `created` and `updated` were not turned into ms (a template's copy).
    fn date_readings(
        &self,
        op: &Value,
        w: &Value,
        raw_times: bool,
        at: &str,
    ) -> Vec<crate::validate::ArgError> {
        let Some(mut w) = w.as_object().cloned() else {
            return Vec::new();
        };
        // `ids` narrows as the planner reads it: a filter on id
        if let Some(ids) = w.remove("ids")
            && let Some(f) = w
                .entry("filter")
                .or_insert_with(|| json!({}))
                .as_object_mut()
        {
            f.insert("id".into(), json!({"in": ids}));
        }
        let default = if op == "reopen" {
            State::Closed
        } else {
            State::Open
        };
        let schema = self.store.schema().clone();
        // what does not parse is refused by the plan itself
        let Ok(sel) = Where::parse(&*schema, &Value::Object(w), at, default) else {
            return Vec::new();
        };
        let zone = &self.cfg.time_zone;
        let is_time = |k: &str| matches!(k, "created" | "updated");
        let mut keys = self.when_keys(sel.kinds.as_deref(), &sel.filter);
        if raw_times {
            keys.extend(sel.filter.keys().filter(|k| is_time(k)).cloned());
        }
        let mut errs = Vec::new();
        // each date key with its condition as the plan and as find read it
        let mut dates: Vec<(String, Value, Value)> = Vec::new();
        let mut rest = sel.clone();
        for k in keys {
            let Some(cond) = rest.filter.remove(&k) else {
                continue;
            };
            let found = if is_time(&k) {
                crate::reads::norm_time(&k, &cond, zone)
            } else {
                crate::reads::norm_when(&k, &cond, zone)
            };
            match found {
                Ok(n) => dates.push((k, cond, n)),
                Err(message) => errs.push(crate::validate::ArgError {
                    argument: format!("{at}/filter/{k}"),
                    code: "invalid_argument",
                    message,
                }),
            }
        }
        if !errs.is_empty() || dates.is_empty() {
            return errs;
        }
        let holds =
            |have: Option<&Value>, cond: &Value| Self::cond(have, cond, None, "", &mut Vec::new());
        let (only_where, only_find, differing) = self.store.read(|v, now| {
            let (mut only_where, mut only_find) = (Vec::new(), Vec::new());
            let mut differing = std::collections::BTreeSet::new();
            for it in v.items.values() {
                if !rest.matches_in(Some(&*schema), v, it, now) {
                    continue;
                }
                let (mut as_where, mut as_find) = (true, true);
                let mut here = Vec::new();
                for (k, cond, found) in &dates {
                    let (text, instant) = if is_time(k) {
                        let t = json!(if k == "created" {
                            it.created.t
                        } else {
                            it.updated.t
                        });
                        (Some(t.clone()), Some(t))
                    } else {
                        let x = it.fields.get(k);
                        (
                            x.cloned(),
                            x.and_then(|x| crate::reads::stored_when_ms(x, zone)),
                        )
                    };
                    let a = holds(text.as_ref(), cond);
                    let b = holds(instant.as_ref(), found);
                    as_where &= a;
                    as_find &= b;
                    if a != b {
                        here.push(k.clone());
                    }
                }
                if as_where != as_find {
                    differing.extend(here);
                    if as_where {
                        only_where.push(id_str(self, v, it.id));
                    } else {
                        only_find.push(id_str(self, v, it.id));
                    }
                }
            }
            (only_where, only_find, differing)
        });
        let list = |ids: &[String]| match ids.len() {
            0 => "nothing more".to_owned(),
            n if n > 5 => format!("{} and {} more", ids[..5].join(", "), n - 5),
            _ => ids.join(", "),
        };
        for k in differing {
            errs.push(crate::validate::ArgError {
                argument: format!("{at}/filter/{k}"),
                code: "invalid_argument",
                message: format!(
                    "{k} reads two ways and they pick different items. As a where reads it (the stored text) it also picks {}; as find reads it (instants, home zone {}) it also picks {}. Nothing was changed: run find with this filter and give the items you mean as targets (id to v) instead of where",
                    list(&only_where),
                    zone.name(),
                    list(&only_find)
                ),
            });
        }
        errs
    }

    /// A plan's `where` filters on `created` or `updated` as find does: a
    /// date or time becomes ms and a whole day the reader's own `_within`
    /// (FT-890). `None` when no op filters on either. [`Self::where_refusals`]
    /// and [`Self::date_readings`] are answered here too, for `for_each`
    /// templates as well.
    fn where_times(&self, args: &Value) -> Result<Option<Value>, Vec<crate::validate::ArgError>> {
        let Some(ops) = args["ops"].as_array() else {
            return Ok(None);
        };
        let mut out = args.clone();
        let mut changed = false;
        let mut errs = Vec::new();
        for (i, o) in ops.iter().enumerate() {
            // a template's copies are checked as they will be expanded; only
            // refused, never rewritten
            if o["op"] == "for_each" {
                let values = o["values"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                for n in 0..values.len().min(flynnos_items::plan::MAX_OPS) {
                    // the planner names a value that cannot fill the template
                    let Ok(copy) = flynnos_items::plan::subst_template(&o["template"], values, n)
                    else {
                        continue;
                    };
                    let at = format!("/ops/{i}/template/where/filter");
                    let mut found = self.where_refusals(&copy["where"], &at);
                    if found.is_empty() {
                        let at = format!("/ops/{i}/template/where");
                        found = self.date_readings(&copy["op"], &copy["where"], true, &at);
                    }
                    for e in found {
                        if !errs
                            .iter()
                            .any(|x: &crate::validate::ArgError| x.argument == e.argument)
                        {
                            errs.push(e);
                        }
                    }
                }
                continue;
            }
            let refused = self.where_refusals(&o["where"], &format!("/ops/{i}/where/filter"));
            let readable = refused.is_empty();
            errs.extend(refused);
            let Some(f) = o
                .get("where")
                .and_then(|w| w.get("filter"))
                .and_then(Value::as_object)
            else {
                continue;
            };
            for (k, w) in f {
                let at = format!("/ops/{i}/where/filter/{k}");
                if !matches!(k.as_str(), "created" | "updated") {
                    continue;
                }
                match crate::reads::norm_time(k, w, &self.cfg.time_zone) {
                    Ok(n) => {
                        out["ops"][i]["where"]["filter"][k] = n;
                        changed = true;
                    }
                    Err(m) => errs.push(crate::validate::ArgError {
                        argument: at,
                        code: "invalid_argument",
                        message: m,
                    }),
                }
            }
            if readable {
                let at = format!("/ops/{i}/where");
                errs.extend(self.date_readings(&o["op"], &out["ops"][i]["where"], false, &at));
            }
        }
        if !errs.is_empty() {
            return Err(errs);
        }
        Ok(changed.then_some(out))
    }

    #[cfg(test)]
    pub(crate) fn plan(&self, args: &Value, who: &Ident) -> CallToolResult {
        self.plan_with(args, who, &mut crate::gate::CallNote::default())
    }

    /// `plan`, then the freshness gate on what the plan reads and writes.
    pub(crate) fn plan_with(
        &self,
        args: &Value,
        who: &Ident,
        note: &mut crate::gate::CallNote,
    ) -> CallToolResult {
        let op = "plan";
        // FT-1643: a draft keeps the ops as sent, before any respelling
        let sent = args;
        let actor = match self.writer(op, who, false) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let presented = match args.get("claim") {
            None => None,
            Some(c) => match parse_prefixed(c["id"].as_str().unwrap_or(""), "cl-") {
                Some(n) => Some(Presented {
                    claim: n,
                    token: c["token"].as_str().unwrap_or("").to_owned(),
                }),
                None => {
                    return arg_refused(
                        self.def(op),
                        &[crate::validate::ArgError {
                            argument: "/claim/id".into(),
                            code: "invalid_argument",
                            message: "a claim id looks like cl-3".into(),
                        }],
                    );
                }
            },
        };
        // a masked re-plan must not be applied as-is: it would write the placeholder
        // and a proposed procedure's SKILL.md: only the server can read the blob
        let bad = self.check_write_ops(&args["ops"], who);
        if !bad.is_empty() {
            return arg_refused(self.def(op), &bad);
        }
        // a where filter's `tag` is taken as `tags`
        let respelled;
        let args = match args.get("ops").and_then(crate::op_words::read) {
            None => args,
            Some(ops) => {
                let mut a = args.clone();
                a["ops"] = ops;
                respelled = a;
                &respelled
            }
        };
        // a where takes created and updated as find does (FT-890)
        let timed;
        let args = match self.where_times(args) {
            Ok(None) => args,
            Ok(Some(a)) => {
                timed = a;
                &timed
            }
            Err(e) => return arg_refused(self.def(op), &e),
        };
        let mut by = self.principal(&actor);
        let filled;
        let args = match crate::work_order::fill(self, &args["ops"], &actor, None, &mut by) {
            Err(r) => return *r,
            Ok(None) => args,
            Ok(Some(ops)) => {
                let mut a = args.clone();
                a["ops"] = ops;
                filled = a;
                &filled
            }
        };
        if flynnos_tron::Tron::<S>::is_device_batch(&args["ops"]) {
            let r = self.plan_device_ops(&args["ops"], who, &self.principal(&actor));
            return self.gate_after_plan(who, note, r, Vec::new());
        }
        // Kora scoring ops (FT-1363): their own plan, in Kora, alone
        if crate::kora_score::is_mixed(&args["ops"]) {
            return self.kora_ops_misuse(op, false);
        }
        if crate::kora_score::is_batch(&args["ops"]) {
            let r = self.plan_kora_ops(&args["ops"], who, &actor);
            return self.gate_after_plan(who, note, r, Vec::new());
        }
        match self.tron.plan(&by, &args["ops"], presented.clone()) {
            Err(r) => {
                let by = self.principal(&actor);
                let r = self.plan_refused(r, &args["ops"], presented.as_ref(), Some(&actor));
                // FT-1643: the ops are kept, so only the fix is sent again
                self.keep_draft(r, sent, by, note.draft.as_deref())
            }
            Ok(out) => {
                let (n, p) = (out.n, out.planned);
                let targets = plan_targets(&p, &out.commented);
                let reads: Vec<Value> = self.store.read(|v, _| {
                    p.reads
                        .iter()
                        .map(|(i, ver)| json!({"id": id_str(self, v, *i), "v": vtok(*ver)}))
                        .collect()
                });
                let counts = json!(p.counts);
                let warnings: Vec<Value> = p.warnings.iter().map(|w| w.to_json()).collect();
                let mut pv = p.preview;
                let mut omitted = 0;
                if args["preview"].as_str() == Some("brief") {
                    pv = brief_preview(pv, &warnings);
                } else if args["preview"].as_str() != Some("full") {
                    compact_preview(&mut pv);
                    (pv, omitted) = slim_preview(pv, &warnings);
                }
                // FT-641: no fixed text on every answer (the digest stays on
                // the server, all-or-nothing is in the tool text, a lost plan
                // says so when applied) and no empty lists
                let mut out = json!({
                    "plan_id": format!("pl-{n}"), "expires_in_s": out.ttl_ms / 1000,
                    "counts": counts, "preview": pv,
                    "next_call": {"tool": "apply", "arguments": {"plan_id": format!("pl-{n}"), "idempotency_key": format!("k-pl{n}-{}", &p.digest[..8])}}
                });
                let replanned: Vec<Value> = p.replanned.iter().map(|r| r.to_json()).collect();
                for (k, list) in [
                    ("warnings", warnings),
                    ("reads", reads),
                    ("replanned", replanned),
                ] {
                    if !list.is_empty() {
                        out[k] = json!(list);
                    }
                }
                if omitted > 0 {
                    out["preview_omitted"] = json!({"no_change_rows": omitted, "send": "preview:\"full\" lists every row"});
                }
                let session = note.session.as_deref();
                crate::advice::for_plan(self, who, session, &args["ops"], &targets, &mut out);
                self.gate_after_plan(who, note, crate::result::read_ok(out), targets)
            }
        }
    }

    pub(crate) fn plan_refused(
        &self,
        r: Refused,
        ops: &Value,
        presented: Option<&Presented>,
        caller: Option<&Actor>,
    ) -> CallToolResult {
        let now = self.store.read(|_, now| now);
        let mut problems: Vec<Value> = r.problems.iter().map(|p| p.to_json()).collect();
        self.humanize_lock_times(&mut problems, now);
        let own = self.own_lock_next(&mut problems, caller, false);
        let msg = format!(
            "{} problem(s); no plan was made, nothing was written",
            problems.len()
        );
        let mut problems = group_problems(problems);
        if !r.conflicts.is_empty() {
            return self.conflict_result(
                "plan",
                &msg,
                &r.conflicts,
                &problems,
                Some(ops),
                presented,
            );
        }
        let code = code_of(
            r.lead
                .or_else(|| r.problems.first().map(|p| p.code))
                .unwrap_or("invalid_argument"),
        );
        let version_next = self.version_required_next(&mut problems, ops);
        let mut extra = json!({"problems": problems});
        if let Some(next) = own {
            extra["legal_next"] = next;
        } else if let Some(next) = locked_comment_next(&problems, Some(ops)) {
            extra["legal_next"] = next;
        } else if let Some(next) = too_many_hint(&r.problems, ops) {
            extra["legal_next"] = json!([next]);
        } else if let Some(next) = version_next {
            extra["legal_next"] = json!([next]);
        }
        error(code, msg, extra, &[])
    }

    /// FT-621: an op sent without `expected_version` says the item's current
    /// version (`have`, and `current_state`), and the plan again with those
    /// versions filled in is the next step. The guard holds: the caller still
    /// sends the plan again itself, with the version in it.
    fn version_required_next(&self, problems: &mut [Value], ops: &Value) -> Option<Value> {
        let mut again = ops.clone();
        let mut filled = 0;
        let mut others = false;
        for p in problems.iter_mut() {
            if p["code"] != "version_required" {
                others = true;
                continue;
            }
            let Some(n) = p["path"]
                .as_str()
                .and_then(|a| a.strip_prefix("/ops/"))
                .and_then(|a| a.strip_suffix("/expected_version"))
                .and_then(|n| n.parse::<usize>().ok())
            else {
                others = true;
                continue;
            };
            let Some(id) = ops
                .get(n)
                .and_then(|o| o.get("id"))
                .and_then(|i| self.id_arg(i, "/id").ok())
            else {
                others = true;
                continue;
            };
            let found = self.store.read(|v, now| {
                v.items.get(&id).map(|it| {
                    let mut st =
                        self.item_json(v, it, "summary", &Some(vec!["status".to_owned()]), now);
                    if let Some(o) = st.as_object_mut() {
                        for k in ["state", "parent", "held_by"] {
                            o.remove(k);
                        }
                    }
                    (vtok(it.version), st)
                })
            });
            let Some((have, state)) = found else {
                others = true;
                continue;
            };
            p["have"] = json!(have);
            p["current_state"] = state;
            again[n]["expected_version"] = json!(have);
            filled += 1;
        }
        if filled == 0 || others {
            return None;
        }
        let (_, leaky) = self.mask_sensitive_sets(&mut again);
        if leaky {
            return None;
        }
        Some(json!({"tool": "plan", "args": {"ops": again},
            "why": "the same ops with each item's current v filled in; look at current_state first, you still send the version yourself"}))
    }

    /// One note for each asset this write added: it is unreviewed until it
    /// is confirmed (by Flynn, or by another agent under AS-002), and where
    /// its page is when the Portal has an address.
    fn waiting_assets(&self, ids_created: &[String]) -> Vec<Value> {
        let waiting: Vec<&String> = self.store.read(|v, _| {
            ids_created
                .iter()
                .filter(|id| {
                    v.items.values().any(|it| {
                        it.kind == flynnos_assets::kinds::ASSET
                            && it.fields.get("confirm") != Some(&json!("confirmed"))
                            && id_str(self, v, it.id) == **id
                    })
                })
                .collect()
        });
        waiting
            .into_iter()
            .map(|id| {
                let mut w = json!({"path": "/ops", "code": "waits_for_confirm",
                    "message": format!("{id} is added and unreviewed until Flynn (Face ID or Touch ID) or another agent under AS-002 confirms it")});
                if let Some(u) = self.portal_url(id) {
                    w["url"] = json!(u);
                }
                w
            })
            .collect()
    }

    /// The exact `plan` call for ops `apply` refused to take without a plan
    /// (secrets masked as a re-plan masks them; none when a template would
    /// leak one).
    fn plan_instead(&self, ops: &Value, claim: Option<&Value>) -> Option<Value> {
        let mut ops = ops.clone();
        let (needs_input, leaky) = self.mask_sensitive_sets(&mut ops);
        if leaky {
            return None;
        }
        let mut next = json!({
            "tool": "plan",
            "args": {"ops": ops},
            "why": "these ops are not merge-safe for apply without a plan; plan them, then apply the plan_id"
        });
        // the claim the apply carried goes to plan too, or following the
        // hint on a claimed item would hit locked (FT-893)
        if let Some(id) = claim.and_then(|c| c.get("id")).and_then(Value::as_str) {
            next["args"]["claim"] = json!({"id": id, "token": "<the token claim returned>"});
        }
        if !needs_input.is_empty() {
            next["needs_input"] = json!(needs_input);
        }
        Some(next)
    }

    /// `apply`, and with `release_after: true` the release of the `claim`
    /// that guarded the plan, once the apply has gone through (FT-357): a
    /// claimed edit is plan (with claim) plus this one call. The release is
    /// its own ledger write under a key derived from the apply's, so a retry
    /// of the apply with the same key answers the release that landed
    /// (FT-1462), and finishes one that did not when it names the claim.
    pub(crate) fn apply(&self, args: &Value, who: &Ident) -> CallToolResult {
        // "is this what you said?": a form to Flynn (FT-207), in its own call
        if crate::forms::is_confirm_call(args) {
            return self.confirm_words(args, who);
        }
        if args.get("release_after") != Some(&json!(true)) {
            return self.apply_inner(args, who);
        }
        // FT-1062: a plan made with a claim carries it; the call need not
        // send it again. Read now: the apply spends the plan.
        let from_plan = who
            .actor
            .as_ref()
            .zip(
                args.get("plan_id")
                    .and_then(Value::as_str)
                    .and_then(|p| parse_prefixed(p, "pl-")),
            )
            .and_then(|(a, p)| self.tron.plan_claim(&self.principal(a), p));
        let named = args
            .pointer("/claim/id")
            .and_then(Value::as_str)
            .and_then(|c| parse_prefixed(c, "cl-"));
        let claim = match (named, from_plan) {
            (Some(n), _) => Some((
                n,
                args.pointer("/claim/token")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )),
            (None, Some((n, t))) => Some((n, Some(t))),
            // FT-1462: the plan is gone, so this may be a retry of an apply
            // that landed: it can only replay or refuse, never write
            (None, None) if self.plan_is_gone(args, who) => None,
            (None, None) => {
                return arg_refused(
                    self.def("apply"),
                    &[crate::validate::ArgError {
                        argument: "/claim".into(),
                        code: "invalid_argument",
                        message: "release_after needs claim {id, token} (the claim you hold, id like cl-3), or a plan made with one"
                            .into(),
                    }],
                );
            }
        };
        let mut r = self.apply_inner(args, who);
        if r.is_error == Some(true) {
            return r;
        }
        let Some(actor) = who.actor.clone() else {
            return r;
        };
        let key = Self::key_of(args);
        let rel_key: String = format!("{}-rl", key.chars().take(124).collect::<String>());
        let released = match claim {
            Some((n, token)) => match self.tron.release(
                &self.principal(&actor),
                n,
                token.as_deref(),
                Some("released after apply"),
                &rel_key,
            ) {
                Ok(Done::Applied(c)) => {
                    json!({"claim": format!("cl-{n}"), "receipt": format!("rc-{}", c.no)})
                }
                Ok(Done::Replay { rc, .. }) => {
                    json!({"claim": format!("cl-{n}"), "receipt": format!("rc-{rc}")})
                }
                Ok(Done::Reused { .. }) => {
                    json!({"failed": {"code": "idempotency_key_reused", "message": "the derived release key was used for another request"}})
                }
                Err(f) => json!({"failed": {"code": code_of(f.code), "message": f.message,
                "next": {"tool": "release", "args": {"claim": format!("cl-{n}"), "token": "<your claim token>", "disposition": "done", "idempotency_key": "k-<8 to 128 characters, new for each call>"}}}}),
            },
            None => self.released_before(&actor.agent, &rel_key),
        };
        let Some(sc) = r.structured_content.clone() else {
            return r;
        };
        let mut new = sc.clone();
        new["data"]["released"] = released;
        let (old_text, new_text) = (sc.to_string(), new.to_string());
        for c in &mut r.content {
            if let Some(t) = c.as_text()
                && let Some(head) = t.text.strip_suffix(old_text.as_str())
            {
                *c = rmcp::model::ContentBlock::text(format!("{head}{new_text}"));
            }
        }
        r.structured_content = Some(new);
        r
    }

    /// True for a `plan_id` call whose plan this session no longer holds
    /// (applied, expired or never made): applying it cannot write.
    fn plan_is_gone(&self, args: &Value, who: &Ident) -> bool {
        let plan = args
            .get("plan_id")
            .and_then(Value::as_str)
            .and_then(|p| parse_prefixed(p, "pl-"));
        match (who.actor.as_ref(), plan) {
            (Some(a), Some(n)) if args.get("ops").is_none() => {
                !self.tron.is_device_plan(n)
                    && self.tron.step_up_ops(&self.principal(a), n).is_none()
            }
            _ => false,
        }
    }

    /// `data.released` for a retry that no longer knows the claim: the
    /// release the first call wrote under `rel_key`, read from the ledger.
    fn released_before(&self, agent: &str, rel_key: &str) -> Value {
        let found = self.store.read(|v, _| {
            v.journal
                .values()
                .rev()
                .filter(|j| j.meta.agent == agent)
                .filter(|j| j.blob.str("op").as_deref() == Some("release"))
                .filter(|j| j.blob.str("key").as_deref() == Some(&*rel_key))
                .find_map(|j| Some((j.blob.u64("claim")?, j.no)))
        });
        match found {
            Some((n, rc)) => json!({"claim": format!("cl-{n}"), "receipt": format!("rc-{rc}")}),
            None => json!({"failed": {"code": "claim_not_found",
                "message": "the apply stands, but no release is recorded for it and the claim of its plan is no longer known; if you still hold that claim, release it",
                "next": {"tool": "release", "args": {"claim": "<the claim the plan was made with>", "token": "<your claim token>", "disposition": "done", "idempotency_key": "k-<8 to 128 characters, new for each call>"}}}}),
        }
    }

    pub(crate) fn apply_inner(&self, args: &Value, who: &Ident) -> CallToolResult {
        self.apply_core(args, who, false)
    }

    /// [`Core::apply_inner`]; `form_answered` is true only for the one update
    /// `confirm_words` makes after the client's yes: it is written as role
    /// `agent_form`, the only role RC-015 lets set the form label.
    pub(crate) fn apply_core(
        &self,
        args: &Value,
        who: &Ident,
        form_answered: bool,
    ) -> CallToolResult {
        let op = "apply";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let key = Self::key_of(args);
        let worded = args.get("ops").and_then(crate::op_words::read);
        let inline = worded.as_ref().or_else(|| args.get("ops"));
        if inline.is_some() == args.get("plan_id").is_some() {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: if inline.is_some() { "/ops" } else { "/plan_id" }.into(),
                    code: "invalid_argument",
                    message: "send plan_id (a plan from plan) or ops (merge-safe ops only, no plan), not both and not neither".into(),
                }],
            );
        }
        // a key Kora's scoring spent is not free for another request (Kora's
        // own retry of its plan is Kora's to answer)
        let pid = args["plan_id"].as_str().unwrap_or("");
        if inline.is_some() || !crate::kora_score::is_plan_id(pid) {
            let kora = crate::kora_score::audit_key(&key);
            if let Some(rc) = self.tron.key_used(&actor.agent, &kora) {
                return self.reused(op, &key, rc);
            }
            // an apply of Kora's that was cut off left no comment (FT-1880)
            let held = self.brief_cfg.kora_score_key_used.as_ref();
            if held.is_some_and(|used| used(&actor.agent, &key)) {
                return write_refused(
                    op,
                    "idempotency_key_reused",
                    format!(
                        "idempotency_key {key:?} was already used to apply Kora marks; nothing was written. Use a new key."
                    ),
                    json!({}),
                    json!({"repeat": "no"}),
                );
            }
        }
        if let Some(ops) = inline {
            let masked = self.check_placeholders(ops);
            if !masked.is_empty() {
                return arg_refused(self.def(op), &masked);
            }
            // Kora scoring ops need a plan: the plan shows the row count
            if crate::kora_score::is_batch(ops) || crate::kora_score::is_mixed(ops) {
                return self.kora_ops_misuse(op, true);
            }
            // device ops: only reads apply without a plan
            if flynnos_tron::Tron::<S>::is_device_batch(ops) {
                return self.apply_device_ops(Err(ops), &key, who, &self.principal(&actor));
            }
            // seen markers are a settings write, not an item batch
            if flynnos_tron::Tron::<S>::is_seen_batch(ops) {
                return self.apply_seen_inline(&actor, ops, &key);
            }
        }
        if inline.is_none() && crate::kora_score::is_plan_id(pid) {
            return self.apply_kora_plan(pid, &key, args["expect_rows"].as_u64(), who, &actor);
        }
        let mut by = if form_answered {
            let form = Principal::mcp_form(actor.agent.clone(), actor.session.clone())
                .with_model(self.claimed_model(&actor));
            crate::session_card::dress(self, &actor, form)
        } else {
            self.principal(&actor)
        };
        let filled = match inline {
            Some(ops) => match crate::work_order::fill(self, ops, &actor, Some(&key), &mut by) {
                Ok(f) => f,
                Err(r) => return *r,
            },
            None => None,
        };
        let inline = filled.as_ref().or(inline);
        let n = if inline.is_some() {
            Some(0)
        } else {
            parse_prefixed(pid, "pl-")
        };
        let Some(n) = n else {
            return arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: "/plan_id".into(),
                    code: "invalid_argument",
                    message: "a plan id looks like pl-12".into(),
                }],
            );
        };
        if inline.is_none() && self.tron.is_device_apply(n) {
            return self.apply_device_ops(Ok(n), &key, who, &self.principal(&actor));
        }
        // one guarded update may carry the claim the caller holds (the same
        // claim argument a plan takes); a stale one's re-plan keeps it
        let inline_claim = inline
            .filter(|ops| flynnos_tron::Tron::<S>::is_inline_update(ops))
            .and_then(|_| args.get("claim"))
            .and_then(|c| {
                parse_prefixed(c["id"].as_str().unwrap_or(""), "cl-").map(|n| Presented {
                    claim: n,
                    token: c["token"].as_str().unwrap_or("").to_owned(),
                })
            });
        // FT-1653: the ops as sent, read before the apply spends the plan
        let sent = match inline {
            Some(_) => None,
            None => self.tron.step_up_ops(&self.principal(&actor), n),
        };
        let result = match inline {
            Some(ops) => self
                .tron
                .apply_inline_claimed(&by, ops, &key, inline_claim.clone()),
            None => self.tron.apply(&by, n, &key),
        };
        let done = match result {
            Err(ApplyErr::Refused(r)) => {
                let mut problems: Vec<Value> = r.problems.iter().map(|p| p.to_json()).collect();
                // a lock says when it ends, as plan says it (FT-595)
                let now = self.store.read(|_, now| now);
                self.humanize_lock_times(&mut problems, now);
                let own = self.own_lock_next(
                    &mut problems,
                    Some(&actor),
                    inline.is_some_and(|o| flynnos_tron::Tron::<S>::is_inline_update(o)),
                );
                // an inline update planned on a stale version: the same
                // conflict answer as a stale plan
                if !r.conflicts.is_empty() {
                    let msg = format!("{} problem(s); nothing was written", problems.len());
                    return self.conflict_result(
                        op,
                        &msg,
                        &r.conflicts,
                        &problems,
                        inline,
                        inline_claim.as_ref(),
                    );
                }
                let code = code_of(
                    r.lead
                        .or_else(|| r.problems.first().map(|p| p.code))
                        .unwrap_or("invalid_argument"),
                );
                let mut extra = json!({"problems": problems});
                // an inline batch that is not merge-safe goes to plan as it is
                if let Some(ops) = inline
                    && r.problems.iter().any(|p| p.code == "not_supported")
                    && let Some(next) = self.plan_instead(ops, args.get("claim"))
                {
                    extra["legal_next"] = json!([next]);
                } else if let Some(next) = own {
                    extra["legal_next"] = next;
                } else if let Some(next) = locked_comment_next(&problems, inline) {
                    extra["legal_next"] = next;
                }
                return write_refused(
                    op,
                    code,
                    format!("{} problem(s); nothing was written", problems.len()),
                    extra,
                    json!({}),
                );
            }
            Ok(Done::Replay { rc, token }) => return self.replay(op, rc, token),
            Ok(Done::Reused { rc }) => return self.reused(op, &key, rc),
            Ok(Done::Applied(a)) => a,
            Err(ApplyErr::NotFound)
                if inline.is_none() && self.tron.plan_of_same_agent(&self.principal(&actor), n) =>
            {
                // FT-628: the plan is alive, made in another session
                return write_refused(
                    op,
                    "plan_not_found",
                    format!(
                        "{pid} was made in another session (or on another connection) of yours; a plan is applied only with the session it was planned with. It is still there; nothing was written"
                    ),
                    json!({"cause": "other_session", "legal_next": [
                        {"tool": "apply", "args": {"plan_id": pid, "session": "<the session you sent to plan>", "idempotency_key": "k-<8 to 128 characters, new for each call>"},
                            "why": "send apply again with the session you planned with"},
                        {"tool": "plan", "args": {"ops": "<the same ops>", "session": "<your session>"},
                            "why": "or plan again in this session"}
                    ]}),
                    json!({}),
                );
            }
            Err(ApplyErr::NotFound) => {
                // say it was spent, when the server still knows (FT-945)
                let spent_rc = self.tron.plan_spent_rc(&self.principal(&actor), n);
                let spent = spent_rc.map(|(c, _)| c);
                // FT-1059: an applied plan is found by its receipt; planning
                // the same ops again would write everything a second time
                if let Some(("applied", rc)) = spent_rc {
                    return self.plan_already_applied(op, pid, rc);
                }
                let message = match spent {
                    Some("applied") => format!(
                        "{pid} was already applied; a plan is single use. Nothing was written"
                    ),
                    Some(code) => format!(
                        "{pid} was spent by an apply refused with {code}; a refused plan is single use (only a locked one stays). Plan again; nothing was written"
                    ),
                    None => format!(
                        "no plan {pid} for you: it was never made, already used, or the server restarted; nothing was written"
                    ),
                };
                let extra = match spent {
                    Some(c) => json!({"cause": if c == "applied" { "applied" } else { "spent" }}),
                    None => json!({}),
                };
                return write_refused(op, "plan_not_found", message, extra, json!({}));
            }
            Err(ApplyErr::Expired) => {
                return write_refused(
                    op,
                    "plan_expired",
                    format!("{pid} expired; plan again. Nothing was written."),
                    json!({}),
                    json!({}),
                );
            }
            Err(ApplyErr::Failed {
                failure,
                ops,
                presented,
            }) => {
                return self.failure_as(op, failure, Some(&ops), presented.as_ref(), Some(&actor));
            }
        };
        {
            {
                let c = done.committed;
                let (items, created, labels) = self.store.read(|v, _| {
                    let items: Vec<Value> = c.touched.iter().map(|(i, ver)| json!({"id": id_str(self, v, *i), "version": vtok(*ver), "outcome": "applied"})).collect();
                    let created: serde_json::Map<String, Value> = c.handles.iter().filter(|(h, _)| !unnamed(h)).map(|(h, i)| (h.clone(), json!(id_str(self, v, *i)))).collect();
                    let labels: Vec<String> = c.touched.keys().map(|i| id_str(self, v, *i)).collect();
                    (items, created, labels)
                });
                let ids_created: Vec<String> = self
                    .store
                    .read(|v, _| c.created.iter().map(|(i, _)| id_str(self, v, *i)).collect());
                // comments that rode in the batch (FT-467): their ids, as a
                // comment batch answers them
                let comment_nos: Vec<u64> = self.store.read(|v, _| {
                    v.journal
                        .get(&c.no)
                        .and_then(|j| j.blob.get("comments"))
                        .as_ref()
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_u64).collect())
                        .unwrap_or_default()
                });
                let comment_ids: Vec<String> =
                    comment_nos.iter().map(|n| format!("cm-{n}")).collect();
                // each comment id with its item, in the order written (FT-1063)
                let comment_pairs: Vec<Value> = self.store.read(|v, _| {
                    comment_nos
                        .iter()
                        .filter_map(|n| {
                            let item = v
                                .comments
                                .iter()
                                .find(|(_, l)| l.iter().any(|x| x.no == *n))
                                .map(|(i, _)| id_str(self, v, *i))?;
                            Some(json!({"comment": format!("cm-{n}"), "item": item}))
                        })
                        .collect()
                });
                // the link records it added or removed (a link or attach
                // moves no item's version, FT-602): `LK-n`, the item ends,
                // and the words for the answer
                let table = self.store.schema().link_table();
                let linked = self.store.read(|v, _| {
                    let handles: Vec<(&str, String)> = c
                        .handles
                        .iter()
                        .map(|(h, i)| (h.as_str(), id_str(self, v, *i)))
                        .collect();
                    c.links
                        .iter()
                        .filter_map(|s| flynnos_items::ids::split_id(*s))
                        .filter_map(|(_, n)| v.links.get(n))
                        .map(|r| {
                            let mut l = link_written(r, c.first_seq, c.count);
                            if table.get(&r.ty).is_some_and(|t| t.symmetric) {
                                l.words = two_way_words(r, l.gone, sent.as_ref(), &handles);
                            }
                            l
                        })
                        .collect::<Vec<_>>()
                });
                // every op was a no-op (a tag already there): nothing was
                // committed (count 0), or an older bare batch (FT-597)
                let nothing = changed_nothing(
                    c.count,
                    c.touched.is_empty(),
                    linked.is_empty(),
                    ids_created.is_empty(),
                );
                // offer undo only where it can work (an undo is planned:
                // `tool` says so, FT-946): a receipt that voided or
                // re-kinded an item is refused by undo
                // nor where it only added comments, which stay (FT-1665)
                let only_comments = !comment_nos.is_empty()
                    && c.touched.is_empty()
                    && c.links.is_empty()
                    && c.created.is_empty();
                let undo_hint = (!nothing
                    && !only_comments
                    && self.store.read(|v, _| receipt_undoable(v, &c)))
                    .then(|| json!({"tool": "plan", "op": "undo", "receipt": format!("rc-{}", c.no), "within_s": flynnos_tron::UNDO_WINDOW_MS / 1000}));
                // the touched items are `items` only: no `object` repeating
                // a lone item, no constant keys (FT-640)
                let mut mws = json!({"shape": "write-result/0.2", "outcome": if nothing { "no_change" } else { "applied" }, "repeat": "same_key", "operation": "apply", "items": items,
                    "applied_count": done.ops});
                link_answer(&mut mws, labels, &linked);
                // every field path the write changed on each item, from
                // all of that item's history entries in this receipt, not
                // only the last one (FT-1017)
                let changed: Vec<Vec<String>> = self.store.read(|v, _| {
                    c.touched
                        .keys()
                        .map(|i| {
                            let mut paths: Vec<String> = v
                                .items
                                .get(i)
                                .map(|it| {
                                    it.history
                                        .iter()
                                        .filter(|h| h.meta.rc == c.no)
                                        .flat_map(|h| h.ev.changed())
                                        .collect()
                                })
                                .unwrap_or_default();
                            paths.sort();
                            paths.dedup();
                            paths
                        })
                        .collect()
                });
                if items.len() == 1 {
                    mws["changed"] = json!(changed[0]);
                } else if let Some(rows) = mws["items"].as_array_mut() {
                    // several items: each row says its own
                    for (row, ch) in rows.iter_mut().zip(&changed) {
                        if !ch.is_empty() {
                            row["changed"] = json!(ch);
                        }
                    }
                }
                // FT-1063: a close names the resolution and the status it
                // picked (the status moves with the close, not on its own)
                let closes: Vec<(String, Value, Value)> = self.store.read(|v, _| {
                    c.touched
                        .keys()
                        .filter_map(|i| {
                            let it = v.items.get(i)?;
                            let closed_here = it.history.iter().any(|h| {
                                h.meta.rc == c.no
                                    && matches!(h.ev, flynnos_items::model::Event::Closed { .. })
                            });
                            let cl = it.closed.as_ref().filter(|_| closed_here)?;
                            Some((
                                id_str(self, v, *i),
                                json!(cl.resolution),
                                it.fields.get("status").cloned().unwrap_or(Value::Null),
                            ))
                        })
                        .collect()
                });
                if let Some(rows) = mws["items"].as_array_mut() {
                    for (id, resolution, status) in &closes {
                        if let Some(row) = rows
                            .iter_mut()
                            .find(|r| r["id"].as_str() == Some(id.as_str()))
                        {
                            row["resolution"] = resolution.clone();
                            row["status"] = status.clone();
                        }
                    }
                }
                // an item that only got a file or lost one is listed too,
                // also when it is the only thing the write touched
                // (FT-1063); a write of links between items keeps
                // `changed: /links` and no items
                if let Some(rows) = mws["items"].as_array_mut() {
                    for l in &linked {
                        if let Some(on) = &l.file_on
                            && !rows.iter().any(|r| r["id"].as_str() == Some(on.as_str()))
                        {
                            rows.push(
                                json!({"id": on, "outcome": "applied", "changed": ["/links"]}),
                            );
                        }
                    }
                }
                // the touched items and their versions are `mws.items` only;
                // empty lists are left out (write-result/0.2)
                // a batch that changed nothing was never committed: no
                // ledger rows, no receipt (FT-597)
                let mut data = if c.count == 0 {
                    json!({})
                } else {
                    json!({"ledger": Self::ledger(&c), "receipt": Self::receipt(&c)})
                };
                // empty on an update: omitted rather than sent as {} and []
                // handle -> id only when the plan named handles (FT-584)
                if !created.is_empty() {
                    data["created"] = json!(created);
                }
                if !ids_created.is_empty() {
                    data["created_ids"] = json!(ids_created);
                }
                if !comment_ids.is_empty() {
                    data["comments"] = json!(comment_ids);
                    data["comment_items"] = json!(comment_pairs);
                }
                let waiting = self.waiting_assets(&ids_created);
                let mut warnings = done.warnings;
                if !waiting.is_empty() {
                    // the plan's note, said again with the id and the page
                    warnings.retain(|w| w["code"] != json!("waits_for_confirm"));
                    warnings.extend(waiting);
                }
                if !warnings.is_empty() {
                    data["warnings"] = json!(warnings);
                }
                if !c.replanned.is_empty() {
                    data["replanned"] =
                        json!(c.replanned.iter().map(|r| r.to_json()).collect::<Vec<_>>());
                }
                if let Some(h) = undo_hint {
                    data["undo"] = h;
                }
                put_links(&mut data, &linked);
                crate::work_order::answer(self, c.no, &mut data);
                crate::takeover::after_apply(self, c.no, &mut data);
                // the plan's would_assign ids were advisory: say which moved
                let moved: Vec<Value> = done
                    .would_assign
                    .iter()
                    .zip(c.created.iter())
                    .filter(|(w, (got, _))| *w != got)
                    .map(|(w, (got, _))| json!({"was": flynnos_items::ids::display(*w), "now": flynnos_items::ids::display(*got)}))
                    .collect();
                if !moved.is_empty() {
                    data["would_assign_moved"] = json!(moved);
                }
                write_done(
                    mws,
                    data,
                    &if nothing {
                        format!(
                            "No change: {} operation(s), each already true; nothing was committed, so there is no receipt and nothing to undo.\nSend the call again only with the same idempotency_key {key:?}.",
                            done.ops
                        )
                    } else {
                        format!(
                            "Applied: {} operation(s), {} item(s) written{}{}{}.\nSend the call again only with the same idempotency_key {key:?}.",
                            done.ops,
                            items.len(),
                            if ids_created.is_empty() {
                                String::new()
                            } else {
                                format!(", created {}", ids_created.join(", "))
                            },
                            if comment_ids.is_empty() {
                                String::new()
                            } else {
                                format!(", {} comment(s) added", comment_ids.len())
                            },
                            linked_words(&linked)
                        )
                    },
                    false,
                )
            }
        }
    }

    /// A lock problem's text says `until t=<ms> ms`: put the home-zone time
    /// and the seconds left in its place, so nobody has to convert epoch
    /// milliseconds.
    fn humanize_lock_times(&self, problems: &mut [Value], now: i64) {
        for p in problems {
            // a locked problem carries its holder and expiry as fields
            if let Some(ms) = p.get("expires_ms").and_then(Value::as_i64) {
                p["t_local"] = json!(self.local(ms));
                p["seconds_left"] = json!(((ms - now) / 1000).max(0));
            }
            if let Some(m) = p["message"].as_str()
                && let Some(n) = humanize_until(m, now, |ms| self.local(ms))
            {
                p["message"] = json!(n);
            }
        }
    }

    /// A lock the caller itself holds (same agent; FT-596, FT-1062):
    /// rewrite each such problem's fix to "pass your claim", and return the
    /// `legal_next` that says how, the call first. `apply_inline` is true for
    /// one guarded inline update, which takes the claim on apply itself;
    /// anything else passes it to plan. `None` when no lock is the caller's.
    fn own_lock_next(
        &self,
        problems: &mut [Value],
        caller: Option<&Actor>,
        apply_inline: bool,
    ) -> Option<Value> {
        let a = caller?;
        let mut claims: Vec<String> = Vec::new();
        for p in problems.iter_mut() {
            if p["code"] != "locked" || p["holder"].as_str() != Some(a.agent.as_str()) {
                continue;
            }
            let Some(cl) = p["claim"].as_str().map(str::to_owned) else {
                continue;
            };
            // the holder has this agent's name but another session (FT-1062):
            // every remote chat is one agent, so it may be this caller's own
            // earlier call (a claim made with no session) or another chat
            if let Some(s) = p["session"].as_str().map(str::to_owned)
                && s != a.session
            {
                p["same_agent"] = json!(true);
                p["fix"] = json!(format!(
                    "{cl} is held under your agent name but session {s}, not the one of this call: if that was you (a claim made with no session), send the same call with claim {{\"id\":\"{cl}\",\"token\":\"<the token claim returned>\"}}; if it is another chat, comment, or wait for the lease to end"
                ));
                continue;
            }
            p["fix"] = json!(format!(
                "you hold {cl} (this session): send the same call with claim {{\"id\":\"{cl}\",\"token\":\"<the token claim returned>\"}}; lost the token? send your claim call again with the same idempotency_key"
            ));
            p["yours"] = json!(true);
            if !claims.contains(&cl) {
                claims.push(cl);
            }
        }
        let cl = claims.first()?;
        let claim_arg = json!({"id": cl, "token": "<the token claim returned>"});
        let first = if apply_inline {
            json!({"tool": "apply", "args": {"ops": "<the same ops>", "claim": claim_arg, "idempotency_key": "k-<8 to 128 characters, new for each call>"},
                "why": format!("you hold {cl}: send the same update with your claim")})
        } else {
            json!({"tool": "plan", "args": {"ops": "<the same ops>", "claim": claim_arg},
                "why": format!("you hold {cl}: plan the same ops with your claim, then apply")})
        };
        Some(json!([
            first,
            {"tool": "claim", "args": {"ids": "<the ids of your claim call>", "idempotency_key": "<the key of your claim call>"},
                "why": "lost the token? your claim call sent again with its idempotency_key returns it while the lease is live and the server has not restarted"},
            {"tool": "release", "args": {"claim": cl, "token": "<the token claim returned>", "disposition": "done", "idempotency_key": "k-<8 to 128 characters, new for each call>"},
                "why": "or release the claim when you no longer need it"}
        ]))
    }

    pub(crate) fn def(&self, name: &str) -> &crate::tools::ToolDef {
        self.catalog
            .iter()
            .find(|t| t.name == name)
            .expect("known tool")
    }
}

/// FT-615: a `where` that picks too many items is counted with that same
/// `where` (it reads as a find query), not with an empty query.
fn too_many_hint(problems: &[flynnos_items::schema::Problem], ops: &Value) -> Option<Value> {
    let p = problems.iter().find(|p| p.code == "too_many")?;
    // FT-1503: too many records, not too many matches: plan it in parts
    if p.extra.as_ref().is_some_and(|x| x["unit"] == "records") {
        return Some(json!({"tool": "plan", "why": p.fix}));
    }
    let at = p.path.strip_prefix("/ops/")?;
    let n: usize = at.split('/').next()?.parse().ok()?;
    let w = ops.get(n)?.get("where")?.as_object()?;
    let mut q = serde_json::Map::new();
    for k in ["kinds", "state", "filter", "text"] {
        if let Some(v) = w.get(k) {
            q.insert(k.to_owned(), v.clone());
        }
    }
    q.insert("count_only".to_owned(), json!(true));
    Some(json!({
        "tool": "find",
        "args": {"queries": [Value::Object(q)]},
        "why": "count what this where picks, then narrow it (add a filter) or split it into several plans of at most 200"
    }))
}

/// The receipt block (FT-204) without a `checkpoint` that is null: no
/// checkpoint index exists yet, so the key says nothing (FT-640).
fn lean_receipt(mut r: Value) -> Value {
    if r.get("checkpoint").is_some_and(Value::is_null)
        && let Some(o) = r.as_object_mut()
    {
        o.remove("checkpoint");
    }
    r
}

/// A batch refused as locked loses its comments with the rest, though a
/// comment is never locked (FT-1074): each one is offered as its own call.
fn locked_comment_next(problems: &[Value], ops: Option<&Value>) -> Option<Value> {
    if !problems.iter().any(|p| p["code"] == "locked") {
        return None;
    }
    let key = "k-<8 to 128 characters, new for each call>";
    let rows: Vec<Value> = ops?
        .as_array()?
        .iter()
        .filter(|o| o["op"] == "comment")
        .filter_map(|o| {
            let mut args = json!({"id": o["id"].as_str()?, "body": o["body"].as_str()?, "idempotency_key": key});
            if let Some(r) = o.get("reverses") {
                args["reverses"] = r.clone();
            }
            Some(json!({"tool": "comment",
                "why": "comments are never locked: the refusal took yours with the rest; send it on its own",
                "args": args}))
        })
        .collect();
    (!rows.is_empty()).then(|| json!(rows))
}

/// What a masked re-plan carries where a Sensitive value was.
const SENSITIVE_PLACEHOLDER: &str = "<sensitive>";

/// Strings that stand for a hidden value and must never be written to a
/// Sensitive field (the read mask is a legal value elsewhere).
/// The existing items a plan reads or writes (the gate's targets).
/// Long text in a plan preview row's `changes` shows as a compact diff
/// (FT-342). Display only: the digest and the effects are made before this.
const LONG_TEXT: usize = 120;
const CONTEXT: usize = 40;

fn compact_preview(rows: &mut [Value]) {
    for row in rows {
        if let Some(Value::Array(ch)) = row.get_mut("changes") {
            for c in ch {
                if let Some(n) = compact_change(c) {
                    *c = n;
                }
            }
        }
    }
}

/// A plan with more rows than this shows only the rows that change or warn
/// (FT-441); `counts` still has every op. Smaller plans show every row.
const COMPACT_ROWS: usize = 12;

/// The compact preview of a bulk plan: drops the `no_change` rows that carry
/// no warning, and the per-item map of a bulk row (its `count` stays; the
/// item rows follow it). Returns the rows kept and how many were dropped.
/// `preview:"full"` skips this.
fn slim_preview(rows: Vec<Value>, warnings: &[Value]) -> (Vec<Value>, usize) {
    if rows.len() <= COMPACT_ROWS {
        return (rows, 0);
    }
    let warned = |at: &str| warnings.iter().any(|w| warns_at(w, at));
    let mut dropped = 0;
    let mut kept = Vec::with_capacity(rows.len());
    for mut row in rows {
        let idle = row["no_change"] == json!(true);
        if idle && !warned(row["at"].as_str().unwrap_or("")) {
            dropped += 1;
            continue;
        }
        if row["op"] == json!("bulk")
            && let Some(o) = row.as_object_mut()
        {
            o.remove("targets");
        }
        kept.push(row);
    }
    (collapse_bulk(kept, &warned), dropped)
}

/// Keys of a preview row that are text, or bookkeeping of the full preview.
const BRIEF_DROPS: [&str; 12] = [
    "i",
    "at",
    "advisory",
    "would_assign",
    "chars",
    "from_version",
    "note",
    "extra_note",
    "answer",
    "inverse",
    "targets",
    "expires_in_s",
];

/// `preview:"brief"` (FT-1655): each row without its text. It may leave out
/// bodies, notes and values, never what changes or which item, so a key not
/// named here stays. The codes of a row's warnings go on the row; `warnings`
/// and `counts` stay whole.
fn brief_preview(rows: Vec<Value>, warnings: &[Value]) -> Vec<Value> {
    rows.into_iter()
        .map(|row| {
            let at = row["at"].as_str().unwrap_or("").to_owned();
            let Value::Object(mut out) = row else {
                return row;
            };
            // a create has no id yet, only a note that says so
            if out.get("op") == Some(&json!("create")) {
                out.remove("id");
            }
            if let Some(fields) = out.remove("fields")
                && let Some(s) = fields.get("subject").or_else(|| fields.get("title"))
            {
                out.insert("subject".into(), s.clone());
            }
            if let Some(Value::Array(changes)) = out.remove("changes") {
                let names: Vec<Value> = changes.iter().map(|c| c["field"].clone()).collect();
                out.insert("changed".into(), json!(names));
            }
            if let Some(Value::Object(moved)) = out.get("moved_to_extra") {
                let names: Vec<String> = moved.keys().cloned().collect();
                out.insert("moved_to_extra".into(), json!(names));
            }
            for k in BRIEF_DROPS {
                out.remove(k);
            }
            // a move keeps `to_parent: null`: that is the top level
            for k in ["parent", "handle", "status"] {
                if out.get(k).is_some_and(Value::is_null) {
                    out.remove(k);
                }
            }
            out.retain(|_, v| {
                !(v.as_array().is_some_and(Vec::is_empty)
                    || v.as_object().is_some_and(serde_json::Map::is_empty))
            });
            // the ids and statuses stay; the sentence that repeats them goes
            for k in ["waiting", "knock_ons", "still_waiting", "kept"] {
                if let Some(Value::Array(list)) = out.get_mut(k) {
                    for entry in list.iter_mut().filter_map(Value::as_object_mut) {
                        entry.remove("text");
                    }
                }
            }
            let codes: Vec<&Value> = warnings
                .iter()
                .filter(|w| warns_at(w, &at))
                .map(|w| &w["code"])
                .collect();
            if !codes.is_empty() {
                out.insert("warnings".into(), json!(codes));
            }
            Value::Object(out)
        })
        .collect()
}

/// Is warning `w` about the preview row at `at`, or something inside it?
fn warns_at(w: &Value, at: &str) -> bool {
    !at.is_empty()
        && w["path"]
            .as_str()
            .and_then(|p| p.strip_prefix(at))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The first item id (`FT-12`, `CP-3`) in a text.
fn first_id(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let mut k = 0;
    while k < b.len() {
        let start = k;
        while k < b.len() && b[k].is_ascii_uppercase() {
            k += 1;
        }
        let letters = k - start;
        if (1..=4).contains(&letters)
            && (start == 0 || !b[start - 1].is_ascii_alphanumeric())
            && k + 1 < b.len()
            && b[k] == b'-'
            && b[k + 1].is_ascii_digit()
        {
            let mut e = k + 1;
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            if e == b.len() || !b[e].is_ascii_alphanumeric() {
                return Some(&s[start..e]);
            }
            k = e;
            continue;
        }
        k = start + 1;
    }
    None
}

/// FT-549: one problem a bulk op hits on every item (the same code, words
/// and fix but for the item's id) is reported once, with the other ids
/// under `same_for`, not once per item.
fn group_problems(problems: Vec<Value>) -> Vec<Value> {
    if problems.len() < 3 {
        return problems;
    }
    let key = |p: &Value| -> Option<(String, String)> {
        let path = p["path"].as_str()?;
        // only the rows a bulk op made (targets or where) are grouped
        let (op, _) = path
            .split_once("/where/")
            .or_else(|| path.split_once("/targets/"))?;
        let msg = p["message"].as_str()?;
        let id = first_id(msg)?;
        let mut q = p.clone();
        let o = q.as_object_mut()?;
        o.remove("path");
        o.insert("message".into(), json!(msg.replace(id, "\u{0}")));
        if let Some(f) = p["fix"].as_str() {
            o.insert("fix".into(), json!(f.replace(id, "\u{0}")));
        }
        Some((op.to_owned(), q.to_string()))
    };
    let mut out: Vec<Value> = Vec::with_capacity(problems.len());
    let mut groups: Vec<(String, String, usize)> = Vec::new();
    for p in problems {
        if let Some((op, k)) = key(&p)
            && let Some(g) = groups.iter().find(|g| g.0 == op && g.1 == k)
        {
            let id = first_id(p["message"].as_str().unwrap_or(""))
                .unwrap_or("")
                .to_owned();
            let first = &mut out[g.2];
            match first.get_mut("same_for").and_then(Value::as_array_mut) {
                Some(a) => a.push(json!(id)),
                None => first["same_for"] = json!([id]),
            }
            continue;
        }
        if let Some((op, k)) = key(&p) {
            groups.push((op, k, out.len()));
        }
        out.push(p);
    }
    for p in &mut out {
        if let Some(n) = p.get("same_for").and_then(Value::as_array).map(Vec::len) {
            p["count"] = json!(n + 1);
        }
    }
    out
}

/// FT-614: the rows a bulk op made that differ only by item (`id`, `at`,
/// `i`) are one row on the bulk header (`each`) and the list of their ids
/// (`ids`); a row that warns or differs stays as it is.
fn collapse_bulk(rows: Vec<Value>, warned: &dyn Fn(&str) -> bool) -> Vec<Value> {
    let headers: Vec<String> = rows
        .iter()
        .filter(|r| r["op"] == json!("bulk"))
        .filter_map(|r| r["at"].as_str().map(str::to_owned))
        .collect();
    let mut rows = rows;
    for at in headers {
        let pre = [format!("{at}/where/"), format!("{at}/targets/")];
        let of_bulk = |r: &Value| {
            r["at"]
                .as_str()
                .is_some_and(|a| pre.iter().any(|p| a.starts_with(p.as_str())))
        };
        let bare = |r: &Value| {
            let mut b = r.clone();
            if let Some(o) = b.as_object_mut() {
                for k in ["id", "at", "i"] {
                    o.remove(k);
                }
            }
            b
        };
        // the most common shape among the bulk's rows that do not warn
        let mut shapes: Vec<(Value, usize)> = Vec::new();
        for r in rows.iter().filter(|r| of_bulk(r)) {
            if warned(r["at"].as_str().unwrap_or("")) {
                continue;
            }
            let b = bare(r);
            match shapes.iter_mut().find(|(s, _)| *s == b) {
                Some(s) => s.1 += 1,
                None => shapes.push((b, 1)),
            }
        }
        let Some((each, n)) = shapes.into_iter().max_by_key(|s| s.1) else {
            continue;
        };
        if n < 2 {
            continue;
        }
        let mut ids = Vec::with_capacity(n);
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            if of_bulk(&r) && !warned(r["at"].as_str().unwrap_or("")) && bare(&r) == each {
                ids.push(r["id"].clone());
            } else {
                out.push(r);
            }
        }
        rows = out;
        if let Some(h) = rows
            .iter_mut()
            .find(|r| r["op"] == json!("bulk") && r["at"] == json!(at))
            && let Some(o) = h.as_object_mut()
        {
            o.insert("each".into(), each);
            o.insert("ids".into(), Value::Array(ids));
        }
    }
    rows
}

/// One `{field, from, to}` change as `{field, from_len, to_len, ...}` when
/// either side is a string over `LONG_TEXT` chars and the other a string or
/// null; `None` leaves the change as it is. Positions count chars.
fn compact_change(c: &Value) -> Option<Value> {
    let side = |k: &str| match c.get(k) {
        Some(Value::String(s)) => Some(s.chars().collect::<Vec<char>>()),
        Some(Value::Null) | None => Some(Vec::new()),
        _ => None,
    };
    let (from, to) = (side("from")?, side("to")?);
    if from.len() <= LONG_TEXT && to.len() <= LONG_TEXT {
        return None;
    }
    let txt = |v: &[char]| v.iter().collect::<String>();
    let pre = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let max_suf = from.len().min(to.len()) - pre;
    let suf = from
        .iter()
        .rev()
        .zip(to.iter().rev())
        .take(max_suf)
        .take_while(|(a, b)| a == b)
        .count();
    let (fe, te) = (from.len() - suf, to.len() - suf);
    let mut o = json!({"field": c["field"], "from_len": from.len(), "to_len": to.len()});
    if pre == fe && pre == from.len() {
        o["appended"] = json!(txt(&to[pre..te]));
    } else if pre == fe {
        o["at"] = json!(pre);
        o["insert"] = json!(txt(&to[pre..te]));
    } else {
        let (a, bf, bt) = (
            pre.saturating_sub(CONTEXT),
            (fe + CONTEXT).min(from.len()),
            (te + CONTEXT).min(to.len()),
        );
        o["at"] = json!(pre);
        o["before"] = json!(txt(&from[a..bf]));
        o["after"] = json!(txt(&to[a..bt]));
    }
    Some(o)
}

/// A link record one write added or removed.
struct LinkWritten {
    /// `LK-n`
    label: String,
    /// the item ends, as ids (`FT-7`); a blob or outside end is left out
    ends: Vec<String>,
    /// "linked FT-1 -> FT-2 (LK-3)" or "unlinked ..."
    words: String,
    /// removed by this batch (FT-1063)
    gone: bool,
    /// the item that got (or lost) a file, when this is an attachment link
    /// (FT-1063)
    file_on: Option<String>,
    /// made from an item's text, not asked for (FT-2023)
    text: bool,
}

/// How many ids of the links made from text an answer names.
const TEXT_LINK_IDS: usize = 5;

/// `data.links_added` lists the link records the batch added (`data.links`
/// says the same for one more release); `links_removed` the ones it took
/// away, each in one list only (FT-1063).
fn put_links(data: &mut Value, linked: &[LinkWritten]) {
    if linked.is_empty() {
        return;
    }
    let of = |gone: bool, text: bool| {
        linked
            .iter()
            .filter(|l| l.gone == gone && l.text == text)
            .map(|l| l.label.as_str())
            .collect::<Vec<_>>()
    };
    let added = of(false, false);
    if !added.is_empty() {
        // `links_added` is the name; `links` stays for one release (FT-1063)
        data["links_added"] = json!(added);
        data["links"] = json!(added);
    }
    let gone = of(true, false);
    if !gone.is_empty() {
        data["links_removed"] = json!(gone);
    }
    // links made from text: how many and the first few, apart from those
    // somebody asked for (FT-2023)
    for (key, ids_key, ids) in [
        ("added", "added_ids", of(false, true)),
        ("removed", "removed_ids", of(true, true)),
    ] {
        if !ids.is_empty() {
            data["text_links"][key] = json!(ids.len());
            data["text_links"][ids_key] = json!(ids[..ids.len().min(TEXT_LINK_IDS)]);
        }
    }
}

/// The links of a write in the answer's words: each one somebody asked for,
/// and those made from text as a count.
fn linked_words(linked: &[LinkWritten]) -> String {
    let mut out: String = linked
        .iter()
        .filter(|l| !l.text)
        .map(|l| format!(", {}", l.words))
        .collect();
    for (gone, what) in [(false, "added"), (true, "removed")] {
        let n = linked.iter().filter(|l| l.text && l.gone == gone).count();
        if n > 0 {
            out.push_str(&format!(", {n} text link(s) {what}"));
        }
    }
    out
}

/// Records in a batch that wrote nothing but itself: its journal record and
/// its seal (`Store::commit` counts `drafts + 2`).
const BARE_BATCH: u32 = 2;

/// True only when a batch provably changed nothing (FT-597): no record past
/// its journal record and seal, so a plugin op, a comment or any other write
/// that adds a record can never read as `no_change`.
fn changed_nothing(count: u32, no_items: bool, no_links: bool, no_created: bool) -> bool {
    count <= BARE_BATCH && no_items && no_links && no_created
}

/// The answer's read and link fields: a read of the items and the links'
/// item ends (never a read of no ids), and for a write that moved no item
/// but links, `changed: /links` and the link as the object (FT-602).
fn link_answer(mws: &mut Value, mut read_ids: Vec<String>, linked: &[LinkWritten]) {
    let items_empty = mws["items"].as_array().is_none_or(Vec::is_empty);
    for l in linked {
        // of a text link, only the item whose text it is: not all it names
        let ends = if l.text { 1 } else { l.ends.len() };
        for e in l.ends.iter().take(ends) {
            if !read_ids.contains(e) {
                read_ids.push(e.clone());
            }
        }
    }
    if !read_ids.is_empty() {
        mws["read_with"] = json!({"tool": "get", "arguments": {"ids": read_ids, "view": "work"}});
    }
    if items_empty && !linked.is_empty() {
        mws["changed"] = json!(["/links"]);
        if let [one] = linked {
            mws["object"] = json!({"type": "link", "id": one.label});
        }
    }
}

/// One link record as a batch that starts at `first` and holds `count`
/// records wrote it: added, or removed when its removal is in the batch.
fn link_written(r: &flynnos_links::LinkRecord, first: u64, count: u32) -> LinkWritten {
    let label = format!("LK-{}", r.no);
    let inside = |seq: u64| seq >= first && seq < first + u64::from(count);
    let gone = r.removed.as_ref().is_some_and(|x| inside(x.seq));
    let ends = [&r.from, &r.to]
        .into_iter()
        .filter(|e| matches!(e, flynnos_links::Ref::Item { .. }))
        .map(ToString::to_string)
        .collect();
    let words = link_words(r, gone, &r.from.to_string(), "->", &r.to.to_string());
    let file_on = (r.ty == flynnos_items::model::ATTACHMENT
        && matches!(r.from, flynnos_links::Ref::Item { .. }))
    .then(|| r.from.to_string());
    LinkWritten {
        label,
        ends,
        words,
        gone,
        file_on,
        text: r.from_text(),
    }
}

/// "linked FT-1 -> FT-2 (LK-3) as blocks".
fn link_words(
    r: &flynnos_links::LinkRecord,
    gone: bool,
    from: &str,
    arrow: &str,
    to: &str,
) -> String {
    let verb = if gone { "unlinked" } else { "linked" };
    format!("{verb} {from} {arrow} {to} (LK-{}) as {}", r.no, r.ty)
}

/// FT-1653: a two-way link is stored lower id first, so its record does not
/// say which end the writer named first. Echo the order of the sent link or
/// unlink op; when no such op names both ends (a link made by a `for_each`
/// or in a create's `links`, an unlink by `LK-n`), claim no direction.
fn two_way_words(
    r: &flynnos_links::LinkRecord,
    gone: bool,
    sent: Option<&Value>,
    handles: &[(&str, String)],
) -> String {
    let (low, high) = (r.from.to_string(), r.to.to_string());
    let id = |v: &Value| -> Option<String> {
        let s = v.as_str()?;
        Some(match handles.iter().find(|(h, _)| *h == s) {
            Some((_, id)) => id.clone(),
            None => s.trim().to_ascii_uppercase(),
        })
    };
    let ops = sent.and_then(Value::as_array).into_iter().flatten();
    for op in ops {
        if op["type"].as_str() != Some(r.ty.as_str()) {
            continue;
        }
        let from = op.get("from").or_else(|| op.get("id")).and_then(id);
        let to = op.get("to").and_then(id);
        match (from, to) {
            (Some(f), Some(t)) if f == low && t == high => {
                return link_words(r, gone, &low, "->", &high);
            }
            (Some(f), Some(t)) if f == high && t == low => {
                return link_words(r, gone, &high, "->", &low);
            }
            _ => {}
        }
    }
    link_words(r, gone, &low, "<->", &high)
}

/// The link records a batch added or removed, in ledger order: a replay
/// has no `Committed`, so they are found by the batch's seq range.
fn links_in(v: &flynnos_items::model::View, first: u64, count: u32) -> Vec<LinkWritten> {
    let end = first + u64::from(count);
    let mut hit: Vec<(u64, &flynnos_links::LinkRecord)> = v
        .links
        .records()
        .filter_map(|r| {
            let seqs = std::iter::once(r.seq).chain(r.removed.as_ref().map(|x| x.seq));
            seqs.filter(|s| *s >= first && *s < end)
                .min()
                .map(|s| (s, r))
        })
        .collect();
    hit.sort_by_key(|(s, _)| *s);
    hit.into_iter()
        .map(|(_, r)| link_written(r, first, count))
        .collect()
}

fn plan_targets(p: &flynnos_items::plan::Planned, commented: &[u64]) -> Vec<u64> {
    use flynnos_items::plan::{Effect, Tgt};
    let mut ids: Vec<u64> = p.reads.keys().copied().collect();
    let mut tgt = |t: &Tgt| {
        if let Tgt::Item(i) = t {
            ids.push(*i);
        }
    };
    let mut direct = Vec::new();
    for e in &p.effects {
        match e {
            Effect::Create { parent, links, .. } => {
                parent.iter().for_each(&mut tgt);
                links.iter().for_each(|(_, t)| tgt(t));
            }
            Effect::Link { from, to, .. } => {
                tgt(from);
                tgt(to);
            }
            Effect::Move { id, to } => {
                direct.push(*id);
                to.iter().for_each(&mut tgt);
            }
            Effect::Unlink { id, to, .. } => direct.extend([*id, *to]),
            // an item this plan makes: nothing existing to lock
            Effect::CloseNew { .. } => {}
            Effect::Patch { id, .. }
            | Effect::Close { id, .. }
            | Effect::Reopen { id }
            | Effect::KindChange { id, .. }
            | Effect::Tag { id, .. }
            | Effect::Void { id }
            | Effect::Unvoid { id } => direct.push(*id),
        }
    }
    ids.extend(direct);
    ids.extend_from_slice(commented);
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn is_placeholder(v: &Value) -> bool {
    matches!(v.as_str(), Some(x) if x == SENSITIVE_PLACEHOLDER || x == flynnos_items::schema::MASK)
}

/// Does anything inside `v` (strings, array items, object keys and values)
/// pull in a for_each value ({value}, {value.key} or {prev})?
fn uses_substitution(v: &Value) -> bool {
    let hit = |x: &str| x.contains("{value}") || x.contains("{value.") || x.contains("{prev}");
    match v {
        Value::String(x) => hit(x),
        Value::Array(a) => a.iter().any(uses_substitution),
        Value::Object(m) => m.iter().any(|(k, x)| hit(k) || uses_substitution(x)),
        _ => false,
    }
}

/// Is `v`, or anything nested in it, a placeholder or the read mask?
fn holds_placeholder(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(holds_placeholder),
        Value::Object(m) => m.values().any(holds_placeholder),
        _ => is_placeholder(v),
    }
}

/// A JSON pointer with `~` and `/` in each segment escaped (RFC 6901).
fn pointer(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1")))
        .collect()
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Refusals for any `set`/`fields` value (or for_each value) in `ops`
    /// that is the `<sensitive>` placeholder or the read mask: a re-plan of
    /// a masked read must not be applied as it is, it would write the
    /// placeholder. One check for every front end (MCP and the Portal).
    pub fn check_placeholders(&self, ops: &Value) -> Vec<crate::validate::ArgError> {
        placeholder_at(ops, &|k| self.is_sensitive_name(k))
            .into_iter()
            .map(|argument| crate::validate::ArgError {
                argument,
                code: "invalid_argument",
                message: "supply the real value; this is a placeholder or a read mask, not a value"
                    .into(),
            })
            .collect()
    }

    /// Everything a front end checks on a batch of ops before TRON sees it
    /// because only the server can: masked placeholders first, then the
    /// `SKILL.md` and hidden-character check of every proposed procedure
    /// file. The MCP `plan` and the Portal command route both call this, so
    /// the two doors cannot drift apart.
    pub fn check_write_ops(&self, ops: &Value, who: &Ident) -> Vec<crate::validate::ArgError> {
        let masked = self.check_placeholders(ops);
        if !masked.is_empty() {
            return masked;
        }
        self.check_proposals(ops, who)
    }
}

/// JSON pointers to every `set`/`fields` value (also in a for_each template)
/// and every for_each `values` entry that is a placeholder or the read mask.
fn placeholder_at(ops: &Value, sensitive: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut at = Vec::new();
    for (i, o) in ops.as_array().into_iter().flatten().enumerate() {
        let i = i.to_string();
        for (base, op) in [
            (vec!["ops".to_owned(), i.clone()], Some(o)),
            (
                vec!["ops".to_owned(), i.clone(), "template".to_owned()],
                o.get("template"),
            ),
        ] {
            for key in ["set", "fields"] {
                for (k, v) in op
                    .and_then(|x| x.get(key))
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                {
                    // "<sensitive>" is refused in any field; the read mask only in a Sensitive
                    // one (and anywhere nested inside its compound value)
                    let bad = if sensitive(k) {
                        holds_placeholder(v)
                    } else {
                        v.as_str() == Some(SENSITIVE_PLACEHOLDER)
                    };
                    if bad {
                        let mut parts = base.clone();
                        parts.extend([key.to_owned(), k.clone()]);
                        at.push(pointer(&parts));
                    }
                }
            }
        }
        for (n, v) in o
            .get("values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            // an object value is refused for a placeholder in any member
            if holds_placeholder(v) {
                at.push(pointer(&[
                    "ops".into(),
                    i.clone(),
                    "values".into(),
                    n.to_string(),
                ]));
            }
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::pointer;

    #[test]
    fn pointer_segments_are_escaped() {
        let p = pointer(&["ops".into(), "0".into(), "set".into(), "a/b~c".into()]);
        assert_eq!(p, "/ops/0/set/a~1b~0c");
    }
}

#[cfg(test)]
mod scope_gate {
    //! The second layer: every write handler refuses a caller whose scopes
    //! lack flynnos:write even when called past the dispatch check.
    use crate::core::{Config, Core, Ident};
    use disc_store_file::MemStore;
    use flynnos_auth::ScopeSet;
    use flynnos_items::TestSchema;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_tron::{Plugins, Tron, TronConfig};
    use serde_json::{Value, json};
    use std::sync::Arc;

    #[test]
    fn every_write_handler_checks_the_scopes() {
        let tron = Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        );
        let ro = Ident {
            actor: Some(Actor {
                agent: "remote-claude".into(),
                session: "g1.s1".into(),
            }),
            door: flynnos_sextant::Door::Local,
            scopes: Some(ScopeSet::read_only()),
        };
        let none = Ident {
            door: flynnos_sextant::Door::Local,
            scopes: Some(ScopeSet::new()),
            ..ro.clone()
        };
        let args = json!({"plan_id": "pl-1", "idempotency_key": "key-gate-0001", "ids": ["FT-1"], "id": "FT-1", "text": "x"});
        let code = |r: rmcp::model::CallToolResult| -> Value {
            r.structured_content.unwrap()["error"]["code"].clone()
        };
        let inline =
            json!({"ops": [{"op":"mark_seen","ids":["FT-1"]}], "idempotency_key": "key-gate-0002"});
        let claims =
            json!({"claims": [{"id":"FT-1","claim_key":"c"}], "idempotency_key": "key-gate-0003"});
        let comments =
            json!({"comments": [{"id":"FT-1","text":"x"}], "idempotency_key": "key-gate-0004"});
        for (name, r) in [
            ("apply", core.apply(&args, &ro)),
            ("apply inline mark_seen", core.apply(&inline, &ro)),
            ("claim", core.claim(&args, &ro)),
            ("release", core.release(&args, &ro)),
            ("release batch", core.release(&claims, &ro)),
            ("comment", core.comment(&args, &ro)),
            ("comment batch", core.comment(&comments, &ro)),
        ] {
            assert_eq!(code(r), "read_only", "{name}");
        }
        assert_eq!(code(core.plan(&json!({"ops": []}), &none)), "not_permitted");
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    fn ch(from: Value, to: Value) -> Value {
        json!({"field": "body", "from": from, "to": to})
    }

    #[test]
    fn pure_append_gives_tail_and_lengths() {
        let old = "a".repeat(900);
        let new = format!("{old}\nnote one\nnote two");
        let o = compact_change(&ch(json!(old), json!(new))).unwrap();
        assert_eq!(o["from_len"], 900);
        assert_eq!(o["to_len"], 900 + 18);
        assert_eq!(o["appended"], "\nnote one\nnote two");
        assert!(o.get("from").is_none() && o.get("to").is_none());
    }

    #[test]
    fn middle_edit_gives_span_with_context() {
        let old = format!("{}X{}", "a".repeat(300), "b".repeat(300));
        let new = format!("{}YYY{}", "a".repeat(300), "b".repeat(300));
        let o = compact_change(&ch(json!(old), json!(new))).unwrap();
        assert_eq!(
            (o["from_len"].as_u64(), o["to_len"].as_u64()),
            (Some(601), Some(603))
        );
        assert_eq!(o["at"], 300);
        assert_eq!(
            o["before"],
            format!("{}X{}", "a".repeat(40), "b".repeat(40))
        );
        assert_eq!(
            o["after"],
            format!("{}YYY{}", "a".repeat(40), "b".repeat(40))
        );
    }

    #[test]
    fn pure_insert_in_the_middle() {
        let old = format!("{}{}", "a".repeat(200), "b".repeat(200));
        let new = format!("{}NEW{}", "a".repeat(200), "b".repeat(200));
        let o = compact_change(&ch(json!(old), json!(new))).unwrap();
        assert_eq!(
            (o["at"].as_u64(), o["insert"].as_str()),
            (Some(200), Some("NEW"))
        );
    }

    #[test]
    fn short_fields_and_non_text_are_unchanged() {
        assert!(compact_change(&ch(json!("old"), json!("new"))).is_none());
        assert!(compact_change(&ch(json!(["a"]), json!(["a", "b"]))).is_none());
        assert!(compact_change(&ch(json!(5), json!(6))).is_none());
    }

    #[test]
    fn bulk_preview_keeps_only_rows_that_change_or_warn() {
        let mut rows: Vec<Value> = (0..20)
            .map(|i| json!({"i": i, "op": "update", "at": format!("/ops/0/targets/FT-{i}"), "no_change": true}))
            .collect();
        rows.push(
            json!({"i": 20, "op": "update", "at": "/ops/1", "changes": [{"field": "status"}]}),
        );
        rows.insert(
            0,
            json!({"op": "bulk", "at": "/ops/0", "count": 20, "targets": {"FT-1": "v:1"}}),
        );
        let warns =
            vec![json!({"path": "/ops/0/targets/FT-3/fields/x", "code": "w", "message": "m"})];
        let (kept, dropped) = slim_preview(rows.clone(), &warns);
        assert_eq!(dropped, 19);
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept[0].get("targets").is_none() && kept[0]["count"] == 20);
        assert!(kept.iter().any(|r| r["at"] == "/ops/0/targets/FT-3"));
        assert!(kept.iter().any(|r| r["changes"].is_array()));
        // a small plan is shown whole
        let (small, d) = slim_preview(rows[..5].to_vec(), &[]);
        assert_eq!((small.len(), d), (5, 0));
    }

    #[test]
    fn bulk_rows_that_differ_only_by_item_are_one_row() {
        let mut rows: Vec<Value> = (0..30)
            .map(|i| json!({"i": i, "op": "tag", "at": format!("/ops/0/where/{i}"), "id": format!("FT-{i}"), "add": ["x"], "remove": []}))
            .collect();
        rows[7]["add"] = json!(["x", "y"]);
        rows.insert(
            0,
            json!({"op": "bulk", "at": "/ops/0", "via": "where", "count": 30, "targets": {"FT-1": ""}}),
        );
        let warns = vec![json!({"path": "/ops/0/where/3", "code": "w", "message": "m"})];
        let (kept, dropped) = slim_preview(rows, &warns);
        assert_eq!(dropped, 0);
        // the header, the row that differs and the row that warns
        assert_eq!(kept.len(), 3, "{kept:?}");
        let h = &kept[0];
        assert_eq!(h["each"], json!({"op": "tag", "add": ["x"], "remove": []}));
        assert_eq!(h["ids"].as_array().unwrap().len(), 28);
        assert!(h.get("targets").is_none());
        assert!(kept.iter().any(|r| r["at"] == "/ops/0/where/7"));
        assert!(kept.iter().any(|r| r["at"] == "/ops/0/where/3"));
    }

    #[test]
    fn one_problem_on_every_bulk_item_is_reported_once() {
        let mut ps: Vec<Value> = (1..=40)
            .map(|i| json!({"path": format!("/ops/0/where/{i}"), "code": "illegal_state", "message": format!("CP-{i} is append-only and cannot be voided"), "fix": "leave it"}))
            .collect();
        ps.push(json!({"path": "/ops/1", "code": "invalid_argument", "message": "other"}));
        let g = group_problems(ps);
        assert_eq!(g.len(), 2, "{g:?}");
        assert_eq!(g[0]["count"], 40);
        assert_eq!(g[0]["same_for"].as_array().unwrap().len(), 39);
        assert_eq!(g[0]["same_for"][0], "CP-2");
        assert_eq!(first_id("x FT-12, y"), Some("FT-12"));
        assert_eq!(first_id("no ids, v:3 or ABCDE-1"), None);
    }

    #[test]
    fn rows_compact_in_place() {
        let old = "z".repeat(500);
        let mut rows =
            vec![json!({"op": "update", "changes": [ch(json!(old), json!(format!("{old}!")))]})];
        compact_preview(&mut rows);
        assert_eq!(rows[0]["changes"][0]["appended"], "!");
    }
}

/// Can `undo` take back this write? It covers create, update, move, close,
/// reopen, void, tag, untag, link and unlink; a write that re-kinded an
/// item, or changed a claim, is refused by it, so no hint is offered.
fn receipt_undoable(v: &flynnos_items::model::View, c: &flynnos_items::store::Committed) -> bool {
    use flynnos_items::model::Event;
    // FT-1063: undo voids what a receipt created and moves back what it
    // moved, so those offer it too; void, a kind change and claims do not
    c.touched.keys().all(|id| {
        v.items.get(id).is_none_or(|it| {
            it.history.iter().filter(|h| h.meta.rc == c.no).all(|h| {
                matches!(
                    h.ev,
                    Event::Patched { .. }
                        | Event::Closed { .. }
                        | Event::Reopened { .. }
                        | Event::Tagged { .. }
                        | Event::LinkAdded { .. }
                        | Event::LinkRemoved { .. }
                        | Event::Created { .. }
                        | Event::Moved { .. }
                        | Event::Voided {}
                )
            })
        })
    })
}

/// `... until t=1234 ms (cl-3)` as `... until <local time> (56 s left) (cl-3)`;
/// `None` when the text has no such time.
pub(crate) fn humanize_until(msg: &str, now: i64, local: impl Fn(i64) -> String) -> Option<String> {
    let at = msg.find("until t=")?;
    let digits_from = at + "until t=".len();
    let digits: String = msg[digits_from..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let ms: i64 = digits.parse().ok()?;
    let after = &msg[digits_from + digits.len()..];
    let after = after.strip_prefix(" ms").unwrap_or(after);
    Some(format!(
        "{}until {} ({} s left){}",
        &msg[..at],
        local(ms),
        ((ms - now) / 1000).max(0),
        after
    ))
}

#[cfg(test)]
mod cap_tests {
    use super::over_cap;

    /// FT-1130: 0 is off, and the cap itself still passes.
    #[test]
    fn the_open_pr_cap_is_off_at_zero_and_refuses_only_past_n() {
        assert!(!over_cap(0, 500));
        assert!(!over_cap(3, 3));
        assert!(over_cap(3, 4));
    }
}
