//! The new record kinds and their fields (Stage 3 §2 to §6).
//!
//! Every list here is closed: the server refuses a value that is not in it,
//! and adding one is a spec change. Payloads are flat: a scalar, a list of
//! scalars, a flat object or a list of flat objects.

use flynnos_items::schema::{FieldSpec, FieldType, HOWS, KindSpec};

pub const DECISION: &str = "decision";
pub const DECISION_PREFIX: &str = "F";
pub const LEGACY_DECISION: &str = "legacy_decision";
pub const LEGACY_PREFIX: &str = "D";
pub const RULE: &str = "rule";
pub const RULE_PREFIX: &str = "RL";
pub const INSTRUCTION: &str = "instruction";
pub const INSTRUCTION_PREFIX: &str = "IN";
/// A procedure (a skill): an instruction-record subtype, one record per
/// version (Stage 4, F-061.1).
pub const PROCEDURE: &str = "procedure";
pub const PROCEDURE_PREFIX: &str = "PRC";
pub const CHECKPOINT: &str = "checkpoint";
pub const HANDOFF: &str = "handoff";
/// Checkpoints and handoffs share one counter.
pub const CHECKPOINT_PREFIX: &str = "CP";
/// A status update (FT-677, F-079): a short dated note of what was done since
/// the last one. A kind inside the `checkpoint` type with its own counter.
pub const STATUS_UPDATE: &str = "status_update";
pub const STATUS_UPDATE_PREFIX: &str = "SU";
/// A mark (FT-715, F-082): one highlight, note or favourite Flynn made on a
/// GEM page. The page is never changed; the mark is stored apart and drawn on
/// top. Its own record type, so nothing that lists work ever shows it.
pub const MARK: &str = flynnos_items::MARK_KIND;
pub const MARK_PREFIX: &str = "MK";
/// A note (FT-860, F-085): Flynn's own loose thinking, or an agent's note
/// for him, that any item can link to. Tags, no folders. Its own record type.
pub const NOTE: &str = "note";
pub const NOTE_PREFIX: &str = "NT";
/// The longest body of a note, in characters (a Codex article's).
pub const NOTE_BODY_MAX: usize = 64 * 1024;
/// Whom an agent's note is for: only Flynn, so it shows in his own list.
pub const NOTE_FOR: &[&str] = &["flynn"];
/// How the words got here: Flynn typed them, or an agent wrote down what he
/// said (relayed). Only Flynn writes `owner` (RC-052).
pub const NOTE_LABELS: &[&str] = &["owner", "relayed"];
/// Where a note was written.
pub const NOTE_SOURCES: &[&str] = &["portal", "capture", "mcp"];
pub const OPEN_LOOP: &str = "open_loop";
pub const OPEN_LOOP_PREFIX: &str = "OL";
pub const PERSON: &str = "person";
pub const PERSON_PREFIX: &str = "PE";
pub const SERVICE: &str = "service";
pub const SERVICE_PREFIX: &str = "SV";
pub const DEVICE: &str = "device";
pub const DEVICE_PREFIX: &str = "DV";
/// A device is reached only while `ready` (HydraP0id, F-084).
pub const DEVICE_STATES: &[&str] = &["waiting", "ready", "retired"];
/// How FlynnOS reaches a device: over SSH (the default), or as a screen
/// running the FlynnOS TV app, which only shows things and has no shell (FT-756).
pub const DEVICE_REACH: &[&str] = &["ssh", "screen"];

/// The id prefixes whose numbers display padded to three digits, so every
/// doc, commit and chat that cites `F-058` still finds it.
pub const PADDED: [(&str, usize); 2] = [(DECISION_PREFIX, 3), (LEGACY_PREFIX, 3)];

/// A decision's status; the first is a new decision's default. Superseded
/// is worked out from links, never stored.
pub const DECISION_STATUSES: &[&str] =
    &["proposed", "discussing", "decided", "rejected", "withdrawn"];
