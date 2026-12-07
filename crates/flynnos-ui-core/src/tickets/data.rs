//! The tickets view's data: what the view reads and writes, independent of
//! how it is fetched. Shapes follow `docs/design/tickets-spec.md` §4 and §8
//! (MCP `find`/`get` rows and `plan` ops), so a client over MCP maps onto
//! them one to one.

use std::collections::BTreeMap;

/// The status groups (spec §4.2).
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

    pub fn finished(self) -> bool {
        matches!(self, Group::Done | Group::Canceled)
    }
}

/// The six lanes (spec §11.1, ids as the server's computed `lane` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Ideas,
    Todo,
    InProgress,
    BlockedWaiting,
    NeedsFlynn,
    Done,
}

impl Lane {
    /// Lane order on screen, left to right.
    pub const ALL: [Lane; 6] = [
        Lane::Ideas,
        Lane::Todo,
        Lane::InProgress,
        Lane::BlockedWaiting,
        Lane::NeedsFlynn,
        Lane::Done,
    ];

    /// The server's lane id.
    pub fn id(self) -> &'static str {
        match self {
            Lane::Ideas => "ideas",
            Lane::Todo => "todo",
            Lane::InProgress => "in_progress",
            Lane::BlockedWaiting => "blocked_waiting",
            Lane::NeedsFlynn => "needs_flynn",
            Lane::Done => "done",
        }
    }

    pub fn from_id(id: &str) -> Option<Lane> {
        Lane::ALL.into_iter().find(|l| l.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Lane::Ideas => "IDEAS",
            Lane::Todo => "TO DO",
            Lane::InProgress => "IN PROGRESS",
            Lane::BlockedWaiting => "BLOCKED / WAITING",
            Lane::NeedsFlynn => "NEEDS FLYNN",
            Lane::Done => "DONE",
        }
    }
}

/// How a field's value is edited and shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldType {
    /// One line of text.
    Text,
    /// Several lines (Markdown).
    Markdown,
    /// One of a fixed list.
    Enum(&'static [&'static str]),
    /// A whole number.
    Int,
    /// A date or date-time (`When`).
    When,
    /// Money: amount and currency.
    Money,
    /// One text per line.
    TextList,
    /// Checklist rows, each done or not.
    Checklist,
    /// Tags (slugs).
    Tags,
    /// An item id of a namespace (`AS`, `FT`...).
    Ref(&'static str),
    /// A slug.
    Slug,
}

/// One editable field.
#[derive(Clone, Copy, Debug)]
pub struct FieldDef {
    pub name: &'static str,
    pub label: &'static str,
    pub ty: FieldType,
    /// Required when a ticket of the kind is created (spec §11.3).
    pub required: bool,
}

const fn f(name: &'static str, label: &'static str, ty: FieldType, required: bool) -> FieldDef {
    FieldDef {
        name,
        label,
        ty,
        required,
    }
}

pub const PRIORITIES: &[&str] = &["none", "low", "normal", "high", "urgent"];
pub const SEVERITIES: &[&str] = &["low", "normal", "high", "critical"];
pub const RESOLUTIONS: &[&str] = &["done", "wont_do", "duplicate", "obsolete"];

/// A kind with its statuses (in order, each with its group) and its own
/// fields (spec §4.2).
#[derive(Clone, Copy, Debug)]
pub struct KindInfo {
    pub name: &'static str,
    pub statuses: &'static [(&'static str, Group)],
    pub fields: &'static [FieldDef],
}

use Group::*;

