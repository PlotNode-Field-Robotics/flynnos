//! The ticket kinds, their statuses and groups, and their fields
//! (tickets-spec §4.1, §4.2; F-004, F-011 #1).
//!
//! Every kind numbers under `FT` (one counter, F-004). The tables here are
//! the only place a kind or a status is spelled; adding one is a design
//! change for the owner (§4.2).

use flynnos_items::schema::{FieldSpec, FieldType, HOWS, KindSpec};

/// The id prefix every ticket kind shares.
pub const PREFIX: &str = "FT";
/// The kind of a category record (the `@categories` registry).
pub const CATEGORY_KIND: &str = "category";
/// The id prefix of category records.
pub const CATEGORY_PREFIX: &str = "CAT";
/// The category a ticket has until someone sorts it (§4.4).
pub const UNSORTED: &str = "unsorted";
/// The kind a quick capture creates (F-011 #1).
pub const IDEA: &str = "idea";

/// The shared status groups (F-004 #2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Backlog,
    Todo,
    Active,
    Waiting,
    Done,
    Canceled,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::Backlog,
        Group::Todo,
        Group::Active,
        Group::Waiting,
        Group::Done,
        Group::Canceled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Group::Backlog => "backlog",
            Group::Todo => "todo",
            Group::Active => "active",
            Group::Waiting => "waiting",
            Group::Done => "done",
            Group::Canceled => "canceled",
        }
    }

    /// Done or canceled: the ticket is finished (closed).
    pub fn finished(self) -> bool {
        matches!(self, Group::Done | Group::Canceled)
    }
}

use Group::*;

/// One ticket kind: its name and its statuses in order, each with its group.
pub struct KindDef {
    pub name: &'static str,
    pub statuses: &'static [(&'static str, Group)],
}

/// §4.2, in the spec's order.
pub const KINDS: &[KindDef] = &[
    KindDef {
        name: "idea",
        statuses: &[
            ("new", Backlog),
            ("exploring", Active),
            ("parked", Waiting),
            ("promoted", Done),
            ("dropped", Canceled),
        ],
    },
    KindDef {
        name: "task",
        statuses: &[
            ("backlog", Backlog),
            ("todo", Todo),
            ("doing", Active),
            // FT-1164: builds and bugs have review; a task takes it too, so a
            // bulk move to "in review" needs no sorting by kind
            ("review", Active),
            ("waiting", Waiting),
            ("done", Done),
            ("canceled", Canceled),
        ],
    },
    KindDef {
        name: "chore",
        statuses: &[
            ("todo", Todo),
            ("doing", Active),
            ("done", Done),
            ("skipped", Canceled),
        ],
    },
    KindDef {
        name: "errand",
        statuses: &[("todo", Todo), ("done", Done), ("canceled", Canceled)],
    },
    KindDef {
        name: "maintenance",
        statuses: &[
            ("todo", Todo),
            ("scheduled", Todo),
            ("doing", Active),
            ("waiting_parts", Waiting),
            ("done", Done),
            ("skipped", Canceled),
        ],
    },
    KindDef {
        name: "purchase",
        statuses: &[
            ("wanted", Backlog),
            ("researching", Active),
            ("ordered", Waiting),
            ("received", Done),
            ("canceled", Canceled),
        ],
    },
    KindDef {
        name: "build",
        statuses: &[
            ("backlog", Backlog),
            ("todo", Todo),
            ("doing", Active),
            ("review", Active),
            ("waiting", Waiting),
            ("done", Done),
            ("canceled", Canceled),
        ],
    },
    KindDef {
        name: "bug",
        statuses: &[
            ("new", Backlog),
            ("confirmed", Todo),
            ("fixing", Active),
            ("review", Active),
            ("waiting", Waiting),
            ("fixed", Done),
            ("wont_fix", Canceled),
        ],
    },
    KindDef {
        name: "question",
        statuses: &[
            ("open", Todo),
            ("asked", Waiting),
            ("answered", Done),
            ("dropped", Canceled),
        ],
    },
    KindDef {
        name: "epic",
        statuses: &[
            ("backlog", Backlog),
            ("todo", Todo),
            ("active", Active),
            ("done", Done),
            ("canceled", Canceled),
        ],
    },
];