/// Who said the words: typed under owner proof, written by an agent and
/// confirmed under owner proof, or an agent's record not yet confirmed.
pub const LABELS: &[&str] = &["owner", "owner_confirmed", "relayed"];
/// The label of words whose agent's client returned yes to the form "is
/// this what you said?" (FT-207). Not signed and not owner proof: it sits
/// below `owner_confirmed` (a passkey signature), is not an owner label, and
/// nothing that needs the owner (RL-55, RL-56, RL-60) accepts it. RC-015
/// refuses any write of it except the MCP server's own form write.
pub const FORM_LABEL: &str = "relayed_form_yes";
/// A decision's word labels: [`LABELS`] plus [`FORM_LABEL`].
pub const DECISION_LABELS: &[&str] = &["owner", "owner_confirmed", "relayed", FORM_LABEL];
/// The groups of the canonical rules.
pub const RULE_GROUPS: &[&str] = &["W", "D", "C", "S", "H", "A", "T"];
/// How hard a rule binds.
pub const STRENGTHS: &[&str] = &["safety", "must", "should"];
/// The state of a rule or an instruction; the first is the default.
pub const RULE_STATES: &[&str] = &["proposed", "confirmed", "live", "retired"];
/// The state of a procedure; the first is the default. No `confirmed`: a
/// procedure goes live on the owner's confirm.
pub const PROCEDURE_STATES: &[&str] = &["proposed", "live", "retired"];
/// When a confirmed rule goes live; the first is the default.
pub const GOES_LIVE: &[&str] = &["on_confirm", "on_switch"];
/// The instruction files that are chained into FlynnOS.
pub const INSTRUCTION_FILES: &[&str] =
    &["RULES.md", "STANDING-ORDERS.md", "AGENTS.md", "CLAUDE.md"];
/// Who wrote a checkpoint.
pub const CHECKPOINT_BY: &[&str] = &["written", "mechanical"];
/// How the work stands, as a status update may say it; none is the default.
pub const HEALTHS: &[&str] = &["on_track", "at_risk", "off_track", "complete"];
/// The longest body of a status update, in characters.
pub const STATUS_BODY_MAX: usize = 4000;
/// The id prefixes a status update's `items` may name: every record but a
/// person, who is never named in one.
pub const STATUS_ITEMS: &[&str] = &[
    "FT", "AS", "PL", "CDX", "PJ", "ST", "SP", "F", "D", "RL", "IN", "PRC", "CP", "OL", "SV", "DV",
];
/// The kinds of mark: three highlight colours, bold, underline, a note on a
/// piece of text, a note on the whole page, and a favourite (star).
pub const MARK_STYLES: &[&str] = &[
    "yellow",
    "green",
    "blue",
    "bold",
    "underline",
    "note",
    "page_note",
    "star",
];
/// The longest `target`, `quote`, `before`/`after`, `section` and `note` of a
/// mark, in characters.
pub const MARK_TARGET_MAX: usize = 210;
pub const MARK_QUOTE_MAX: usize = 1000;
pub const MARK_AROUND_MAX: usize = 120;
pub const MARK_SECTION_MAX: usize = 200;
pub const MARK_NOTE_MAX: usize = 4000;
/// The state of a handoff; the first is the default.
pub const HANDOFF_STATES: &[&str] = &["open", "accepted", "expired", "returned", "closed"];
/// How a returned work order came out.
pub const HANDOFF_RESULTS: &[&str] = &["done", "partial", "none"];
/// Most lines of `returned`, and so the highest `n` of one.
pub const RETURNED_MAX: usize = 30;
/// The longest `judgement` of a status update, in characters.
pub const STATUS_JUDGEMENT_MAX: usize = 600;
/// The state of an open loop; the first is the default.
pub const LOOP_STATES: &[&str] = &["open", "closed", "handed_back"];
/// What a service costs.
pub const PLANS: &[&str] = &["free", "paid", "none"];

