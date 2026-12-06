//! find, get, history.

use crate::core::{Core, DEFAULT_MAX_BYTES, id_str, parse_marker, qhash, size_of, vtok};
use crate::result::{error, read_ok};
use crate::validate::ArgError;
use flynnos_items::model::{ItemState, View};
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

fn aerr(p: &str, m: impl Into<String>) -> ArgError {
    ArgError {
        argument: p.into(),
        code: "invalid_argument",
        message: m.into(),
    }
}

fn strs(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// The smallest share of the byte budget one query of a batch gets.
const MIN_QUERY_BYTES: usize = 500;
/// The smallest share of a history budget one item gets.
const MIN_ITEM_BYTES: usize = 300;
/// The smallest remaining budget worth running another query for.
const MIN_RESULT_BYTES: usize = 150;
const FIND_HINT: &str =
    "send cut or skipped queries again alone (cut ones with next_cursor), or raise max_bytes";
const HISTORY_HINT: &str =
    "ask for omitted or truncated ids again alone, lower limit, or raise max_bytes";

/// A refused query: one query of a batch fails alone, with its own errors.
struct FindErr {
    code: &'static str,
    message: String,
    errs: Vec<ArgError>,
}

impl FindErr {
    fn new(code: &'static str, message: String, errs: Vec<ArgError>) -> Self {
        FindErr {
            code,
            message,
            errs,
        }
    }
    fn into_result(self) -> CallToolResult {
        error(self.code, self.message, json!({}), &self.errs)
    }
    fn to_value(&self) -> Value {
        json!({"error": {"code": self.code, "message": self.message,
            "argument_errors": self.errs.iter().map(|a| json!({"argument": a.argument, "code": a.code, "message": a.message})).collect::<Vec<_>>()}})
    }
}

const PSEUDO: &[&str] = &[
    "kind",
    "id",
    "parent",
    "closed",
    "claimed",
    "blocked",
    "has_children",
];

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    fn pseudo(&self, v: &View, it: &ItemState, key: &str, now: i64) -> Value {
        match key {
            "kind" => json!(it.kind),
            "id" => json!(id_str(self, v, it.id)),
            "parent" => it
                .parent
                .map(|p| json!(id_str(self, v, p)))
                .unwrap_or(Value::Null),
            "closed" => json!(it.closed.is_some()),
            "claimed" => json!(v.live_claim(it.id, now).is_some()),
            "blocked" => json!(!v.open_blockers(it.id).is_empty()),
            "has_children" => json!(v.children.get(&it.id).is_some_and(|c| !c.is_empty())),
            _ => Value::Null,
        }
    }

    fn cond(have: Option<&Value>, want: &Value, path: &str, errs: &mut Vec<ArgError>) -> bool {
        use std::cmp::Ordering::*;
        let cmp = |a: &Value, b: &Value| -> Option<std::cmp::Ordering> {
            match (a, b) {
                (Value::Number(x), Value::Number(y)) => x.as_f64()?.partial_cmp(&y.as_f64()?),
                (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
                _ => None,
            }
        };
        let eq = |h: Option<&Value>, w: &Value| match h {
            Some(Value::Array(a)) => a.contains(w),
            Some(x) => x == w,
            None => w.is_null(),
        };
        let Some(ops) = want.as_object() else {
            return eq(have, want);
        };
        let mut ok = true;
        for (op, w) in ops {
            let r = match op.as_str() {
                "eq" => eq(have, w),
                "ne" => !eq(have, w),
                "in" => match w.as_array() {
                    Some(l) => l.iter().any(|x| eq(have, x)),
                    None => {
                        errs.push(aerr(path, "in needs a list"));
                        false
                    }
                },
                "exists" => have.is_some_and(|x| !x.is_null()) == w.as_bool().unwrap_or(true),
                "contains" => match (have, w) {
                    (Some(Value::String(h)), Value::String(x)) => {
                        h.to_lowercase().contains(&x.to_lowercase())
                    }
                    (Some(Value::Array(a)), x) => a.contains(x),
                    _ => false,
                },
                "lt" | "lte" | "gt" | "gte" => match have.and_then(|h| cmp(h, w)) {
                    Some(o) => match op.as_str() {
                        "lt" => o == Less,
                        "lte" => o != Greater,
                        "gt" => o == Greater,
                        _ => o != Less,
                    },
                    None => false,
                },
                other => {
                    errs.push(aerr(&format!("{path}/{other}"), format!("unknown operator {other}; use eq, ne, in, lt, lte, gt, gte, exists, contains")));
                    false
                }
            };
            ok &= r;
        }
        ok
    }

    fn known_filter_keys(&self) -> Vec<String> {
        let mut k: Vec<String> = PSEUDO.iter().map(|s| (*s).to_owned()).collect();
        for kind in self.store.schema().kinds() {
            for f in &kind.fields {
                if !k.contains(&f.name) {
                    k.push(f.name.clone());
                }
            }
        }
        k
    }

    pub(crate) fn find(&self, args: &Value) -> CallToolResult {
        if args.get("queries").is_some() {
            return self.find_many(args);
        }
        match self.find_one(
            args,
            Self::max_bytes(args),
            args.get("cost_hint")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            None,
        ) {
            Ok(o) => read_ok(o),
            Err(e) => e.into_result(),
        }
    }

    /// Many queries in one call and one byte budget. The budget is shared:
    /// each query gets an equal share of what is left, so a small query
    /// leaves its unused bytes to the ones after it.
    fn find_many(&self, args: &Value) -> CallToolResult {
        let queries = args["queries"].as_array().cloned().unwrap_or_default();
        let stray: Vec<ArgError> = args
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| !["queries", "max_bytes", "cost_hint"].contains(&k.as_str()))
            .map(|(k, _)| aerr(&format!("/{k}"), format!("with queries, put {k} inside each query; only max_bytes and cost_hint go beside it")))
            .collect();
        if !stray.is_empty() {
            return error(
                "invalid_argument",
                format!("{} argument(s) beside queries", stray.len()),
                json!({}),
                &stray,
            );
        }
        let cost = args
            .get("cost_hint")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let total_budget = Self::max_bytes(args);
        let n = queries.len();
        // Everything the wrapper can hold, at its largest: what is left is the
        // budget for the results themselves.
        let skeleton = {
            let mut o = json!({"results": [], "queries": n, "failed": n,
                "skipped_queries": (0..n).collect::<Vec<_>>(), "truncated": true,
                "narrow": {"argument": "max_bytes", "hint": FIND_HINT}});
            if cost {
                o["cost"] = json!({"bytes": 99_999_999, "approx_tokens": 99_999_999});
            }
            size_of(&o)
        };
        if skeleton > total_budget {
            return error(
                "invalid_argument",
                format!(
                    "max_bytes {total_budget} is too small for {n} queries; the minimum is {skeleton}"
                ),
                json!({"minimum_max_bytes": skeleton}),
                &[aerr(
                    "/max_bytes",
                    format!("use at least {skeleton} for {n} queries, or send fewer queries"),
                )],
            );
        }
        let mut remaining = total_budget - skeleton;
        let mut results = Vec::new();
        let mut any_cut = false;
        let mut failed = 0;
        let mut skipped = Vec::new();
        for (i, q) in queries.iter().enumerate() {
            if remaining < MIN_RESULT_BYTES {
                // the budget cannot afford another result: name the query, send no rows
                any_cut = true;
                skipped.push(json!(i));
                continue;
            }
            let share = (remaining / (n - i))
                .max(MIN_QUERY_BYTES.min(remaining))
                .min(remaining);
            // what the batch adds to this query's result after it is built
            let mut extra =
                json!({"next_cursor": "cur:99999999:xxxxxxxx", "truncated": true, "query": 99});
            if let Some(l) = q.get("label") {
                extra["label"] = l.clone();
            }
            let reserve = size_of(&extra) + 2;
            let mut failed_here = false;
            let mut r = match self.find_one(q, share, cost, Some(reserve)) {
                Ok(o) => o,
                Err(mut e) => {
                    failed_here = true;
                    for a in &mut e.errs {
                        a.argument = format!("/queries/{i}{}", a.argument);
                    }
                    e.to_value()
                }
            };
            r["query"] = json!(i);
            if let Some(l) = q.get("label") {
                r["label"] = l.clone();
            }
            if failed_here && size_of(&r) + 1 > remaining {
                // a refusal with a long message: keep the code, drop the detail
                let code = r["error"]["code"].clone();
                r = json!({"error": {"code": code}, "query": i});
            }
            if size_of(&r) + 1 > remaining {
                any_cut = true;
                skipped.push(json!(i));
                continue;
            }
            if failed_here {
                failed += 1;
            }
            any_cut |= r.get("truncated").is_some();
            remaining -= size_of(&r) + 1;
            results.push(r);
        }
        let mut o = json!({"results": results, "queries": n});
        if failed > 0 {
            o["failed"] = json!(failed);
        }
        if !skipped.is_empty() {
            o["skipped_queries"] = json!(skipped);
        }
        if any_cut {
            o["truncated"] = json!(true);
            o["narrow"] = json!({"argument": "max_bytes", "hint": FIND_HINT});
        }
        if cost {
            let full = size_of(&o) + 48;
            o["cost"] = json!({"bytes": full, "approx_tokens": full / 4});
        }
        read_ok(o)
    }

    fn find_one(
        &self,
        args: &Value,
        max_bytes: usize,
        cost: bool,
        // None: a single query (its first row is always sent). Some(n): one of a
        // batch; the budget is a hard limit and n bytes are kept back for the
        // fields the batch adds (cursor, truncated, query, label)
        batch_reserve: Option<usize>,
    ) -> Result<Value, FindErr> {
        if args.get("view").and_then(Value::as_str) == Some(crate::logs::VIEW) {
            let budget = max_bytes.saturating_sub(batch_reserve.unwrap_or(0));
            return self
                .logs_find(args, budget)
                .map_err(|(code, msg, errs)| FindErr::new(code, msg, errs));
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
        let state = args.get("state").and_then(Value::as_str).unwrap_or("open");
        let kinds = strs(args.get("kinds"));
        let sel = strs(args.get("fields"));
        let order = args.get("order").and_then(Value::as_str).unwrap_or("id");
        let count_only = args
            .get("count_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let text: Vec<String> = args
            .get("text")
            .and_then(Value::as_str)
            .map(|t| {
                t.to_lowercase()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let qh = qhash(
            args,
            &[
                "cursor",
                "limit",
                "fields",
                "max_bytes",
                "cost_hint",
                "count_only",
                "label",
            ],
        );
        let mut errs = Vec::new();
        if let Some(k) = &kinds {
            for (i, x) in k.iter().enumerate() {
                if self.store.schema().kind(x).is_none() {
                    let names: Vec<&str> = self
                        .store
                        .schema()
                        .kinds()
                        .iter()
                        .map(|k| k.name.as_str())
                        .collect();
                    errs.push(aerr(
                        &format!("/kinds/{i}"),
                        format!("unknown kind {x:?}; kinds: {}", names.join(", ")),
                    ));
                }
            }
        }
        let filter = args
            .get("filter")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let known = self.known_filter_keys();
        for k in filter.keys() {
            if self.is_sensitive_name(k) {
                return Err(FindErr::new(
                    "not_permitted",
                    format!("{k} is sensitive and cannot be used in a filter"),
                    vec![aerr(
                        &format!("/filter/{k}"),
                        "filter on a field that is not sensitive",
                    )],
                ));
            }
            if !known.contains(k) {
                errs.push(aerr(
                    &format!("/filter/{k}"),
                    format!("unknown filter key {k}; keys: {}", known.join(", ")),
                ));
            }
        }
        let offset = match args.get("cursor").and_then(Value::as_str) {
            None => 0usize,
            Some(c) => match c
                .strip_prefix("cur:")
                .and_then(|r| r.split_once(':'))
                .filter(|(_, h)| *h == qh)
                .and_then(|(o, _)| o.parse().ok())
            {
                Some(o) => o,
                None => {
                    return Err(FindErr::new(
                        "cursor_invalid",
                        "this cursor is from a different query or is not a cursor".into(),
                        vec![aerr(
                            "/cursor",
                            "pass next_cursor unchanged, with the same other arguments",
                        )],
                    ));
                }
            },
        };
        if !errs.is_empty() {
            return Err(FindErr::new(
                "invalid_argument",
                format!("{} problem(s) with the query", errs.len()),
                errs,
            ));
        }
        let out = self.store.read(|v, now| {
            let mut hits: Vec<&ItemState> = Vec::new();
            let mut ferrs = Vec::new();
            for it in v.items.values().filter(|i| !i.voided) {
                match state {
                    "open" if it.closed.is_some() => continue,
                    "closed" if it.closed.is_none() => continue,
                    _ => {}
                }
                if kinds.as_ref().is_some_and(|k| !k.contains(&it.kind)) {
                    continue;
                }
                let mut ok = true;
                for (k, w) in &filter {
                    let have = if PSEUDO.contains(&k.as_str()) { Some(self.pseudo(v, it, k, now)) } else { it.fields.get(k).cloned() };
                    ok &= Self::cond(have.as_ref(), w, &format!("/filter/{k}"), &mut ferrs);
                }
                if ok && !text.is_empty() {
                    let mut hay = id_str(self, v, it.id).to_lowercase();
                    for (name, x) in &it.fields {
                        if self.is_sensitive_name(name) {
                            continue;
                        }
                        match x {
                            Value::String(s) => {
                                hay.push(' ');
                                hay.push_str(&s.to_lowercase());
                            }
                            Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(|s| {
                                hay.push(' ');
                                hay.push_str(&s.to_lowercase());
                            }),
                            _ => {}
                        }
                    }
                    ok = text.iter().all(|t| hay.contains(t));
                }
                if ok {
                    hits.push(it);
                }
            }
            if !ferrs.is_empty() {
                return Err(ferrs);
            }
            match order {
                "-id" => hits.reverse(),
                "updated" => hits.sort_by_key(|i| (i.updated.t, i.id)),
                "-updated" => hits.sort_by_key(|i| std::cmp::Reverse((i.updated.t, i.id))),
                _ => {}
            }
            let total = hits.len();
            let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
            for h in &hits {
                *by_kind.entry(h.kind.as_str()).or_default() += 1;
            }
            let mut o = json!({"counts": {"total": total, "by_kind": by_kind}, "state": state});
            if count_only {
                return Ok(o);
            }
            let row = |it: &ItemState| -> Value {
                let mut r = Map::new();
                r.insert("id".into(), json!(id_str(self, v, it.id)));
                r.insert("kind".into(), json!(it.kind));
                r.insert("v".into(), json!(vtok(it.version)));
                let names: Vec<String> = match &sel {
                    Some(s) => s.clone(),
                    None => self.store.schema().summary_fields().iter().map(|s| (*s).to_owned()).collect(),
                };
                for f in names {
                    let val = if PSEUDO.contains(&f.as_str()) { self.pseudo(v, it, &f, now) } else { self.shown(&f, it.fields.get(&f).cloned().unwrap_or(Value::Null)) };
                    if !val.is_null() || PSEUDO.contains(&f.as_str()) {
                        r.insert(f, val);
                    }
                }
                if sel.is_none() && v.live_claim(it.id, now).is_some() {
                    r.insert("held_by".into(), json!(v.live_claim(it.id, now).map(|c| c.holder.agent.clone())));
                }
                Value::Object(r)
            };
            let mut rows = Vec::new();
            let mut used = match batch_reserve {
                None => size_of(&o) + 120,
                Some(r) => size_of(&o) + size_of(&json!({"rows": [], "shown": 99999})) + r,
            };
            let mut cut = false;
            let mut taken = 0;
            for it in hits.iter().skip(offset).take(limit) {
                let r = row(it);
                let n = size_of(&r) + 1;
                // the single form always sends its first row so a caller can make
                // progress; in a batch the budget is a hard limit
                if used + n > max_bytes && (!rows.is_empty() || batch_reserve.is_some()) {
                    cut = true;
                    break;
                }
                used += n;
                rows.push(r);
                taken += 1;
            }
            // the first row is always sent, so progress is possible; say so when it alone is over
            cut |= used > max_bytes;
            let end = offset + taken;
            o["rows"] = json!(rows);
            o["shown"] = json!(taken);
            if end < total {
                o["next_cursor"] = json!(format!("cur:{end}:{qh}"));
            }
            if cut {
                o["truncated"] = json!(true);
                if batch_reserve.is_none() {
                    o["narrow"] = json!({"argument": "limit", "hint": format!("the byte budget ({max_bytes}) cut this page at {taken} rows; use next_cursor for the rest, or narrow with fields (fewer fields per row), filter or text, or raise max_bytes")});
                }
            } else if batch_reserve.is_none() && offset + limit < total && taken == limit {
                o["more"] = json!(format!("{} more rows; pass next_cursor", total - end));
            }
            if cost && batch_reserve.is_none() {
                let full = size_of(&o);
                let ids_only: usize = hits.iter().skip(offset).take(taken).map(|i| id_str(self, v, i.id).len() + 12).sum();
                o["cost"] = json!({"bytes": full, "approx_tokens": full / 4,
                    "cheaper": [{"argument": "fields", "value": ["title"], "approx_tokens": (ids_only + taken * 40) / 4}, {"argument": "count_only", "value": true, "approx_tokens": 40}]});
            }
            Ok(o)
        });
        out.map_err(|e| {
            FindErr::new(
                "invalid_argument",
                format!("{} problem(s) with the filter", e.len()),
                e,
            )
        })
    }

    /// `get` with registry ids: `@logs` is the log feed summary (I/O TOWER);
    /// other ids are read as usual and the registries come first.
    fn get_with_registries(&self, args: &Value, all: &[Value]) -> CallToolResult {
        let mut regs = Vec::new();
        let mut unknown = Vec::new();
        let mut rest = Vec::new();
        for x in all {
            match x.as_str() {
                Some(crate::logs::REGISTRY) => regs.push(self.logs_registry()),
                Some(r) if r.starts_with('@') => unknown.push(json!(r)),
                _ => rest.push(x.clone()),
            }
        }
        let mut out = if rest.is_empty() {
            json!({"items": []})
        } else {
            let mut a = args.clone();
            a["ids"] = json!(rest);
            let r = self.get(&a);
            let sc = r.structured_content.clone().unwrap_or(Value::Null);
            match (r.is_error == Some(true), sc.pointer("/error/code")) {
                (false, _) => sc,
                // none of the items exist, but a registry does: not an error
                (true, Some(c)) if c == "not_found" && !regs.is_empty() => {
                    json!({"items": [], "not_found": sc["error"]["not_found"]})
                }
                (true, _) => return r,
            }
        };
        if let Some(items) = out["items"].as_array_mut() {
            for (i, r) in regs.into_iter().enumerate() {
                items.insert(i, r);
            }
        }
        if !unknown.is_empty() {
            let mut nf = out["not_found"].as_array().cloned().unwrap_or_default();
            nf.extend(unknown);
            out["not_found"] = json!(nf);
            if out["items"].as_array().is_some_and(Vec::is_empty) {
                return error(
                    "not_found",
                    format!("no such registry; registries: {}", crate::logs::REGISTRY),
                    json!({"not_found": out["not_found"]}),
                    &[],
                );
            }
        }
        read_ok(out)
    }

    pub(crate) fn get(&self, args: &Value) -> CallToolResult {
        // registries (`@logs`) answer beside the items
        let all = args["ids"].as_array().cloned().unwrap_or_default();
        if all
            .iter()
            .any(|x| x.as_str().is_some_and(|s| s.starts_with('@')))
        {
            return self.get_with_registries(args, &all);
        }
        let view = args
            .get("view")
            .and_then(Value::as_str)
            .unwrap_or("summary");
        let sel = strs(args.get("fields"));
        let max_bytes = Self::max_bytes(args);
        let cost = args
            .get("cost_hint")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut ids = Vec::new();
        let mut errs = Vec::new();
        for (i, x) in args["ids"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match self.id_arg(x, &format!("/ids/{i}")) {
                Ok(n) => ids.push(n),
                Err(e) => errs.push(e),
            }
        }
        if !errs.is_empty() {
            return error(
                "invalid_argument",
                format!("{} id(s) not understood", errs.len()),
                json!({}),
                &errs,
            );
        }
        let out = self.store.read(|v, now| {
            let mut items = Vec::new();
            let mut missing = Vec::new();
            let mut omitted = Vec::new();
            let mut used = 200usize;
            let mut cut = false;
            let mut sizes: BTreeMap<&str, usize> = BTreeMap::new();
            for id in &ids {
                match v.items.get(id).filter(|i| !i.voided) {
                    None => missing.push(json!(format!("{}", id_label(self, v, *id)))),
                    Some(it) => {
                        if cost {
                            for vw in ["summary", "work", "full"] {
                                *sizes.entry(vw).or_default() += size_of(&self.item_json(v, it, vw, &sel, now));
                            }
                        }
                        let j = self.item_json(v, it, view, &sel, now);
                        let n = size_of(&j) + 1;
                        if used + n > max_bytes && !items.is_empty() {
                            cut = true;
                            omitted.push(json!(id_str(self, v, *id)));
                            continue;
                        }
                        used += n;
                        items.push(j);
                    }
                }
            }
            cut |= used > max_bytes;
            let mut o = json!({"view": view, "items": items});
            if !missing.is_empty() {
                o["not_found"] = json!(missing);
            }
            if cut {
                o["truncated"] = json!(true);
                o["omitted_ids"] = json!(omitted);
                o["narrow"] = json!({"argument": "ids", "hint": format!("the byte budget ({max_bytes}) was reached; ask for the omitted_ids in a second call, use view summary, select fields, or raise max_bytes")});
            }
            if cost {
                o["cost"] = json!({"view": view, "bytes": size_of(&o), "approx_tokens": size_of(&o) / 4,
                    "by_view_approx_tokens": sizes.iter().map(|(k, n)| (k.to_string(), json!(n / 4))).collect::<Map<_, _>>()});
            }
            o
        });
        if out["items"].as_array().is_some_and(Vec::is_empty) && out.get("not_found").is_some() {
            return error(
                "not_found",
                "none of those items exist",
                json!({"not_found": out["not_found"]}),
                &[],
            );
        }
        read_ok(out)
    }

    /// The history of many items in one call and one shared byte budget.
    fn history_many(&self, args: &Value) -> CallToolResult {
        if args.get("id").is_some() || args.get("since").is_some() {
            return error(
                "invalid_argument",
                "pass ids (many items), or id, or since; not together",
                json!({}),
                &[aerr("", "give ids alone")],
            );
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
        let max_bytes = Self::max_bytes(args);
        let mut ids = Vec::new();
        let mut errs = Vec::new();
        for (i, x) in args["ids"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            match self.id_arg(x, &format!("/ids/{i}")) {
                Ok(n) if !ids.contains(&n) => ids.push(n),
                Ok(_) => {} // the same item twice is answered once
                Err(e) => errs.push(e),
            }
        }
        if !errs.is_empty() {
            return error(
                "invalid_argument",
                format!("{} id(s) not understood", errs.len()),
                json!({}),
                &errs,
            );
        }
        let out = self.store.read(|v, _| {
            let (known, missing): (Vec<u64>, Vec<u64>) = ids
                .iter()
                .partition(|i| v.items.get(i).is_some_and(|x| !x.voided));
            let missing: Vec<Value> = missing.iter().map(|i| json!(id_label(self, v, *i))).collect();
            if known.is_empty() {
                return Ok(json!({"items": [], "not_found": missing}));
            }
            let labels: Vec<String> = known.iter().map(|i| id_str(self, v, *i)).collect();
            // everything the wrapper can hold, at its largest: what is left is
            // the budget for the items themselves
            let skeleton = size_of(&json!({"items": [], "marker": format!("m:{}", v.last_seq),
                "not_found": missing, "omitted_ids": labels, "truncated": true,
                "narrow": {"argument": "ids", "hint": HISTORY_HINT}}));
            if skeleton > max_bytes {
                return Err(skeleton);
            }
            let mut remaining = max_bytes - skeleton;
            let mut items = Vec::new();
            let mut omitted = Vec::new();
            let mut cut = false;
            let n = known.len();
            for (k, id) in known.iter().enumerate() {
                let it = &v.items[id];
                // newest first, as for one item
                let mut all: Vec<(u64, Value)> = it.history.iter().map(|h| (h.seq, self.hist_json_pub(v, it.id, h))).collect();
                all.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
                let total = all.len();
                // an item with no entries at all, at its largest
                let base = size_of(&json!({"id": labels[k], "total": 99_999, "shown": 99_999, "entries": [], "truncated": true})) + 1;
                if remaining < base {
                    // the budget cannot afford this item: name it, ask for it alone
                    cut = true;
                    omitted.push(json!(labels[k]));
                    continue;
                }
                let share = (remaining / (n - k))
                    .max(MIN_ITEM_BYTES.min(remaining))
                    .min(remaining);
                let mut rows = Vec::new();
                let mut used = base;
                let mut item_cut = false;
                for (_, j) in all.into_iter().take(limit) {
                    let sz = size_of(&j) + 1;
                    if used + sz > share {
                        item_cut = true;
                        break;
                    }
                    used += sz;
                    rows.push(j);
                }
                item_cut |= total > rows.len();
                let mut o = json!({"id": labels[k], "total": total, "shown": rows.len(), "entries": rows});
                if item_cut {
                    o["truncated"] = json!(true);
                    cut = true;
                }
                remaining = remaining.saturating_sub(size_of(&o) + 1);
                items.push(o);
            }
            let mut o = json!({"items": items, "marker": format!("m:{}", v.last_seq)});
            if !missing.is_empty() {
                o["not_found"] = json!(missing);
            }
            if !omitted.is_empty() {
                o["omitted_ids"] = json!(omitted);
            }
            if cut {
                o["truncated"] = json!(true);
                o["narrow"] = json!({"argument": "ids", "hint": HISTORY_HINT});
            }
            Ok(o)
        });
        let out = match out {
            Ok(o) => o,
            Err(min) => {
                return error(
                    "invalid_argument",
                    format!(
                        "max_bytes {max_bytes} is too small for {} ids; the minimum is {min}",
                        ids.len()
                    ),
                    json!({"minimum_max_bytes": min}),
                    &[aerr(
                        "/max_bytes",
                        format!("use at least {min} for these ids, or send fewer"),
                    )],
                );
            }
        };
        if out["items"].as_array().is_some_and(Vec::is_empty) && out.get("omitted_ids").is_none() {
            return error(
                "not_found",
                "none of those items exist",
                json!({"not_found": out["not_found"]}),
                &[],
            );
        }
        read_ok(out)
    }

    pub(crate) fn history(&self, args: &Value) -> CallToolResult {
        if args.get("ids").is_some() {
            return self.history_many(args);
        }
        let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
        let max_bytes = args
            .get("max_bytes")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(DEFAULT_MAX_BYTES);
        let id = match args.get("id") {
            None => None,
            Some(x) => match self.id_arg(x, "/id") {
                Ok(n) => Some(n),
                Err(e) => return error("invalid_argument", e.message.clone(), json!({}), &[e]),
            },
        };
        let since = match args.get("since").and_then(Value::as_str) {
            None => None,
            Some(s) => match parse_marker(s) {
                Some(n) => Some(n),
                None => {
                    return error(
                        "invalid_argument",
                        format!("{s:?} is not a marker"),
                        json!({}),
                        &[aerr("/since", "markers look like \"m:120\"")],
                    );
                }
            },
        };
        let out = self.store.read(|v, _| {
            let mut all: Vec<(u64, Value)> = Vec::new();
            let mut consider = |it: &ItemState| {
                for h in &it.history {
                    if since.is_none_or(|s| h.seq > s) {
                        all.push((h.seq, self.hist_json_pub(v, it.id, h)));
                    }
                }
            };
            match id {
                Some(i) => match v.items.get(&i) {
                    Some(it) => consider(it),
                    None => return Err(()),
                },
                None => v.items.values().for_each(&mut consider),
            }
            // one item without since: newest first; a feed (from the start or since): oldest first
            if id.is_some() && since.is_none() {
                all.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
            } else {
                all.sort_by_key(|(s, _)| *s);
            }
            let total = all.len();
            let mut rows = Vec::new();
            let mut used = 200;
            let mut cut = false;
            for (_, j) in all.into_iter().take(limit) {
                let n = size_of(&j) + 1;
                if used + n > max_bytes && !rows.is_empty() {
                    cut = true;
                    break;
                }
                used += n;
                rows.push(j);
            }
            cut |= used > max_bytes;
            let last = rows.iter().filter_map(|r| r["seq"].as_u64()).max();
            let mut o = json!({"total": total, "shown": rows.len(), "entries": rows, "marker": format!("m:{}", v.last_seq)});
            if id.is_none()
                && let Some(l) = last {
                    o["next_since"] = json!(format!("m:{l}"));
                }
            if cut || total > limit {
                o["truncated"] = json!(true);
                o["narrow"] = json!({"argument": "limit", "hint": "ask with since set to next_since for the following entries, or pass id for one item"});
            }
            Ok(o)
        });
        match out {
            Ok(o) => read_ok(o),
            Err(()) => error("not_found", "that item does not exist", json!({}), &[]),
        }
    }
}

fn id_label<S: disc::Store>(core: &Core<S>, v: &View, id: u64) -> String
where
    S::Error: std::fmt::Debug,
{
    if v.items.contains_key(&id) {
        id_str(core, v, id)
    } else {
        format!("{id} (no such item)")
    }
}
