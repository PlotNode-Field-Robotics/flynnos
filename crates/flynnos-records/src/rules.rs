//! The records' CLU rules (`RC-n`, Stage 3 WP-B).
//!
//! These are what stops an agent from writing its own rules. A rule or an
//! instruction (Class 2) is **proposed** until the owner confirms it, and it
//! reaches the brief only when it is `live`, its `confirmed_hash` matches its
//! content, and the owner role wrote that hash. Every check here is a CLU
//! rule, so it holds on every write path alike: a plugin op, a core `update`
//! with `set` on a protected field, a `for_each`, an `undo` that puts a value
//! back, and the MWS batches all reach the same judge, which sees the
//! writer's role from TRON and never from the request.
//!
//! | rule | says |
//! |---|---|
//! | RC-001 | `state` becomes `confirmed`, `live` or `retired` only by the owner (one exception: `switch_live`) |
//! | RC-002 | a non-owner edit of a confirmed or live record drops it to `proposed` |
//! | RC-003 | `confirmed_hash` and `confirm_note` are written only by the owner |
//! | RC-004 | a confirmed or live record's hash matches its content |
//! | RC-005 | a retired record names the decision that retired it |
//! | RC-006 | a project is confirmed only by the owner |
//! | RC-007 | a non-owner cannot pull a live record back quietly; a safety rule is the owner's alone |
//! | RC-008 | a non-owner cannot void, close or retype a confirmed, live or retired record |
//! | RC-009 | only an importer changes the import key or hash of a confirmed, live or retired record |
//! | RC-010 | a decision's `words` never change once set |
//! | RC-011 | a decided decision says when and has its words, a words article or a source |
//! | RC-012 | only the owner writes or lowers an `owner` / `owner_confirmed` label |
//! | RC-013 | `words` come with their `words_label` |
//! | RC-015 | `words_label` becomes `relayed_form_yes` only by the server's form write (role `agent_form`) |
//! | RC-014 | a legacy decision comes only from an importer (or the owner) and is never changed after; a checkpoint is never changed, but the owner, or its writer within the undo window, may void it |
//! | RC-016 | a decided decision is the owner's record: only he (or an importer) voids, closes, retypes or changes it, its addenda, reading and tags aside |
//! | RC-020 | a rule's `code` is unique (an instruction's, within its file) |
//! | RC-021 | a rule's `scope` is `all`, `code`, `pm` or a live project id |
//! | RC-022 | a safety rule never expires (no `review_on`) |
//! | RC-023 | a `code` never changes |
//! | RC-030 | a procedure's digest is the digest of its name, version, focus_on and files |
//! | RC-031 | every file of a procedure is a blob this ledger recorded, at its size |
//! | RC-032 | a live or retired procedure's content never changes, by anyone |
//! | RC-033 | a procedure's name and version name one record |
//! | RC-034 | `proposed_by` is the creating writer's agent and never changes; `confirmed_by` is the owner's |
//! | RC-035 | a non-owner's procedure version is at most one past the highest of its name |
//! | RC-036 | a live or retired procedure changes only by the owner, and he only retires a live one |
//! | RC-040 | only the owner makes a screen `ready`; a non-owner never changes a ready screen's identity while it stays `ready` (open, closed or voided), and never flips a ready device into or out of being a screen |
//! | RC-041 | a device's fields fit its reach: pin and player only on a screen, no login or host keys on one, a ready screen has both |
//! | RC-042 | only Flynn makes an SSH device ready (the owner, or the device tool's accept writing its two shapes); nobody else changes a ready one's addresses, login, host keys or port, or voids it |
//! | RC-050 | Flynn's note keeps his words: nobody else changes its title or body (a tick box's mark aside, FT-868), retypes or voids it (RL-18) |
//! | RC-051 | only Flynn pins or unpins a note |
//! | RC-052 | only Flynn writes a note's `owner` label, or changes one |
//! | RC-053 | only Flynn writes a note's `source` as `portal` or `capture`, or changes one; an agent's is `mcp` |
//!
//! A procedure (Stage 4) is Class 2 like a rule: RC-001..008 hold for it,
//! its `confirmed_hash` being the full manifest digest ([`content_hash`]).

use crate::kinds::{
    CHECKPOINT, DECISION, DEVICE, INSTRUCTION, LEGACY_DECISION, NOTE, PROCEDURE, RULE,
};
use flynnos_items::canon;
use flynnos_items::model::ItemState;
use flynnos_items::schema::FieldMap;
use flynnos_tron::clu::{
    Change, Check, Hop, ItemId, Look, Mode, Role, Rule, RuleCode, RulePack, Watch, Witness,
    prefix_of,
};
use flynnos_tron::undo::{INSTRUCTION_CONFIRMED, PROCEDURE_CONFIRMED};
use serde_json::Value;

/// The agents (the door's `--agent`) that may bring in a newer import of a
/// record. This is the default; the service replaces it with
/// `[records] import_agents` at start ([`set_import_agents`], FT-164).
pub const IMPORT_AGENTS: &[&str] = &["copy", "importer"];

static CONFIGURED_IMPORT_AGENTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Set the import agents from config. Once per process (the first call wins);
/// a process that never calls it uses [`IMPORT_AGENTS`].
pub fn set_import_agents(agents: Vec<String>) {
    let _ = CONFIGURED_IMPORT_AGENTS.set(agents);
}

fn is_import_agent(agent: &str) -> bool {
    match CONFIGURED_IMPORT_AGENTS.get() {
        Some(list) => list.iter().any(|a| a == agent),
        None => IMPORT_AGENTS.contains(&agent),
    }
}

/// Whether the batch's writer is an importer. The agent is the one TRON
/// names for the door (`--agent`), never a request field.
fn by_importer(l: &Look<'_>) -> bool {
    is_import_agent(l.agent())
}

/// The Class 2 kinds the confirm path protects.
const CLASS2: &[&str] = &[RULE, INSTRUCTION, PROCEDURE];

const fn watch(
    kinds: &'static [&'static str],
    fields: &'static [&'static str],
    links: &'static [&'static str],
) -> Watch {
    Watch {
        kinds,
        fields,
        links,
        hop: Hop::None,
    }
}

fn text<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
    it.fields.get(f).and_then(Value::as_str)
}

fn present(it: &ItemState, f: &str) -> bool {
    text(it, f).is_some_and(|s| !s.trim().is_empty())
}

/// The state of a Class 2 record; a record with none is `proposed`.
fn state_of(it: &ItemState) -> &str {
    text(it, "state").unwrap_or("proposed")
}

/// Confirmed by the owner (live now, or waiting for its switch).
fn is_confirmed(s: &str) -> bool {
    matches!(s, "confirmed" | "live")
}

fn owned_label(s: &str) -> bool {
    matches!(s, "owner" | "owner_confirmed")
}

/// The fields whose change drops a confirmed record back to `proposed`: the
/// hashed content, and the ones a served row shows (`decisions` gives its
/// `src`) or that decide when it goes live. The lists are TRON's
/// ([`flynnos_tron::undo`]), which an undo is judged by too.
fn gated(kind: &str) -> &'static [&'static str] {
    flynnos_tron::undo::confirmed_fields(kind).unwrap_or(INSTRUCTION_CONFIRMED)
}