/// Every id prefix a loop's `item` may point at.
pub const ANY_ITEM: &[&str] = &[
    "FT", "CAT", "AS", "PL", "RD", "CDX", "PJ", "ST", "SP", "F", "D", "RL", "IN", "PRC", "CP",
    "OL", "PE", "SV", "DV",
];

fn text(max: usize) -> FieldType {
    FieldType::Text { max }
}

fn md(max: usize) -> FieldType {
    FieldType::Markdown { max }
}

fn one_of(v: &[&str]) -> FieldType {
    FieldType::Enum(v.iter().map(|s| (*s).to_owned()).collect())
}

fn list(max_items: usize, max_len: usize) -> FieldType {
    FieldType::TextList { max_items, max_len }
}

fn int(min: i64, max: i64) -> FieldType {
    FieldType::Int { min, max }
}

fn refs(prefixes: &[&str]) -> FieldType {
    FieldType::Ref {
        namespaces: prefixes.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn sensitive(t: FieldType) -> FieldType {
    FieldType::Sensitive(Box::new(t))
}

fn tags() -> FieldSpec {
    FieldSpec::new("tags", FieldType::SlugList { max_items: 20 }, false, "tags")
}

fn f(name: &str, ty: FieldType, required: bool, what: &str) -> FieldSpec {
    FieldSpec::new(name, ty, required, what)
}

fn import_fields() -> Vec<FieldSpec> {
    vec![
        f(
            "import_key",
            text(200),
            false,
            "where an import found it: repo:path#anchor",
        ),
        f(
            "import_hash",
            text(64),
            false,
            "sha256 of the imported bytes",
        ),
    ]
}

/// An addendum to a decision: a later note on it, kept apart from the text.
fn addenda() -> FieldSpec {
    f(
        "addenda",
        FieldType::List {
            item: Box::new(FieldType::Object {
                fields: vec![
                    f("at", FieldType::When, false, "when it was added"),
                    f("title", text(200), true, "what it is"),
                    f("body", md(16 * 1024), true, "the note"),
                    f("pos", int(0, 100_000), false, "position in the source file"),
                    f("heading", text(300), false, "the heading line, verbatim"),
                ],
            }),
            max_items: 10,
        },
        false,
        "later notes: an addendum, a status update",
    )
}

fn decision() -> KindSpec {
    let mut fields = vec![
        f("title", text(200), true, "what was decided or asked"),
        f(
            "status",
            one_of(DECISION_STATUSES),
            false,
            "default proposed",
        ),
        f(
            "decided_at",
            FieldType::When,
            false,
            "when it was decided (home zone)",
        ),
        f(
            "when_text",
            text(40),
            false,
            "the heading time when it is not a When",
        ),
        f("question", text(1000), false, "what was asked"),
        f(
            "words",
            md(8 * 1024),
            false,
            "the owner's exact words only; never edited after create",
        ),
        f(
            "words_label",
            one_of(DECISION_LABELS),
            false,
            "who said the words; needed when words is set",
        ),
        f(
            "reading",
            md(8 * 1024),
            false,
            "the agent's reading, kept apart from the words",
        ),
        f("options", list(8, 200), false, "the options"),
        f(
            "outcome",
            text(2000),
            false,
            "one paragraph: what was decided",
        ),
        f(
            "body",
            md(64 * 1024),
            false,
            "the decided points as written",
        ),
        addenda(),
        f("amends", list(20, 40), false, "parts it changes: F-004.5"),
        f(
            "source",
            text(300),
            false,
            "where it came from: chat date and surface, an import",
        ),
        f(
            "file_pos",
            int(0, 100_000),
            false,
            "position in the source file",
        ),
    ];
    fields.extend(import_fields());
    fields.push(tags());
    KindSpec {
        name: DECISION.into(),
        prefix: DECISION_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields,
    }
}

fn legacy_decision() -> KindSpec {
    let mut fields = vec![
        f("title", text(200), true, "the decision's title"),
        f(
            "decided_at",
            FieldType::When,
            false,
            "when it was decided (home zone)",
        ),
        f(
            "when_text",
            text(40),
            false,
            "the heading time when it is not a When",
        ),
        f("who", text(40), false, "who decided"),
        f("heading", text(300), false, "the heading line, verbatim"),
        f("md", md(64 * 1024), false, "the section body, verbatim"),
        f(
            "group_of",
            refs(&[LEGACY_PREFIX]),
            false,
            "a member of a grouped heading points at the first",
        ),
        addenda(),
        f(
            "file_pos",
            int(0, 100_000),
            false,
            "position in the source file",
        ),
    ];
    fields.extend(import_fields());
    KindSpec {
        name: LEGACY_DECISION.into(),
        prefix: LEGACY_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields,
    }
}

/// The fields a rule and an instruction share: the confirm path.
fn confirm_fields() -> Vec<FieldSpec> {
    vec![
        f(
            "state",
            one_of(RULE_STATES),
            false,
            "default proposed; only the owner confirms",
        ),
        f(
            "goes_live",
            one_of(GOES_LIVE),
            false,
            "default on_confirm; on_switch waits for the switch",
        ),
        f(
            "confirmed_hash",
            text(11),
            false,
            "c- and 8 hex of the content; written only by the owner",
        ),
        f(
            "confirm_note",
            text(500),
            false,
            "the owner's words of the yes, quoted",
        ),
        f(
            "label",
            one_of(LABELS),
            false,
            "who stands behind the words",
        ),
        f(
            "retired_by",
            text(40),
            false,
            "the decision that retired it",
        ),
    ]
}

fn rule() -> KindSpec {
    let mut fields = vec![
        f("code", text(16), true, "RULE-S-01; unique, never changes"),
        f("group", one_of(RULE_GROUPS), true, "W D C S H A T"),
        f("text", text(300), true, "the rule, one short statement"),
        f(
            "strength",
            one_of(STRENGTHS),
            true,
            "safety, must or should",
        ),
        f(
            "scope",
            text(40),
            true,
            "all, code, pm, or a project id PJ-n",
        ),
        f(
            "decisions",
            list(10, 40),
            true,
            "the decisions it comes from; the first is its source",
        ),
        f("sources", text(300), false, "the raw source cell"),
        f(
            "review_on",
            FieldType::When,
            false,
            "review date; never on a safety rule",
        ),
        f(
            "gotcha",
            FieldType::Bool,
            false,
            "a trap that was fallen into once",
        ),
        f(
            "prevented",
            int(0, 1_000_000_000),
            false,
            "times it stopped a mistake; count_prevented bumps it",
        ),
    ];
    fields.extend(confirm_fields());
    fields.extend(import_fields());
    fields.push(f(
        "applies_to",
        list(10, 80),
        false,
        "where it applies: op:, kind:, field: or tag:, parts joined by +",
    ));
    KindSpec {
        name: RULE.into(),
        prefix: RULE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields,
    }
}

fn instruction() -> KindSpec {
    let mut fields = vec![
        f(
            "file",
            one_of(INSTRUCTION_FILES),
            true,
            "the instruction file it is a section of",
        ),
        f("code", text(16), true, "R5, P1, SO-1, AGENTS-9, head"),
        f(
            "md",
            md(16 * 1024),
            true,
            "the section, verbatim, heading included",
        ),
        f("file_pos", int(0, 100_000), false, "position in the file"),
    ];
    fields.extend(confirm_fields());
    fields.extend(import_fields());
    KindSpec {
        name: INSTRUCTION.into(),
        prefix: INSTRUCTION_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields,
    }
}

/// A procedure version: the manifest of its blobs and its digest, and the
/// confirm path. `confirmed_hash` holds the full digest the owner confirmed.
fn procedure() -> KindSpec {
    use crate::procedure::{MAX_FILE_SIZE, MAX_FILES, MAX_NAME, MAX_PATH};
    KindSpec {
        name: PROCEDURE.into(),
        prefix: PROCEDURE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f(
                "name",
                text(MAX_NAME),
                true,
                "the skill name: lowercase letters, digits, hyphens",
            ),
            f(
                "version",
                int(1, 1_000_000),
                true,
                "1, 2, ...: one record per version",
            ),
            f(
                "files",
                FieldType::List {
                    item: Box::new(FieldType::Object {
                        fields: vec![
                            f("path", text(MAX_PATH), true, "SKILL.md or references/x.md"),
                            f("sha256", text(64), true, "the blob's sha256, 64 hex"),
                            f("size", int(0, MAX_FILE_SIZE), true, "bytes"),
                        ],
                    }),
                    max_items: MAX_FILES,
                },
                true,
                "the manifest: every file as a blob",
            ),
            f(
                "digest",
                text(71),
                true,
                "sha256: and the manifest's digest, the content hash",
            ),
            f(
                "focus_on",
                list(10, 54),
                false,
                "kinds or tag:<tag> a brief focus names it for",
            ),
            f(
                "state",
                one_of(PROCEDURE_STATES),
                false,
                "default proposed; only the owner confirms",
            ),
            f(
                "confirmed_hash",
                text(71),
                false,
                "the digest the owner confirmed; written only by the owner",
            ),
            f(
                "confirm_note",
                text(500),
                false,
                "the owner's words of the yes, quoted",
            ),
            f(
                "confirmed_by",
                text(80),
                false,
                "who confirmed, and the proof's session; the owner's",
            ),
            f(
                "proposed_by",
                text(80),
                false,
                "the agent that proposed it; set at create",
            ),
            f(
                "retired_by",
                text(40),
                false,
                "the decision or newer version that retired it",
            ),
            tags(),
        ],
    }
}

fn checkpoint() -> KindSpec {
    KindSpec {
        name: CHECKPOINT.into(),
        prefix: CHECKPOINT_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("project", refs(&["PJ"]), false, "the project it is about"),
            f("summary", text(300), true, "one line"),
            f("done", list(20, 200), false, "what was finished"),
            f("decided", list(20, 200), false, "decision ids"),
            f("next", list(20, 200), false, "what comes next"),
            f(
                "blocked",
                list(20, 200),
                false,
                "what is stuck, and on what",
            ),
            f("loops", list(20, 20), false, "open loop ids"),
            f(
                "from_m",
                int(0, i64::MAX / 2),
                false,
                "first marker covered",
            ),
            f("to_m", int(0, i64::MAX / 2), false, "last marker covered"),
            f("session", text(48), false, "the session that wrote it"),
            f(
                "by_kind",
                one_of(CHECKPOINT_BY),
                false,
                "written or mechanical",
            ),
        ],
    }
}