/// Resolutions a close may record (§4.1); `done` for the done group, the
/// others for canceled.
pub const RESOLUTIONS: &[&str] = &["done", "wont_do", "duplicate", "obsolete"];
/// Priorities, lowest first.
pub const PRIORITIES: &[&str] = &["none", "low", "normal", "high", "urgent"];

/// The ticket kind named `name`.
pub fn def(name: &str) -> Option<&'static KindDef> {
    KINDS.iter().find(|k| k.name == name)
}

/// Is `name` a ticket kind (not a category)?
pub fn is_ticket(name: &str) -> bool {
    def(name).is_some()
}

/// The names of every ticket kind.
pub fn ticket_kinds() -> Vec<&'static str> {
    KINDS.iter().map(|k| k.name).collect()
}

impl KindDef {
    /// The group of `status` in this kind.
    pub fn group_of(&self, status: &str) -> Option<Group> {
        self.statuses
            .iter()
            .find(|(s, _)| *s == status)
            .map(|(_, g)| *g)
    }

    /// The kind's first status (a new ticket's default).
    pub fn first(&self) -> &'static str {
        self.statuses[0].0
    }

    /// The kind's first status in group `g`.
    pub fn first_in(&self, g: Group) -> Option<&'static str> {
        self.statuses.iter().find(|(_, x)| *x == g).map(|(s, _)| *s)
    }

    /// The status a reopened ticket returns to: the first in todo, else
    /// backlog, else active, else the first.
    pub fn open_status(&self) -> &'static str {
        [Todo, Backlog, Active]
            .iter()
            .find_map(|g| self.first_in(*g))
            .unwrap_or(self.first())
    }

    /// The kind has a status in group `g`.
    pub fn has(&self, g: Group) -> bool {
        self.first_in(g).is_some()
    }
}

fn text(max: usize) -> FieldType {
    FieldType::Text { max }
}

/// The fields every ticket kind has (§4.1). `body_max` differs per kind.
fn base(def: &KindDef, body_max: usize) -> Vec<FieldSpec> {
    let statuses: Vec<String> = def.statuses.iter().map(|(s, _)| (*s).to_owned()).collect();
    vec![
        FieldSpec::new(
            "subject",
            text(80),
            true,
            "one line; there is no separate name",
        ),
        FieldSpec::new(
            "status",
            FieldType::Enum(statuses),
            false,
            "the kind's own status; default its first",
        ),
        FieldSpec::new(
            "category",
            text(81),
            false,
            "a code from @categories (area or area.sub); default unsorted",
        ),
        FieldSpec::new(
            "tags",
            FieldType::SlugList { max_items: 20 },
            false,
            "free slugs",
        ),
        FieldSpec::new(
            "priority",
            FieldType::Enum(PRIORITIES.iter().map(|p| (*p).to_owned()).collect()),
            false,
            "default none",
        ),
        FieldSpec::new(
            "body",
            FieldType::Markdown { max: body_max },
            false,
            "the longer text",
        ),
        FieldSpec::new(
            "origin_note",
            text(500),
            false,
            "what sparked it when that is not an item",
        ),
        FieldSpec::new(
            "start",
            FieldType::When,
            false,
            "hidden from ready until then",
        ),
        FieldSpec::new("planned", FieldType::When, false, "when it is planned"),
        FieldSpec::new("due", FieldType::When, false, "the hard deadline"),
        FieldSpec::new(
            "waiting_on",
            text(80),
            false,
            "owner, part, weather, agent:<name> or free text; required while waiting",
        ),
        FieldSpec::new(
            "known",
            FieldType::Object {
                fields: vec![
                    FieldSpec::new(
                        "how",
                        FieldType::Enum(HOWS.iter().map(|h| (*h).to_owned()).collect()),
                        true,
                        "said, ran, seen or confirmed",
                    ),
                    FieldSpec::new("ref", text(200), false, "what shows it"),
                ],
            },
            false,
            "how the outcome is known",
        ),
    ]
}