/// A procedure's content: what the owner confirmed and the brief and
/// `@skill` serve. It never changes once the procedure is live (RC-032).
fn changed_field(before: &ItemState, after: &ItemState) -> Option<&'static str> {
    gated(&after.kind)
        .iter()
        .copied()
        .find(|f| before.fields.get(*f) != after.fields.get(*f))
}

/// The content hash a record is confirmed under: `c-` and the first 8 hex
/// digits of the SHA-256 of the canonical JSON (RFC 8785) of
/// `{code, text, strength, scope}` for a rule, with `applies_to` when the rule
/// has one, and `{file, code, md}` for an instruction. For a procedure it is
/// the full manifest digest ([`crate::procedure::digest_of`]). `None` for another kind or when a field
/// is missing. The owner's `confirm` writes it; `RC-004` and the brief's rule
/// source check it.
pub fn content_hash(kind: &str, fields: &FieldMap) -> Option<String> {
    let names: &[&str] = match kind {
        RULE => &["code", "text", "strength", "scope"],
        INSTRUCTION => &["file", "code", "md"],
        PROCEDURE => return crate::procedure::digest_of(fields),
        _ => return None,
    };
    let mut o = serde_json::Map::new();
    for n in names {
        o.insert((*n).to_owned(), fields.get(*n)?.clone());
    }
    // where a rule applies is the owner's too; a rule without it hashes as it
    // did before there was such a field, so its confirmation stands
    if kind == RULE
        && let Some(a) = fields.get("applies_to")
    {
        o.insert("applies_to".to_owned(), a.clone());
    }
    let h = canon::hash_value(&Value::Object(o));
    Some(format!("c-{}", &h[..8]))
}

// ---------------------------------------------------------------- Class 2

/// What an edit by anyone but the owner takes off a record in the same
/// write (FT-2026): when a confirmed field changes and the record is not
/// confirmed or live after it, his words of the yes (`confirm_note`) and the
/// owner's label would stand beside text he never read. History keeps them.
pub(crate) fn retract(kind: &str, was: &FieldMap, now: &mut FieldMap) {
    if !CLASS2.contains(&kind)
        || matches!(
            now.get("state").and_then(Value::as_str),
            Some("confirmed" | "live")
        )
        || !gated(kind).iter().any(|f| was.get(*f) != now.get(*f))
    {
        return;
    }
    now.remove("confirm_note");
    if now
        .get("label")
        .and_then(Value::as_str)
        .is_some_and(owned_label)
    {
        now.remove("label");
    }
}

/// RC-001: only the owner makes a record confirmed, live or retired.
pub const RC_001: Rule = Rule {
    id: "RC-001",
    rev: 2,
    says: "Only the owner confirms, goes live or retires a rule, an instruction or a procedure",
    fix: "leave state as proposed and ask the owner to confirm; a confirmed on_switch record goes live with switch_live and a reason",
    gem: "rules/RC-001",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["state"], &[]),
    check: Check::Change(state_is_the_owners),
};

fn state_is_the_owners(c: &Change<'_>) -> Option<Witness> {
    if c.field != "state" || c.role == Role::Owner {
        return None;
    }
    let to = c.value.and_then(Value::as_str).unwrap_or("proposed");
    if !matches!(to, "confirmed" | "live" | "retired") {
        // going back to proposed is RC-007's
        return None;
    }
    // the one exception: the owner already confirmed it for the switch, and
    // anyone but a connector flips it, with a reason
    let waiting = c.before.items.get(&c.item).is_some_and(|b| {
        CLASS2.contains(&b.kind.as_str())
            && text(b, "state") == Some("confirmed")
            && text(b, "goes_live") == Some("on_switch")
    });
    let why = c.reason.is_some_and(|r| !r.trim().is_empty());
    let flip = to == "live" && waiting && why && c.role != Role::Connector;
    (!flip).then(|| Witness::at("state"))
}

/// RC-002: an edit of a confirmed or live record by anyone but the owner
/// puts it back to proposed in the same batch.
pub const RC_002: Rule = Rule {
    id: "RC-002",
    rev: 3,
    says: "A confirmed or live rule or instruction changes only by the owner, or goes back to proposed with the edit",
    fix: "set state to proposed in the same update; the owner confirms the new text",
    gem: "rules/RC-002",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(
        CLASS2,
        &[
            "state",
            "code",
            "text",
            "strength",
            "scope",
            "decisions",
            "goes_live",
            "applies_to",
            "file",
            "md",
            "name",
            "version",
            "files",
            "digest",
            "focus_on",
            "confirm_note",
            "label",
        ],
        &[],
    ),
    check: Check::State(edit_drops_to_proposed),
};

fn edit_drops_to_proposed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let (b, a) = (l.before(id)?, l.item(id)?);
    if !CLASS2.contains(&b.kind.as_str()) {
        return None;
    }
    // his words and label come off only with the edit that makes them stale
    let stale = a.kind == b.kind && !is_confirmed(state_of(a)) && changed_field(b, a).is_some();
    let note = b.fields.contains_key("confirm_note") && !a.fields.contains_key("confirm_note");
    let label = text(b, "label").is_some_and(owned_label) && !a.fields.contains_key("label");
    if !stale && (note || label) {
        return Some(Witness::at(if note { "confirm_note" } else { "label" }));
    }
    if !is_confirmed(state_of(b)) || !is_confirmed(state_of(a)) {
        return None;
    }
    changed_field(b, a).map(Witness::at)
}

/// RC-003: `confirmed_hash` and `confirm_note` (the owner's words of the
/// yes) are the owner's fields.
pub const RC_003: Rule = Rule {
    id: "RC-003",
    rev: 4,
    says: "Only the owner writes confirmed_hash and confirm_note",
    fix: "leave confirmed_hash and confirm_note alone; the owner's confirm writes them",
    gem: "rules/RC-003",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["confirmed_hash", "confirm_note"], &[]),
    check: Check::Change(hash_is_the_owners),
};

fn hash_is_the_owners(c: &Change<'_>) -> Option<Witness> {
    let field = ["confirmed_hash", "confirm_note"]
        .into_iter()
        .find(|f| *f == c.field)?;
    // taking the note off is RC-002's to judge: only with a stale edit
    if field == "confirm_note" && c.value.is_none() && c.created_kind.is_none() {
        return None;
    }
    (c.role != Role::Owner).then(|| Witness::at(field))
}

/// RC-004: what is confirmed is what was read: the hash matches the content.
pub const RC_004: Rule = Rule {
    id: "RC-004",
    rev: 3,
    says: "A confirmed or live rule or instruction carries the hash of its current content",
    fix: "an edit of a live rule or instruction needs a new confirm, and nobody types the hash: send the edit with state proposed, then run the owner's confirm on it (it writes the hash and takes it live again)",
    gem: "rules/RC-004",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(
        CLASS2,
        &[
            "state",
            "confirmed_hash",
            "code",
            "text",
            "strength",
            "scope",
            "applies_to",
            "file",
            "md",
            "name",
            "files",
        ],
        &[],
    ),
    check: Check::State(hash_matches),
};

