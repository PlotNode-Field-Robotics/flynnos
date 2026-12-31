//! The tickets plugin's CLU rules (`TK-n`). TRON runs them at plan time and
//! again under the writer lock; a rule only ever says no, and only to a
//! batch that makes a new violation (F-015 #7), so older records never
//! block unrelated edits.

use crate::computed::status_of;
use crate::kinds::{self, CATEGORY_KIND, CATEGORY_PREFIX, Group, UNSORTED};
use crate::standing;
use flynnos_items::model::ItemState;
use flynnos_tron::clu::{
    Change, Check, Hop, ItemId, Look, Mode, Role, Rule, RuleCode, RulePack, Watch, Witness,
    prefix_of,
};
use serde_json::Value;

/// Every ticket kind (not the category record).
pub const TICKETS: &[&str] = &[
    "idea",
    "task",
    "chore",
    "errand",
    "maintenance",
    "purchase",
    "build",
    "bug",
    "question",
    "epic",
];

const fn watch(kinds: &'static [&'static str], fields: &'static [&'static str]) -> Watch {
    Watch {
        kinds,
        fields,
        links: &[],
        hop: Hop::None,
    }
}

fn group(it: &ItemState) -> Option<Group> {
    let d = kinds::def(&it.kind)?;
    status_of(it).and_then(|s| d.group_of(s))
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

/// TK-001: a ticket is closed exactly when its status is in the done or
/// canceled group. `close` and `reopen` move both together.
pub const TK_001: Rule = Rule {
    id: "TK-001",
    rev: 1,
    says: "A ticket's status is done or canceled exactly when the ticket is closed",
    fix: "finish it with close (status picks the done or canceled status) and bring it back with reopen; update only moves between open statuses",
    gem: "rules/TK-001",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(TICKETS, &["status", "closed", "kind"]),
    check: Check::State(status_matches_closed),
};

fn status_matches_closed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        return None;
    }
    let finished = group(it)?.finished();
    (finished != it.closed.is_some()).then(|| Witness::at("status"))
}

/// TK-002: a waiting ticket says what it waits on (§4.1).
pub const TK_002: Rule = Rule {
    id: "TK-002",
    rev: 1,
    says: "A ticket in a waiting status needs waiting_on",
    // FT-554: the fix is a valid op fragment the caller can paste
    fix: "add waiting_on in the same set, e.g. \"set\":{\"status\":\"waiting\",\"waiting_on\":\"owner\"}; owner (or owner: <what>) means it needs Flynn, though not on a parked idea (to ask him a question use op ask {subject, choices, on}), else part, weather, agent:<name> or a short note",
    gem: "rules/TK-002",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(TICKETS, &["status", "waiting_on", "kind"]),
    check: Check::State(waiting_needs_waiting_on),
};

fn waiting_needs_waiting_on(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.closed.is_some() || group(it)? != Group::Waiting {
        return None;
    }
    // an asked question waits on the owner by what it is (§11.1)
    if it.kind == "question" && status_of(it) == Some("asked") {
        return None;
    }
    text(it, "waiting_on")
        .is_none_or(|w| w.trim().is_empty())
        .then(|| Witness::at("waiting_on"))
}

/// TK-003: maintenance is about an asset (§4.2). Enforced since the assets
/// plugin registers `AS-n` (Flynn, 2026-12-06, #216): a new or changed
/// maintenance ticket needs an `about` link to an asset. Older tickets that
/// break it never block unrelated edits (F-015 #7).
pub const TK_003: Rule = Rule {
    id: "TK-003",
    rev: 2,
    says: "A maintenance ticket needs an about link to an asset",
    fix: "add the link in the same op: \"links\":[{\"type\":\"about\",\"to\":\"AS-n\"}] on create, or {\"op\":\"link\",\"from\":\"FT-n\",\"type\":\"about\",\"to\":\"AS-n\"} beside an update; find the asset with find {\"kinds\":[\"asset\"],\"text\":\"...\"}, or use another kind (task, chore)",
    gem: "rules/TK-003",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&["maintenance"], &[]),
    check: Check::State(maintenance_about_asset),
};

fn maintenance_about_asset(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.closed.is_some() || it.kind != "maintenance" {
        return None;
    }
    let ok = l
        .links_from(id, "about")
        .into_iter()
        .any(|x| prefix_of(x).as_deref() == Some("AS"));
    (!ok).then(|| Witness::at(""))
}

