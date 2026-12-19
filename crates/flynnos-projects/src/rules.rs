//! The projects plugin's CLU rules (`PJ-n`). TRON runs them at plan time and
//! again under the writer lock; a rule only ever says no, and only to a
//! batch that makes a new violation (F-015 #7), so older records never
//! block unrelated edits.

use crate::kinds::{NEEDS, PROJECT, STAGE, STEP, TRACKS};
use flynnos_items::model::ItemState;
use flynnos_tron::clu::{Check, Hop, ItemId, Look, Mode, Rule, RuleCode, RulePack, Watch, Witness};

const ALL: &[&str] = &[PROJECT, STAGE, STEP];

/// PJ-001: the tree stays whole.
pub const PJ_001: Rule = Rule {
    id: "PJ-001",
    rev: 1,
    says: "A stage sits in a live project and a step in a live stage; a project or stage with live children cannot be voided",
    fix: "void the steps and stages under it in the same plan, or move them first",
    gem: "rules/PJ-001",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: ALL,
        fields: &[],
        links: &[],
        hop: Hop::None,
    },
    check: Check::State(tree_whole),
};

fn tree_whole(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        let live: Vec<ItemId> = l
            .children(id)
            .into_iter()
            .filter(|c| !c.voided)
            .map(|c| c.id)
            .collect();
        return (!live.is_empty()).then(|| Witness::with("", live));
    }
    if it.kind == PROJECT {
        return None;
    }
    // a stage has a project and a step a stage: never loose
    let Some(parent) = l.parent(id) else {
        return Some(Witness::at("parent"));
    };
    parent
        .voided
        .then(|| Witness::with("parent", vec![parent.id]))
}

/// PJ-002: a dependency joins two different stages of one project.
pub const PJ_002: Rule = Rule {
    id: "PJ-002",
    rev: 1,
    says: "Only a stage needs, and only other stages of its own project",
    fix: "link a stage to a stage under the same project, never to itself",
    gem: "rules/PJ-002",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["*"],
        fields: &["parent", "voided"],
        links: &[NEEDS],
        // a stage that moves or goes is also judged through the stages that need it
        hop: Hop::LinkTo(NEEDS),
    },
    check: Check::State(needs_stay_inside),
};

fn needs_stay_inside(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        return None;
    }
    let to = l.links_from(id, NEEDS);
    if to.is_empty() {
        return None;
    }
    // only a stage needs, and only a stage of its own project
    let bad: Vec<ItemId> = if it.kind != STAGE {
        to
    } else {
        to.into_iter()
            .filter(|t| {
                *t == id
                    || l.item(*t)
                        .is_none_or(|o: &ItemState| o.kind != STAGE || o.parent != it.parent)
            })
            .collect()
    };
    (!bad.is_empty()).then(|| Witness::with("", bad))
}

/// PJ-003: only a step tracks work.
pub const PJ_003: Rule = Rule {
    id: "PJ-003",
    rev: 1,
    says: "Only a step tracks tickets, epics, articles or assets, and never itself",
    fix: "add the tracks link from a step (op track)",
    gem: "rules/PJ-003",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["*"],
        fields: &[],
        links: &[TRACKS],
        hop: Hop::None,
    },
    check: Check::State(only_steps_track),
};

fn only_steps_track(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        return None;
    }
    let to = l.links_from(id, TRACKS);
    if to.is_empty() {
        return None;
    }
    (it.kind != STEP || to.contains(&id)).then(|| Witness::with("", to))
}

/// PJ-004: a step done by hand while it tracks an open ticket (FT-1012).
pub const PJ_004: Rule = Rule {
    id: "PJ-004",
    rev: 1,
    says: "A step that tracks an open ticket is done when the ticket closes: its own done flag does not count until then",
    fix: "leave done off and close the ticket, or untrack it",
    gem: "rules/PJ-004",
    code: RuleCode::IllegalState,
    mode: Mode::Shadow,
    watch: Watch {
        kinds: &[STEP],
        fields: &["done"],
        links: &[TRACKS],
        hop: Hop::None,
    },
    check: Check::State(done_but_tracking_open),
};

fn done_but_tracking_open(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != STEP || it.fields.get("done") != Some(&serde_json::json!(true)) {
        return None;
    }
    let open: Vec<ItemId> = l
        .links_from(id, TRACKS)
        .into_iter()
        .filter(|t| {
            flynnos_items::ids::split_id(*t).is_some_and(|(p, _)| p == crate::kinds::TICKET_PREFIX)
                && l.item(*t).is_some_and(|x| x.closed.is_none() && !x.voided)
        })
        .collect();
    (!open.is_empty()).then(|| Witness::with("done", open))
}

/// PJ-005: a stage that needs a deferred stage waits on it for good.
pub const PJ_005: Rule = Rule {
    id: "PJ-005",
    rev: 1,
    says: "A stage that needs a deferred stage stays waiting: a deferred stage is not done",
    fix: "drop the needs link, or move the deferred stage out of deferred",
    gem: "rules/PJ-005",
    code: RuleCode::IllegalState,
    mode: Mode::Shadow,
    watch: Watch {
        kinds: &[STAGE],
        fields: &["status"],
        links: &[NEEDS],
        hop: Hop::LinkTo(NEEDS),
    },
    check: Check::State(needs_a_deferred_stage),
};

fn needs_a_deferred_stage(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != STAGE {
        return None;
    }
    let deferred: Vec<ItemId> = l
        .links_from(id, NEEDS)
        .into_iter()
        .filter(|n| {
            l.item(*n).is_some_and(|x| {
                !x.voided && x.fields.get("status").and_then(|s| s.as_str()) == Some("deferred")
            })
        })
        .collect();
    (!deferred.is_empty()).then(|| Witness::with("needs", deferred))
}

/// The pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "projects",
        rules: vec![PJ_001, PJ_002, PJ_003, PJ_004, PJ_005],
    }
}