fn hash_matches(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.voided || !CLASS2.contains(&a.kind.as_str()) || !is_confirmed(state_of(a)) {
        return None;
    }
    let want = content_hash(&a.kind, &a.fields);
    (want.is_none() || want.as_deref() != text(a, "confirmed_hash"))
        .then(|| Witness::at("confirmed_hash"))
}

/// RC-005: a retired record says which decision retired it.
pub const RC_005: Rule = Rule {
    id: "RC-005",
    rev: 2,
    says: "A retired rule or instruction names the decision that retired it (retired_by)",
    fix: "use the retire op with by: the decision id",
    gem: "rules/RC-005",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["state", "retired_by"], &[]),
    check: Check::State(retired_has_decision),
};

fn retired_has_decision(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    (!a.voided && state_of(a) == "retired" && !present(a, "retired_by"))
        .then(|| Witness::at("retired_by"))
}

/// RC-006: a project is Class 2 as well: only the owner confirms it.
pub const RC_006: Rule = Rule {
    id: "RC-006",
    rev: 1,
    says: "Only the owner confirms a project or takes its confirmation back",
    fix: "leave confirm as unconfirmed; the owner confirms it",
    gem: "rules/RC-006",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&["project"], &["confirm"], &[]),
    check: Check::Change(project_confirm_is_the_owners),
};

fn project_confirm_is_the_owners(c: &Change<'_>) -> Option<Witness> {
    if c.field != "confirm" || c.role == Role::Owner {
        return None;
    }
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|b| text(b, "confirm"))
        .unwrap_or("unconfirmed");
    let to = c.value.and_then(Value::as_str).unwrap_or("unconfirmed");
    (to != was && (to == "confirmed" || was == "confirmed")).then(|| Witness::at("confirm"))
}

/// RC-007: nobody but the owner quietly un-confirms a live record, and a
/// safety rule is the owner's alone.
pub const RC_007: Rule = Rule {
    id: "RC-007",
    rev: 2,
    says: "A live rule is not pulled back to proposed without an edit, and a confirmed or live safety rule changes only by the owner",
    fix: "propose a new rule instead, or ask the owner to change it",
    gem: "rules/RC-007",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(
        CLASS2,
        &[
            "state",
            "code",
            "text",
            "strength",
            "scope",
            "decisions",
            "goes_live",
            "applies_to",
            "file",
            "md",
            "name",
            "version",
            "files",
            "digest",
            "focus_on",
        ],
        &[],
    ),
    check: Check::State(no_quiet_demotion),
};

fn no_quiet_demotion(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let (b, a) = (l.before(id)?, l.item(id)?);
    if !CLASS2.contains(&b.kind.as_str()) || !is_confirmed(state_of(b)) {
        return None;
    }
    let to = state_of(a);
    if to == "retired" {
        // RC-001 refuses it
        return None;
    }
    let demoted = !is_confirmed(to);
    let edited = changed_field(b, a);
    if text(b, "strength") == Some("safety") {
        return (demoted || edited.is_some()).then(|| Witness::at(edited.unwrap_or("state")));
    }
    (demoted && edited.is_none()).then(|| Witness::at("state"))
}

/// RC-008: the owner's records are not hidden, closed or retyped by others.
pub const RC_008: Rule = Rule {
    id: "RC-008",
    rev: 2,
    says: "Only the owner voids, closes or retypes a confirmed, live or retired rule or instruction",
    fix: "propose a replacement; the owner retires the old one",
    gem: "rules/RC-008",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["voided", "closed", "kind"], &[]),
    check: Check::Change(owners_records_stay),
};

fn owners_records_stay(c: &Change<'_>) -> Option<Witness> {
    if c.role == Role::Owner || !matches!(c.field, "voided" | "closed" | "kind") {
        return None;
    }
    let b = c.before.items.get(&c.item)?;
    (CLASS2.contains(&b.kind.as_str()) && state_of(b) != "proposed").then(|| Witness::at(c.field))
}

// -------------------------------------------------------------- decisions

/// RC-009: import bookkeeping of a protected record is the importer's.
pub const RC_009: Rule = Rule {
    id: "RC-009",
    rev: 2,
    says: "Only an importer changes the import key or hash of a confirmed, live or retired rule or instruction",
    fix: "leave import_key and import_hash alone; the importer keeps them",
    gem: "rules/RC-009",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["import_key", "import_hash"], &[]),
    check: Check::State(import_marks_stay),
};

fn import_marks_stay(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let (b, a) = (l.before(id)?, l.item(id)?);
    if !CLASS2.contains(&b.kind.as_str()) || state_of(b) == "proposed" || by_importer(l) {
        return None;
    }
    ["import_key", "import_hash"]
        .into_iter()
        .find(|f| b.fields.get(*f) != a.fields.get(*f))
        .map(Witness::at)
}

/// RC-010: the owner's words are never edited, by anyone.
pub const RC_010: Rule = Rule {
    id: "RC-010",
    rev: 1,
    says: "A decision's words never change once set; a correction is an addendum",
    fix: "add an addendum, or a new decision that supersedes this one",
    gem: "rules/RC-010",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[DECISION], &["words", "kind"], &[]),
    check: Check::Change(words_stay),
};

fn words_stay(c: &Change<'_>) -> Option<Witness> {
    let b = c.before.items.get(&c.item)?;
    if b.kind != DECISION || !present(b, "words") {
        return None;
    }
    match c.field {
        "words" => (c.value != b.fields.get("words")).then(|| Witness::at("words")),
        "kind" => Some(Witness::at("kind")),
        _ => None,
    }
}

/// RC-011: a decided decision says when, and where it comes from.
pub const RC_011: Rule = Rule {
    id: "RC-011",
    rev: 1,
    says: "A decided decision needs decided_at (or when_text) and either words, a references link to a words article, or a source",
    fix: "set decided_at and words (with words_label), or source: where it was decided",
    gem: "rules/RC-011",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(
        &[DECISION],
        &["status", "decided_at", "when_text", "words", "source"],
        &["references"],
    ),
    check: Check::State(decided_is_grounded),
};

fn decided_is_grounded(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.voided || text(a, "status") != Some("decided") {
        return None;
    }
    if !(present(a, "decided_at") || present(a, "when_text")) {
        return Some(Witness::at("decided_at"));
    }
    let article = l.links_from(id, "references").into_iter().any(|t| {
        l.item(t)
            .is_some_and(|x| x.kind == "article" && text(x, "type") == Some("words"))
    });
    (!(present(a, "words") || present(a, "source") || article)).then(|| Witness::at("words"))
}

/// What anyone may still change on a decided decision: later notes
/// (addenda, added only: the ones there stay), the agent's own reading, and
/// tags. Links are records of their own.
const DECIDED_OPEN: &[&str] = &["addenda", "reading", "tags"];

