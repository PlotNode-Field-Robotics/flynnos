//! Results: structuredContent plus a full text mirror, a closed error-code
//! set with `legal_next` hints, and MWS write-result/0.2 for writes.

use crate::validate::ArgError;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

/// The closed set of error codes. Anything else is a bug.
pub const CODES: &[&str] = &[
    "invalid_argument",
    "not_found",
    "conflict",
    "locked",
    "stale_generation",
    "claim_expired",
    "claim_not_found",
    "version_required",
    "idempotency_key_reused",
    "plan_not_found",
    "plan_expired",
    "not_permitted",
    "read_only",
    "illegal_state",
    "cycle",
    "cursor_invalid",
    "unavailable",
    "internal_error",
    "too_many",
    "not_supported",
    "payload_too_large",
    "orient_required",
    "not_on_this_door",
];

/// What to call next after a code. `args` is a hint, not a promise.
pub fn legal_next(code: &str) -> Vec<Value> {
    let t = |tool: &str, why: &str| json!({"tool": tool, "why": why});
    match code {
        "conflict" => vec![
            t("get", "read the item again (view full) before writing"),
            t("plan", "plan again from what you read"),
        ],
        "locked" => vec![
            t("get", "see who holds it and until when"),
            t("comment", "comments are never locked"),
        ],
        "stale_generation" | "claim_expired" => vec![t(
            "claim",
            "claim the item again, then plan and apply with the new token",
        )],
        "claim_not_found" => vec![t("get", "view work shows the live claim")],
        "version_required" => vec![t("get", "read the item and pass its v as expected_version")],
        "idempotency_key_reused" => vec![
            t("history", "look at what the key did first"),
            t("plan", "send a different request under a new key"),
        ],
        "plan_not_found" | "plan_expired" => {
            vec![t("plan", "plan again; plan ids are single use and expire")]
        }
        "read_only" => vec![t("find", "reads still work"), t("get", "reads still work")],
        "cursor_invalid" => vec![t("find", "run the query again without a cursor")],
        "not_found" => vec![t("find", "search by text")],
        "too_many" => vec![t("find", "count what the filter matches, then narrow it")],
        "illegal_state" | "cycle" => vec![t("get", "read the current state")],
        "invalid_argument" => vec![],
        "orient_required" => vec![t(
            "brief",
            "orient, then retry the call with the session the brief returns",
        )],
        _ => vec![t("brief", "orient again")],
    }
}

/// Item ids (`FT-12`) and receipts (`rc-4`) a problem's text names, in order.
pub fn named_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let Some((p, n)) = w.rsplit_once('-') else {
            continue;
        };
        let item = (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_uppercase());
        let receipt = p == "rc";
        if (item || receipt)
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
            && !out.iter().any(|x| x == w)
        {
            out.push(w.to_owned());
        }
    }
    out
}

/// Item ids a call named, in the order given (at most `n`): `id`, `ids`,
/// comment and plan-op ids, and a plan's `targets` keys.
pub fn named_ids(args: &serde_json::Map<String, Value>, n: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |v: &Value| {
        if let Some(s) = v.as_str()
            && !s.starts_with('$')
            && !s.starts_with('@')
            && !out.iter().any(|x| x == s)
            && out.len() < n
        {
            out.push(s.to_owned());
        }
    };
    let list = |k: &str| args.get(k).and_then(Value::as_array);
    push(args.get("id").unwrap_or(&Value::Null));
    for v in list("ids").into_iter().flatten() {
        push(v);
    }
    for c in list("comments").into_iter().flatten() {
        push(&c["id"]);
    }
    for o in list("ops").into_iter().flatten() {
        push(&o["id"]);
        for k in o["targets"].as_object().into_iter().flat_map(|m| m.keys()) {
            push(&json!(k));
        }
    }
    out
}