fn handoff() -> KindSpec {
    KindSpec {
        name: HANDOFF.into(),
        prefix: CHECKPOINT_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f(
                "objective",
                text(300),
                true,
                "what the next session is to do",
            ),
            f("established", list(20, 200), false, "what is settled"),
            f("remaining", list(20, 200), true, "what is left"),
            f("constraints", list(20, 200), false, "what must hold"),
            f("claim", text(20), false, "the claim the work is under"),
            f("worktree", text(200), false, "where the code is"),
            f("branch", text(120), false, "the branch"),
            f(
                "cursor",
                int(0, i64::MAX / 2),
                false,
                "the marker to wake from",
            ),
            f(
                "card_hash",
                text(16),
                false,
                "the card it was written under",
            ),
            f("receiver", text(80), true, "desk-a, code, next-chat or any"),
            f("state", one_of(HANDOFF_STATES), false, "default open"),
            f("accepted_by", text(48), false, "the session that took it"),
            f("item", refs(&["FT"]), false, "the ticket"),
            f("role", text(40), false, "pm, builder, reviewer or research"),
            f("model", text(80), false, "the model assigned"),
            f(
                "paths",
                list(20, 200),
                false,
                "files it will touch: a path or dir/**",
            ),
            f("devices", list(10, 40), false, "devices it will touch"),
            f("parent", text(48), false, "the session that issued it"),
            f("orders", list(5, 200), false, "the issuer's orders"),
            f("understood", text(300), false, "what the taker understood"),
            f("result", one_of(HANDOFF_RESULTS), false, "how it came out"),
            f(
                "returned",
                FieldType::List {
                    item: Box::new(FieldType::Object {
                        fields: vec![
                            f(
                                "n",
                                int(1, RETURNED_MAX as i64),
                                true,
                                "the line of remaining",
                            ),
                            f("met", FieldType::Bool, true, "was it met"),
                            f("how", one_of(&HOWS), false, "how that is known"),
                            f("ref", text(200), false, "what shows it"),
                            f("why", text(200), false, "why not; needed when not met"),
                        ],
                    }),
                    max_items: RETURNED_MAX,
                },
                false,
                "each line of remaining, answered",
            ),
        ],
    }
}