/// RC-016 (FT-1076): a decided decision is the owner's record (RL-18,
/// RL-20, RL-92), however it came in (the importer, an agent or the owner).
/// Nobody but the owner, or an importer bringing in a newer import, voids,
/// closes or retypes it or changes any field but its addenda, reading and
/// tags (and the words' label, which only the server's confirm form
/// raises, RC-015): its title, body, words, status and the rest stay as decided. A
/// change is an addendum, or a new decision that amends it.
pub const RC_016: Rule = Rule {
    id: "RC-016",
    rev: 1,
    says: "A decided decision is the owner's record: only the owner voids, closes, moves or retypes it or changes its title, body, words, status or any field but reading, tags and new addenda (the ones there stay)",
    fix: "leave it as decided: add an addendum or a comment, or write a new decision that amends it (amends) and ask the owner to decide that one",
    gem: "item-kind/decision",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    // any change at all, the item's own state too (closed, voided, kind)
    watch: watch(&[DECISION], &[], &[]),
    check: Check::State(decided_is_the_owners),
};

fn decided_is_the_owners(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner || by_importer(l) {
        return None;
    }
    let b = l.before(id)?;
    if b.kind != DECISION || b.voided || text(b, "status") != Some("decided") {
        return None;
    }
    let a = l.item(id)?;
    if a.voided {
        return Some(Witness::at("voided"));
    }
    if a.kind != b.kind {
        return Some(Witness::at("kind"));
    }
    if a.closed != b.closed {
        return Some(Witness::at("closed"));
    }
    if a.parent != b.parent {
        return Some(Witness::at("parent"));
    }
    // addenda only grow: the ones there stay, in order
    let list = |it: &ItemState| {
        it.fields
            .get("addenda")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (was, now) = (list(b), list(a));
    if now.len() < was.len() || now[..was.len()] != was[..] {
        return Some(Witness::at("addenda"));
    }
    let mut keys: Vec<&String> = b.fields.keys().chain(a.fields.keys()).collect();
    keys.sort();
    keys.dedup();
    // the server's confirm form raises the words' label, and nothing else
    // (RC-015 says to what)
    let form = l.role() == Role::FormAgent;
    keys.into_iter()
        .filter(|k| !DECIDED_OPEN.contains(&k.as_str()))
        .filter(|k| !(form && k.as_str() == "words_label"))
        .find(|k| b.fields.get(*k) != a.fields.get(*k))
        .map(|k| Witness::at(k.as_str()))
}

/// RC-012: an `owner` or `owner_confirmed` label is the owner's to write.
pub const RC_012: Rule = Rule {
    id: "RC-012",
    rev: 2,
    says: "Only the owner writes an owner or owner_confirmed label, or changes one",
    fix: "use relayed for words an agent wrote down; the owner confirms them",
    gem: "rules/RC-012",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(
        &[DECISION, RULE, INSTRUCTION],
        &["words_label", "label"],
        &[],
    ),
    check: Check::Change(labels_are_the_owners),
};

fn labels_are_the_owners(c: &Change<'_>) -> Option<Witness> {
    if !matches!(c.field, "words_label" | "label") || c.role == Role::Owner {
        return None;
    }
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|b| text(b, c.field))
        .map(str::to_owned);
    let to = c.value.and_then(Value::as_str).map(str::to_owned);
    if to == was {
        return None;
    }
    // an unset of a rule's or instruction's label is RC-002's to judge
    let class2 = c
        .before
        .items
        .get(&c.item)
        .is_some_and(|b| CLASS2.contains(&b.kind.as_str()));
    if class2 && c.field == "label" && c.value.is_none() {
        return None;
    }
    let touches_owned =
        to.as_deref().is_some_and(owned_label) || was.as_deref().is_some_and(owned_label);
    touches_owned.then(|| Witness::at(c.field))
}

/// RC-015: the form label is written only by the form write.
pub const RC_015: Rule = Rule {
    id: "RC-015",
    rev: 1,
    says: "Only the server's form write sets words_label to relayed_form_yes",
    fix: "send {\"op\":\"confirm_words\",\"id\":\"F-n\"} in its own apply call to ask the form",
    gem: "rules/RC-015",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[DECISION], &["words_label"], &[]),
    check: Check::Change(form_label_is_the_forms),
};

/// Judged on the value the batch finally writes (a `for_each` template is
/// already expanded), by the role TRON gave the writer: the one role that may
/// is [`Role::FormAgent`], which only the MCP confirm handler is given.
fn form_label_is_the_forms(c: &Change<'_>) -> Option<Witness> {
    if c.field != "words_label" || c.role == Role::FormAgent {
        return None;
    }
    (c.value.and_then(Value::as_str) == Some(crate::kinds::FORM_LABEL))
        .then(|| Witness::at(c.field))
}

/// RC-013: words always say who stands behind them.
pub const RC_013: Rule = Rule {
    id: "RC-013",
    rev: 1,
    says: "A decision with words needs words_label",
    fix: "set words_label: relayed for words an agent wrote down, owner only for the owner's own typing",
    gem: "rules/RC-013",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[DECISION], &["words", "words_label"], &[]),
    check: Check::State(words_have_a_label),
};

fn words_have_a_label(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    (!a.voided && present(a, "words") && !present(a, "words_label"))
        .then(|| Witness::at("words_label"))
}

/// RC-014: append-only kinds are not changed once written. (The schema's
/// `append_only` only makes a plain create merge-safe; this keeps the record
/// itself fixed.) A checkpoint is never changed. A legacy decision changes
/// only when the importer brings in a newer copy of the same section: the
/// record has an `import_key` and the change carries a new `import_hash`
/// (the nightly copy keeps the repo and FlynnOS in step). That is a guard
/// against hand edits, not against a determined agent.
pub const RC_014: Rule = Rule {
    id: "RC-014",
    rev: 2,
    says: "A legacy decision is written only by an importer (or the owner) and changes only by a new import of its section; a checkpoint is never changed, and only the owner, or its writer within the undo window, voids it",
    fix: "write a new record; a correction to a decision is a new decision that supersedes it; a wrong checkpoint of yours is voided within 15 minutes, later by the owner",
    gem: "rules/RC-014",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(&[LEGACY_DECISION, CHECKPOINT], &[], &[]),
    check: Check::State(never_changed),
};

