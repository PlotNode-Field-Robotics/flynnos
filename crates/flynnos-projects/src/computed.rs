//! What a project's reads work out from its stages and steps: never stored,
//! the same on every replay (F-041 #3).
//!
//! - a step is **finished** when every ticket or epic (`FT-n`) it `tracks`
//!   is closed; a step that tracks none is finished by its own `done` flag;
//! - a step is **dropped** when every ticket it tracks is closed and none of
//!   them as done (won't do, duplicate, obsolete: F-044); a dropped step
//!   counts toward neither done nor total, and a stage whose steps are all
//!   dropped weighs like a stage with no steps;
//! - a stage's **progress** is the effort of its finished steps over the
//!   effort of all its steps (a step weighs its `effort`, default 1);
//! - a stage's **effective** status is its stored status, except that a
//!   `ready` stage whose `needs` are not all `done` is `waiting`;
//! - a stage's **effort** is the sum of its steps' effort (its own `effort`
//!   when it has no steps), which the roadmap draws as border thickness.

use crate::kinds::{NEEDS, PROJECT, PROJECT_PREFIX, STAGE, STAGE_PREFIX, STEP, TRACKS, WAITING};
use flynnos_items::ids::{code_of, display, make_id};
use flynnos_items::model::{ItemState, View, id_of_ref};
use serde_json::{Map, Value, json};

/// The names of the computed fields, of a project, a stage and a step.
pub const NAMES: &[&str] = &[
    "stages",
    "progress",
    "progress_basis",
    "steps_done",
    "steps_total",
    "effort_total",
    "effective",
    "needs",
    "needed_by",
    "waiting_on",
    "steps",
    "finished",
    "dropped",
    "tracks",
];

pub fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

fn int(it: &ItemState, f: &str) -> Option<i64> {
    it.fields.get(f).and_then(Value::as_i64)
}

/// A stage's or step's place: its `order`, else its number.
pub fn place(it: &ItemState) -> i64 {
    int(it, "order").unwrap_or((it.id & ((1 << flynnos_items::ids::NUM_BITS) - 1)) as i64)
}

fn live(view: &View, id: u64) -> Option<&ItemState> {
    view.items.get(&id).filter(|i| !i.voided)
}

/// The live children of `id` of one kind, in place order.
fn children<'v>(view: &'v View, id: u64, kind: &str) -> Vec<&'v ItemState> {
    let mut v: Vec<&ItemState> = view
        .children
        .get(&id)
        .into_iter()
        .flatten()
        .filter_map(|c| live(view, *c))
        .filter(|c| c.kind == kind)
        .collect();
    v.sort_by_key(|c| (place(c), c.id));
    v
}

/// The live steps of a stage, in order.
pub fn steps_of(view: &View, stage: u64) -> Vec<&ItemState> {
    children(view, stage, STEP)
}

/// The live stages of a project, in flow order.
pub fn stages_of(view: &View, project: u64) -> Vec<&ItemState> {
    children(view, project, STAGE)
}

/// The live items a step tracks, in link order.
pub fn tracked(view: &View, step: u64) -> Vec<&ItemState> {
    view.links_out(step)
        .into_iter()
        .filter(|l| l.ty == TRACKS)
        .filter_map(|l| id_of_ref(&l.to))
        .filter_map(|id| live(view, id))
        .collect()
}

/// The stages a stage needs (live ones), in link order.
pub fn needs_of(view: &View, stage: u64) -> Vec<&ItemState> {
    view.links_out(stage)
        .into_iter()
        .filter(|l| l.ty == NEEDS)
        .filter_map(|l| id_of_ref(&l.to))
        .filter_map(|id| live(view, id))
        .collect()
}

/// The stages that need this stage (live ones), in link order.
pub fn needed_by(view: &View, stage: u64) -> Vec<&ItemState> {
    view.backlinks(stage)
        .into_iter()
        .filter(|l| l.ty == NEEDS)
        .filter_map(|l| id_of_ref(&l.from))
        .filter_map(|id| live(view, id))
        .filter(|s| s.kind == STAGE)
        .collect()
}

/// Whether a step is dropped (see the module doc).
pub fn step_dropped(view: &View, step: &ItemState) -> bool {
    let tickets = tracked_tickets(view, step);
    !tickets.is_empty()
        && tickets.iter().all(|t| t.closed.is_some())
        && !tickets
            .iter()
            .any(|t| t.closed.as_ref().is_some_and(closed_as_done))
}