/// When and by whom are the write's own time and writer, so neither is a field.
fn status_update() -> KindSpec {
    KindSpec {
        name: STATUS_UPDATE.into(),
        prefix: STATUS_UPDATE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("title", text(200), true, "one line: what happened"),
            f(
                "body",
                md(STATUS_BODY_MAX),
                true,
                "what was done since the last one, short and high level",
            ),
            f(
                "from_m",
                int(0, i64::MAX / 2),
                false,
                "first marker covered",
            ),
            f("to_m", int(0, i64::MAX / 2), false, "last marker covered"),
            f(
                "judgement",
                text(STATUS_JUDGEMENT_MAX),
                false,
                "the writer's own view",
            ),
            f("health", one_of(HEALTHS), false, "how the work stands"),
            f(
                "items",
                FieldType::List {
                    item: Box::new(refs(STATUS_ITEMS)),
                    max_items: 30,
                },
                false,
                "the ids it is about",
            ),
        ],
    }
}

/// Who and when are the write's own, so neither is a field.
fn mark() -> KindSpec {
    KindSpec {
        name: MARK.into(),
        prefix: MARK_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f(
                "target",
                text(MARK_TARGET_MAX),
                true,
                "what it is on: gem:<kind>/<name>",
            ),
            f("style", one_of(MARK_STYLES), true, "which kind of mark"),
            f("quote", text(MARK_QUOTE_MAX), false, "the marked words"),
            f(
                "before",
                text(MARK_AROUND_MAX),
                false,
                "the words just before the quote",
            ),
            f(
                "after",
                text(MARK_AROUND_MAX),
                false,
                "the words just after the quote",
            ),
            f(
                "section",
                text(MARK_SECTION_MAX),
                false,
                "the heading it is under",
            ),
            f("note", text(MARK_NOTE_MAX), false, "Flynn's note"),
        ],
    }
}