pub const KINDS: &[KindInfo] = &[
    KindInfo {
        name: "idea",
        statuses: &[
            ("new", Backlog),
            ("exploring", Active),
            ("parked", Waiting),
            ("promoted", Done),
            ("dropped", Canceled),
        ],
        fields: &[],
    },
    KindInfo {
        name: "task",
        statuses: &[
            ("backlog", Backlog),
            ("todo", Todo),
            ("doing", Active),
            ("waiting", Waiting),
            ("done", Done),
            ("canceled", Canceled),
        ],
        fields: &[],
    },
    KindInfo {
        name: "chore",
        statuses: &[
            ("todo", Todo),
            ("doing", Active),
            ("done", Done),
            ("skipped", Canceled),
        ],
        fields: &[],
    },
    KindInfo {
        name: "errand",
        statuses: &[("todo", Todo), ("done", Done), ("canceled", Canceled)],
        fields: &[],
    },
    KindInfo {
        name: "maintenance",
        statuses: &[
            ("todo", Todo),
            ("scheduled", Todo),
            ("doing", Active),
            ("waiting_parts", Waiting),
            ("done", Done),
            ("skipped", Canceled),
        ],
        fields: &[
            f("parts", "parts", FieldType::TextList, false),
            f("cost", "cost", FieldType::Money, false),
            f("about", "about", FieldType::Ref("AS"), true),
        ],
    },
    KindInfo {
        name: "purchase",
        statuses: &[
            ("wanted", Backlog),
            ("researching", Active),
            ("ordered", Waiting),
            ("received", Done),
            ("canceled", Canceled),
        ],
        fields: &[
            f("vendor", "vendor", FieldType::Text, false),
            f("cost", "cost", FieldType::Money, false),
            f("url", "url", FieldType::Text, false),
            f("qty", "qty", FieldType::Int, false),
        ],
    },
    KindInfo {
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
        fields: &[
            f("repo", "repo", FieldType::Slug, false),
            f("acceptance", "acceptance", FieldType::Checklist, false),
            f("prs", "prs", FieldType::TextList, false),
        ],
    },
    KindInfo {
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
        fields: &[
            f("severity", "severity", FieldType::Enum(SEVERITIES), false),
            f("repro", "repro", FieldType::Markdown, false),
            f("repo", "repo", FieldType::Slug, false),
        ],
    },
    KindInfo {
        name: "question",
        statuses: &[
            ("open", Todo),
            ("asked", Waiting),
            ("answered", Done),
            ("dropped", Canceled),
        ],
        fields: &[
            f("choices", "choices", FieldType::TextList, false),
            f("recommendation", "recommendation", FieldType::Text, false),
            // Owner only (F-025): the view shows it read-only unless the
            // viewer is the owner.
            f("answer", "answer", FieldType::Markdown, false),
        ],
    },
    KindInfo {
        name: "decision",
        statuses: &[
            ("proposed", Todo),
            ("discussing", Active),
            ("decided", Done),
            ("rejected", Canceled),
        ],
        fields: &[
            f("options", "options", FieldType::TextList, false),
            f("outcome", "outcome", FieldType::Text, false),
        ],
    },
    KindInfo {
        name: "epic",
        statuses: &[
            ("backlog", Backlog),
            ("todo", Todo),
            ("active", Active),
            ("done", Done),
            ("canceled", Canceled),
        ],
        fields: &[
            f("goal", "goal", FieldType::Text, false),
            f("acceptance", "acceptance", FieldType::Checklist, false),
        ],
    },
];

pub fn kind_info(name: &str) -> Option<&'static KindInfo> {
    KINDS.iter().find(|k| k.name == name)
}

impl KindInfo {
    pub fn status_names(&self) -> Vec<&'static str> {
        self.statuses.iter().map(|(s, _)| *s).collect()
    }

    pub fn group_of(&self, status: &str) -> Option<Group> {
        self.statuses
            .iter()
            .find(|(s, _)| *s == status)
            .map(|(_, g)| *g)
    }

    /// The first status in a group (what a lane move lands on).
    pub fn first_in(&self, group: Group) -> Option<&'static str> {
        self.statuses
            .iter()
            .find(|(_, g)| *g == group)
            .map(|(s, _)| *s)
    }

    pub fn field(&self, name: &str) -> Option<&'static FieldDef> {
        self.fields.iter().find(|d| d.name == name)
    }

    /// Whether the kind has a waiting status.
    pub fn can_wait(&self) -> bool {
        self.statuses.iter().any(|(_, g)| *g == Waiting)
    }
}

/// Base fields every kind has (spec §4.1), the ones a person edits. `status`
/// and `kind` choices depend on the ticket and are filled in by the editor.
pub const BASE_FIELDS: &[FieldDef] = &[
    f("subject", "subject", FieldType::Text, true),
    f("status", "status", FieldType::Text, false),
    f("kind", "kind", FieldType::Text, false),
    f("priority", "priority", FieldType::Enum(PRIORITIES), false),
    f("category", "category", FieldType::Text, false),
    f("tags", "tags", FieldType::Tags, false),
    f("start", "start", FieldType::When, false),
    f("planned", "planned", FieldType::When, false),
    f("due", "due", FieldType::When, false),
    f("waiting_on", "waiting on", FieldType::Text, false),
    f("body", "body", FieldType::Markdown, false),
    f("origin_note", "origin note", FieldType::Text, false),
];

/// Every editable field of a kind: base fields, then the kind's own.
pub fn editable_fields(kind: &str) -> Vec<FieldDef> {
    let mut v: Vec<FieldDef> = BASE_FIELDS.to_vec();
    if let Some(k) = kind_info(kind) {
        v.extend_from_slice(k.fields);
    }
    v
}

/// One checklist row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckItem {
    pub text: String,
    pub done: bool,
}

/// A field value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Int(i64),
    /// Canonical decimal string and ISO 4217 code.
    Money {
        amount: String,
        currency: String,
    },
    List(Vec<String>),
    Checklist(Vec<CheckItem>),
}

