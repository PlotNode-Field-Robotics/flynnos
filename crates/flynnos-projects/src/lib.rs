//! FlynnOS projects (GH #50 and #237; F-041 #3, F-043): the roadmap.
//!
//! The plugin registers with TRON like any other ([`plugin`]):
//! - **kinds** ([`kinds`]): `project` (`PJ-n`), `stage` (`ST-n`, a box of the
//!   flow chart) and `step` (`SP-n`, a piece of work in a stage);
//! - **links**: `needs` (stage to an earlier stage, acyclic) and `tracks`
//!   (step to the ticket, epic, article or asset that does the work);
//! - **rules** ([`rules`]): CLU rules `PJ-n`: the tree stays whole, a stage
//!   needs only stages of its own project, only a step tracks;
//! - **ops** ([`ops`]): `depend`, `undepend`, `track`, `untrack`;
//! - **reads**: computed `effective` (stored status, or `waiting` from the
//!   dependencies), `progress` (finished effort over total effort),
//!   `steps_done`/`steps_total`, `effort_total` on a stage; the `@roadmap`
//!   registry ([`computed::roadmap_of`]).
//!
//! A stage's parent is its project and a step's parent is its stage, so a
//! whole roadmap is one `plan` of `create` ops with `$handles`. The plugin
//! never writes: every change is a plan TRON checks and commits.
#![forbid(unsafe_code)]

pub mod computed;
pub mod gem;
pub mod kinds;
pub mod ops;
pub mod rules;

use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::{FieldMap, KindSpec, LinkType, Problem, Schema};
use kinds::{PROJECT, STAGE, STEP};
use serde_json::{Value, json};
use std::sync::Arc;

pub use gem::REGISTRIES;

/// The projects model as the item store sees it.
pub struct ProjectSchema {
    kinds: Vec<KindSpec>,
    link_types: Vec<LinkType>,
}

impl Default for ProjectSchema {
    fn default() -> Self {
        ProjectSchema {
            kinds: kinds::kind_specs(),
            link_types: vec![
                LinkType {
                    name: kinds::NEEDS.into(),
                    acyclic: true,
                    description: "a stage needs an earlier stage: it waits until that one is done; a loop is refused".into(),
                },
                LinkType {
                    name: kinds::TRACKS.into(),
                    acyclic: false,
                    description: "a step is done by this ticket or epic (done = closed); an article or an asset is shown beside it".into(),
                },
            ],
        }
    }
}

/// The projects plugin, ready for `PluginsBuilder::add`.
pub fn plugin() -> flynnos_tron::Plugin {
    flynnos_tron::Plugin {
        schema: Arc::new(ProjectSchema::default()),
        ops: ops::specs(),
        rules: rules::pack(),
    }
}

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