/// Who wrote it is the creating write's own writer, worked out by the server
/// (the computed `author`), so it is not a field a caller can send.
fn note() -> KindSpec {
    KindSpec {
        name: NOTE.into(),
        prefix: NOTE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f(
                "title",
                text(200),
                false,
                "one line; when empty the first line of the body stands for it",
            ),
            f(
                "body",
                md(NOTE_BODY_MAX),
                true,
                "the note, Markdown; - [ ] and - [x] are tick boxes",
            ),
            tags(),
            f(
                "pinned",
                FieldType::Bool,
                false,
                "kept at the top of the list; only Flynn pins",
            ),
            f(
                "archived",
                FieldType::Bool,
                false,
                "true hides it from the list; nothing is deleted",
            ),
            f(
                "for",
                one_of(NOTE_FOR),
                false,
                "an agent's note written for Flynn: flynn",
            ),
            f(
                "label",
                one_of(NOTE_LABELS),
                false,
                "owner (Flynn typed it) or relayed (an agent wrote down what he said)",
            ),
            f(
                "source",
                one_of(NOTE_SOURCES),
                false,
                "where it was written: portal, capture or mcp",
            ),
        ],
    }
}

fn open_loop() -> KindSpec {
    KindSpec {
        name: OPEN_LOOP.into(),
        prefix: OPEN_LOOP_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("text", text(300), true, "what is owed"),
            f(
                "owes",
                text(80),
                false,
                "who owes it: owner, agent:<name> or a note",
            ),
            f(
                "from_session",
                text(48),
                false,
                "the session that opened it",
            ),
            f("item", refs(ANY_ITEM), false, "the item it is about"),
            f("due", FieldType::When, false, "when it is due"),
            f("state", one_of(LOOP_STATES), false, "default open"),
            f("closed_note", text(300), false, "how it ended"),
        ],
    }
}

