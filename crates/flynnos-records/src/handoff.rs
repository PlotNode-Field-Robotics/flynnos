//! Work orders: what the handoff ops do with the fields of a `handoff` record.
//!
//! - `accept_handoff {id, understood?}`: the session taking a handoff. A work
//!   order (a handoff that names its `item`) that was accepted already can be
//!   retaken once the session that had it holds no live claim and runs no
//!   job. Nothing new stops that session: taking the ticket's claim moves its
//!   generation on, so its old claim is `stale_generation`;
//! - `return_work {id, result, lines}`: the work order comes back with every
//!   line of `remaining` answered, from the session that holds it (or the
//!   owner). What a plain `update` may do to a card is guarded in TRON.
//!
//! Like every plugin op, each stands for the one core `update` it turns into.

use crate::kinds::{HANDOFF, HANDOFF_RESULTS};
use crate::ops::{bad, note_arg, only_keys, target, text, update};
use flynnos_items::ids::display;
use flynnos_items::model::View;
use flynnos_items::schema::Problem;
use flynnos_tron::interim::reach::{JOB_KEPT_MS, RECENT_MS, job_in_view};
use flynnos_tron::{Channel, OpCtx, Role};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The longest `understood` line, as the field takes it.
const UNDERSTOOD_MAX: usize = 300;
/// The most of a session name `accepted_by` keeps.
const WHO_MAX: usize = 48;

/// A caller as `accepted_by` records it: the session, or the agent name when
/// there is no session.
fn short_name(agent: &str, session: &str) -> String {
    let who = if session.is_empty() { agent } else { session };
    who.chars().take(WHO_MAX).collect()
}

/// Why the session recorded as `old` still counts as at work: a live claim it
/// holds, or a job it started that still runs. `None` when it has neither.
fn still_working(v: &View, old: &str, now: i64) -> Option<&'static str> {
    let claimed = v.claims.values().any(|c| {
        c.live(now)
            && short_name(&c.holder.agent, &c.holder.session) == old
            // a claim whose items have all moved on holds nothing
            && c.items.iter().any(|(id, g)| v.item_gen.get(id) == Some(g))
    });
    if claimed {
        return Some("holds a live claim");
    }
    // a job cannot run longer than the device keeps it
    let running = v
        .device_actions
        .iter()
        .rev()
        .filter(|(_, d)| d.meta.t >= now.saturating_sub(JOB_KEPT_MS))
        .filter(|(_, d)| short_name(&d.meta.agent, &d.meta.session) == old)
        .any(|(no, d)| {
            job_in_view(v, *no).is_some_and(|j| {
                // with no outcome recorded at all, only a recent one counts
                let heard = d.meta.t >= now.saturating_sub(RECENT_MS)
                    || v.device_actions
                        .range(no + 1..)
                        .any(|(_, o)| o.rec.intent == Some(*no));
                j.state == "running" && !j.past_limit(now) && heard
            })
        });
    running.then_some("has a job running")
}

pub(crate) fn accept_handoff(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(&o, &["op", "id", "expected_version", "understood"], path);
    let understood = match note_arg(&o, "understood", UNDERSTOOD_MAX, path) {
        Ok(u) => u,
        Err(e) => {
            errs.extend(e);
            None
        }
    };
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[HANDOFF])?;
    let state = text(it, "state").unwrap_or("open");
    let who = short_name(ctx.who.agent(), ctx.who.session());
    let old = text(it, "accepted_by").unwrap_or("");
    // only a work order is retaken: a plain handoff is accepted once
    let retake = state == "accepted" && it.fields.contains_key("item") && old != who;
    if state != "open" && !retake {
        return Err(vec![Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!(
                "{} is {state}; only an open handoff is accepted",
                display(it.id)
            ),
        )]);
    }
    if retake && let Some(why) = still_working(ctx.view, old, ctx.now) {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!("{} is accepted by {old}, which {why}", display(it.id)),
            )
            .fix("it can be retaken once that session holds no live claim and runs no job"),
        ]);
    }
    let mut set = json!({"state": "accepted", "accepted_by": who});
    let said = understood.is_some();
    if let Some(u) = understood {
        set["understood"] = json!(u);
    }
    let mut out = update(&o, it, set);
    // what the session before understood is not what this one did
    if retake && !said && it.fields.contains_key("understood") {
        out["unset"] = json!(["understood"]);
    }
    Ok(out)
}