/// The item ids a refusal itself names, when the call named none: its
/// conflicts' ids, then the items its problems' words name (FT-945).
fn refused_ids(err: &Value) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for c in err["conflicts"].as_array().into_iter().flatten() {
        if let Some(id) = c["id"].as_str()
            && !v.iter().any(|x| x == id)
        {
            v.push(id.to_owned());
        }
    }
    if v.is_empty() {
        for p in err["problems"].as_array().into_iter().flatten() {
            // only the first id a problem names: the item it is about
            // ("FT-3 is claimed by ..."); later words name the holder
            if let Some(id) = p["message"]
                .as_str()
                .map(named_in)
                .and_then(|n| n.into_iter().find(|i| !i.starts_with("rc-")))
                && !v.contains(&id)
            {
                v.push(id);
            }
        }
    }
    v
}

/// The call that lists what a tool's not_found was about, for the tools
/// whose names are no items (FT-892): devices and jobs, screens, Home
/// Assistant. `None` for item tools, whose next step is find.
fn not_an_item(tool: &str) -> Option<Value> {
    let (args, why) = match tool {
        "device" | "device_copy" | "screen" => (
            json!({"do": "list"}),
            "device list names every device (name or DV-n) and the running jobs (J-n); use one from it, do not send the same call again",
        ),
        "tv" => (
            json!({"do": "list"}),
            "tv list names the screens; use one from it, do not send the same call again",
        ),
        "home_assistant" => (
            json!({"do": "rest", "name": "GET /api/states"}),
            "Home Assistant's states list its entities; a path it does not know will not appear by sending it again",
        ),
        _ => return None,
    };
    let tool = if tool == "device_copy" || tool == "screen" {
        "device"
    } else {
        tool
    };
    Some(json!({"tool": tool, "args": args, "why": why}))
}

fn key_hint() -> &'static str {
    "k-<8 to 128 characters, new for each call>"
}

/// `legal_next` for a refusal of `tool`: each entry names the tool and the
/// call that fixes the refusal as far as the request says it, or says
/// plainly that only the owner can (`owner_only`). `err` is the error object
/// (its problems and argument errors say what to fix).
pub fn legal_next_for(tool: &str, ids: &[String], err: &Value) -> Vec<Value> {
    let mut next = next_for_first(tool, ids, err);
    // FT-1647: the step above speaks of the first problem; name them all
    let mut paths: Vec<&str> = Vec::new();
    for p in ["problems", "argument_errors"]
        .iter()
        .find_map(|k| err[k].as_array())
        .into_iter()
        .flatten()
    {
        if let Some(at) = p["path"].as_str().or_else(|| p["argument"].as_str())
            && !at.is_empty()
            && !paths.contains(&at)
        {
            paths.push(at);
        }
    }
    if paths.len() > 1
        && let Some(why) = next.first_mut().and_then(|n| n.get_mut("why"))
    {
        let more = paths.len().saturating_sub(PATHS_NAMED);
        let mut all = paths[..paths.len() - more].join(", ");
        if more > 0 {
            all.push_str(&format!(" and {more} more"));
        }
        *why = json!(format!(
            "{}. Fix all {} before sending again: {all}",
            why.as_str().unwrap_or(""),
            paths.len()
        ));
    }
    next
}

/// How many refused paths `legal_next` names before it counts the rest.
const PATHS_NAMED: usize = 20;