fn person() -> KindSpec {
    KindSpec {
        name: PERSON.into(),
        prefix: PERSON_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("full_name", sensitive(text(120)), true, "their name"),
            f("relation", text(80), false, "how they relate to the owner"),
            f(
                "private_notes",
                sensitive(md(4 * 1024)),
                false,
                "private notes",
            ),
            tags(),
        ],
    }
}

fn service() -> KindSpec {
    KindSpec {
        name: SERVICE.into(),
        prefix: SERVICE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("name", text(120), true, "the service"),
            f("provider", text(80), false, "who runs it"),
            f("url", text(300), false, "its address"),
            f("plan", one_of(PLANS), false, "free, paid or none"),
            f(
                "limit_note",
                text(300),
                false,
                "the free-tier limit to watch",
            ),
            tags(),
        ],
    }
}

fn device() -> KindSpec {
    KindSpec {
        name: DEVICE.into(),
        prefix: DEVICE_PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            f("name", text(120), true, "the device"),
            f("asset", refs(&["AS"]), false, "the asset it is"),
            f(
                "plugin",
                FieldType::Slug,
                false,
                "the device plugin that serves it",
            ),
            f(
                "config_id",
                FieldType::Slug,
                false,
                "its id in the config file",
            ),
            f("job", text(200), false, "what it is for right now"),
            f("system", text(80), false, "what it runs"),
            f(
                "state",
                one_of(DEVICE_STATES),
                false,
                "waiting for the owner's yes, ready to use, or retired; default waiting",
            ),
            f(
                "addresses",
                list(8, 253),
                false,
                "names and addresses it answers at, tried in order",
            ),
            f(
                "reach",
                one_of(DEVICE_REACH),
                false,
                "ssh (default), or screen: a TV with the FlynnOS app, shown things with the tv tool, no shell",
            ),
            f(
                "port",
                int(1, 65535),
                false,
                "its SSH port, default 22; for a screen, the TV app's port",
            ),
            f("login", text(32), false, "the login FlynnOS uses on it"),
            f(
                "host_keys",
                list(4, 1000),
                false,
                "its public SSH identity, from the setup line",
            ),
            f(
                "screen_pin",
                text(64),
                false,
                "a screen's TLS certificate SHA-256 (64 hex), read from it over ADB",
            ),
            f(
                "ha_entity",
                text(120),
                false,
                "a screen's Home Assistant media player, to wake it and reach it over ADB",
            ),
            f("notes", md(4 * 1024), false, "anything odd about it"),
            f(
                "always_on",
                FieldType::Bool,
                false,
                "it should always be on, so silence means down; missing means no",
            ),
            tags(),
        ],
    }
}

/// Every new kind as the item store sees it.
pub fn kind_specs() -> Vec<KindSpec> {
    vec![
        decision(),
        legacy_decision(),
        rule(),
        instruction(),
        procedure(),
        checkpoint(),
        handoff(),
        status_update(),
        mark(),
        note(),
        open_loop(),
        person(),
        service(),
        device(),
    ]
}

/// Kinds that are never changed after they are written.
pub fn is_append_only(kind: &str) -> bool {
    matches!(kind, LEGACY_DECISION | CHECKPOINT)
}