impl Value {
    /// One-line display.
    pub fn show(&self) -> String {
        match self {
            Value::Text(t) => t.clone(),
            Value::Int(n) => n.to_string(),
            Value::Money { amount, currency } => match currency.as_str() {
                "USD" => format!("${amount}"),
                c => format!("{amount} {c}"),
            },
            Value::List(l) => l.join(" · "),
            Value::Checklist(c) => {
                let done = c.iter().filter(|i| i.done).count();
                format!("{done}/{} done", c.len())
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Value::Text(t) => t.is_empty(),
            Value::List(l) => l.is_empty(),
            Value::Checklist(c) => c.is_empty(),
            _ => false,
        }
    }
}

/// Who holds a live claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    /// `cl-N`, what `release` takes.
    pub claim: String,
    pub agent: String,
    pub expires_in_s: u32,
}

/// A link as the detail pane lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkVm {
    /// `LK-n`.
    pub id: String,
    /// `about`, `blocks`, `in_project`, `link`...
    pub ty: String,
    /// True when the ticket is the target (inward).
    pub inward: bool,
    pub other: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub blob: String,
    pub filename: String,
    pub mime: String,
    /// The attachment link (`LK-n`): what a save in the viewer revises.
    pub lk: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub no: u32,
    pub by: String,
    pub at: String,
    pub body: String,
}

/// One row of the list (`find` columns).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub v: u32,
    pub kind: String,
    pub subject: String,
    pub status: String,
    pub group: Group,
    pub lane: Lane,
    pub category: String,
    pub priority: String,
    pub tags: Vec<String>,
    pub due: Option<String>,
    pub holder: Option<String>,
    pub overdue: bool,
    pub repeats: bool,
    pub urgency: i32,
    /// `FT-n` blocking it, when blocked.
    pub blocked_by: Vec<String>,
    pub waiting_on: Option<String>,
    pub resolution: Option<String>,
    /// Open question's choice count (Needs Flynn cards).
    pub choices: usize,
    pub recommendation: Option<String>,
    pub sparked_by: Option<String>,
    pub updated: String,
    /// Changes by others since Flynn last looked (0 = seen). The dot on the
    /// row (spec 11.4).
    pub unseen: u32,
}

/// A whole ticket (`get view=full`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub row: Row,
    pub body: String,
    pub origin_note: String,
    pub start: Option<String>,
    pub planned: Option<String>,
    pub fields: BTreeMap<String, Value>,
    pub holder: Option<Holder>,
    pub epic: Option<String>,
    pub project: Option<String>,
    pub links: Vec<LinkVm>,
    pub attachments: Vec<Attachment>,
    pub comments: Vec<Comment>,
    pub created: String,
    pub created_by: String,
    pub updated_by: String,
    pub history_len: u32,
    /// The seen marker: the version Flynn last looked at (0 = never).
    pub seen: u32,
    /// What others changed since the marker, oldest first (from `history`:
    /// who, which fields, why).
    pub changes: Vec<Change>,
}

/// One field of one change: `priority normal → high`. The service names the
/// fields (`changed_since_seen[].fields`); the values come from joining
/// `history`, and are `None` when it does not carry them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// How the owner's own writes through the Mac app are shown (ledger name
/// `flynn`, role `human`). Views that style Flynn's lines accept this label
/// as well as the raw name.
pub const HUMAN_LABEL: &str = "Flynn (via Mac app)";

/// Whether a shown author is Flynn (raw ledger name or [`HUMAN_LABEL`]).
pub fn is_flynn(by: &str) -> bool {
    by == "flynn" || by == HUMAN_LABEL
}

/// One write by someone else since Flynn last looked: a row of
/// `get {id, seen:true}.changed_since_seen` (spec 11.4: `{version, rc,
/// agent, role, op, fields, reasons, mine}`), joined with `history`.
///
/// The join, which the real client does: for each `changed_since_seen` row,
/// read `history {targets:[id]}` and take the entry with the same version
/// `v` for `at` and, where the history carries them, each field's before and
/// after value. Without a before value the view shows only the new value
/// (taken from the ticket itself), never a guess.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The version it produced (`v`).
    pub version: u32,
    /// `rc-N`, the receipt of the write.
    pub receipt: String,
    /// Who (`claude`).
    pub agent: String,
    /// `owner` or `agent`.
    pub role: String,
    /// `update`, `close`, `comment`, `link`...
    pub op: String,
    pub fields: Vec<FieldChange>,
    /// The reasons given with the write (`reasons`).
    pub reasons: Vec<String>,
    /// Flynn's own write: it never counts as unseen.
    pub mine: bool,
    /// When (`14:02`), from `history`.
    pub at: Option<String>,
}

impl Ticket {
    pub fn id(&self) -> &str {
        &self.row.id
    }