pub(crate) fn return_work(ctx: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    let path = ctx.path;
    let o = op.as_object().cloned().unwrap_or_default();
    let mut errs = only_keys(
        &o,
        &["op", "id", "expected_version", "result", "lines"],
        path,
    );
    let result = o.get("result").and_then(Value::as_str).unwrap_or("");
    if !HANDOFF_RESULTS.contains(&result) {
        errs.push(bad(
            format!("{path}/result"),
            format!("result is one of {}", HANDOFF_RESULTS.join(", ")),
        ));
    }
    let mut lines: Vec<Value> = Vec::new();
    let mut answered = BTreeSet::new();
    match o.get("lines").and_then(Value::as_array) {
        None => errs.push(
            bad(
                format!("{path}/lines"),
                "lines is a list of {n, met, how?, ref?, why?}, one for each line of remaining",
            )
            .fix("[{\"n\":1,\"met\":true},{\"n\":2,\"met\":false,\"why\":\"...\"}]"),
        ),
        Some(a) => {
            for (i, line) in a.iter().enumerate() {
                let at = format!("{path}/lines/{i}");
                let Some(mut line) = line.as_object().cloned() else {
                    errs.push(bad(at, "a line is an object: {n, met, how?, ref?, why?}"));
                    continue;
                };
                match line.get("n").and_then(Value::as_u64) {
                    Some(n) => {
                        answered.insert(n);
                    }
                    None => errs.push(bad(format!("{at}/n"), "n is the line of remaining")),
                }
                // an agent can only say so; anything firmer is set by others
                match line.get("how") {
                    None => {
                        line.insert("how".into(), json!("said"));
                    }
                    Some(h) if ctx.who.role() != Role::Owner && h.as_str() != Some("said") => {
                        errs.push(
                            bad(format!("{at}/how"), "an agent sends only said")
                                .fix("leave how out, and put what shows it in ref"),
                        );
                    }
                    Some(_) => {}
                }
                lines.push(Value::Object(line));
            }
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let it = target(ctx, &o, &[HANDOFF])?;
    let state = text(it, "state").unwrap_or("open");
    let holder = text(it, "accepted_by").unwrap_or("");
    let owner = ctx.who.role() == Role::Owner
        || (ctx.who.role() == Role::Human && ctx.who.channel() == Channel::Web);
    if state == "accepted" && !owner && holder != short_name(ctx.who.agent(), ctx.who.session()) {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "not_permitted",
                format!(
                    "{} is held by {}; only that session or the owner returns it",
                    display(it.id),
                    if holder.is_empty() { "nobody" } else { holder }
                ),
            )
            .fix("accept_handoff takes it over once that session holds no claim and runs no job"),
        ]);
    }
    if state != "accepted" {
        return Err(vec![
            Problem::new(
                format!("{path}/id"),
                "illegal_state",
                format!(
                    "{} is {state}; only an accepted handoff is returned",
                    display(it.id)
                ),
            )
            .fix("accept_handoff takes it first"),
        ]);
    }
    let total = it
        .fields
        .get("remaining")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let missing: Vec<String> = (1..=total as u64)
        .filter(|n| !answered.contains(n))
        .map(|n| n.to_string())
        .collect();
    if !missing.is_empty() {
        return Err(vec![
            bad(
                format!("{path}/lines"),
                format!("every line is answered; missing: {}", missing.join(", ")),
            )
            .fix("an unmet line is {\"n\":2,\"met\":false,\"why\":\"...\"}"),
        ]);
    }
    // the record's own checks hold the rest: each line once, within
    // remaining, and a reason when it was not met
    Ok(update(
        &o,
        it,
        json!({"state": "returned", "result": result, "returned": lines}),
    ))
}

#[cfg(test)]
mod tests {
    use super::still_working;
    use flynnos_items::model::{DeviceActionRec, DeviceActionState, Meta, View};
    use flynnos_tron::interim::reach::{JOB_KEPT_MS, PAST_LIMIT_GRACE_MS, RECENT_MS};
    use serde_json::json;

    const T0: i64 = 1_796_558_400_000;

    /// A view holding one command `session` started at `T0` with a limit of
    /// an hour, and its outcome `code` when given.
    fn view(session: &str, code: Option<&str>) -> View {
        let rec = DeviceActionRec {
            phase: "intent".into(),
            device: "DV-1".into(),
            action: "shell.run".into(),
            version: 1,
            risk: "SH".into(),
            plan: String::new(),
            args: Some(json!({"command": "true", "limit_s": 3600})),
            args_hash: String::new(),
            why: "synthetic".into(),
            hold: String::new(),
            fence: 0,
            intent: None,
            ok: None,
            code: None,
            summary: None,
            snapshot: None,
            snapshot_hash: None,
        };
        let meta = Meta {
            rc: 1,
            t: T0,
            agent: "claude".into(),
            session: session.into(),
            wv: 0,
        };
        let mut v = View::default();
        let mut put = |no: u64, rec: DeviceActionRec| {
            let meta = meta.clone();
            v.device_actions.insert(
                no,
                DeviceActionState {
                    no,
                    seq: no,
                    meta,
                    rec,
                    trimmed: false,
                },
            );
        };
        put(1, rec.clone());
        if let Some(c) = code {
            let mut o = rec;
            o.phase = "outcome".into();
            o.intent = Some(1);
            o.args = None;
            o.code = Some(c.into());
            put(2, o);
        }
        v
    }

    #[test]
    fn a_running_job_is_work_until_it_ends_or_passes_its_limit() {
        let busy = Some("has a job running");
        for v in [view("s1", None), view("s1", Some("running"))] {
            assert_eq!(still_working(&v, "s1", T0 + 1000), busy);
            assert_eq!(still_working(&v, "s2", T0 + 1000), None);
            let over = T0 + 3_600_000 + PAST_LIMIT_GRACE_MS + 1;
            assert_eq!(still_working(&v, "s1", over), None);
        }
        for code in ["done", "lost", "stopped", "not_started"] {
            let v = view("s1", Some(code));
            assert_eq!(still_working(&v, "s1", T0 + 1000), None, "{code}");
        }
        // with no session, the agent's name is what was recorded
        assert_eq!(still_working(&view("", None), "claude", T0 + 1000), busy);
    }

    #[test]
    fn an_old_job_with_no_end_is_not_work() {
        let mut v = view("s1", None);
        for d in v.device_actions.values_mut() {
            d.rec.args = None; // no limit recorded
        }
        assert!(still_working(&v, "s1", T0 + RECENT_MS).is_some());
        assert_eq!(still_working(&v, "s1", T0 + RECENT_MS + 1), None);
        let mut v = view("s1", Some("running"));
        for d in v.device_actions.values_mut() {
            d.rec.args = None;
        }
        assert!(still_working(&v, "s1", T0 + JOB_KEPT_MS).is_some());
        assert_eq!(still_working(&v, "s1", T0 + JOB_KEPT_MS + 1), None);
    }
}