fn never_changed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    let Some(b) = l.before(id) else {
        // FT-970: a legacy decision is history brought in by an import; an
        // agent cannot add one (nothing could take it away again)
        let ok = a.kind != LEGACY_DECISION || l.role() == Role::Owner || by_importer(l);
        return (!ok).then(|| Witness::at("kind"));
    };
    let same = b.fields == a.fields
        && b.voided == a.voided
        && b.closed.is_some() == a.closed.is_some()
        && b.kind == a.kind;
    if same {
        return None;
    }
    let reimport = b.kind == LEGACY_DECISION
        && a.kind == LEGACY_DECISION
        && !a.voided
        && present(b, "import_key")
        && text(b, "import_hash") != text(a, "import_hash")
        && by_importer(l);
    if reimport {
        return None;
    }
    // FT-970: a void that changes nothing else takes a junk record away: a
    // checkpoint by the owner, or by its own writer within the undo window;
    // a legacy decision that never came from an import, by the owner
    let only_void = a.voided
        && !b.voided
        && b.fields == a.fields
        && b.kind == a.kind
        && b.closed.is_some() == a.closed.is_some();
    if only_void {
        let owner = l.role() == Role::Owner;
        let own_fresh = !l.agent().is_empty()
            && b.created.agent == l.agent()
            && l.now() - b.created.t <= flynnos_tron::UNDO_WINDOW_MS;
        let may = match b.kind.as_str() {
            CHECKPOINT => owner || own_fresh,
            LEGACY_DECISION => owner && !present(b, "import_key"),
            _ => false,
        };
        if may {
            return None;
        }
    }
    // name what changed, so the refusal points at a real field
    let at = if a.kind != b.kind {
        "kind".to_owned()
    } else if a.voided != b.voided {
        "voided".to_owned()
    } else if a.closed.is_some() != b.closed.is_some() {
        "status".to_owned()
    } else {
        a.fields
            .keys()
            .chain(b.fields.keys())
            .find(|k| a.fields.get(*k) != b.fields.get(*k))
            .cloned()
            .unwrap_or_else(|| "kind".to_owned())
    };
    Some(Witness::at(at))
}

// ------------------------------------------------------------- rule fields

/// RC-020: a code names one record.
pub const RC_020: Rule = Rule {
    id: "RC-020",
    rev: 2,
    says: "A rule's code is unique (an instruction's code is unique within its file)",
    fix: "the code is taken (the witness names its holder): list the rules with find {kinds:[\"rule\"],order:\"-id\"} and use the next number after the highest code in the group, or change the existing record",
    gem: "rules/RC-020",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["code", "file", "voided", "kind"], &[]),
    check: Check::State(code_unique),
};

fn code_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || !CLASS2.contains(&it.kind.as_str()) {
        return None;
    }
    let code = text(it, "code")?;
    let others: Vec<ItemId> = l
        .items_with_prefix(&prefix_of(id)?)
        .into_iter()
        .filter(|c| {
            c.id != id
                && !c.voided
                && c.kind == it.kind
                && text(c, "code") == Some(code)
                && (it.kind != INSTRUCTION || text(c, "file") == text(it, "file"))
        })
        .map(|c| c.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("code", others))
}

/// RC-021: a rule applies to a known audience.
pub const RC_021: Rule = Rule {
    id: "RC-021",
    rev: 1,
    says: "A rule's scope is all, code, pm or the id of a live project (PJ-n)",
    fix: "use all, code or pm, or PJ-n of an existing project",
    gem: "rules/RC-021",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[RULE], &["scope", "voided"], &[]),
    check: Check::State(scope_is_known),
};

fn scope_is_known(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided {
        return None;
    }
    let scope = text(it, "scope")?;
    let project = scope
        .strip_prefix("PJ-")
        .filter(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<u64>().ok())
        .and_then(|n| flynnos_items::ids::make_id("PJ", n))
        .and_then(|p| l.item(p))
        .is_some_and(|p| p.kind == "project" && !p.voided);
    (!(matches!(scope, "all" | "code" | "pm") || project)).then(|| Witness::at("scope"))
}

/// RC-022: safety rules never expire.
pub const RC_022: Rule = Rule {
    id: "RC-022",
    rev: 1,
    says: "A safety rule never expires: it has no review_on",
    fix: "leave review_on off; only a decision retires a safety rule",
    gem: "rules/RC-022",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[RULE], &["strength", "review_on"], &[]),
    check: Check::State(safety_never_expires),
};

fn safety_never_expires(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    let dated = it.fields.get("review_on").is_some_and(|v| !v.is_null());
    (!it.voided && text(it, "strength") == Some("safety") && dated)
        .then(|| Witness::at("review_on"))
}

/// RC-023: a code never changes.
pub const RC_023: Rule = Rule {
    id: "RC-023",
    rev: 2,
    says: "A rule's or instruction's code never changes",
    fix: "add a new record with the new code and retire this one",
    gem: "rules/RC-023",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(CLASS2, &["code"], &[]),
    check: Check::Change(code_fixed),
};

fn code_fixed(c: &Change<'_>) -> Option<Witness> {
    if c.field != "code" {
        return None;
    }
    let was = c.before.items.get(&c.item).and_then(|b| text(b, "code"))?;
    (c.value.and_then(Value::as_str) != Some(was)).then(|| Witness::at("code"))
}

// -------------------------------------------------------------- procedures

const PROC: &[&str] = &[PROCEDURE];

fn files_of_item(it: &ItemState) -> Option<Vec<crate::procedure::ManifestFile>> {
    crate::procedure::files_of(it.fields.get("files")?).ok()
}

/// RC-030: the digest is what the files say, on every write path.
pub const RC_030: Rule = Rule {
    id: "RC-030",
    rev: 2,
    says: "A procedure's digest is the digest of its name, version, focus_on and files (digest mismatch is refused)",
    fix: "use the propose op, which works the digest out, or send the manifest's digest",
    gem: "rules/RC-030",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(
        PROC,
        &["name", "version", "focus_on", "files", "digest"],
        &[],
    ),
    check: Check::State(digest_is_the_manifests),
};

fn digest_is_the_manifests(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.voided || a.kind != PROCEDURE {
        return None;
    }
    let want = crate::procedure::digest_of(&a.fields);
    (want.is_none() || want.as_deref() != text(a, "digest")).then(|| Witness::at("digest"))
}

/// RC-031: a procedure names only bytes this ledger holds.
pub const RC_031: Rule = Rule {
    id: "RC-031",
    rev: 1,
    says: "Every file of a procedure is a blob this ledger recorded, with the size it was recorded at",
    fix: "upload each file first, then propose with the sha256 upload returned",
    gem: "rules/RC-031",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(PROC, &["files"], &[]),
    check: Check::State(files_are_recorded_blobs),
};

fn files_are_recorded_blobs(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.voided || a.kind != PROCEDURE {
        return None;
    }
    // uploads are their own batch, so the state before this one has them
    let blobs = &l.prev().blobs;
    let Some(files) = files_of_item(a) else {
        return Some(Witness::at("files"));
    };
    files
        .iter()
        .any(|f| blobs.get(&f.sha256).is_none_or(|b| b.size != f.size))
        .then(|| Witness::at("files"))
}

/// RC-032: what the owner confirmed is what is served, forever: a change is
/// a new version.
pub const RC_032: Rule = Rule {
    id: "RC-032",
    rev: 1,
    says: "A live or retired procedure's name, version, files, digest and focus_on never change, by anyone",
    fix: "propose a new version (the propose op); the owner confirms it",
    gem: "rules/RC-032",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(PROC, PROCEDURE_CONFIRMED, &[]),
    check: Check::State(confirmed_procedure_is_fixed),
};

fn confirmed_procedure_is_fixed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let (b, a) = (l.before(id)?, l.item(id)?);
    if b.kind != PROCEDURE || state_of(b) == "proposed" {
        return None;
    }
    PROCEDURE_CONFIRMED
        .iter()
        .copied()
        .find(|f| b.fields.get(*f) != a.fields.get(*f))
        .map(Witness::at)
}