// TK-004 is retired: F-025 (only the owner writes a question's answer, by
// every path) is enforced once, in the planner (`answer_is_the_owners`,
// #128), for every model that declares questions.

/// TK-005: a ticket's category is `unsorted` or a live category (§4.4).
pub const TK_005: Rule = Rule {
    id: "TK-005",
    rev: 1,
    says: "A ticket's category is unsorted or a category in @categories that is not archived",
    fix: "pick a code from get @categories, or add one first with add_category",
    gem: "rules/TK-005",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(TICKETS, &["category", "kind"]),
    check: Check::State(category_is_live),
};

fn live_category<'a>(l: &Look<'a>, code: &str) -> Option<&'a ItemState> {
    l.items_with_prefix(CATEGORY_PREFIX).into_iter().find(|c| {
        !c.voided
            && text(c, "code") == Some(code)
            && c.fields.get("archived").and_then(Value::as_bool) != Some(true)
    })
}

fn category_is_live(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || !kinds::is_ticket(&it.kind) {
        return None;
    }
    match text(it, "category") {
        None => None,
        Some(c) if c == UNSORTED => None,
        Some(c) => live_category(l, c)
            .is_none()
            .then(|| Witness::at("category")),
    }
}

/// TK-006: closing as a duplicate names what it duplicates (§3).
pub const TK_006: Rule = Rule {
    id: "TK-006",
    rev: 1,
    says: "A ticket closed as a duplicate needs a duplicates link to the one it repeats",
    fix: "add {\"op\":\"link\",\"from\":\"FT-n\",\"type\":\"duplicates\",\"to\":\"FT-m\"} in the same plan",
    gem: "rules/TK-006",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: TICKETS,
        fields: &["closed"],
        links: &["duplicates"],
        hop: Hop::None,
    },
    check: Check::State(duplicate_names_original),
};

fn duplicate_names_original(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    let dup = it
        .closed
        .as_ref()
        .is_some_and(|c| c.resolution.as_deref() == Some("duplicate"));
    (dup && !it.voided && l.links_from(id, "duplicates").is_empty())
        .then(|| Witness::at("resolution"))
}

const CATS: &[&str] = &[CATEGORY_KIND];

/// TK-010: top-level categories are the owner's (§4.4, F-012 #3).
pub const TK_010: Rule = Rule {
    id: "TK-010",
    rev: 1,
    says: "Only the owner adds a top-level category; agents may add second-level ones (area.sub)",
    fix: "add it under an existing area (code area.sub), or ask the owner for a new area",
    gem: "rules/TK-010",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CATS, &[]),
    check: Check::State(top_level_by_owner),
};

fn top_level_by_owner(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if l.before(id).is_some() || l.role() == Role::Owner || it.voided {
        return None;
    }
    let code = text(it, "code")?;
    kinds::parent_code(code)
        .is_none()
        .then(|| Witness::at("code"))
}

/// TK-011: a second-level category sits under a live top-level one.
pub const TK_011: Rule = Rule {
    id: "TK-011",
    rev: 1,
    says: "A second-level category (area.sub) needs its area as a live category",
    fix: "use an area from get @categories, or ask the owner to add the area",
    gem: "rules/TK-011",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CATS, &["code", "voided", "archived"]),
    check: Check::State(sub_has_area),
};

fn sub_has_area(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    // an archived sub needs no live area (archiving an area takes its subs)
    if it.voided || it.fields.get("archived").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let area = kinds::parent_code(text(it, "code")?)?;
    live_category(l, area)
        .is_none()
        .then(|| Witness::at("code"))
}

/// TK-014: archiving, unarchiving, voiding or restoring a top-level
/// category (an area) is the owner's, like adding one (F-012 #3); agents
/// may archive `area.sub`.
pub const TK_014: Rule = Rule {
    id: "TK-014",
    rev: 1,
    says: "Only the owner archives, unarchives, voids or restores a top-level category",
    fix: "ask the owner; agents may archive second-level categories (area.sub)",
    gem: "rules/TK-014",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CATS, &["archived", "voided"]),
    check: Check::State(area_archive_by_owner),
};

fn area_archive_by_owner(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let it = l.item(id)?;
    let before = l.before(id)?;
    kinds::parent_code(text(it, "code")?)
        .is_none()
        .then_some(())?;
    let arch = |x: &ItemState| x.fields.get("archived").and_then(Value::as_bool) == Some(true);
    if it.voided != before.voided {
        return Some(Witness::at(""));
    }
    (arch(it) != arch(before)).then(|| Witness::at("archived"))
}