/// A close with no resolution, or the resolution `done`, finished the work.
fn closed_as_done(c: &flynnos_items::model::Closed) -> bool {
    matches!(c.resolution.as_deref(), None | Some("done"))
}

fn tracked_tickets<'v>(view: &'v View, step: &ItemState) -> Vec<&'v ItemState> {
    tracked(view, step.id)
        .into_iter()
        .filter(|t| code_of(t.id) == 0)
        .collect()
}

/// Whether a step is finished (see the module doc). A dropped step is not.
pub fn step_finished(view: &View, step: &ItemState) -> bool {
    let tickets = tracked_tickets(view, step);
    if tickets.is_empty() {
        step.fields.get("done").and_then(Value::as_bool) == Some(true)
    } else {
        tickets.iter().all(|t| t.closed.is_some()) && !step_dropped(view, step)
    }
}

pub fn step_effort(step: &ItemState) -> i64 {
    int(step, "effort").unwrap_or(1)
}

/// `(steps done, steps total, effort done, effort total)` of a stage.
pub fn tally(view: &View, stage: &ItemState) -> (usize, usize, i64, i64) {
    let steps: Vec<&ItemState> = steps_of(view, stage.id)
        .into_iter()
        .filter(|s| !step_dropped(view, s))
        .collect();
    let (mut d, mut ed, mut et) = (0usize, 0i64, 0i64);
    for s in &steps {
        let e = step_effort(s);
        et += e;
        if step_finished(view, s) {
            d += 1;
            ed += e;
        }
    }
    if steps.is_empty() {
        // a stage with no steps weighs its own effort, all done when it is
        let e = int(stage, "effort").unwrap_or(1).max(1);
        let done = i64::from(stored_status(stage) == "done");
        return (0, 0, e * done, e);
    }
    (d, steps.len(), ed, et)
}

/// The weight the roadmap draws a stage with.
pub fn stage_effort(view: &View, stage: &ItemState) -> i64 {
    tally(view, stage).3
}

fn ratio(done: i64, total: i64) -> f64 {
    if total <= 0 {
        0.0
    } else {
        (done as f64 / total as f64 * 1000.0).round() / 1000.0
    }
}

/// The stored status of a stage (the default when unset).
pub fn stored_status(stage: &ItemState) -> &str {
    text(stage, "status").unwrap_or(crate::kinds::STAGE_STATUSES[0])
}

/// The stages a stage still waits on: its needs that are not `done`.
pub fn waiting_on<'v>(view: &'v View, stage: &ItemState) -> Vec<&'v ItemState> {
    needs_of(view, stage.id)
        .into_iter()
        .filter(|n| stored_status(n) != "done")
        .collect()
}

/// The status a stage shows: `waiting` for a `ready` stage that has an
/// earlier stage not yet done, else the stored status.
pub fn effective(view: &View, stage: &ItemState) -> String {
    let s = stored_status(stage);
    if s == "ready" && !waiting_on(view, stage).is_empty() {
        WAITING.to_owned()
    } else {
        s.to_owned()
    }
}

fn ids(v: &[&ItemState]) -> Value {
    json!(v.iter().map(|i| display(i.id)).collect::<Vec<_>>())
}

/// What `progress` counts, so the number is not read as a share of stages or
/// steps (FT-1012).
pub fn progress_basis(done: i64, total: i64) -> Value {
    json!({"effort_done": done, "effort_total": total,
        "rule": "progress is effort done over effort total: each step weighs its effort and counts when finished (dropped steps are left out); a stage with no steps weighs its own effort (default 1) and counts when the stage is done"})
}