    /// The current value of a field as a single line (empty when unset).
    pub fn show_field(&self, name: &str) -> String {
        let r = &self.row;
        match name {
            "subject" => r.subject.clone(),
            "status" => r.status.clone(),
            "kind" => r.kind.clone(),
            "priority" => r.priority.clone(),
            "category" => r.category.clone(),
            "tags" => r.tags.join(" · "),
            "start" => self.start.clone().unwrap_or_default(),
            "planned" => self.planned.clone().unwrap_or_default(),
            "due" => r.due.clone().unwrap_or_default(),
            "waiting_on" => r.waiting_on.clone().unwrap_or_default(),
            "resolution" => r.resolution.clone().unwrap_or_default(),
            "updated" => r.updated.clone(),
            "body" => self.body.clone(),
            "origin_note" => self.origin_note.clone(),
            other => self.fields.get(other).map(Value::show).unwrap_or_default(),
        }
    }
}

// ---- dates ----------------------------------------------------------------

/// Days since 1970-01-01 for a civil date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Parses the date part of a `When` (`2026-12-08` or `2026-12-08T...`).
pub fn parse_date(s: &str) -> Option<i64> {
    let date = s.get(..10)?;
    let mut it = date.split('-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn format_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["thu", "fri", "sat", "sun", "mon", "tue", "wed"];

/// Short label for a due date seen from `today` (both ISO dates):
/// `-2d` late, `today`, a weekday within the week, else `dec 14`.
pub fn due_label(due: &str, today: &str) -> String {
    let (Some(d), Some(t)) = (parse_date(due), parse_date(today)) else {
        return due.to_string();
    };
    let diff = d - t;
    match diff {
        i64::MIN..=-1 => format!("{diff}d"),
        0 => "today".to_string(),
        1..=6 => WEEKDAYS[d.rem_euclid(7) as usize].to_string(),
        _ => {
            let (_, m, day) = civil_from_days(d);
            format!("{} {day}", MONTHS[(m - 1) as usize])
        }
    }
}

/// `dec 4` style label for any date.
pub fn short_date(date: &str) -> String {
    match parse_date(date) {
        Some(d) => {
            let (_, m, day) = civil_from_days(d);
            format!("{} {day}", MONTHS[(m - 1) as usize])
        }
        None => date.to_string(),
    }
}

/// Reads what a person types for a date: `2026-12-08`, `today`,
/// `tomorrow`, `+3d`, `+2w`, `dec 8` (this year, or next if past), or a full
/// date-time (kept as typed). Empty input is `Ok(None)` (unset).
pub fn parse_when_input(input: &str, today: &str) -> Result<Option<String>, String> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    let Some(t) = parse_date(today) else {
        return Err("no date today".into());
    };
    if s.len() > 10 && s.as_bytes().get(10) == Some(&b't') {
        return match parse_date(&s) {
            Some(_) => Ok(Some(input.trim().to_string())),
            None => Err(format!("{input:?} is not a date")),
        };
    }
    if let Some(d) = parse_date(&s).filter(|_| s.len() == 10) {
        return Ok(Some(format_date(d)));
    }
    match s.as_str() {
        "today" => return Ok(Some(format_date(t))),
        "tomorrow" => return Ok(Some(format_date(t + 1))),
        _ => {}
    }
    if let Some(rest) = s.strip_prefix('+') {
        let (num, unit) = rest.split_at(rest.len().saturating_sub(1));
        if let (Ok(n), "d" | "w") = (num.parse::<i64>(), unit) {
            let days = if unit == "w" { n * 7 } else { n };
            return Ok(Some(format_date(t + days)));
        }
    }
    let mut parts = s.split_whitespace();
    if let (Some(mon), Some(day), None) = (parts.next(), parts.next(), parts.next())
        && let (Some(mi), Ok(dn)) = (MONTHS.iter().position(|m| *m == mon), day.parse::<i64>())
        && (1..=31).contains(&dn)
    {
        let (y, _, _) = civil_from_days(t);
        let mut d = days_from_civil(y, mi as i64 + 1, dn);
        if d < t {
            d = days_from_civil(y + 1, mi as i64 + 1, dn);
        }
        return Ok(Some(format_date(d)));
    }
    Err(format!(
        "{input:?} is not a date: try 2026-12-08, today, +3d or dec 8"
    ))
}

/// Parses money typed as `18`, `18.5` or `$18.50` into the canonical string
/// with two decimals (USD).
pub fn parse_money_input(input: &str) -> Result<Value, String> {
    let s = input.trim().trim_start_matches('$').trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let ok = !whole.is_empty()
        && whole.chars().all(|c| c.is_ascii_digit())
        && frac.len() <= 2
        && frac.chars().all(|c| c.is_ascii_digit());
    if !ok {
        return Err(format!("{input:?} is not an amount: try 18.50"));
    }
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    Ok(Value::Money {
        amount: format!("{whole}.{frac:0<2}"),
        currency: "USD".into(),
    })
}