/// TK-012: category codes are unique.
pub const TK_012: Rule = Rule {
    id: "TK-012",
    rev: 1,
    says: "A category code is used once",
    fix: "use the existing category, or pick another code",
    gem: "rules/TK-012",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CATS, &["code", "voided"]),
    check: Check::State(code_unique),
};

fn code_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        return None;
    }
    let code = text(it, "code")?;
    let others: Vec<ItemId> = l
        .items_with_prefix(CATEGORY_PREFIX)
        .into_iter()
        .filter(|c| c.id != id && !c.voided && text(c, "code") == Some(code))
        .map(|c| c.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("code", others))
}

/// TK-013: a category code never changes (labels can).
pub const TK_013: Rule = Rule {
    id: "TK-013",
    rev: 1,
    says: "A category's code never changes; only its label can",
    fix: "change label instead, or add a new category and archive this one",
    gem: "rules/TK-013",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CATS, &["code"]),
    check: Check::State(code_fixed),
};

fn code_fixed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let now = text(l.item(id)?, "code");
    let was = l.before(id).and_then(|b| text(b, "code"));
    (was.is_some() && now != was).then(|| Witness::at("code"))
}

/// TK-015 (F-026): an unanswered question is finished as answered (or
/// closed done) only by the owner. Agents may still cancel it (TK-016).
pub const TK_015: Rule = Rule {
    id: "TK-015",
    rev: 1,
    says: "Only the owner marks a question with no answer as answered or done, or changes its kind",
    fix: "only the owner answers it or closes it again; to drop it, close it as canceled with a reason",
    gem: "rules/TK-015",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&["question"], &["status", "closed", "answer", "kind"]),
    check: Check::State(unanswered_done_by_owner),
};

fn unanswered_done_by_owner(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let it = l.item(id)?;
    // judged on the kind it had before the batch too: a kind change out of
    // an unanswered question would let it be closed done as something else
    let was_unanswered_q = l.before(id).is_some_and(|b| {
        b.kind == "question" && !b.fields.contains_key("answer") && b.closed.is_none()
    });
    if was_unanswered_q && it.kind != "question" {
        return Some(Witness::at("kind"));
    }
    if it.voided || it.kind != "question" || it.fields.contains_key("answer") {
        return None;
    }
    let done = crate::computed::group_of(it) == Some(Group::Done);
    done.then(|| Witness::at("status"))
}

/// TK-016 (F-026): a non-owner closes an unanswered question only with a
/// reason, as KR-001 asks for an owner-set field (TK-015 leaves it only the
/// canceled close).
pub const TK_016: Rule = Rule {
    id: "TK-016",
    rev: 1,
    says: "Closing or voiding a question with no answer needs a short reason unless the owner does it",
    fix: "add \"reason\": \"why\" to the op; it is recorded with the change",
    gem: "rules/TK-016",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&["question"], &["closed", "voided"]),
    check: Check::Change(unanswered_close_needs_reason),
};

fn unanswered_close_needs_reason(c: &Change<'_>) -> Option<Witness> {
    if c.role == Role::Owner || !matches!(c.field, "closed" | "voided") {
        return None;
    }
    let blank = c.reason.is_none_or(|r| r.trim().is_empty());
    if !blank {
        return None;
    }
    // the kind before the batch, or the kind it is created with in it (a
    // question created and canceled in one batch is judged the same; it
    // cannot carry an answer, which is the owner's alone)
    let ends = match c.before.items.get(&c.item) {
        Some(it) => {
            it.kind == "question"
                && !it.fields.contains_key("answer")
                && match c.field {
                    "closed" => it.closed.is_none(),
                    _ => !it.voided,
                }
        }
        None => c.created_kind == Some("question"),
    };
    ends.then(|| Witness::at("reason"))
}

/// What a question that holds the owner's answer keeps: what was asked,
/// the options and pick he answered, his answer, and where it came from.
const ANSWERED_KEPT: &[&str] = &[
    "answer",
    "subject",
    "body",
    "choices",
    "recommendation",
    "import_key",
    "import_hash",
];

