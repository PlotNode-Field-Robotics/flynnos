//! The seen marker on the MCP surface (tickets spec §11.4, #114): `get` and
//! `find` with `"seen":true` add the caller's marker to every item or row,
//! moved by the tickets view through `Tron::mark_seen` (no MCP tool yet:
//! the core profile has no room under its tools/list budget; it joins the
//! deferred tools with `record`, `upload` and `show`). The marker itself lives in TRON's
//! settings namespace (see `flynnos_tron::settings`), per agent name.

use crate::core::{Core, Ident, vtok};
use flynnos_items::plan::parse_id;
use flynnos_tron::SeenRow;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

/// The most changes listed per item under `changed_since_seen` in `get`.
const MAX_CHANGES: usize = 20;

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The `seen` members of one item or row. `full` lists each change
    /// (`get`); otherwise only the fields, writers and reasons (`find`).
    fn seen_json(row: &SeenRow, full: bool) -> Value {
        let mut o = json!({
            "seen": row.seen.map(vtok),
            "unseen": row.unseen,
        });
        if row.seen.is_some() && !row.changes.is_empty() {
            let mut by: Vec<&str> = row.changes.iter().map(|c| c.agent.as_str()).collect();
            by.sort();
            by.dedup();
            let mut reasons: Vec<&str> = row
                .changes
                .iter()
                .flat_map(|c| c.reasons.iter().map(String::as_str))
                .collect();
            reasons.dedup();
            let mut c = json!({"fields": row.fields(), "by": by});
            if !reasons.is_empty() {
                c["reasons"] = json!(reasons);
            }
            if full {
                let n = row.changes.len();
                c["changes"] = json!(
                    row.changes
                        .iter()
                        .rev()
                        .take(MAX_CHANGES)
                        .rev()
                        .map(|x| {
                            let mut e = json!({"v": vtok(x.version), "op": x.op, "by": x.agent,
                                "t": x.t, "changed": x.fields, "receipt": format!("rc-{}", x.rc)});
                            if let Some(r) = &x.role {
                                e["role"] = json!(r);
                            }
                            match x.reasons.as_slice() {
                                [] => {}
                                [one] => e["reason"] = json!(one),
                                many => e["reasons"] = json!(many),
                            }
                            e
                        })
                        .collect::<Vec<_>>()
                );
                if n > MAX_CHANGES {
                    c["changes_omitted"] = json!(n - MAX_CHANGES);
                }
            }
            o["changed_since_seen"] = c;
        }
        o
    }

    /// Add the caller's seen marker to every object with an `id` in `list`.
    fn add_seen(&self, list: Option<&mut Value>, user: &str, full: bool) {
        let Some(list) = list.and_then(Value::as_array_mut) else {
            return;
        };
        let schema = self.store.schema().clone();
        let ids: Vec<Option<u64>> = list
            .iter()
            .map(|r| {
                r.get("id")
                    .and_then(Value::as_str)
                    .and_then(|s| parse_id(&*schema, s).ok())
            })
            .collect();
        let known: Vec<u64> = ids.iter().flatten().copied().collect();
        let rows = self.tron.since_seen(user, &known);
        for (item, id) in list.iter_mut().zip(ids) {
            let Some(row) = id.and_then(|i| rows.iter().find(|r| r.id == i)) else {
                continue;
            };
            if let (Some(o), Value::Object(add)) =
                (item.as_object_mut(), Self::seen_json(row, full))
            {
                o.extend(add);
            }
        }
    }

    /// Decorate a `get` or `find` result with the caller's seen markers when
    /// the call asked for them. Without an identity there is no marker: the
    /// result says so.
    pub(crate) fn with_seen(
        &self,
        mut r: CallToolResult,
        args: &Value,
        who: &Ident,
        get: bool,
    ) -> CallToolResult {
        let asked = args.get("seen").and_then(Value::as_bool).unwrap_or(false)
            || args
                .get("queries")
                .and_then(Value::as_array)
                .is_some_and(|q| q.iter().any(|q| q.get("seen") == Some(&json!(true))));
        if !asked || r.is_error == Some(true) {
            return r;
        }
        let Some(sc) = r.structured_content.as_mut() else {
            return r;
        };
        let Some(user) = who.actor.as_ref().map(|a| a.agent.clone()) else {
            sc["seen_note"] = json!("no identity on this connection, so no seen markers");
            r.content = vec![ContentBlock::text(sc.to_string())];
            return r;
        };
        if get {
            self.add_seen(sc.get_mut("items"), &user, true);
        } else if let Some(results) = sc.get_mut("results").and_then(Value::as_array_mut) {
            let queries = args.get("queries").and_then(Value::as_array);
            for (i, res) in results.iter_mut().enumerate() {
                let want = queries
                    .and_then(|q| q.get(i))
                    .and_then(|q| q.get("seen"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if want {
                    self.add_seen(res.get_mut("rows"), &user, false);
                }
            }
        } else {
            self.add_seen(sc.get_mut("rows"), &user, false);
        }
        r.content = vec![ContentBlock::text(sc.to_string())];
        r
    }
}