fn next_for_first(tool: &str, ids: &[String], err: &Value) -> Vec<Value> {
    let code = err["code"].as_str().unwrap_or("");
    // never a made-up example id (FT-945): a placeholder says what goes there
    let first_id = ids
        .first()
        .cloned()
        .unwrap_or_else(|| "<item id>".to_owned());
    let ids_or = |v: &str| {
        if ids.is_empty() {
            json!([v])
        } else {
            json!(ids)
        }
    };
    let call =
        |tool: &str, args: Value, why: String| json!({"tool": tool, "args": args, "why": why});
    let only_owner = |why: String| json!({"owner_only": true, "why": why});
    let is_write = matches!(
        tool,
        "plan" | "apply" | "claim" | "release" | "comment" | "upload"
    );
    // what the first problem says to do about it
    let problem = err["problems"]
        .as_array()
        .and_then(|p| p.first())
        .cloned()
        .or_else(|| {
            err["argument_errors"]
                .as_array()
                .and_then(|p| p.first().cloned())
        });
    let fix = problem.as_ref().and_then(|p| {
        p["fix"]
            .as_str()
            .or_else(|| p["message"].as_str())
            .map(
                |s| match p["path"].as_str().or_else(|| p["argument"].as_str()) {
                    Some(at) if !at.is_empty() => format!("{at}: {s}"),
                    _ => s.to_owned(),
                },
            )
    });
    let retry = |why: String| call(tool, json!({"idempotency_key": key_hint()}), why);
    match code {
        "invalid_argument"
            if tool == "release"
                && err["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("disposition") && !m.contains("reason")) => {
            // FT-1129: a release says how the holder leaves the work
            let one = |d: &str, what: &str| {
                json!({"tool": "release", "args": {"disposition": d, "idempotency_key": key_hint()}, "why": format!("send release again with disposition {d}: {what}")})
            };
            vec![
                one("done", "the work is finished"),
                one("waiting", "waiting on something; reason: WAKE: <if> -> <step>"),
                one("blocked", "stuck; reason says what is left"),
                one("yielded", "handing it back; reason says what comes next"),
            ]
        }
        "invalid_argument" => {
            let why = match &fix {
                Some(f) => format!("send {tool} again with this fixed: {f}"),
                None => format!("send {tool} again with the arguments the tool describes"),
            };
            vec![json!({"tool": tool, "why": why})]
        }
        "not_found" => {
            if is_write {
                // FT-613: name what the problem names (an item or a receipt),
                // never a made-up example id
                let said = problem
                    .as_ref()
                    .and_then(|p| p["message"].as_str())
                    .map(named_in)
                    .unwrap_or_default();
                // a store refusal has no problems: its text is the error's
                let text = problem
                    .as_ref()
                    .and_then(|p| p["message"].as_str())
                    .or_else(|| err["message"].as_str())
                    .unwrap_or("");
                let voided_id = text
                    .contains(" was voided")
                    .then(|| named_in(text).into_iter().find(|n| !n.starts_with("rc-")))
                    .flatten();
                // FT-1019: a meter or place that is not there says so, and
                // the read that lists what is
                let path = problem.as_ref().and_then(|p| p["path"].as_str()).unwrap_or("");
                let meter_asset = text
                    .contains(" has no meter ")
                    .then(|| said.iter().find(|n| !n.starts_with("rc-")).cloned())
                    .flatten();
                if let Some(asset) = meter_asset {
                    vec![
                        call(
                            "get",
                            json!({"ids": [asset], "view": "work"}),
                            format!("{asset} has no such meter; its computed meters name the ones it has"),
                        ),
                        call(
                            "plan",
                            json!({"ops": [{"op": "add_meter", "id": asset, "name": "<meter name>", "unit": "<unit>", "kind": "counter"}]}),
                            "or add the meter first, then record the reading".into(),
                        ),
                    ]
                } else if text.contains("is not a live place") || (path.ends_with("/place") && text.contains("not a live")) {
                    vec![call(
                        "get",
                        json!({"ids": ["@places"]}),
                        "no such place: @places lists the live ones, with their ids".into(),
                    )]
                } else if let Some(id) = voided_id {
                    // FT-1061: it is there, voided; no search, no remake
                    vec![call(
                        "get",
                        json!({"ids": [id]}),
                        format!("{id} is voided; get shows when, by whom and why"),
                    )]
                } else if let Some(rc) = said.iter().find(|n| n.starts_with("rc-")) {
                    vec![call(
                        "history",
                        json!({"since": "m:<recent marker>", "limit": 20}),
                        format!("{rc} is not a write here; history entries carry their receipt"),
                    )]
                } else {
                    let mut v = vec![call(
                        "find",
                        json!({"queries": [{"text": "<words of its title>"}]}),
                        "look the item up by its title".into(),
                    )];
                    if let Some(id) = said.first() {
                        v.push(call("get", json!({"ids": [id], "view": "summary"}), format!("check that {id} exists")));
                    }
                    v
                }
            } else {
                match not_an_item(tool) {
                    // FT-892: a device, screen, job or HA path is no item;
                    // the list that names it is the next call, not find
                    Some(next) => vec![next],
                    None => vec![call(
                        "find",
                        json!({"queries": [{"text": "<words of its title>"}]}),
                        "search by text for the id you want".into(),
                    )],
                }
            }
        }
        "conflict" => vec![
            call("get", json!({"ids": ids_or("<item id>"), "view": "full"}), "read the item again, then send the write with the v it returns as expected_version".into()),
            if tool == "plan" || tool == "apply" {
                call("plan", json!({"ops": "<the same ops with the new expected_version>"}), "plan again from what you read".into())
            } else {
                retry("send the same request again under a new idempotency_key".into())
            },
        ],
        "locked" => vec![
            call("get", json!({"ids": ids_or("<item id>"), "view": "work"}), "read who holds it; the locked problem's t_local and seconds_left say when it frees".into()),
            call(
                "comment",
                json!({"id": first_id, "body": "...", "idempotency_key": key_hint()}),
                "comments are never locked: say it there while you wait".into(),
            ),
            only_owner("only the holder (with its claim token) or the owner can end the claim early; otherwise wait seconds_left and plan again".into()),
        ],
        // FT-1074: someone holds it now: read, comment or wait, as locked
        "stale_generation"
            if problem
                .as_ref()
                .is_some_and(|p| p.get("holder").is_some()) =>
        {
            vec![
                call("get", json!({"ids": ids_or("<item id>"), "view": "work"}), "read what the new holder changed before you write anything".into()),
                call(
                    "comment",
                    json!({"id": first_id, "body": "...", "idempotency_key": key_hint()}),
                    "comments are never locked: tell the holder what you had done".into(),
                ),
                call(
                    "claim",
                    json!({"ids": ids_or("<item id>"), "idempotency_key": key_hint()}),
                    "only after the problem's seconds_left: claim it again, then plan from a fresh read".into(),
                ),
            ]
        }
        // FT-1062: the claim ended and nobody else holds the item: the write
        // needs no claim at all, so say that before "claim again"
        "claim_expired" if is_write && tool != "claim" => vec![
            retry("drop the claim: nobody holds the item now, so send the same call again without the claim argument".into()),
            call(
                "claim",
                json!({"ids": ids_or("<item id>"), "idempotency_key": key_hint()}),
                "or claim the item again and write with the new token".into(),
            ),
        ],
        "stale_generation" | "claim_expired" => {
            // a renew names no items: take them from the problem's text
            // rather than a placeholder (FT-1074)
            let said: Vec<String> = problem
                .as_ref()
                .and_then(|p| p["message"].as_str())
                .or_else(|| err["message"].as_str())
                .map(named_in)
                .unwrap_or_default()
                .into_iter()
                .filter(|n| !n.starts_with("cl-") && !n.starts_with("rc-"))
                .collect();
            let ids = if ids.is_empty() && !said.is_empty() {
                json!(said)
            } else {
                ids_or("<item id>")
            };
            vec![call(
                "claim",
                json!({"ids": ids, "idempotency_key": key_hint()}),
                "claim the item again, then plan and apply with the new token".into(),
            )]
        }
        // FT-945: a release names a claim, not an item: the brief lists
        // the caller's live claims; a get with no ids is refused
        "claim_not_found" if ids.is_empty() => vec![call(
            "brief",
            json!({}),
            "its `you` list shows your live claims (cl-N) and their items; a released or expired claim is gone".into(),
        )],
        "claim_not_found" => vec![call(
            "get",
            json!({"ids": ids, "view": "work"}),
            "view work shows the live claim and its id (cl-N)".into(),
        )],
        "version_required" => vec![call(
            "get",
            json!({"ids": ids_or("<item id>"), "view": "summary"}),
            "read the item and pass its v as expected_version".into(),
        )],
        "idempotency_key_reused" => vec![
            call("history", json!({"limit": 5}), "see what the first use of that key did".into()),
            retry("if this is a new request, send it again with a new idempotency_key".into()),
        ],
        "plan_not_found" | "plan_expired" => vec![call(
            "plan",
            json!({"ops": "<the same ops>"}),
            "plan again; a plan id is single use, yours, and expires".into(),
        )],
        "read_only" => vec![
            only_owner("only the owner can turn off read-only mode or grant flynnos:write to this connection".into()),
            call("find", json!({"queries": [{}]}), "reads still work".into()),
        ],
        "not_permitted" => {
            if let Some(n) = err["needs_scope"].as_str() {
                return vec![only_owner(format!(
                    "this connection's grant lacks {n}. Only the owner can add it: reconnect the connector so a consent page opens and tick {n}, or on the box run `flynnosd grants pending`, then `flynnosd grants approve <display id> --scopes \"<every scope to keep> {n}\"`. Nothing is granted automatically."
                ))];
            }
            // FT-1062: a wrong claim token is the holder's to fix, as on
            // release (FT-594): send it again, or replay the claim call
            if problem
                .as_ref()
                .is_some_and(|p| p["path"].as_str() == Some("/claim/token"))
            {
                return vec![
                    call(tool, json!({"claim": {"id": "<cl-N>", "token": "<the token your claim call returned>"}}), "send it again with the token exactly as claim returned it".into()),
                    call("claim", json!({"ids": ids_or("<the claimed ids>"), "idempotency_key": "<the key of your claim call>"}), "lost the token? your claim call sent again with the same ids, ttl_s and idempotency_key returns it while the lease is live".into()),
                    only_owner("only if neither works: the owner can release the claim without the token".into()),
                ];
            }
            let owner_text = fix
                .as_deref()
                .is_some_and(|f| f.contains("Flynn") || f.contains("owner"));
            let ruled = problem.as_ref().is_some_and(|p| p["rule"].is_string());
            match (&fix, ruled) {
                (Some(f), true) if owner_text => vec![only_owner(f.clone())],
                (Some(f), true) => vec![json!({"tool": tool, "why": f})],
                // an upload path refusal is the caller's to fix (a base64
                // upload or another folder), not an owner matter (FT-1078)
                (Some(f), false) if tool == "upload" => vec![json!({"tool": tool, "why": f})],
                _ => vec![only_owner(
                    "only the owner can do this; ask the owner, or do something this connection may".into(),
                )],
            }
        }
        "illegal_state" | "cycle" | "not_supported" => {
            let mut v = Vec::new();
            // FT-1064: a closed item takes no change until it is reopened;
            // the refusal carries the exact reopen op
            if let Some(r) = problem.as_ref().and_then(|p| p.get("reopen")).filter(|r| r.is_object()) {
                v.push(call(
                    "plan",
                    json!({"ops": [r]}),
                    "reopen it first (a closed item keeps its close time and resolution), then plan the change and close it again".into(),
                ));
            } else if let Some(f) = &fix {
                v.push(json!({"tool": if is_write {tool} else {"get"}, "why": f}));
            }
            // FT-586: nothing to read when the call names no existing item
            // (a create); an empty ids list is not a valid get
            if !ids.is_empty() {
                v.push(call("get", json!({"ids": ids, "view": "full"}), "read the current state first".into()));
            }
            v
        }
        "too_many" => vec![call(
            "find",
            json!({"queries": [{"count_only": true}]}),
            "count what the filter matches, then narrow it".into(),
        )],
        "cursor_invalid" => vec![call("find", json!({"queries": [{}]}), "run the query again without a cursor".into())],
        "payload_too_large" => vec![json!({"tool": tool, "why": "send a smaller payload, or split it across calls"})],
        "unavailable" | "internal_error" => vec![
            if is_write {
                retry("send the same call again with the same idempotency_key; it is safe to repeat".into())
            } else {
                json!({"tool": tool, "why": "send the same call again"})
            },
            only_owner("if it keeps failing only the owner can fix the server (get @health says what is wrong)".into()),
        ],
        _ => vec![call("brief", json!({}), "orient again".into())],
    }
}