/// TK-017 (FT-1076): a question that holds the owner's answer is his
/// record. Nobody else voids it, retypes it, or changes its answer, subject,
/// body, choices, recommendation or import marks; it may still be closed,
/// reopened, tagged or linked, and anyone may comment.
pub const TK_017: Rule = Rule {
    id: "TK-017",
    rev: 1,
    says: "Only the owner voids or retypes a question that holds his answer, or changes its answer, subject, body, choices, recommendation or import marks",
    fix: "leave the question as it is: comment on it, or ask a new question that links to it",
    gem: "item-kind/question",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    // any change at all: a void, a kind change, a field of ANSWERED_KEPT
    watch: watch(&["question"], &[]),
    check: Check::State(answered_question_is_the_owners),
};

fn answered_question_is_the_owners(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let b = l.before(id)?;
    let answered = b
        .fields
        .get("answer")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    if b.kind != "question" || b.voided || !answered {
        return None;
    }
    let a = l.item(id)?;
    if a.voided {
        return Some(Witness::at("voided"));
    }
    if a.kind != b.kind {
        return Some(Witness::at("kind"));
    }
    ANSWERED_KEPT
        .iter()
        .copied()
        .find(|f| b.fields.get(*f) != a.fields.get(*f))
        .map(Witness::at)
}

/// TK-018 (FT-1126, FT-1152, Bosun): a ticket tagged security does not go to
/// backlog, and does not lose the security tag, unless the owner does it.
/// Security follow-ups stay out of the backlog (only bugs also get the 48
/// hour due date, F-102). It judges the state after
/// the batch against the state before, so it holds however the change
/// arrives: a status update, a `tag`/`untag` op, a tags update, or tags and
/// status changed in one update.
pub const TK_018: Rule = Rule {
    id: "TK-018",
    rev: 2,
    says: "Only the owner moves a ticket tagged security to backlog, or takes the security tag off it",
    fix: "keep the tag and finish it by its due date, or ask the owner to move it to backlog or drop the tag",
    gem: "rules/TK-018",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(TICKETS, &["status", "tags"]),
    check: Check::State(security_kept_by_non_owner),
};

fn has_security_tag(it: &ItemState) -> bool {
    it.fields
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|t| t.iter().any(|x| x.as_str() == Some(crate::SECURITY_TAG)))
}

fn security_kept_by_non_owner(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let a = l.item(id)?;
    let before = l.before(id).filter(|b| !b.voided);
    let was_tagged = before.is_some_and(has_security_tag);
    let is_tagged = has_security_tag(a);
    if was_tagged && !is_tagged && !a.voided {
        return Some(Witness::at("tags"));
    }
    // a new ticket starts in backlog by default, so a create is not a move
    // (a security bug also gets its 48 hour due date, FT-1126)
    let before = before?;
    let to_backlog = group(a) == Some(Group::Backlog) && group(before) != Some(Group::Backlog);
    ((was_tagged || is_tagged) && to_backlog).then(|| Witness::at("status"))
}

/// TK-019 (A6): an agent only says so. `ran` and `seen` are FlynnOS's words
/// and `confirmed` is Flynn's, on `known` and on an acceptance line alike,
/// so an agent's update cannot type one (as `return_work` refuses it too).
pub const TK_019: Rule = Rule {
    id: "TK-019",
    rev: 1,
    says: "An agent says how it knows only as said; ran and seen are written by FlynnOS and confirmed is Flynn's (refusal approved by Flynn 2026-12-30); what they wrote stands until a reopen",
    fix: "send how said (or leave how out) and put what shows it in ref",
    gem: "rules/TK-019",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(TICKETS, &["known", "acceptance"]),
    check: Check::Change(agent_update_only_says),
};

/// TK-020: the same on an item made in this batch, as a warning only: the
/// close writes `said` and the reads judge by who wrote
/// ([`crate::standing`]), so the typed word counts for nothing.
pub const TK_020: Rule = Rule {
    id: "TK-020",
    rev: 1,
    says: "A new ticket an agent makes says how it knows only as said",
    fix: "send how said (or leave how out) and put what shows it in ref",
    gem: "rules/TK-020",
    code: RuleCode::NotPermitted,
    mode: Mode::Shadow,
    watch: watch(TICKETS, &["known", "acceptance"]),
    check: Check::Change(agent_create_only_says),
};