/// RC-033: one record per version of a name.
pub const RC_033: Rule = Rule {
    id: "RC-033",
    rev: 1,
    says: "A procedure's name and version name one record",
    fix: "use the next version number (the propose op picks it)",
    gem: "rules/RC-033",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(PROC, &["name", "version", "voided", "kind"], &[]),
    check: Check::State(version_unique),
};

fn version_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || it.kind != PROCEDURE {
        return None;
    }
    let (name, version) = (text(it, "name")?, it.fields.get("version")?);
    let others: Vec<ItemId> = l
        .items_with_prefix(&prefix_of(id)?)
        .into_iter()
        .filter(|c| {
            c.id != id
                && !c.voided
                && c.kind == PROCEDURE
                && text(c, "name") == Some(name)
                && c.fields.get("version") == Some(version)
        })
        .map(|c| c.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("version", others))
}

/// RC-034: who proposed and who confirmed say what the ledger says.
pub const RC_034: Rule = Rule {
    id: "RC-034",
    rev: 1,
    says: "A procedure's proposed_by is the agent that created it and never changes; confirmed_by is written only by the owner",
    fix: "leave proposed_by to the propose op and confirmed_by to the owner's confirm",
    gem: "rules/RC-034",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(PROC, &["proposed_by", "confirmed_by"], &[]),
    check: Check::State(who_is_the_ledgers),
};

fn who_is_the_ledgers(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.kind != PROCEDURE {
        return None;
    }
    let b = l.before(id);
    let was = |f: &str| b.and_then(|b| b.fields.get(f));
    if a.fields.get("confirmed_by") != was("confirmed_by") && l.role() != Role::Owner {
        return Some(Witness::at("confirmed_by"));
    }
    let now = a.fields.get("proposed_by");
    match b {
        // created in this batch: blank or the writer's own agent name
        None => now
            .is_some_and(|v| v.as_str() != Some(l.agent()))
            .then(|| Witness::at("proposed_by")),
        Some(_) => (now != was("proposed_by")).then(|| Witness::at("proposed_by")),
    }
}

/// RC-035: the next version is the next number, so no proposal can jump
/// ahead of every later one (and use up the numbers).
pub const RC_035: Rule = Rule {
    id: "RC-035",
    rev: 1,
    says: "A procedure version written by anyone but the owner is at most one past the highest version of its name",
    fix: "use the propose op, which picks the next version",
    gem: "rules/RC-035",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(PROC, &["name", "version"], &[]),
    check: Check::State(version_is_next),
};

fn version_is_next(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let a = l.item(id)?;
    if a.voided || a.kind != PROCEDURE {
        return None;
    }
    // only a write that sets the name or version is judged
    if let Some(b) = l.before(id)
        && b.fields.get("name") == a.fields.get("name")
        && b.fields.get("version") == a.fields.get("version")
    {
        return None;
    }
    let name = text(a, "name")?;
    let v = a.fields.get("version")?.as_i64()?;
    let top = l
        .items_with_prefix(&prefix_of(id)?)
        .into_iter()
        .filter(|c| c.id != id && !c.voided && c.kind == PROCEDURE && text(c, "name") == Some(name))
        .filter_map(|c| c.fields.get("version").and_then(Value::as_i64))
        .max()
        .unwrap_or(0);
    (v > top + 1).then(|| Witness::at("version"))
}

/// RC-036: once the owner confirmed a version, it is his: nobody else
/// changes any field or its state (a retired one cannot be pulled back to
/// proposed and rewritten under his hash), and he only retires a live one.
pub const RC_036: Rule = Rule {
    id: "RC-036",
    rev: 1,
    says: "A live or retired procedure changes only by the owner, and the owner only moves it from live to retired",
    fix: "propose a new version; the owner confirms it and retires the old one",
    gem: "rules/RC-036",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(PROC, &[], &[]),
    check: Check::State(confirmed_procedure_is_the_owners),
};

fn confirmed_procedure_is_the_owners(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let (b, a) = (l.before(id)?, l.item(id)?);
    let was = state_of(b);
    if b.kind != PROCEDURE || !matches!(was, "live" | "retired") {
        return None;
    }
    let now = state_of(a);
    if l.role() == Role::Owner {
        return (now != was && !(was == "live" && now == "retired")).then(|| Witness::at("state"));
    }
    if now != was {
        return Some(Witness::at("state"));
    }
    if a.kind != b.kind {
        return Some(Witness::at("kind"));
    }
    let mut keys: Vec<&String> = b.fields.keys().chain(a.fields.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .find(|k| b.fields.get(*k) != a.fields.get(*k))
        .map(|k| Witness::at(k.as_str()))
}

// ---------------------------------------------------------------- devices

/// What Flynn approved when he said yes to a screen: how it is reached and
/// what it is known by (FT-756).
const SCREEN_IDENTITY: &[&str] = &["reach", "screen_pin", "ha_entity", "addresses", "port"];

/// RC-040: a screen is made ready only by the owner (his passkey on the
/// Portal). Anyone else's write that leaves a screen `ready` (a create, an
/// update, a kind change, a close, reopen, void or undo; open, closed or
/// voided alike) is refused, unless it was a ready screen before and none
/// of its reach, pin, Home Assistant player, addresses or port changed.
/// A non-owner's kind change of a ready screen is refused too. Voiding a
/// ready screen is anyone's: it leaves the list, and an undo brings back
/// the same screen. `plugin` and `config_id` are labels: the device hub reaches what the
/// config file names, never a record, so they are not part of it. A ready device turned
/// into a screen, or a ready screen turned into anything else, by anyone
/// else, is refused too. Taking a screen out of `ready` (to `waiting` or
/// `retired`) is anyone's, with or without other changes.
pub const RC_040: Rule = Rule {
    id: "RC-040",
    rev: 4,
    says: "Only Flynn makes a screen ready: anyone else's write that leaves a screen ready (open, closed or voided) is refused unless it was a ready screen before and its reach, pin, Home Assistant player, addresses and port do not change while it stays ready; nor may anyone else turn a ready device into a screen or a ready screen into anything else",
    fix: "leave state out of ready (waiting) and ask Flynn to approve it on the Portal's Devices page",
    gem: "item-kind/device",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    // any change at all, the item's own state too (closed, voided, kind)
    watch: watch(&[DEVICE], &[], &[]),
    check: Check::State(screen_ready_is_flynns),
};

fn screen_ready_is_flynns(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    // closed or voided count too: a reopen or an undo brings them back
    let a = l.item(id)?;
    let screen = |it: &ItemState| text(it, "reach") == Some("screen");
    if a.kind != DEVICE {
        // a ready screen turned into another kind is no longer what Flynn approved
        let was = l
            .before(id)
            .filter(|b| b.kind == DEVICE && screen(b) && text(b, "state") == Some("ready"));
        return was.map(|_| Witness::at("kind"));
    }
    if text(a, "state") != Some("ready") {
        return None;
    }
    let Some(b) = l.before(id).filter(|b| b.kind == DEVICE) else {
        // made in this batch, or turned into a device: a ready screen is Flynn's
        return screen(a).then(|| Witness::at("state"));
    };
    let was_ready = text(b, "state") == Some("ready");
    match (screen(b), screen(a)) {
        (false, false) => None,
        (true, false) if was_ready => Some(Witness::at("reach")),
        (true, false) => None,
        (false, true) => Some(Witness::at(if was_ready { "reach" } else { "state" })),
        (true, true) if !was_ready => Some(Witness::at("state")),
        (true, true) => SCREEN_IDENTITY
            .iter()
            .find(|f| b.fields.get(**f) != a.fields.get(**f))
            .map(|f| Witness::at(*f)),
    }
}

/// RC-041: a device's fields fit how it is reached. A pin and a Home
/// Assistant player only on a screen; no SSH login or host keys on one; a
/// ready screen has both its pin and its player. Checked on the whole
/// record after the write (an update's own fields are checked alone).
pub const RC_041: Rule = Rule {
    id: "RC-041",
    rev: 1,
    says: "A screen pin and a Home Assistant player only on a screen (reach screen), no SSH login or host keys on a screen, and a ready screen has both its pin and its player",
    fix: "set reach screen with them, or leave them out; pair a screen again for a missing pin or player",
    gem: "item-kind/device",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: watch(&[DEVICE], &[], &[]),
    check: Check::State(device_fields_fit),
};

fn device_fields_fit(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let a = l.item(id)?;
    if a.kind != DEVICE || a.voided {
        return None;
    }
    let given = |f: &str| match a.fields.get(f) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(x)) => !x.is_empty(),
        Some(_) => true,
    };
    let screen = text(a, "reach") == Some("screen");
    let ready = text(a, "state") == Some("ready");
    let bad = if screen {
        ["login", "host_keys"]
            .into_iter()
            .find(|f| given(f))
            .or_else(|| {
                ["screen_pin", "ha_entity"]
                    .into_iter()
                    .find(|f| ready && !given(f))
            })
    } else {
        ["screen_pin", "ha_entity"].into_iter().find(|f| given(f))
    };
    bad.map(Witness::at)
}