/// Replace a refusal's generic `legal_next` (the code's default) with the
/// call-specific one from [`legal_next_for`], in the structured content and
/// in its text mirror. A refusal that set its own `legal_next` is kept.
pub fn refine(tool: &str, ids: &[String], mut r: CallToolResult) -> CallToolResult {
    if r.is_error != Some(true) {
        return r;
    }
    let Some(sc) = r.structured_content.clone() else {
        return r;
    };
    let Some(code) = sc["error"]["code"].as_str().map(str::to_owned) else {
        return r;
    };
    if sc["error"]["legal_next"] != Value::Array(legal_next(&code)) {
        return r;
    }
    let mut new = sc.clone();
    // a conflict names its items in the refusal, not in the call's
    // arguments; a lock (an apply by plan_id names no ids) names them in
    // its problems (FT-945)
    let from_conflicts: Vec<String> = if ids.is_empty() {
        refused_ids(&sc["error"])
    } else {
        Vec::new()
    };
    let ids = if from_conflicts.is_empty() {
        ids
    } else {
        &from_conflicts[..]
    };
    new["error"]["legal_next"] = Value::Array(legal_next_for(tool, ids, &sc["error"]));
    let (old_text, new_text) = (mirror(&sc), mirror(&new));
    for c in &mut r.content {
        if let Some(t) = c.as_text()
            && let Some(head) = t.text.strip_suffix(old_text.as_str())
        {
            *c = ContentBlock::text(format!("{head}{new_text}"));
        }
    }
    r.structured_content = Some(new);
    r
}