fn agent_update_only_says(c: &Change<'_>) -> Option<Witness> {
    // on a create only `confirmed`, which is Flynn's word, is refused
    let confirmed = |v: &Value| v.get("how").and_then(Value::as_str) == Some("confirmed");
    agent_only_says(c).filter(|_| {
        c.created_kind.is_none()
            || c.value.is_some_and(|v| {
                confirmed(v) || v.as_array().is_some_and(|a| a.iter().any(confirmed))
            })
    })
}

fn agent_create_only_says(c: &Change<'_>) -> Option<Witness> {
    agent_only_says(c).filter(|_| c.created_kind.is_some())
}

fn agent_only_says(c: &Change<'_>) -> Option<Witness> {
    if c.role.gate() != Role::Agent || c.writer_is_flynn {
        return None;
    }
    let item = c.before.items.get(&c.item);
    // a closed item here is being reopened by this batch: nothing stands
    let open = item.filter(|it| it.closed.is_none());
    let how = |v: &Value| v.get("how").and_then(Value::as_str).map(str::to_owned);
    let stronger = |v: &Value| how(v).is_some_and(|h| h != "said");
    let broken = match c.field {
        "known" => {
            let held = open.and_then(|it| it.fields.get("known"));
            let typed = c
                .value
                .is_some_and(|v| stronger(v) && held.and_then(how) != how(v));
            let changed = open.is_some_and(|it| {
                held.is_some_and(stronger)
                    && c.value != held
                    && standing::vouched_known(c.before, it)
            });
            typed || changed
        }
        "acceptance" => {
            let list = |v: Option<&Value>| v.and_then(Value::as_array).cloned().unwrap_or_default();
            let old = list(item.and_then(|it| it.fields.get("acceptance")));
            let new = list(c.value);
            let text = |v: &Value| v.get("text").and_then(Value::as_str).map(str::to_owned);
            // the old line `o` is still there as `n`: a typo may be fixed,
            // but not under `confirmed`
            let kept = |o: &Value, n: &Value, texts: &[&str]| {
                standing::same_but_text(o, n)
                    && (text(o) == text(n)
                        || (how(o).as_deref() != Some("confirmed")
                            && text(o)
                                .zip(text(n))
                                .is_some_and(|(a, b)| standing::one_edit(&a, &b))
                            && text(n)
                                .is_some_and(|b| texts.iter().any(|a| standing::one_edit(a, &b)))))
            };
            let mut lost = false;
            let mut carried = vec![false; new.len()];
            for o in old.iter().filter(|o| stronger(o)) {
                let Some(it) = item else { break };
                let texts = standing::vouched_texts(c.before, it, o);
                let found = (0..new.len())
                    .filter(|&i| !carried[i] && kept(o, &new[i], &texts))
                    .min_by_key(|&i| text(&new[i]) != text(o));
                if let Some(i) = found {
                    carried[i] = true;
                } else if open.is_some() && !texts.is_empty() {
                    lost = true;
                }
            }
            // a line that already held that word is only being carried along
            lost || new.iter().enumerate().any(|(i, n)| {
                stronger(n)
                    && !carried[i]
                    && !old.iter().any(|o| text(o) == text(n) && how(o) == how(n))
            })
        }
        _ => false,
    };
    broken.then(|| Witness::at(c.field))
}

/// The tickets plugin's rule pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "tickets",
        rules: vec![
            TK_001, TK_002, TK_003, TK_005, TK_006, TK_010, TK_011, TK_012, TK_013, TK_014, TK_015,
            TK_016, TK_017, TK_018, TK_019, TK_020,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::View;

    /// TK-016 judges a question created in the same batch by the kind it is
    /// created with (no plan op can close a handle today; this covers any
    /// path that does).
    #[test]
    fn a_question_created_and_closed_in_one_batch_needs_a_reason() {
        let before = View::default();
        let c = |reason: Option<&'static str>, kind: Option<&'static str>| Change {
            before: &before,
            item: 7,
            field: "closed",
            link: None,
            role: Role::Agent,
            writer_is_flynn: false,
            reason,
            created_kind: kind,
            value: None,
        };
        assert!(unanswered_close_needs_reason(&c(None, Some("question"))).is_some());
        assert!(unanswered_close_needs_reason(&c(Some("why"), Some("question"))).is_none());
        assert!(unanswered_close_needs_reason(&c(None, Some("task"))).is_none());
        let owner = Change {
            role: Role::Owner,
            ..c(None, Some("question"))
        };
        assert!(unanswered_close_needs_reason(&owner).is_none());
    }
}