/// The computed fields of one item.
pub fn computed(view: &View, it: &ItemState) -> Map<String, Value> {
    let mut m = Map::new();
    match it.kind.as_str() {
        PROJECT => {
            let stages = stages_of(view, it.id);
            let (mut sd, mut st, mut ed, mut et) = (0usize, 0usize, 0i64, 0i64);
            for s in &stages {
                let (d, n, e1, e2) = tally(view, s);
                sd += d;
                st += n;
                ed += e1;
                et += e2;
            }
            let done = stages.iter().filter(|s| stored_status(s) == "done").count();
            m.insert(
                "stages".into(),
                json!({"total": stages.len(), "done": done}),
            );
            m.insert("steps_done".into(), json!(sd));
            m.insert("steps_total".into(), json!(st));
            m.insert("progress".into(), json!(ratio(ed, et)));
            m.insert("progress_basis".into(), progress_basis(ed, et));
        }
        STAGE => {
            let (d, n, ed, et) = tally(view, it);
            m.insert("effective".into(), json!(effective(view, it)));
            m.insert("progress".into(), json!(ratio(ed, et)));
            m.insert("progress_basis".into(), progress_basis(ed, et));
            m.insert("steps_done".into(), json!(d));
            m.insert("steps_total".into(), json!(n));
            m.insert("effort_total".into(), json!(stage_effort(view, it)));
            m.insert("needs".into(), ids(&needs_of(view, it.id)));
            m.insert("needed_by".into(), ids(&needed_by(view, it.id)));
            m.insert("waiting_on".into(), ids(&waiting_on(view, it)));
            m.insert("steps".into(), ids(&steps_of(view, it.id)));
        }
        STEP => {
            m.insert("finished".into(), json!(step_finished(view, it)));
            m.insert("dropped".into(), json!(step_dropped(view, it)));
            m.insert("tracks".into(), ids(&tracked(view, it.id)));
        }
        _ => {}
    }
    m
}

/// Live projects, in id order.
pub fn projects(view: &View) -> impl Iterator<Item = &ItemState> {
    let lo = make_id(PROJECT_PREFIX, 1).unwrap_or(u64::MAX);
    let hi = make_id(PROJECT_PREFIX, flynnos_items::ids::MAX_NUM).unwrap_or(0);
    view.items
        .range(lo..=hi.max(lo))
        .map(|(_, i)| i)
        .filter(|i| !i.voided)
}

/// Live items of the stage prefix, in id order (for rules and tests).
pub fn stage_range(view: &View) -> impl Iterator<Item = &ItemState> {
    let lo = make_id(STAGE_PREFIX, 1).unwrap_or(u64::MAX);
    let hi = make_id(STAGE_PREFIX, flynnos_items::ids::MAX_NUM).unwrap_or(0);
    view.items
        .range(lo..=hi.max(lo))
        .map(|(_, i)| i)
        .filter(|i| !i.voided)
}

/// The whole roadmap of one project as JSON: its stages in flow order with
/// the computed fields, dependencies and steps. What `get @roadmap` returns
/// per project, and what the PORTAL lens draws.
pub fn roadmap_of(view: &View, project: &ItemState) -> Value {
    let (pd, pt, ed, et) = {
        let (mut sd, mut st, mut ed, mut et) = (0usize, 0usize, 0i64, 0i64);
        for s in stages_of(view, project.id) {
            let (d, n, e1, e2) = tally(view, s);
            sd += d;
            st += n;
            ed += e1;
            et += e2;
        }
        (sd, st, ed, et)
    };
    let stages: Vec<Value> = stages_of(view, project.id)
        .into_iter()
        .map(|s| {
            let steps: Vec<Value> = steps_of(view, s.id)
                .into_iter()
                .map(|p| {
                    let tracks: Vec<Value> = tracked(view, p.id)
                        .into_iter()
                        .map(|t| {
                            json!({"id": display(t.id), "closed": t.closed.is_some(),
                                "title": text(t, "subject").or_else(|| text(t, "name"))})
                        })
                        .collect();
                    json!({"id": display(p.id), "text": text(p, "text"),
                        "effort": step_effort(p), "finished": step_finished(view, p),
                        "dropped": step_dropped(view, p),
                        "tracks": tracks})
                })
                .collect();
            let (d, n, e1, e2) = tally(view, s);
            json!({
                "id": display(s.id),
                "name": text(s, "name"),
                "type": text(s, "type").unwrap_or("software"),
                "status": stored_status(s),
                "effective": effective(view, s),
                "goal": text(s, "goal"),
                "exit": s.fields.get("exit").cloned().unwrap_or_else(|| json!([])),
                "blocked_note": text(s, "blocked_note"),
                "effort": stage_effort(view, s),
                "progress": ratio(e1, e2),
                "steps_done": d,
                "steps_total": n,
                "version": format!("v:{}", s.version),
                "needs": ids(&needs_of(view, s.id)),
                "needed_by": ids(&needed_by(view, s.id)),
                "steps": steps,
            })
        })
        .collect();
    json!({
        "id": display(project.id),
        "name": text(project, "name"),
        "status": text(project, "status").unwrap_or("active"),
        "body": text(project, "body"),
        "version": format!("v:{}", project.version),
        "progress": ratio(ed, et),
        "progress_basis": progress_basis(ed, et),
        "steps_done": pd,
        "steps_total": pt,
        "stages": stages,
    })
}