fn mirror(sc: &Value) -> String {
    sc.to_string()
}

/// A ledger chain hash as a result shows it: its first 12 hex characters.
/// The full head is in `get @system` (`ledger.head`) (FT-349).
pub fn short_head(head: &str) -> String {
    head.chars().take(12).collect()
}

/// A successful read.
pub fn read_ok(data: Value) -> CallToolResult {
    let text = mirror(&data);
    let mut r = CallToolResult::structured(data);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A refused read or write input. `extra` members are merged into the error
/// object (problems, conflicts, held_by, ...).
pub fn error(
    code: &'static str,
    message: impl Into<String>,
    extra: Value,
    args: &[ArgError],
) -> CallToolResult {
    debug_assert!(CODES.contains(&code), "unknown code {code}");
    let mut err = json!({"code": code, "message": message.into(), "legal_next": legal_next(code)});
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            err[k] = v.clone();
        }
    }
    version_tokens(&mut err);
    if !args.is_empty() {
        err["argument_errors"] = args
            .iter()
            .map(|a| json!({"argument": a.argument, "code": a.code, "message": a.message}))
            .collect();
        err["argument"] = json!(args[0].argument);
    }
    let sc = json!({"error": err});
    let text = format!(
        "Error {}: {}\n{}",
        code,
        err["message"].as_str().unwrap_or(""),
        mirror(&sc)
    );
    let mut r = CallToolResult::structured_error(sc);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A problem's or conflict row's `have` and `expected` versions as the