impl Schema for ProjectSchema {
    fn name(&self) -> &str {
        "projects/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &self.link_types
    }
    fn summary_fields(&self) -> &[&str] {
        &["name", "status"]
    }
    fn summary_fields_of(&self, kind: &str) -> Vec<String> {
        let f: &[&str] = match kind {
            STAGE => &["name", "type", "status"],
            STEP => &["text", "effort", "done"],
            _ => &["name", "status"],
        };
        f.iter().map(|s| (*s).to_owned()).collect()
    }
    fn validate(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        let mut out = Vec::new();
        let blank = |f: &str| {
            fields
                .get(f)
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().is_empty())
        };
        let key = match kind.name.as_str() {
            STEP => "text",
            _ => "name",
        };
        if blank(key) {
            out.push(bad(
                format!("{path}/{key}"),
                format!("{key} must not be blank"),
            ));
        }
        if kind.name == STAGE
            && fields.get("status").and_then(Value::as_str) == Some(kinds::WAITING)
        {
            out.push(
                bad(
                    format!("{path}/status"),
                    "waiting is worked out from needs and is never stored",
                )
                .fix("set status ready, and add the dependency with op depend"),
            );
        }
        out
    }
    fn text_key(&self, kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        let key = if kind.name == STEP { "text" } else { "name" };
        fields.get(key).and_then(Value::as_str).map(str::to_owned)
    }
    fn create_defaults(&self, kind: &KindSpec) -> FieldMap {
        let mut m = FieldMap::new();
        match kind.name.as_str() {
            PROJECT => {
                m.insert("status".into(), json!(kinds::PROJECT_STATUSES[0]));
                m.insert("confirm".into(), json!(kinds::CONFIRM[0]));
            }
            STAGE => {
                m.insert("type".into(), json!(kinds::STAGE_TYPES[0]));
                m.insert("status".into(), json!(kinds::STAGE_STATUSES[0]));
            }
            _ => {}
        }
        m
    }
    fn computed_fields(&self) -> Vec<String> {
        computed::NAMES.iter().map(|s| (*s).to_owned()).collect()
    }
    fn computes(&self, kind: &str, field: &str) -> bool {
        match kind {
            PROJECT => [
                "stages",
                "progress",
                "progress_basis",
                "steps_done",
                "steps_total",
            ]
            .contains(&field),
            STAGE => [
                "effective",
                "progress",
                "progress_basis",
                "steps_done",
                "steps_total",
                "effort_total",
                "needs",
                "needed_by",
                "waiting_on",
                "steps",
            ]
            .contains(&field),
            STEP => ["finished", "dropped", "tracks"].contains(&field),
            _ => false,
        }
    }
    fn computed(&self, view: &View, it: &ItemState, _now: i64) -> FieldMap {
        computed::computed(view, it)
    }
    /// Nothing here is listed: the ticket views list every listed kind and
    /// know only tickets, so projects, stages and steps are read through
    /// `@roadmap` (or `find` with the kind named).
    fn listed(&self, _kind: &str) -> bool {
        false
    }
    /// A done or deferred stage, a done or dropped project and a finished or
    /// dropped step count as closed in a read's state (FT-904). A step is
    /// finished by its tracked tickets when it has any (FT-1592).
    fn settled(&self, view: &View, it: &ItemState) -> bool {
        let status = it.fields.get("status").and_then(Value::as_str);
        match it.kind.as_str() {
            STAGE => matches!(status, Some("done" | "deferred")),
            PROJECT => matches!(status, Some("done" | "dropped")),
            STEP => computed::step_finished(view, it) || computed::step_dropped(view, it),
            _ => false,
        }
    }
    fn registries(&self) -> Vec<String> {
        REGISTRIES.iter().map(|(n, _)| (*n).to_string()).collect()
    }
    fn registry(&self, view: &View, _now: i64, name: &str) -> Option<Value> {
        match name {
            // `@roadmap/PJ-n`: one project (FT-952)
            n if n == "@roadmap" || n.starts_with("@roadmap/") => {
                // `@roadmap/stages`, `@roadmap/PJ-n/stages`: the stages without
                // their steps (FT-952)
                let rest = n.strip_prefix("@roadmap/");
                let (rest, stages_only) = match rest {
                    Some(r) if r.eq_ignore_ascii_case("stages") => (None, true),
                    Some(r) => match r.rsplit_once('/') {
                        Some((p, t)) if t.eq_ignore_ascii_case("stages") => (Some(p), true),
                        _ => (Some(r), false),
                    },
                    None => (None, false),
                };
                let only = rest.map(str::to_ascii_uppercase);
                let projects: Vec<Value> = computed::projects(view)
                    .filter(|p| {
                        only.as_deref().is_none_or(|o| {
                            flynnos_items::ids::display(p.id).eq_ignore_ascii_case(o)
                        })
                    })
                    .map(|p| {
                        let mut r = computed::roadmap_of(view, p);
                        if stages_only
                            && let Some(st) = r.get_mut("stages").and_then(Value::as_array_mut)
                        {
                            for x in st {
                                if let Some(m) = x.as_object_mut() {
                                    m.remove("steps");
                                }
                            }
                        }
                        prune_defaults(&mut r);
                        r
                    })
                    .collect();
                if only.is_some() && projects.is_empty() {
                    return None;
                }
                Some(json!({
                    "count": projects.len(),
                    "projects": projects,
                    "stage_types": kinds::STAGE_TYPES,
                    "stage_statuses": kinds::STAGE_STATUSES,
                    "shown_statuses": "the stage statuses, and waiting for a ready stage whose needs are not all done",
                    "add": "plan {\"ops\":[{\"op\":\"create\",\"kind\":\"project\",\"as\":\"$p\",\"fields\":{\"name\":\"Rover\"}},{\"op\":\"create\",\"kind\":\"stage\",\"as\":\"$s\",\"parent\":\"$p\",\"fields\":{\"name\":\"Chassis\",\"type\":\"hardware\"}},{\"op\":\"create\",\"kind\":\"step\",\"parent\":\"$s\",\"fields\":{\"text\":\"Cut the frame\"}}]}",
                    "depend": "{\"op\":\"depend\",\"stage\":\"ST-2\",\"on\":\"ST-1\"}",
                    "track": "{\"op\":\"track\",\"step\":\"SP-4\",\"item\":\"FT-87\"}"
                }))
            }
            _ => None,
        }
    }
    fn describe(&self) -> String {
        format!(
            "Model {}. Projects PJ-N: name*, status, confirm, body. Stages ST-N (parent a project): name*, type ({}), status ({}), goal, exit[], effort, order, blocked_note; shown status adds waiting (ready + a need not done). Steps SP-N (parent a stage): text*, effort, done. Links: needs (stage to earlier stage, acyclic), tracks (step to FT/epic/article/asset; ticket closed = step done). Ops: depend, undepend, track, untrack; create/update/void for the rest. get @roadmap.",
            self.name(),
            kinds::STAGE_TYPES.join("|"),
            kinds::STAGE_STATUSES.join("|")
        )
    }
}

/// Leave out the keys of a project, its stages and their steps that hold a
/// default: null, false or an empty list (FT-952). A reader treats a missing
/// key as that default; the rows get much shorter.
pub(crate) fn prune_defaults(project: &mut Value) {
    fn strip(o: &mut Value) {
        if let Some(m) = o.as_object_mut() {
            m.retain(|_, v| {
                !(v.is_null()
                    || *v == Value::Bool(false)
                    || v.as_array().is_some_and(Vec::is_empty))
            });
        }
    }
    strip(project);
    if let Some(stages) = project.get_mut("stages").and_then(Value::as_array_mut) {
        for st in stages {
            if let Some(steps) = st.get_mut("steps").and_then(Value::as_array_mut) {
                for sp in steps {
                    strip(sp);
                }
            }
            strip(st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_stays_small() {
        let d = ProjectSchema::default().describe();
        assert!(d.len() < 900, "describe is {} bytes", d.len());
    }

    #[test]
    fn registries_match_the_gem_list() {
        let s = ProjectSchema::default();
        let v = View::default();
        for n in s.registries() {
            assert!(s.registry(&v, 0, &n).is_some(), "{n}");
        }
    }
}