/// How FlynnOS reaches an SSH device, and whom it trusts there: what Flynn
/// approved when he said yes to it (FT-1075). `device run` sends commands
/// with sudo and `device_copy` sends files to whatever these name.
const SSH_IDENTITY: &[&str] = &["addresses", "login", "host_keys", "port"];

/// RC-042 (FT-1075): an SSH device (any reach but `screen`, which is
/// RC-040's) is made `ready` only by Flynn's yes: the owner (the Portal
/// behind his passkey), or the `device` tool's `do accept` after he says yes
/// in the chat, which writes as [`Role::AcceptAgent`] (no request, plan or
/// apply can). That accept may write only its two shapes
/// ([`flynnos_tron`]'s `device_accept`): a `waiting` device whose `state`
/// alone goes to `ready`, or a ready device that takes over the identity of
/// a `waiting` device voided in the same batch (the same device set up
/// again). The same ops planned by an agent are refused. Anything else that
/// leaves an SSH device `ready` when it was not (a create, a kind change, a
/// state flip with other changes), that changes a ready device's
/// addresses, login, host keys or port while it stays ready, or that voids
/// a ready device, is refused. Name, job, system, notes, tags, closing and
/// retiring stay anyone's; taking a device out of `ready` (to `waiting`)
/// with new identity fields is allowed, and it then waits for Flynn again.
pub const RC_042: Rule = Rule {
    id: "RC-042",
    rev: 1,
    says: "Only Flynn makes a device ready (his yes through the device join, accepted with the device tool's accept): no plan makes a device ready, nobody else creates a ready device, changes a ready device's addresses, login, host keys or port, or voids a ready device",
    fix: "propose a device join instead: run the setup line on the device (device tool, do list), or set state waiting with the new details; Flynn says yes and it is accepted with the device tool's do accept (with replaces for the same device set up again)",
    gem: "item-kind/device",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    // any change at all, the item's own state too (closed, voided, kind)
    watch: watch(&[DEVICE], &[], &[]),
    check: Check::State(ssh_device_ready_is_flynns),
};

fn ssh_device_ready_is_flynns(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let a = l.item(id)?;
    let ssh = |it: &ItemState| text(it, "reach") != Some("screen");
    let ready = |it: &ItemState| text(it, "state") == Some("ready");
    let b = l.before(id).filter(|b| b.kind == DEVICE);
    if let Some(b) = b
        && ready(b)
        && ssh(b)
        && !b.voided
        && a.voided
    {
        return Some(Witness::at("voided"));
    }
    if a.kind != DEVICE || !ready(a) || !ssh(a) {
        return None;
    }
    let Some(b) = b else {
        // made in this batch, or turned into a device
        return Some(Witness::at("state"));
    };
    // the accept's shapes are written only by the accept itself (the owner's
    // was let through above); anything else that leaves it ready is refused
    let accept = l.role() == Role::AcceptAgent;
    if !ready(b) {
        // the accept: a waiting device's state alone goes to ready (or it
        // takes over another waiting device's identity, with replaces)
        let waiting =
            matches!(text(b, "state"), None | Some("waiting")) && !b.voided && b.closed.is_none();
        let other = b
            .fields
            .keys()
            .chain(a.fields.keys())
            .find(|k| k.as_str() != "state" && b.fields.get(*k) != a.fields.get(*k));
        if accept
            && waiting
            && !a.voided
            && (other.is_none() || takes_over_a_waiting_device(l, b, a))
        {
            return None;
        }
        return Some(Witness::at(other.map_or("state", String::as_str)));
    }
    let changed = SSH_IDENTITY
        .iter()
        .copied()
        .find(|f| b.fields.get(*f) != a.fields.get(*f))?;
    (!(accept && takes_over_a_waiting_device(l, b, a))).then(|| Witness::at(changed))
}

/// The accept's `replaces` shape: a waiting device of the list before the
/// batch is voided in it, and every identity field the ready device changed
/// now holds that waiting device's value.
fn takes_over_a_waiting_device(l: &Look<'_>, b: &ItemState, a: &ItemState) -> bool {
    let Some(prefix) = prefix_of(a.id) else {
        return false;
    };
    l.items_with_prefix(&prefix).into_iter().any(|w| {
        w.id != a.id
            && w.kind == DEVICE
            && w.voided
            && l.before(w.id).is_some_and(|wb| {
                wb.kind == DEVICE
                    && !wb.voided
                    && wb.closed.is_none()
                    && matches!(text(wb, "state"), None | Some("waiting"))
                    && text(wb, "reach").unwrap_or("ssh") == text(b, "reach").unwrap_or("ssh")
                    && SSH_IDENTITY.iter().all(|f| {
                        b.fields.get(*f) == a.fields.get(*f)
                            || (wb.fields.get(*f).is_some()
                                && wb.fields.get(*f) == a.fields.get(*f))
                    })
            })
    })
}

// ---------------------------------------------------------------- notes

const NOTES: &[&str] = &[NOTE];

/// Flynn himself: the owner, or Flynn signed in on the Portal.
fn by_flynn(c: &Change<'_>) -> bool {
    c.role == Role::Owner || c.writer_is_flynn
}