/// token every other answer uses (`v:3`), never a bare number (FT-942).
fn version_tokens(err: &mut Value) {
    for list in ["problems", "conflicts"] {
        // get_mut: indexing would add the list as null when it is absent
        let rows = err.get_mut(list).and_then(Value::as_array_mut);
        for p in rows.into_iter().flatten() {
            for k in ["have", "expected"] {
                if let Some(n) = p.get(k).and_then(Value::as_u64) {
                    p[k] = json!(format!("v:{n}"));
                }
            }
        }
    }
}

/// Input of a write tool refused: write-result/0.2 with `not_applied`. The
/// refusal's words are in `error.message` once (the `mws` block carries the
/// code and the outcome, not the sentence again).
pub fn write_refused(
    operation: &str,
    code: &'static str,
    message: String,
    extra: Value,
    mws_extra: Value,
) -> CallToolResult {
    let mut mws = json!({"shape": "write-result/0.2", "outcome": "not_applied", "repeat": "read_first", "operation": operation, "code": code});
    if let Some(o) = mws_extra.as_object() {
        for (k, v) in o {
            mws[k] = v.clone();
        }
    }
    let mut err = json!({"code": code, "message": message, "legal_next": legal_next(code)});
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            err[k] = v.clone();
        }
    }
    version_tokens(&mut err);
    let sc = json!({"mws": mws, "error": err});
    let text = format!(
        "Not applied ({code}); nothing was written.\n{}",
        mirror(&sc)
    );
    let mut r = CallToolResult::structured_error(sc);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// Add `fresh_plan` to a [`write_refused`] reply, in the structured content
