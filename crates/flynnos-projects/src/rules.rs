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

/// The pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "projects",
        rules: vec![PJ_001, PJ_002, PJ_003],
    }
}