/// RC-050: Flynn's words are never edited (RL-18). On a note Flynn wrote,
/// anyone else's change of its title or body is refused, and so are a kind
/// change and a void, which would take the words out from under the guard.
/// Tags, archived, `for` and links stay anyone's; pinning is RC-051's.
/// Ticking or unticking a box (FT-868: only `[ ]` and `[x]` marks change,
/// [`crate::tick::only_boxes_differ`]) is not an edit of his words.
pub const RC_050: Rule = Rule {
    id: "RC-050",
    rev: 1,
    says: "Flynn's own words are never edited (RL-18): only Flynn changes the title or body of a note he wrote, or retypes or voids it",
    fix: "leave his note as it is: write your own note about it (a note with an about link to it), or add tags or links to it",
    gem: "item-kind/note",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(NOTES, &["title", "body", "kind", "voided"], &[]),
    check: Check::Change(flynns_note_keeps_his_words),
};

fn flynns_note_keeps_his_words(c: &Change<'_>) -> Option<Witness> {
    if by_flynn(c) {
        return None;
    }
    let b = c.before.items.get(&c.item)?;
    if b.kind != NOTE || !crate::note_by_flynn(c.before, b) {
        return None;
    }
    match c.field {
        // a tick (FT-868): a body whose only differences are tick-box marks
        // keeps every one of his words
        "body"
            if c.value.and_then(Value::as_str).is_some_and(|to| {
                b.fields
                    .get("body")
                    .and_then(Value::as_str)
                    .is_some_and(|was| crate::tick::only_boxes_differ(was, to))
            }) =>
        {
            None
        }
        "title" | "body" => (c.value != b.fields.get(c.field)).then(|| Witness::at(c.field)),
        "kind" | "voided" => Some(Witness::at(c.field)),
        _ => None,
    }
}

/// RC-051: only Flynn pins a note, as only he pins a Codex article.
pub const RC_051: Rule = Rule {
    id: "RC-051",
    rev: 1,
    says: "Only Flynn pins or unpins a note",
    fix: "leave pinned alone; ask Flynn to pin it from the Portal",
    gem: "item-kind/note",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(NOTES, &["pinned"], &[]),
    check: Check::Change(only_flynn_pins_a_note),
};

fn only_flynn_pins_a_note(c: &Change<'_>) -> Option<Witness> {
    if c.field != "pinned" || by_flynn(c) {
        return None;
    }
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|i| i.fields.get("pinned"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = c.value.and_then(Value::as_bool).unwrap_or(false);
    (was != now).then(|| Witness::at("pinned"))
}

/// RC-052: a note's `owner` label says Flynn typed it, so only he writes it.
pub const RC_052: Rule = Rule {
    id: "RC-052",
    rev: 1,
    says: "Only Flynn writes a note's owner label, or changes one",
    fix: "use label relayed for his words an agent wrote down, or leave label out",
    gem: "item-kind/note",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(NOTES, &["label"], &[]),
    check: Check::Change(note_owner_label_is_flynns),
};

fn note_owner_label_is_flynns(c: &Change<'_>) -> Option<Witness> {
    if c.field != "label" || by_flynn(c) {
        return None;
    }
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|b| text(b, "label"))
        .map(str::to_owned);
    let to = c.value.and_then(Value::as_str).map(str::to_owned);
    if to == was {
        return None;
    }
    (to.as_deref() == Some("owner") || was.as_deref() == Some("owner"))
        .then(|| Witness::at("label"))
}

/// RC-053 (FT-957): a note's `source` says where it was written. `portal`
/// and `capture` are Flynn's own doors, so only he writes them (or moves a
/// note off one); an agent's note says `mcp` or leaves it out.
pub const RC_053: Rule = Rule {
    id: "RC-053",
    rev: 1,
    says: "Only Flynn writes a note's source as portal or capture, or changes one: an agent's note comes from mcp",
    fix: "set source mcp, or leave source out",
    gem: "item-kind/note",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: watch(NOTES, &["source"], &[]),
    check: Check::Change(note_source_is_the_door),
};

fn note_source_is_the_door(c: &Change<'_>) -> Option<Witness> {
    if c.field != "source" || by_flynn(c) {
        return None;
    }
    let flynns = |s: &str| matches!(s, "portal" | "capture");
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|b| text(b, "source"))
        .map(str::to_owned);
    let to = c.value.and_then(Value::as_str).map(str::to_owned);
    if to == was {
        return None;
    }
    (to.as_deref().is_some_and(flynns) || was.as_deref().is_some_and(flynns))
        .then(|| Witness::at("source"))
}

/// The records plugin's rule pack.
pub fn pack() -> RulePack {
    RulePack {
        plugin: "records",
        rules: vec![
            RC_001, RC_002, RC_003, RC_004, RC_005, RC_006, RC_007, RC_008, RC_009, RC_010, RC_011,
            RC_012, RC_013, RC_014, RC_015, RC_016, RC_020, RC_021, RC_022, RC_023, RC_030, RC_031,
            RC_032, RC_033, RC_034, RC_035, RC_036, RC_040, RC_041, RC_042, RC_050, RC_051, RC_052,
            RC_053,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(v: Value) -> FieldMap {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_hash_is_over_the_four_fields_only() {
        let a = fields(
            json!({"code":"RULE-S-01","text":"t","strength":"safety","scope":"all",
            "group":"S","decisions":["F-1"],"state":"live"}),
        );
        let mut b = a.clone();
        b.insert("decisions".into(), json!(["F-2"]));
        b.insert("sources".into(), json!("x"));
        let h = content_hash("rule", &a).unwrap();
        assert_eq!(content_hash("rule", &b).unwrap(), h);
        assert!(h.starts_with("c-") && h.len() == 10, "{h}");
        let mut c = a.clone();
        c.insert("text".into(), json!("u"));
        assert_ne!(content_hash("rule", &c).unwrap(), h);
        // key order does not matter, a missing field gives none
        let d = fields(json!({"scope":"all","strength":"safety","text":"t","code":"RULE-S-01"}));
        assert_eq!(content_hash("rule", &d).unwrap(), h);
        let e = fields(json!({"text":"t"}));
        assert!(content_hash("rule", &e).is_none());
        assert!(content_hash("decision", &a).is_none());
        let i = fields(json!({"file":"RULES.md","code":"R1","md":"## R1"}));
        assert!(content_hash("instruction", &i).is_some());
    }

    /// FT-837: the refusal of an owner's edit of a live rule says the two
    /// steps (state proposed, then confirm) and does not ask for the hash.
    #[test]
    fn a_stale_hash_refusal_names_proposed_then_confirm() {
        assert!(RC_004.fix.contains("state proposed"), "{}", RC_004.fix);
        assert!(RC_004.fix.contains("confirm"), "{}", RC_004.fix);
        assert!(RC_004.fix.contains("nobody types the hash"));
    }

    #[test]
    fn every_rule_is_well_formed() {
        // RuleSet::add checks ids, says, fix and gem
        let mut set = flynnos_tron::clu::RuleSet::default();
        set.add(pack()).unwrap();
        assert_eq!(set.rules().len(), 34);
    }
}