/// and in its text mirror (FT-1666).
pub fn with_fresh_plan(mut r: CallToolResult, fresh: Option<Value>) -> CallToolResult {
    let (Some(fresh), Some(sc)) = (fresh, r.structured_content.as_mut()) else {
        return r;
    };
    sc["fresh_plan"] = fresh;
    let code = sc["mws"]["code"].as_str().unwrap_or("conflict");
    let text = format!("Not applied ({code}); nothing was written.\n{}", mirror(sc));
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A gated write refused by the freshness gate (`enforce`): the same
/// write-result/0.2 shape as [`write_refused`], with the briefing attached.
/// The briefing already counted as the caller's orient, so a retry with
/// `session` goes through, unless `ack_needed` lists safety retractions:
/// those need `brief {"reconcile":{"ack":[...]}}` first.
pub fn orient_required(
    operation: &str,
    reasons: &[&str],
    session: Option<&str>,
    ack_needed: &[String],
    briefing: Value,
    briefing_text: &str,
) -> CallToolResult {
    // the reasons are in `error.reasons`; the message is the one line to act on
    let mut message =
        "Call brief first (session missing or stale); the briefing is embedded below.".to_owned();
    if !ack_needed.is_empty() {
        message.push_str(" Acknowledge the listed retractions with brief reconcile.ack first.");
    }
    let retry = match session {
        Some(s) => format!("retry the same call with \"session\":\"{s}\""),
        None => "retry the same call".to_owned(),
    };
    let mws = json!({"shape": "write-result/0.2", "outcome": "not_applied", "repeat": "read_first",
        "operation": operation, "code": "orient_required"});
    let err = json!({"code": "orient_required", "message": message, "reasons": reasons,
    "session": session, "ack_needed": ack_needed,
    "legal_next": [
        {"tool": operation, "why": retry},
        {"tool": "brief", "why": "acknowledge with reconcile.ack, then retry"},
    ]});
    let sc = json!({"mws": mws, "error": err, "briefing": briefing});
    let text = format!("{message}\n{briefing_text}");
    let mut r = CallToolResult::structured_error(sc);
    r.content = vec![ContentBlock::text(text)];
    r
}

/// A write that happened (or an honest unknown).
pub fn write_done(mws: Value, data: Value, sentence: &str, is_error: bool) -> CallToolResult {
    let sc = json!({"mws": mws, "data": data});
    // `mws.repeat` already says to retry only under the same key: the
    // sentence does not say it again (FT-349)
    let sentence = sentence
        .lines()
        .filter(|l| !l.starts_with("Send the call again only with the same idempotency_key"))
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!("{sentence}\n{}", mirror(&sc));
    let mut r = if is_error {
        CallToolResult::structured_error(sc)
    } else {
        CallToolResult::structured(sc)
    };
    r.content = vec![ContentBlock::text(text)];
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FT-892: a device tool's not_found points at its list, never find.
    #[test]
    fn a_not_found_from_a_device_tool_lists_devices_not_items() {
        let err = json!({"code": "not_found", "message": "no device \"lab\" on the list"});
        for (tool, next) in [
            ("device", "device"),
            ("device_copy", "device"),
            ("screen", "device"),
            ("tv", "tv"),
            ("home_assistant", "home_assistant"),
        ] {
            let n = legal_next_for(tool, &[], &err);
            assert_eq!(n[0]["tool"], next, "{tool}: {n:?}");
            assert!(!n[0].to_string().contains("title"), "{tool}: {n:?}");
        }
        assert_eq!(legal_next_for("get", &[], &err)[0]["tool"], "find");
    }

    /// FT-355: no code leaves a refusal of a write tool with an empty or
    /// plan-only `legal_next`; every entry says why.
    #[test]
    fn every_code_has_a_call_that_fixes_it() {
        for tool in ["comment", "claim", "release", "upload"] {
            for code in CODES {
                if matches!(*code, "plan_not_found" | "plan_expired") {
                    continue;
                }
                let err = json!({"code": code});
                let next = legal_next_for(tool, &["FT-3".to_owned()], &err);
                assert!(!next.is_empty(), "{tool} {code}");
                for n in &next {
                    assert!(n["why"].is_string(), "{tool} {code}: {n}");
                    assert!(n["tool"] != json!("plan"), "{tool} {code}: {n}");
                    assert!(
                        n["tool"].is_string() || n["owner_only"] == json!(true),
                        "{tool} {code}: {n}"
                    );
                }
            }
        }
    }

    /// FT-340: the needs_scope refusal names a procedure that works:
    /// `grants pending` lists the display ids `grants approve` takes.
    #[test]
    fn needs_scope_names_pending_then_approve_without_a_duplicate_scope() {
        for n in ["devices:read", "flynnos:read"] {
            let err = json!({"code": "not_permitted", "needs_scope": n});
            let next = legal_next_for("get", &[], &err);
            assert_eq!(next.len(), 1);
            assert_eq!(next[0]["owner_only"], true);
            let why = next[0]["why"].as_str().unwrap();
            assert!(why.contains("`flynnosd grants pending`"), "{why}");
            assert!(why.contains("grants approve <display id>"), "{why}");
            assert!(
                why.contains(&format!("\"<every scope to keep> {n}\"")),
                "{why}"
            );
            assert!(!why.contains("grants list"), "{why}");
            assert!(!why.contains("flynnos:read flynnos:read"), "{why}");
        }
    }

    /// FT-586: a refusal that names no existing item (a create) has no `get`
    /// hint, and never one with an empty ids list.
    #[test]
    fn illegal_state_without_ids_has_no_get_hint() {
        let err = json!({"code": "illegal_state", "problems": [{"path": "/ops/0/fields", "message": "x", "fix": "set waiting_on"}]});
        let next = legal_next_for("plan", &[], &err);
        assert!(next.iter().all(|n| n["tool"] != "get"), "{next:?}");
        assert_eq!(next.len(), 1);
        let next = legal_next_for("plan", &["FT-3".to_owned()], &err);
        assert!(next.iter().any(|n| n["tool"] == "get"), "{next:?}");
    }

    #[test]
    fn named_in_reads_items_and_receipts() {
        assert_eq!(
            named_in("rc-99999 and FT-12, then CDX-3 (not ft-4 or $e1)"),
            ["rc-99999", "FT-12", "CDX-3"]
        );
    }

    #[test]
    fn refine_conflict_reads_ids_from_the_conflicts() {
        let r = error(
            "conflict",
            "x",
            json!({"conflicts": [{"id": "FT-7"}, {"id": "FT-7"}, {"id": "FT-9"}]}),
            &[],
        );
        let out = refine("apply", &[], r).structured_content.unwrap();
        assert_eq!(
            out["error"]["legal_next"][0]["args"]["ids"],
            json!(["FT-7", "FT-9"])
        );
    }

    #[test]
    fn refine_keeps_a_custom_legal_next() {
        let r = error(
            "conflict",
            "x",
            json!({"legal_next": [{"tool": "get", "why": "mine"}]}),
            &[],
        );
        let before = r.structured_content.clone();
        assert_eq!(refine("plan", &[], r).structured_content, before);
    }
}