/// The extra fields of one kind (§4.2).
fn extra(name: &str) -> Vec<FieldSpec> {
    let list = |max_items: usize, max_len: usize| FieldType::TextList { max_items, max_len };
    match name {
        "maintenance" => vec![
            FieldSpec::new("parts", list(30, 200), false, "parts needed"),
            FieldSpec::new("cost", FieldType::Money, false, "what it cost"),
        ],
        "purchase" => vec![
            FieldSpec::new("vendor", text(100), false, "where from"),
            FieldSpec::new("cost", FieldType::Money, false, "price"),
            FieldSpec::new("url", text(2000), false, "product page"),
            FieldSpec::new(
                "qty",
                FieldType::Int { min: 1, max: 9999 },
                false,
                "how many",
            ),
        ],
        "build" => vec![
            FieldSpec::new("repo", FieldType::Slug, false, "the repository"),
            FieldSpec::new(
                "acceptance",
                FieldType::Checklist { max_items: 30 },
                false,
                "done when",
            ),
            FieldSpec::new("prs", list(20, 200), false, "pull requests"),
        ],
        "bug" => vec![
            FieldSpec::new(
                "severity",
                FieldType::Enum(
                    ["low", "normal", "high", "critical"]
                        .iter()
                        .map(|s| (*s).to_owned())
                        .collect(),
                ),
                false,
                "how bad",
            ),
            FieldSpec::new(
                "repro",
                FieldType::Markdown { max: 8 * 1024 },
                false,
                "how to reproduce",
            ),
            FieldSpec::new("repo", FieldType::Slug, false, "the repository"),
        ],
        "question" => vec![
            FieldSpec::new("choices", list(8, 200), false, "the options"),
            FieldSpec::new("recommendation", text(500), false, "Claude's pick and why"),
            FieldSpec::new(
                "answer",
                text(8 * 1024),
                false,
                "the owner's answer, verbatim (owner only)",
            ),
            FieldSpec::new(
                "import_key",
                text(200),
                false,
                "where an import found it: repo:path#anchor",
            ),
            FieldSpec::new(
                "import_hash",
                text(64),
                false,
                "sha256 of the imported bytes",
            ),
        ],
        "epic" => vec![
            FieldSpec::new("goal", text(500), false, "what it is for"),
            FieldSpec::new("orders", list(5, 200), false, "orders for this push"),
            FieldSpec::new(
                "acceptance",
                FieldType::Checklist { max_items: 30 },
                false,
                "done when",
            ),
        ],
        _ => Vec::new(),
    }
}

/// Every kind as the item store sees it: the ten ticket kinds, then the
/// category record.
pub fn kind_specs() -> Vec<KindSpec> {
    // any ticket but an idea can be a parent (an idea can't have children,
    // F-011 #1); an idea can sit under any of them
    let parents: Vec<String> = KINDS
        .iter()
        .filter(|k| k.name != IDEA)
        .map(|k| k.name.to_owned())
        .collect();
    let mut out: Vec<KindSpec> = KINDS
        .iter()
        .map(|d| {
            let body = if d.name == IDEA { 4 * 1024 } else { 64 * 1024 };
            let mut fields = base(d, body);
            fields.extend(extra(d.name));
            KindSpec {
                name: d.name.to_owned(),
                prefix: PREFIX.to_owned(),
                parent_kinds: parents.clone(),
                fields,
            }
        })
        .collect();
    out.push(KindSpec {
        name: CATEGORY_KIND.to_owned(),
        prefix: CATEGORY_PREFIX.to_owned(),
        parent_kinds: Vec::new(),
        fields: vec![
            FieldSpec::new("code", text(81), true, "area or area.sub; never changes"),
            FieldSpec::new("label", text(80), true, "what people see"),
            FieldSpec::new("archived", FieldType::Bool, false, "no new tickets"),
        ],
    });
    out
}

/// A category code: `area` or `area.sub`, each part a slug of at most 40.
pub fn valid_code(code: &str) -> bool {
    let slug = |s: &str| {
        let b = s.as_bytes();
        !b.is_empty()
            && b.len() <= 40
            && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
    };
    match code.split_once('.') {
        None => slug(code),
        Some((a, b)) => slug(a) && slug(b),
    }
}

/// The parent code of a second-level code (`home` of `home.solar`).
pub fn parent_code(code: &str) -> Option<&str> {
    code.split_once('.').map(|(a, _)| a)
}
