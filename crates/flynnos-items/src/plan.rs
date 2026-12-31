//! `plan`: the answer across a whole batch before anything moves.
//!
//! [`plan`] parses an ordered list of operations (create, update, move, link,
//! unlink, close, reopen, plus `for_each` templates), expands the templates,
//! runs every check against a copy-on-write overlay of the current view, and
//! returns either every problem with its location, or a [`Planned`] value:
//! the expanded ops, the versions read, a preview, non-blocking warnings and
//! a digest. It changes nothing. `apply` runs the same code again under the
//! store lock, so there is one validation path.
//!
//! Patterns follow sea-lite's `sea_apply` (batch-local refs, templates,
//! cycle check over batch plus existing edges, every error located) and
//! S.A.W.'s `plan` (a refused list gets no id, a digest binds the versions).

use crate::canon::hash_value;
use crate::model::{Actor, FieldMap, ItemState, Link, View, id_of_ref, ref_of_id};
use crate::query::{State, Where};
use crate::schema::{
    DupText, FieldType, KindSpec, Problem, Schema, Warning, check_value, validate_fields,
};
use flynnos_links::check::Extras;
use flynnos_links::{Change, LinkExtra, LinkTable, Namespaces, Ref as LRef};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_OPS: usize = 200;
pub const MAX_CREATES: usize = 50;
pub const MAX_LINKS: usize = 100;
/// Most links one item's own text makes ([`Schema::derived_links`]); what
/// is named past them is not linked, and the plan warns. They do not count
/// against [`MAX_LINKS`].
pub const MAX_TEXT_LINKS: usize = 40;
/// The `meta` of a link made from an item's text. No `link` op can write
/// it (only an attachment takes meta), so an edit of the text removes only
/// links this made, never one somebody made by hand.
pub const TEXT_LINK_KEY: &str = flynnos_links::index::TEXT_LINK_KEY;
pub const TEXT_LINK_VALUE: &str = flynnos_links::index::TEXT_LINK_VALUE;

/// What an item's fields name ([`Schema::derived_links`]), of the items that
/// exist and are not voided: the first [`MAX_TEXT_LINKS`], and how many are
/// named in all.
fn named_text_links(
    schema: &dyn Schema,
    view: &View,
    ks: &KindSpec,
    fields: &FieldMap,
) -> (Vec<(&'static str, u64)>, usize) {
    named_among(schema, ks, fields, |n| {
        view.items.get(&n).is_some_and(|it| !it.voided)
    })
}

/// [`named_text_links`], with the caller saying which items are there.
fn named_among(
    schema: &dyn Schema,
    ks: &KindSpec,
    fields: &FieldMap,
    there: impl Fn(u64) -> bool,
) -> (Vec<(&'static str, u64)>, usize) {
    let mut out: Vec<(&'static str, u64)> = schema
        .derived_links(ks, fields)
        .into_iter()
        .filter_map(|(ty, to)| Some((ty, parse_id(schema, &to).ok()?)))
        .filter(|(_, n)| there(*n))
        .collect();
    let named = out.len();
    out.truncate(MAX_TEXT_LINKS);
    (out, named)
}

/// The text links live items name and do not have yet, as `(from, type,
/// to)` in id order: what a backfill makes (FT-2023). A text link somebody
/// removed is not missing: it stays removed. Reads only.
pub fn missing_text_links(schema: &dyn Schema, view: &View) -> Vec<(u64, &'static str, u64)> {
    let mut out = Vec::new();
    let removed: BTreeSet<(u64, &str, u64)> = view
        .links
        .records()
        .filter(|l| !l.live() && l.from_text())
        .filter_map(|l| Some((id_of_ref(&l.from)?, l.ty.as_str(), id_of_ref(&l.to)?)))
        .collect();
    for it in view.items.values().filter(|it| !it.voided) {
        let Some(ks) = schema.kind(&it.kind) else {
            continue;
        };
        let (named, _) = named_text_links(schema, view, ks, &it.fields);
        if named.is_empty() {
            continue;
        }
        let have = view.links_out(it.id);
        out.extend(
            named
                .into_iter()
                .filter(|(ty, to)| {
                    *to != it.id
                        && !removed.contains(&(it.id, *ty, *to))
                        && !have
                            .iter()
                            .any(|l| l.ty == *ty && id_of_ref(&l.to) == Some(*to))
                })
                .map(|(ty, to)| (it.id, ty, to)),
        );
    }
    out
}

/// The live items whose text names more than [`MAX_TEXT_LINKS`] items, as
/// `(item, how many it names)` in id order: what a backfill leaves out.
pub fn capped_text_links(schema: &dyn Schema, view: &View) -> Vec<(u64, usize)> {
    view.items
        .values()
        .filter(|it| !it.voided)
        .filter_map(|it| {
            let ks = schema.kind(&it.kind)?;
            let named = named_text_links(schema, view, ks, &it.fields).1;
            (named > MAX_TEXT_LINKS).then_some((it.id, named))
        })
        .collect()
}

/// Stand-in number for an item the batch creates, in link checks (real
/// numbers never get this far).
const NEW_BASE: u64 = 1_000_000_000_000;
/// The most items one `targets` or `where` may name.
pub const MAX_TARGETS: usize = 200;
/// A create preview shows a text field up to this many characters; a
/// longer one is left out and counted under `chars` (FT-894).
const PREVIEW_TEXT_CHARS: usize = 200;
/// The most ready where clauses a too_many answer splits a where into
/// (FT-972); past that the where must be narrowed.
const MAX_SPLIT: usize = 10;
/// Largest for_each template (serialized bytes) and longest substituted value.
pub const MAX_TEMPLATE_BYTES: usize = 8 * 1024;
pub const MAX_VALUE_CHARS: usize = 200;
/// Largest object value of a for_each (serialized bytes), and the most text
/// one copy may take from it (FT-1659). A ticket body is longer than
/// [`MAX_VALUE_CHARS`]; every filled field keeps its own limit.
pub const MAX_OBJECT_VALUE_BYTES: usize = MAX_TEMPLATE_BYTES;
/// A date in this year or later gets a `far_future_date` warning.
const FAR_YEAR: u32 = 2100;
pub const DUPLICATE_THRESHOLD: f64 = 0.6;

/// A target: an existing item or one created earlier in the same batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tgt {
    Item(u64),
    New(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Create {
        kind: String,
        fields: FieldMap,
        parent: Option<Ref>,
        links: Vec<(String, Ref)>,
        handle: Option<String>,
        /// A resolution on a create: the item is made and closed in the
        /// same op (a closed status in `fields` does the same).
        resolution: Option<String>,
    },
    /// An op on an item this same batch creates, named by its `$handle`:
    /// it needs no version, because the item has none yet.
    OnNew { handle: String, act: NewAct },
    Update {
        id: u64,
        expected: Option<u32>,
        set: FieldMap,
        unset: Vec<String>,
        /// Text added to the end of the current body after a newline (FT-335).
        append_body: Option<String>,
    },
    Move {
        id: u64,
        expected: Option<u32>,
        parent: Option<Ref>,
    },
    Link {
        from: Ref,
        expected: Option<u32>,
        ty: String,
        to: LinkEnd,
        /// note, anchor and meta (the far end, when it is not an item, is
        /// in `to`)
        extra: LinkExtra,
    },
    Unlink {
        id: u64,
        /// accepted and ignored: a link record has no version of its own
        expected: Option<u32>,
        ty: String,
        to: u64,
    },
    /// Remove a link by its record, `LK-n`. No version: links are immutable,
    /// so the id is the version.
    UnlinkLk { link: u64 },
    /// Remove an attachment by its link record, `LK-n`: an unlink that
    /// refuses any link that is not an `attachment`.
    Detach { link: u64 },
    /// `detach` by the item and the file (blob id or filename), the way
    /// `attach` names it (FT-995): resolved to the one attachment record
    /// when planned
    DetachFile {
        id: u64,
        blob: Option<String>,
        filename: Option<String>,
    },
    /// Replace an attached file with a new version (the viewer's save,
    /// F-024): the `attachment` link `link` must still hold the blob `from`
    /// (else `conflict`: the file changed since it was read); it is removed
    /// and an attachment of `blob` with the same filename, caption and note
    /// is made on the same item, in one batch. Undo puts the old one back.
    Revise {
        link: u64,
        from: String,
        blob: String,
    },
    Close {
        id: u64,
        expected: Option<u32>,
        resolution: Option<String>,
        /// The done or canceled status to close into, when the kind has
        /// statuses (the schema picks one when this is `None`).
        status: Option<String>,
    },
    Reopen {
        id: u64,
        expected: Option<u32>,
        /// The open status to go back to; `None`: the one before the close.
        status: Option<String>,
    },
    /// Soft delete: the item is hidden, nothing is erased. With `unlink`,
    /// its links to and from other items are removed in the same write, each
    /// one recorded (FT-559); its attachment links go too, the files stay
    /// stored (FT-1057).
    Void {
        id: u64,
        expected: Option<u32>,
        unlink: bool,
    },
    /// A void taken back (FT-1003): the item is visible again. Who may is
    /// decided by TRON (the owner, or the agent that voided it within the
    /// undo window); links a void removed are not put back by it (`undo` of
    /// the void does that).
    Unvoid { id: u64, expected: Option<u32> },
    /// Add (or remove) tags. Takes no version unless the caller sends one.
    Tag {
        id: u64,
        expected: Option<u32>,
        tags: Vec<String>,
        remove: bool,
        /// `tag` only: tags to take off in the same step (how `merge_tags`
        /// retags an item in one op).
        untag: Vec<String>,
    },
    /// Ask the owner (tickets spec §8.2): create a question that `blocks`
    /// each `on` ticket, and set each of them that can wait to waiting on
    /// the owner.
    Ask {
        fields: FieldMap,
        on: Vec<u64>,
        handle: Option<String>,
    },
    /// Answer a question (owner only; TRON checks the role): close it as
    /// answered and, in the same batch, end the wait of each ticket it
    /// blocks (tickets spec §8.2.1).
    Answer {
        id: u64,
        expected: Option<u32>,
        answer: Value,
    },
}

/// What an [`Op::OnNew`] does to the item its handle names.
#[derive(Clone, Debug, PartialEq)]
pub enum NewAct {
    Update {
        set: FieldMap,
        unset: Vec<String>,
    },
    Close {
        resolution: Option<String>,
        status: Option<String>,
    },
    Tag {
        tags: Vec<String>,
        remove: bool,
        untag: Vec<String>,
    },
}

/// The most tickets one `ask` may be about.
pub const MAX_ASK_ON: usize = 20;
/// What a ticket waits on when it waits for the owner.
pub const WAITING_OWNER: &str = "owner";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    Id(u64),
    Handle(String),
}

/// The far end of a `link` op: an item (or a handle of one made in the same
/// batch), or something outside the store (`url:`, `gh:`, `blob:`), kept in
/// its canonical text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkEnd {
    Ref(Ref),
    Ext(String),
}

/// An expanded op with the pointer it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct SrcOp {
    pub src: String,
    pub op: Op,
    /// The `where` this op was expanded from, kept so apply can run it again.
    pub bound: Option<std::sync::Arc<Bound>>,
}

/// The ops one `targets` or `where` expanded to (source pointer and op
/// object each), and the `where` they came from.
type Expanded = (Vec<(String, Value)>, Option<std::sync::Arc<Bound>>);

/// A `where` as the plan resolved it: the selector and what it picked.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    /// where the op sits in the request, e.g. `/ops/2`
    pub at: String,
    pub w: Where,
    /// every item it picked, with the version it was read at
    pub picked: Vec<(u64, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Create {
        idx: usize,
        kind: String,
        fields: FieldMap,
        parent: Option<Tgt>,
        links: Vec<(String, Tgt)>,
    },
    Patch {
        id: u64,
        set: FieldMap,
        unset: Vec<String>,
    },
    Move {
        id: u64,
        to: Option<Tgt>,
    },
    /// A link. When `extra.to_ext` is set the far end is not an item and
    /// `to` is only a placeholder (the source again).
    Link {
        from: Tgt,
        ty: String,
        to: Tgt,
        extra: LinkExtra,
    },
    /// Remove a link: the record `lk` (internal id of `LK-n`) when given,
    /// else the live link `id --ty--> to`.
    Unlink {
        id: u64,
        ty: String,
        to: u64,
        lk: Option<u64>,
    },
    Close {
        id: u64,
        resolution: Option<String>,
    },
    /// Close an item this batch creates (`idx` as in [`Effect::Create`]).
    CloseNew {
        idx: usize,
        resolution: Option<String>,
    },
    Reopen {
        id: u64,
    },
    /// A kind change in place: the whole field result as a diff.
    KindChange {
        id: u64,
        to: String,
        set: FieldMap,
        unset: Vec<String>,
    },
    Tag {
        id: u64,
        add: Vec<String>,
        remove: Vec<String>,
    },
    Void {
        id: u64,
    },
    Unvoid {
        id: u64,
    },
}

/// A claim the caller presents (id and the secret token).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presented {
    pub claim: u64,
    pub token: String,
}

/// A stale or blocked write, with what the caller needs to recover.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub id: u64,
    pub path: String,
    pub expected: u32,
    pub current: u32,
    pub changed_by: Value,
    pub changed: Vec<String>,
    /// the fields (pointers) the refused op wanted to change
    pub wanted: Vec<String>,
    /// the fields both sides touched: `{field, value, by}` each, `value` the
    /// current one (masked when sensitive), `by` who wrote it last (empty
    /// when the conflict is not about fields, like a moved read)
    pub overlap: Vec<Value>,
}

/// A stale op that was planned again on the current version because the
/// changes since the caller's version touched none of the fields it wants
/// (tickets spec §2, F-021 #3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replanned {
    pub id: u64,
    /// the version the caller sent
    pub from: u32,
    /// the version it was planned on
    pub to: u32,
    /// the fields others changed in between (names, like `planned`)
    pub others_changed: Vec<String>,
}

impl Replanned {
    pub fn to_json(&self) -> Value {
        json!({"id": crate::ids::display(self.id), "from": format!("v:{}", self.from), "to": format!("v:{}", self.to), "others_changed": self.others_changed})
    }
}

/// What a pointer from `Event::changed` names, for people: `/fields/planned`
/// is `planned`, `/parent` is `parent`.
pub fn field_name(ptr: &str) -> String {
    ptr.strip_prefix("/fields/")
        .or_else(|| ptr.strip_prefix('/'))
        .unwrap_or(ptr)
        .to_owned()
}

/// Every part of an item, for an op that wants all of it (a kind change, a
/// void) and for a change that touched all of it (a kind change since).
/// Links are not here: they are records of their own and never conflict.
pub const ALL_FIELDS: &[&str] = &["/kind", "/fields", "/parent", "/closed", "/voided"];

/// What `close` and `reopen` want: open or closed, and the fields a close
/// decides (`status`, `resolution`, `waiting_on`).
fn close_wants() -> Vec<String> {
    [
        "/closed",
        "/fields/status",
        "/fields/resolution",
        "/fields/waiting_on",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// Whether a history entry is a change to the item, and not a record shown
/// on it without a version of its own (an owner's claim release).
pub fn is_change(h: &crate::model::HistEntry) -> bool {
    !matches!(h.ev, crate::model::Event::ClaimReleased { .. })
}

/// What a change touched, as conflicts name it: [`crate::model::Event::changed`],
/// with a link record as `link:<type>` (tickets spec §2).
pub fn changes_of(ev: &crate::model::Event) -> Vec<String> {
    use crate::model::Event;
    match ev {
        Event::LinkAdded { link } | Event::LinkRemoved { link } => {
            vec![format!("link:{}", link.ty)]
        }
        e => e.changed(),
    }
}

fn all_fields() -> Vec<String> {
    ALL_FIELDS.iter().map(|s| (*s).to_owned()).collect()
}

#[derive(Clone, Debug)]
pub struct Planned {
    pub ops: Vec<SrcOp>,
    pub reads: BTreeMap<u64, u32>,
    pub effects: Vec<Effect>,
    pub preview: Vec<Value>,
    pub warnings: Vec<Warning>,
    pub counts: BTreeMap<&'static str, usize>,
    pub digest: String,
    /// handle -> index of the created item
    pub handles: BTreeMap<String, usize>,
    pub created_kinds: Vec<String>,
    /// The id each created item would get at plan time (advisory; apply
    /// reports the ones that moved).
    pub would_assign: Vec<u64>,
    /// For each effect, the index into `ops` of the op that produced it, so
    /// a later check (the rules layer) can point at the step that touched an
    /// item (`ops[effect_op[i]].src`).
    pub effect_op: Vec<usize>,
    /// stale ops planned again on the current version (F-021 #3)
    pub replanned: Vec<Replanned>,
    /// planned for the owner (as TRON verified it); apply plans again the same way
    pub owner: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Refused {
    pub problems: Vec<Problem>,
    pub conflicts: Vec<Conflict>,
    /// a code to lead with when every problem shares one
    pub lead: Option<&'static str>,
}

impl Refused {
    pub fn one(p: Problem) -> Self {
        Refused {
            problems: vec![p],
            ..Default::default()
        }
    }
}

/// `https://github.com/owner/repo/pull/12` (or `/issues/12`) as `gh:owner/repo#12`.
fn github_ref(u: &str) -> Option<String> {
    let rest = u
        .strip_prefix("https://github.com/")
        .or_else(|| u.strip_prefix("http://github.com/"))?;
    let mut it = rest.split('/');
    let (owner, repo, kind, n) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if !matches!(kind, "pull" | "issues") || it.next().is_some_and(|x| !x.is_empty()) {
        return None;
    }
    let n = n.split(['#', '?']).next()?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("gh:{owner}/{repo}#{n}"))
}

/// A `When` value (`2026-12-08` or `2026-12-08T09:00-05:00[zone]`) as its
/// date and, for a date-time, its instant in ms since 1970 UTC.
fn when_key(v: &Value) -> Option<(String, Option<i64>)> {
    let s = v.as_str()?;
    let date = s.get(0..10)?.to_owned();
    let Some(rest) = s.get(11..) else {
        return Some((date, None));
    };
    let rest = rest.split('[').next()?;
    let (time, off) = match rest.strip_suffix(['Z', 'z']) {
        Some(t) => (t, 0),
        None => {
            let i = rest.rfind(['+', '-'])?;
            let (h, m) = rest[i + 1..].split_once(':')?;
            let o = h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?;
            (&rest[..i], if rest[i..].starts_with('-') { -o } else { o })
        }
    };
    let mut tp = time.split('.').next()?.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next()?.parse().ok()?;
    let sec: i64 = tp.next().map_or(Some(0), |x| x.parse().ok())?;
    let (y, mo, d): (i64, i64, i64) = (
        date.get(0..4)?.parse().ok()?,
        date.get(5..7)?.parse().ok()?,
        date.get(8..10)?.parse().ok()?,
    );
    // days from civil (proleptic Gregorian)
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let ms = ((days * 86_400 + h * 3600 + mi * 60 + sec) - off * 60) * 1000;
    Some((date, Some(ms)))
}

/// Is `a` after `b`? Two date-times by instant; otherwise by date.
fn when_after(a: &(String, Option<i64>), b: &(String, Option<i64>)) -> bool {
    match (a.1, b.1) {
        (Some(x), Some(y)) => x > y,
        _ => a.0 > b.0,
    }
}

/// Warnings, never refusals, when the dates of one item are out of order:
/// start after due, or planned before start or after due (FT-964).
fn date_order_warnings(fields: &FieldMap, path: &str) -> Vec<Warning> {
    let get = |f: &str| fields.get(f).and_then(when_key);
    let (start, planned, due) = (get("start"), get("planned"), get("due"));
    let mut out = Vec::new();
    let mut warn = |f: &str, msg: String| {
        out.push(Warning::new(format!("{path}/{f}"), "date_order", msg));
    };
    if let (Some(s), Some(d)) = (&start, &due)
        && when_after(s, d)
    {
        warn("start", "start is after due; check the dates".to_owned());
    }
    if let Some(p) = &planned {
        if let Some(s) = &start
            && when_after(s, p)
        {
            warn(
                "planned",
                "planned is before start; check the dates".to_owned(),
            );
        }
        if let Some(d) = &due
            && when_after(p, d)
        {
            warn(
                "planned",
                "planned is after due; check the dates".to_owned(),
            );
        }
    }
    out
}

/// The display id of an item (`FT-21`). The id carries its own prefix, so
/// neither the schema nor the view is needed; they stay in the signature so
/// callers do not change.
pub fn fmt_id(_schema: &dyn Schema, _view: &View, id: u64) -> String {
    crate::ids::display(id)
}

pub fn fmt_id_kind(_schema: &dyn Schema, _kind: &str, id: u64) -> String {
    crate::ids::display(id)
}

/// `FT-12` to the internal id, checking that the prefix is one this schema
/// numbers under (or an old prefix it still accepts, like `T` for `FT`).
pub fn parse_id(schema: &dyn Schema, s: &str) -> Result<u64, String> {
    // an id as typed (` ft-336 `) reads as FT-336 everywhere (FT-940)
    let s = s.trim();
    let Some((p, n)) = s.rsplit_once('-') else {
        return Err(format!(
            "{s:?} is not an item id like {}",
            example_id(schema)
        ));
    };
    let upper = p.to_ascii_uppercase();
    let prefix = if schema.prefix_known(p) {
        p.to_owned()
    } else if schema.prefix_known(&upper) {
        upper
    } else if let Some(now) = schema.legacy_prefix(p) {
        now
    } else if let Some(now) = schema.legacy_prefix(&upper) {
        now
    } else {
        return Err(format!(
            "unknown id prefix {p:?} in {s:?}; ids look like {}",
            example_id(schema)
        ));
    };
    // `F-58` and `F-058` are one id; leading zeros are refused everywhere
    // else (`FT-012` is not an id)
    let n = match crate::ids::pad_width(&prefix) {
        0 => n,
        w if n.len() == w && n.starts_with('0') => n.trim_start_matches('0'),
        _ => n,
    };
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || n.len() > 15 || n.starts_with('0')
    {
        return Err(format!(
            "{s:?} is not an item id like {}",
            example_id(schema)
        ));
    }
    let num = n
        .parse::<u64>()
        .map_err(|_| format!("{s:?} is not an item id"))?;
    crate::ids::make_id(&prefix, num).ok_or_else(|| format!("{s:?} is not an item id"))
}

/// The id and version an op was sent with, when they look like ones (an id
/// of letters, digits and a dash, or a `$handle`; `v:3`), else `FT-1` and
/// `v:1`: the example in a fix is the caller's own item (FT-1078).
fn sent_example(o: &serde_json::Map<String, Value>) -> (String, String) {
    let id = o
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 40
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '$' | '_'))
        })
        .unwrap_or("FT-1")
        .to_owned();
    let v = o
        .get("expected_version")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 12 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == ':'))
        .unwrap_or("v:1")
        .to_owned();
    (id, v)
}

fn example_id(schema: &dyn Schema) -> String {
    schema
        .kinds()
        .first()
        .map(|k| format!("{}-12", k.prefix))
        .unwrap_or_else(|| "FT-12".into())
}

fn valid_handle(h: &str) -> bool {
    let b = h.as_bytes();
    b.len() >= 2
        && b.len() <= 33
        && b[0] == b'$'
        && b[1].is_ascii_alphabetic()
        && b[2..]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// The strings of a tags value (anything else is skipped).
fn tag_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Is `op` a quick capture: a create of the schema's capture kind that sets
/// only that kind's required fields, with no parent, links or handle? Such a
/// create cannot conflict with anything (merge-safe).
pub fn is_capture(schema: &dyn Schema, op: &Op) -> bool {
    let Op::Create {
        kind,
        fields,
        parent,
        links,
        handle,
        resolution,
    } = op
    else {
        return false;
    };
    let Some(ck) = schema.capture_kind() else {
        return false;
    };
    let Some(ks) = schema.kind(ck) else {
        return false;
    };
    kind == ck
        && parent.is_none()
        && links.is_empty()
        && handle.is_none()
        && resolution.is_none()
        && fields
            .keys()
            .all(|k| ks.field(k).is_some_and(|f| f.required))
}

/// The optional fields a `capture` op takes beside the required ones
/// (`category` and `priority` so they can be filled at creation, FT-447).
/// A note's `title` and `for` (FT-861) are kept the same way; a kind takes
/// only the extras it has.
const CAPTURE_EXTRAS: [&str; 6] = ["body", "tags", "category", "priority", "title", "for"];

/// Is `op` what a `capture` op parses to, optional `body`, `tags` and
/// `parent` included: a create of the capture kind with no links, handle or
/// resolution, setting only its required fields, `body` and `tags`? Still a
/// new item that no other writer can conflict with, so `apply` may take it
/// without a plan. An explicit `create` is judged by [`is_capture`] instead:
/// apply checks the request's op name too.
pub fn is_capture_shape(schema: &dyn Schema, op: &Op) -> bool {
    let Op::Create {
        kind,
        fields,
        links,
        handle,
        resolution,
        ..
    } = op
    else {
        return false;
    };
    if !schema.capture_kinds().contains(&kind.as_str()) {
        return false;
    }
    let Some(ks) = schema.kind(kind) else {
        return false;
    };
    links.is_empty()
        && handle.is_none()
        && resolution.is_none()
        && fields.keys().all(|k| {
            ks.field(k).is_some_and(|f| f.required) || CAPTURE_EXTRAS.contains(&k.as_str())
        })
}

/// Is `op` a merge-safe create: a quick capture ([`is_capture`]), or a
/// plain create of a kind that stands alone ([`Schema::stands_alone`], such as
/// a meter reading or a status update) with no parent, links or handle? Neither can conflict with
/// any other writer, so both may go to `apply` without a plan and neither
/// counts against the create limit.
pub fn is_merge_safe_create(schema: &dyn Schema, op: &Op) -> bool {
    if is_capture(schema, op) {
        return true;
    }
    matches!(op, Op::Create { kind, parent, links, handle, .. }
        if schema.stands_alone(kind) && parent.is_none() && links.is_empty() && handle.is_none())
}

/// A tag list after taking tags off and putting tags on (an untag op takes
/// `tags` off; a tag op puts `tags` on after taking `untag` off): the tags
/// really added, the tags really removed, and the new list.
fn merge_tags(
    have: &[Value],
    tags: &[String],
    remove: bool,
    untag: &[String],
) -> (Vec<String>, Vec<String>, Vec<Value>) {
    let (mut add, mut rem) = (Vec::new(), Vec::new());
    let mut merged = have.to_vec();
    let (to_remove, to_add): (&[String], &[String]) =
        if remove { (tags, &[]) } else { (untag, tags) };
    for t in to_remove {
        if merged.iter().any(|x| x.as_str() == Some(t.as_str())) && !rem.contains(t) {
            rem.push(t.clone());
        }
    }
    merged.retain(|x| !x.as_str().is_some_and(|s| rem.iter().any(|r| r == s)));
    for t in to_add {
        if !merged.iter().any(|x| x.as_str() == Some(t.as_str())) {
            merged.push(Value::String(t.clone()));
            add.push(t.clone());
        }
    }
    (add, rem, merged)
}

// ---------------------------------------------------------------- parsing

struct Parser<'a> {
    schema: &'a dyn Schema,
    /// the live state a `where` selects from; `None` when parsing alone
    scope: Option<(&'a View, i64)>,
    problems: Vec<Problem>,
    /// existing items an earlier op of this plan already wrote: a later op
    /// on one may omit `expected_version` (the first op's version guards it)
    touched: BTreeSet<u64>,
    /// source paths of the ops sent as `capture` (not a plain `create`)
    captures: BTreeSet<String>,
    /// items a `where` of a void, close or reopen already picked, keyed by
    /// the op without its selector: a later, overlapping `where` with the
    /// same op skips them instead of failing on them (FT-548)
    bulk_done: BTreeMap<String, BTreeSet<u64>>,
}

pub use crate::gem::OPS;
/// Listed in [`OPS`] for GEM, but not parsed by this parser: `comment` is
/// answered with how to comment, and the others are applied by the server
/// (`apply` inline ops, `plan` for a device, the owner's words, undo).
#[cfg(test)]
const OUTSIDE_THE_PARSER: [&str; 11] = [
    "ask_round",
    "comment",
    "confirm_said",
    "confirm_words",
    "device",
    "dispute_said",
    "kora_miss",
    "kora_score",
    "mark_seen",
    "relay_answer",
    "undo",
];
/// Ops the plan parser does not take but the tools do (FT-638): named in the
/// unknown-op hint so the list is whole.
/// FT-759: a resolution is one of a few words; the reason goes in a comment.
const RESOLUTION_HINT: &str = "resolution is one word: done, wont_do, duplicate or obsolete (at most 200 characters); put the reason in a comment, not here";
const OP_NAMES_ELSEWHERE: &str = "comment (its own call), ask_round and relay_answer (plan or apply), confirm_said and dispute_said (apply, the owner on the Portal), undo, confirm_words and mark_seen (apply, alone), device, kora_score and kora_miss (plan, alone)";
const OP_NAMES: &str = "create, capture, update, move, link, unlink, attach, detach, revise, close, reopen, void, unvoid, tag, untag, ask, answer, for_each, add_category";
/// Ops that act on one existing item by `id` and so also take `targets` or `where`.
const BULK_OPS: [&str; 8] = [
    "update", "move", "unlink", "close", "reopen", "void", "tag", "untag",
];

impl<'a> Parser<'a> {
    fn bad(&mut self, path: &str, msg: impl Into<String>) {
        self.problems
            .push(Problem::new(path, "invalid_argument", msg));
    }

    fn only_keys(&mut self, o: &serde_json::Map<String, Value>, allowed: &[&str], path: &str) {
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                // FT-550: a create names its batch handle `as`
                let fix = if k == "handle" && allowed.contains(&"as") {
                    format!(
                        "the batch handle is named as, e.g. \"as\": \"$e1\"; allowed here: {}",
                        allowed.join(", ")
                    )
                } else if k == "fields" && allowed.contains(&"set") {
                    // FT-589: create takes fields, update takes set
                    format!(
                        "on update use set (fields is for create); allowed here: {}",
                        allowed.join(", ")
                    )
                } else if allowed.contains(&"set")
                    && !allowed.contains(&"fields")
                    && !k.contains("version")
                {
                    // FT-1064: capture and create take flat fields, so a
                    // flat field on update is the natural first guess
                    // (reason and note are taken too, FT-995)
                    format!(
                        "if {k} is a field, put it inside set: \"set\": {{\"{k}\": ...}}; allowed here: {}, reason, note",
                        allowed.join(", ")
                    )
                } else if k == "set" && allowed.contains(&"fields") {
                    format!(
                        "on create use fields (set is for update); allowed here: {}",
                        allowed.join(", ")
                    )
                } else {
                    // FT-995: reason (any op) and note (close, update) are
                    // taken before the parser sees the op; name them too
                    let mut shown = allowed.to_vec();
                    if allowed.contains(&"id") && !shown.contains(&"reason") {
                        shown.push("reason");
                    }
                    let close =
                        allowed.contains(&"resolution") && allowed.contains(&"expected_version");
                    if (close || allowed.contains(&"set")) && !shown.contains(&"note") {
                        shown.push("note");
                    }
                    format!("allowed here: {}", shown.join(", "))
                };
                self.problems.push(
                    Problem::new(
                        format!("{path}/{k}"),
                        "invalid_argument",
                        format!("unknown property {k}"),
                    )
                    .fix(fix),
                );
            }
        }
    }

    fn id_of(&mut self, o: &serde_json::Map<String, Value>, key: &str, path: &str) -> Option<u64> {
        match o.get(key) {
            Some(Value::String(s)) => match parse_id(self.schema, s) {
                Ok(n) => Some(n),
                Err(m) => {
                    self.bad(&format!("{path}/{key}"), m);
                    None
                }
            },
            Some(_) => {
                self.bad(
                    &format!("{path}/{key}"),
                    format!("{key} must be an item id string"),
                );
                None
            }
            None => {
                self.bad(&format!("{path}/{key}"), format!("{key} is required"));
                None
            }
        }
    }

    /// `Some(Some(v))` a version sent; `Some(None)` none sent and none
    /// needed (an earlier op of the plan guards the item, or the op takes
    /// none); `None` a problem was recorded.
    fn expected_of(
        &mut self,
        o: &serde_json::Map<String, Value>,
        path: &str,
        required: bool,
    ) -> Option<Option<u32>> {
        // an item an earlier op of this plan wrote is already guarded by that
        // op's version: this op may omit its own (None = inherit the in-plan version, FT-395)
        let tid = o
            .get("id")
            .and_then(Value::as_str)
            .and_then(|s| parse_id(self.schema, s).ok());
        let prior = tid.is_some_and(|t| self.touched.contains(&t));
        if required && let Some(t) = tid {
            self.touched.insert(t);
        }
        if prior && !o.contains_key("expected_version") {
            // tag, link and unlink keep 0 here: for them None means no guard
            // at all, a different thing from "inherit" (no behaviour change)
            return Some(if required { None } else { Some(0) });
        }
        match o.get("expected_version") {
            Some(Value::String(s)) => {
                match s.strip_prefix("v:").and_then(|n| n.parse::<u32>().ok()) {
                    Some(n) if n >= 1 => Some(Some(n)),
                    _ => {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/expected_version"),
                                "invalid_argument",
                                format!("{s:?} is not a version token"),
                            )
                            .fix("pass the v field exactly as a read returned it, like \"v:3\""),
                        );
                        None
                    }
                }
            }
            Some(_) => {
                self.bad(
                    &format!("{path}/expected_version"),
                    "expected_version must be a version string like \"v:3\"",
                );
                None
            }
            None if required => {
                // Name the op's own item, not a fixed example.
                let fix = match o.get("id").and_then(Value::as_str) {
                    Some(h) if h.starts_with('$') => format!(
                        "{h} is created in this plan: a new item needs no expected_version (only an existing item does)"
                    ),
                    Some(id) if parse_id(self.schema, id).is_ok() => format!(
                        "get {{\"ids\":[\"{id}\"]}} returns v; send it back as expected_version"
                    ),
                    _ => "get the item by id; it returns v; send it back as expected_version"
                        .to_owned(),
                };
                self.problems.push(
                    Problem::new(
                        format!("{path}/expected_version"),
                        "version_required",
                        "expected_version is required: read the item and pass its v",
                    )
                    .fix(fix),
                );
                None
            }
            None => Some(None),
        }
    }

    /// The `$handle` an op's `id` names, when it names an item this batch
    /// creates (such an item has no version: none is taken, and one sent is
    /// refused).
    fn new_target(&mut self, o: &serde_json::Map<String, Value>, path: &str) -> Option<String> {
        let h = o.get("id").and_then(Value::as_str)?.strip_prefix('$')?;
        let h = format!("${h}");
        if !valid_handle(&h) {
            self.bad(
                &format!("{path}/id"),
                format!(
                    "{h:?} is not a valid handle; use $ then a letter then letters, digits or _"
                ),
            );
        }
        if o.contains_key("expected_version") {
            self.bad(
                &format!("{path}/expected_version"),
                "a $handle item is created in this batch and has no version yet; send no expected_version",
            );
        }
        Some(h)
    }

    /// The key of two spellings of one list that the op uses (`main`, or
    /// `alt`); both at once is refused.
    fn alias(
        &mut self,
        o: &serde_json::Map<String, Value>,
        main: &'static str,
        alt: &'static str,
        path: &str,
    ) -> &'static str {
        if o.contains_key(main) && o.contains_key(alt) {
            self.bad(
                &format!("{path}/{alt}"),
                format!("give {main} or {alt}, not both: they are the same list"),
            );
        }
        if o.contains_key(alt) && !o.contains_key(main) {
            alt
        } else {
            main
        }
    }

    fn ref_of(&mut self, v: &Value, path: &str) -> Option<Ref> {
        match v {
            Value::String(s) if s.starts_with('$') => {
                if valid_handle(s) {
                    Some(Ref::Handle(s.clone()))
                } else {
                    self.bad(path, format!("{s:?} is not a valid handle; use $ then a letter then letters, digits or _"));
                    None
                }
            }
            Value::String(s) => match parse_id(self.schema, s) {
                Ok(n) => Some(Ref::Id(n)),
                Err(m) => {
                    self.bad(path, m);
                    None
                }
            },
            _ => {
                self.bad(path, "must be an item id string or a $handle");
                None
            }
        }
    }

    /// A link end: an item id, a $handle, or an outside reference
    /// (`url:`, `gh:`, `blob:`). A namespace no plugin registered is
    /// `not_supported`, not a typo.
    fn link_end_of(&mut self, v: &Value, path: &str) -> Option<LinkEnd> {
        // FT-639: a bare web address is an outside link; a GitHub issue or PR
        // address is the gh: form
        if let Value::String(s) = v
            && (s.starts_with("https://") || s.starts_with("http://"))
        {
            let canon = github_ref(s).unwrap_or_else(|| format!("url:{s}"));
            return match LRef::parse(&canon) {
                Ok(r) => Some(LinkEnd::Ext(r.to_string())),
                Err(m) => {
                    self.bad(path, m.to_string());
                    None
                }
            };
        }
        if let Value::String(s) = v
            && !s.starts_with('$')
            && let Ok(r) = LRef::parse(s)
        {
            return match r {
                LRef::Item { prefix, .. } => {
                    if self.schema.prefix_known(&prefix)
                        || self.schema.legacy_prefix(&prefix).is_some()
                    {
                        self.ref_of(v, path).map(LinkEnd::Ref)
                    } else {
                        let ns = self.schema.namespaces();
                        let known: Vec<&str> = ns.prefixes().collect();
                        self.problems.push(
                            Problem::new(
                                path,
                                "not_supported",
                                format!(
                                    "the {prefix} namespace is not registered (registered: {}); a link into it waits for its plugin",
                                    known.join(", ")
                                ),
                            )
                            .fix("link to a registered namespace, or url:/gh: for something outside"),
                        );
                        None
                    }
                }
                ext => Some(LinkEnd::Ext(ext.to_string())),
            };
        }
        self.ref_of(v, path).map(LinkEnd::Ref)
    }

    /// `LK-4` as the number 4.
    fn lk_of(&mut self, v: Option<&Value>, path: &str) -> Option<u64> {
        match v.and_then(Value::as_str).map(LRef::parse) {
            Some(Ok(LRef::Item { prefix, num })) if prefix == flynnos_links::LINK_PREFIX => {
                Some(num)
            }
            _ => {
                self.bad(path, "a link is named by its record id, like LK-4");
                None
            }
        }
    }

    /// The optional parts of a `link` op: note, anchor, meta, and the
    /// outside far end.
    fn link_extra(
        &mut self,
        o: &serde_json::Map<String, Value>,
        path: &str,
        to: Option<&LinkEnd>,
    ) -> LinkExtra {
        let mut x = LinkExtra::default();
        if let Some(LinkEnd::Ext(t)) = to {
            x.to_ext = Some(t.clone());
        }
        match o.get("note") {
            None => {}
            Some(Value::String(n)) => x.note = Some(n.clone()),
            Some(_) => self.bad(&format!("{path}/note"), "note must be a string"),
        }
        if let Some(a) = o.get("anchor") {
            let ok = a.as_object().is_some_and(|m| {
                let page = m.get("page").and_then(Value::as_u64).filter(|p| *p >= 1);
                let quote = m
                    .get("quote")
                    .and_then(Value::as_str)
                    .filter(|q| !q.is_empty() && q.chars().count() <= 500);
                let only = |allowed: &[&str]| m.keys().all(|k| allowed.contains(&k.as_str()));
                let text = |k: &str| {
                    m.get(k)
                        .is_none_or(|v| v.as_str().is_some_and(|t| t.chars().count() <= 500))
                };
                (page.is_some() && m.len() == 1)
                    || (quote.is_some()
                        && only(&["quote", "prefix", "suffix"])
                        && text("prefix")
                        && text("suffix"))
            });
            if ok {
                x.anchor = Some(a.clone());
            } else {
                self.problems.push(
                    Problem::new(
                        format!("{path}/anchor"),
                        "invalid_argument",
                        "an anchor is {\"page\":N} or {\"quote\":\"...\",\"prefix\":\"...\",\"suffix\":\"...\"}",
                    ),
                );
            }
        }
        if let Some(m) = o.get("meta") {
            let ok = flynnos_links::index::is_text_link_meta(m)
                || m.as_object().is_some_and(|m| {
                    m.keys().all(|k| k == "filename" || k == "caption")
                        && m.get("filename")
                            .and_then(Value::as_str)
                            .is_some_and(|f| flynnos_links::filename_ok(f).is_ok())
                        && m.get("caption").is_none_or(|c| {
                            c.as_str().is_some_and(|t| {
                                t.chars().count() <= flynnos_links::MAX_CAPTION
                                    && flynnos_links::display_text_ok(t)
                            })
                        })
                });
            if ok {
                x.meta = Some(m.clone());
            } else {
                self.bad(
                    &format!("{path}/meta"),
                    "meta is {\"filename\":\"...\",\"caption\":\"...\"} (caption is optional, at most 500 characters); neither may hold control, bidi or invisible characters",
                );
            }
        }
        x
    }

    /// FT-797: a capture given a `fields` object reads as if its fields sat
    /// at the top level. A field given in both places with different values
    /// is refused; the same value twice is fine.
    fn fields_down(
        &mut self,
        o: &serde_json::Map<String, Value>,
        path: &str,
    ) -> serde_json::Map<String, Value> {
        let mut out = o.clone();
        let Some(f) = out.remove("fields") else {
            return out;
        };
        let Some(f) = f.as_object() else {
            self.bad(
                &format!("{path}/fields"),
                "fields must be an object of field values (or put them at the top level)",
            );
            return out;
        };
        for (k, v) in f {
            match out.get(k) {
                Some(top) if top != v => self.both_places(path, k),
                Some(_) => {}
                None => {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        out
    }

    /// FT-797: a create's top-level keys that are fields of `kind` (and not
    /// one of the op's own keys) move into its `fields` object. A field
    /// given in both places with different values is refused.
    fn fields_up(
        &mut self,
        o: &serde_json::Map<String, Value>,
        kind: &str,
        own: &[&str],
        path: &str,
    ) -> serde_json::Map<String, Value> {
        let Some(ks) = self.schema.kind(kind) else {
            return o.clone();
        };
        let top: Vec<String> = o
            .keys()
            .filter(|k| {
                !own.contains(&k.as_str())
                    && (ks.field(k).is_some() || self.schema.create_alias(kind, k).is_some())
            })
            .cloned()
            .collect();
        if top.is_empty() {
            return o.clone();
        }
        let mut out = o.clone();
        let mut fields = match out.remove("fields") {
            None => serde_json::Map::new(),
            Some(Value::Object(m)) => m,
            // a fields that is not an object is reported by fields_of
            Some(other) => {
                out.insert("fields".into(), other);
                return out;
            }
        };
        for k in top {
            let v = out.remove(&k).unwrap_or(Value::Null);
            match fields.get(&k) {
                Some(inner) if *inner != v => self.both_places(path, &k),
                Some(_) => {}
                None => {
                    fields.insert(k, v);
                }
            }
        }
        out.insert("fields".into(), Value::Object(fields));
        out
    }

    /// Puts each create alias ([`Schema::create_alias`]) into the object
    /// field it names, keeping the members already there.
    fn fold_aliases(&mut self, kind: &str, fields: &mut FieldMap, path: &str) {
        let found: Vec<(String, &'static str, &'static str)> = fields
            .keys()
            .filter_map(|k| {
                let (into, member) = self.schema.create_alias(kind, k)?;
                Some((k.clone(), into, member))
            })
            .collect();
        for (name, into, member) in found {
            let at = format!("{path}/{name}");
            let Some(v) = fields.remove(&name) else {
                continue;
            };
            if !v.is_string() {
                self.bad(&at, format!("{name} is a string"));
                continue;
            }
            let object = fields
                .entry(into.to_owned())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            // an `into` that is no object is refused by its own type check
            let Some(m) = object.as_object_mut() else {
                continue;
            };
            match m.get(member) {
                Some(had) if *had != v => self.problems.push(
                    Problem::new(
                        at,
                        "invalid_argument",
                        format!("{name} and {into}.{member} say different things"),
                    )
                    .fix(format!("give {name} once")),
                ),
                Some(_) => {}
                None => {
                    m.insert(member.to_owned(), v);
                }
            }
        }
    }

    fn both_places(&mut self, path: &str, k: &str) {
        self.problems.push(
            Problem::new(
                format!("{path}/fields/{k}"),
                "invalid_argument",
                format!("{k} is given twice with different values: at the top level and in fields"),
            )
            .fix(format!(
                "give {k} once, either at the top level or in fields"
            )),
        );
    }

    fn fields_of(&mut self, v: Option<&Value>, path: &str) -> FieldMap {
        match v {
            Some(Value::Object(m)) => m.clone(),
            Some(_) => {
                self.bad(path, "must be an object of field values");
                FieldMap::new()
            }
            None => FieldMap::new(),
        }
    }

    /// A `where` with its `ids` list (FT-547) turned into the filter
    /// `id in [...]` it means, and the ids in their shown form. `ids` and a
    /// filter on `id` together are refused.
    fn where_ids(&mut self, w: &Value, path: &str) -> Option<(Value, Vec<String>)> {
        let Some(list) = w.get("ids") else {
            return Some((w.clone(), Vec::new()));
        };
        let Some(a) = list.as_array().filter(|a| !a.is_empty()) else {
            self.bad(
                &format!("{path}/ids"),
                "ids must be a list of item ids, like [\"FT-12\",\"FT-13\"]",
            );
            return None;
        };
        let mut ids: Vec<String> = Vec::new();
        let n0 = self.problems.len();
        for (k, x) in a.iter().enumerate() {
            match x.as_str().map(|t| parse_id(self.schema, t)) {
                Some(Ok(n)) => {
                    let shown = crate::ids::display(n);
                    if !ids.contains(&shown) {
                        ids.push(shown);
                    }
                }
                Some(Err(m)) => self.bad(&format!("{path}/ids/{k}"), m),
                None => self.bad(&format!("{path}/ids/{k}"), "an id is a string like FT-12"),
            }
        }
        if ids.len() > MAX_TARGETS {
            self.bad(
                &format!("{path}/ids"),
                format!("{} ids; at most {MAX_TARGETS} per op", ids.len()),
            );
        }
        let mut out = w.as_object().cloned().unwrap_or_default();
        out.remove("ids");
        let mut filter = match out.remove("filter") {
            None => serde_json::Map::new(),
            Some(Value::Object(f)) => f,
            Some(other) => {
                // left for the where parse to refuse
                out.insert("filter".into(), other);
                return (self.problems.len() == n0).then_some((Value::Object(out), ids));
            }
        };
        if filter.contains_key("id") {
            self.bad(
                &format!("{path}/filter/id"),
                "give ids or a filter on id, not both",
            );
        }
        if self.problems.len() > n0 {
            return None;
        }
        filter.insert("id".into(), json!({"in": ids}));
        out.insert("filter".into(), Value::Object(filter));
        Some((Value::Object(out), ids))
    }

    /// Expand `targets` or `where` into one op per item, each carrying the
    /// id and the version it was read at. The expanded ops are what a plan
    /// stores, so apply checks exactly those versions.
    fn expand_bulk(
        &mut self,
        o: &serde_json::Map<String, Value>,
        name: &str,
        path: &str,
    ) -> Option<Expanded> {
        let (has_id, has_t, has_w) = (
            o.contains_key("id"),
            o.contains_key("targets"),
            o.contains_key("where"),
        );
        if usize::from(has_id) + usize::from(has_t) + usize::from(has_w) != 1 {
            self.problems.push(
                Problem::new(
                    path,
                    "invalid_argument",
                    "give exactly one of id, targets or where",
                )
                .fix(format!(
                    "{{\"op\":\"{name}\",\"targets\":{{\"FT-12\":\"v:3\",\"FT-13\":\"v:5\"}}}} or {{\"op\":\"{name}\",\"where\":{{\"filter\":{{\"status\":\"todo\"}}}}}}"
                )),
            );
            return None;
        }
        if o.contains_key("expected_version") {
            self.bad(
                &format!("{path}/expected_version"),
                "targets and where carry their own versions; expected_version is for a single id",
            );
            return None;
        }
        if has_t && o.contains_key("all") {
            self.bad(&format!("{path}/all"), "all goes with where, not targets");
            return None;
        }
        let n0 = self.problems.len();
        let mut bound_w: Option<(Where, Vec<(u64, u32)>)> = None;
        let mut picked: Vec<(u64, String, String, String)> = Vec::new(); // id, key shown, version, src
        if has_t {
            let Some(t) = o["targets"].as_object().filter(|t| !t.is_empty()) else {
                self.bad(
                    &format!("{path}/targets"),
                    "targets must be an object of id to version, like {\"FT-12\":\"v:3\"}",
                );
                return None;
            };
            for (k, ver) in t {
                match (parse_id(self.schema, k), ver.as_str()) {
                    (Ok(id), Some(v)) => {
                        picked.push((id, k.clone(), v.to_owned(), format!("{path}/targets/{k}")))
                    }
                    (Err(m), _) => self.bad(&format!("{path}/targets/{k}"), m),
                    (_, None) => self.bad(
                        &format!("{path}/targets/{k}"),
                        "a target's version must be a string like \"v:3\"",
                    ),
                }
            }
            picked.sort_by_key(|p| p.0);
        } else {
            let Some((view, now)) = self.scope else {
                self.problems.push(Problem::new(
                    format!("{path}/where"),
                    "not_supported",
                    "where selects from the live store and cannot be parsed alone; use targets",
                ));
                return None;
            };
            let default = if name == "reopen" {
                State::Closed
            } else {
                State::Open
            };
            let (wv, ids) = self.where_ids(&o["where"], &format!("{path}/where"))?;
            let w = match Where::parse(self.schema, &wv, &format!("{path}/where"), default) {
                Ok(w) => w,
                Err(mut ps) => {
                    // `ids` was taken out before the parse: name it too
                    for p in &mut ps {
                        if p.fix.as_deref() == Some("allowed in where: kinds, state, filter, text")
                        {
                            p.fix =
                                Some("allowed in where: ids, kinds, state, filter, text".into());
                        }
                    }
                    self.problems.extend(ps);
                    return None;
                }
            };
            match o.get("all") {
                None | Some(Value::Bool(_)) => {}
                Some(_) => {
                    self.bad(&format!("{path}/all"), "all must be true or false");
                    return None;
                }
            }
            if w.is_match_all() && o.get("all") != Some(&Value::Bool(true)) {
                self.problems.push(
                    Problem::new(
                        format!("{path}/where"),
                        "invalid_argument",
                        "this where selects every item; say so with \"all\":true or narrow it",
                    )
                    .fix(format!(
                        "{{\"op\":\"{name}\",\"where\":{{...}},\"all\":true}} or add kinds, filter or text"
                    )),
                );
                return None;
            }
            let hits = w.select_in(self.schema, view, now);
            // every id named must be picked: a known list never shrinks quietly
            let missed: Vec<&String> = ids
                .iter()
                .filter(|k| !hits.iter().any(|(h, _)| crate::ids::display(*h) == **k))
                .collect();
            if !missed.is_empty() {
                let list: Vec<&str> = missed.iter().map(|k| k.as_str()).collect();
                self.problems.push(
                    Problem::new(
                        format!("{path}/where/ids"),
                        "not_found",
                        format!(
                            "where does not pick {}: voided, missing, in another state or filtered out",
                            list.join(", ")
                        ),
                    )
                    .fix("check them with get; add \"state\":\"any\" or drop them from ids"),
                );
                return None;
            }
            if hits.is_empty() {
                self.problems.push(
                    Problem::new(
                        format!("{path}/where"),
                        "not_found",
                        "where matched no items; nothing to do",
                    )
                    .fix("check the filter with find, or use state any"),
                );
                return None;
            }
            for (k, (id, ver)) in hits.iter().copied().enumerate() {
                let shown = crate::ids::display(id);
                picked.push((id, shown, format!("v:{ver}"), format!("{path}/where/{k}")));
            }
            bound_w = Some((w, hits));
        }
        if picked.len() > MAX_TARGETS {
            // FT-972: a where has no limit or cursor, so hand back the split
            // itself: the same where with ids, one per op of at most 200 (a
            // close or reopen may write two records an item, FT-1503)
            let size = if ["close", "reopen"].contains(&name) {
                crate::size::MAX_PLAN_RECORDS / 2
            } else {
                MAX_TARGETS
            };
            let split: Vec<Value> = if has_w && picked.len() <= MAX_TARGETS * MAX_SPLIT {
                let ids: Vec<String> = picked.iter().map(|p| p.1.clone()).collect();
                crate::size::split_where(&o["where"], &ids, size)
            } else {
                Vec::new()
            };
            let fix = if split.is_empty() {
                "narrow the where, or split the work into several plans".to_owned()
            } else {
                format!(
                    "send the same {name} once per where in split, one plan each ({} plans): each where names its ids, at most {size}",
                    split.len()
                )
            };
            let mut extra = json!({"limit": MAX_TARGETS, "got": picked.len()});
            if !split.is_empty() {
                extra["split"] = Value::Array(split);
            }
            self.problems.push(
                Problem::new(
                    format!("{path}/{}", if has_t { "targets" } else { "where" }),
                    "too_many",
                    format!(
                        "{} items selected; at most {MAX_TARGETS} per op",
                        picked.len()
                    ),
                )
                .fix(fix)
                .extra(extra),
            );
            return None;
        }
        if self.problems.len() > n0 {
            return None;
        }
        let mut base = o.clone();
        for k in ["targets", "where", "all"] {
            base.remove(k);
        }
        // the same void, close or reopen over items an earlier where of this
        // plan already picked: done once, not refused the second time
        if has_w && ["void", "close", "reopen"].contains(&name) {
            let mut key = base.clone();
            key.remove("reason");
            let key = Value::Object(key).to_string();
            let done = self.bulk_done.entry(key.clone()).or_default();
            picked.retain(|(id, ..)| done.insert(*id));
            // a reopen undoes an earlier close (and a close an earlier
            // reopen): a repeat of the other op is new work again (FT-769)
            for (k, ids) in self.bulk_done.iter_mut() {
                if *k != key {
                    for (id, ..) in &picked {
                        ids.remove(id);
                    }
                }
            }
        }
        let bound = bound_w.map(|(w, hits)| {
            std::sync::Arc::new(Bound {
                at: path.to_owned(),
                w,
                picked: hits,
            })
        });
        Some((
            picked
                .into_iter()
                .map(|(_, key, ver, src)| {
                    let mut inst = base.clone();
                    inst.insert("id".into(), Value::String(key));
                    inst.insert("expected_version".into(), Value::String(ver));
                    (src, Value::Object(inst))
                })
                .collect(),
            bound,
        ))
    }

    /// The copies a `for_each` op stands for, each with the index of its
    /// value. `so_far` is how many ops the batch holds already. `None` when
    /// the batch is over the op limit and parsing stops; a template that is
    /// refused makes no copy.
    fn for_each_instances(
        &mut self,
        e: &Value,
        path: &str,
        so_far: usize,
    ) -> Option<Vec<(usize, Value)>> {
        let o = e.as_object()?;
        self.only_keys(o, &["op", "values", "template"], path);
        let values = match o.get("values").and_then(Value::as_array) {
            Some(v) if !v.is_empty() => v.clone(),
            _ => {
                self.bad(
                    &format!("{path}/values"),
                    "values must be a non-empty list of strings, numbers or objects",
                );
                return Some(Vec::new());
            }
        };
        // Refuse before expanding anything: a huge values list must not
        // cost memory or time first.
        if so_far + values.len() > MAX_OPS {
            self.bad(
                    &format!("{path}/values"),
                    format!(
                        "this for_each would expand to {} operations; a plan takes at most {MAX_OPS} ops, of which at most {MAX_CREATES} creates and {MAX_LINKS} links; split the batch{}",
                        so_far + values.len(),
                        // FT-1077: a template of creates meets the create limit first
                        if o.get("template").and_then(|t| t.get("op")).and_then(Value::as_str) == Some("create") {
                            format!(" into plans of at most {MAX_CREATES} creates")
                        } else {
                            String::new()
                        }
                    ),
                );
            return None;
        }
        let Some(tmpl) = o.get("template") else {
            self.bad(
                &format!("{path}/template"),
                "template is required: an operation using {i}, {value}, {prev}",
            );
            return Some(Vec::new());
        };
        if tmpl.to_string().len() > MAX_TEMPLATE_BYTES {
            self.bad(
                &format!("{path}/template"),
                format!("template is larger than {MAX_TEMPLATE_BYTES} bytes"),
            );
            return Some(Vec::new());
        }
        if tmpl.get("op").and_then(Value::as_str) == Some("for_each") {
            self.bad(&format!("{path}/template"), "templates do not nest");
            return Some(Vec::new());
        }
        // FT-617: a misspelt placeholder would stay as literal text in
        // every copy; refuse it where it sits
        let mut unknown = Vec::new();
        let dotted = has_objects(&values);
        unknown_placeholders(tmpl, &format!("{path}/template"), dotted, &mut unknown);
        if !unknown.is_empty() {
            for (at, name) in unknown {
                let mut pr = Problem::new(
                    at,
                    "invalid_argument",
                    format!(
                        "unknown placeholder {{{name}}}; the placeholders are {{i}}, {{value}} and {{prev}}"
                    ),
                );
                pr = pr.fix(match PLACEHOLDERS.iter().find(|m| near(&name, m)) {
                        Some(m) => format!(
                            "did you mean {{{m}}}? For the literal text {{{name}}}, write {{{{{name}}}}}"
                        ),
                        None => format!("for the literal text {{{name}}}, write {{{{{name}}}}}"),
                    });
                self.problems.push(pr);
            }
            return Some(Vec::new());
        }
        // {prev} is the handle of the copy before: with no as it would
        // be empty in every copy (FT-903)
        if tmpl.get("as").is_none() {
            let mut at = Vec::new();
            prev_uses(tmpl, &format!("{path}/template"), &mut at);
            if let Some(first) = at.into_iter().next() {
                self.problems.push(
                        Problem::new(
                            first,
                            "invalid_argument",
                            "{prev} is the handle (as) of the copy before; this template has no as, so {prev} would be empty",
                        )
                        .fix("give the template \"as\":\"$x{i}\" (then {prev} is $x1, $x2, ...), or write {{prev}} for the literal text"),
                    );
                return Some(Vec::new());
            }
        }
        let mut instances = Vec::with_capacity(values.len());
        let mut prev = String::new();
        for (k, val) in values.iter().enumerate() {
            if let Some(m) = value_problem(tmpl, val, dotted) {
                self.bad(&format!("{path}/values/{k}"), m);
                continue;
            }
            let inst = subst(tmpl, k + 1, val, dotted, &prev);
            if let Some(h) = inst.get("as").and_then(Value::as_str) {
                prev = h.to_owned();
            }
            instances.push((k, inst));
        }
        Some(instances)
    }

    fn parse_op(&mut self, v: &Value, path: &str) -> Option<Op> {
        let Some(o) = v.as_object() else {
            self.bad(path, "an operation must be an object with an op property");
            return None;
        };
        let Some(name) = o.get("op").and_then(Value::as_str) else {
            self.problems.push(
                Problem::new(format!("{path}/op"), "invalid_argument", "op is required").fix(
                    format!(
                        "one of: {OP_NAMES}; also, outside the plan parser: {OP_NAMES_ELSEWHERE}"
                    ),
                ),
            );
            return None;
        };
        let n0 = self.problems.len();
        // FT-797: capture and create take their item fields either at the
        // top level or in a fields object; both read the same merged form
        let lifted;
        let o = if name == "capture" {
            lifted = self.fields_down(o, path);
            &lifted
        } else {
            o
        };
        // FT-336: `link` names its source `from` and `unlink` `id`: the ends
        // form takes either word
        let renamed;
        let o = if name == "unlink" && !o.contains_key("id") && !o.contains_key("link") {
            let mut m = o.clone();
            if let Some(from) = m.remove("from") {
                m.insert("id".into(), from);
            }
            renamed = m;
            &renamed
        } else {
            o
        };
        let op = match name {
            "capture" => {
                self.captures.insert(path.to_owned());
                // `{"op":"capture","subject":"..."}`: a create of the schema's
                // capture kind with only its required text field set.
                let Some(default_kind) = self.schema.capture_kind().map(str::to_owned) else {
                    self.problems.push(
                        Problem::new(
                            format!("{path}/op"),
                            "not_supported",
                            "this model has no capture kind",
                        )
                        .fix("use create with a kind"),
                    );
                    return None;
                };
                // an optional `kind` picks another capturable kind (the
                // default stays the schema's capture kind); `as` says the
                // same (`"as":"note"`, FT-861)
                let picked = match (o.get("kind"), o.get("as")) {
                    (Some(k), Some(a)) if k != a => {
                        self.bad(
                            &format!("{path}/as"),
                            "kind and as name the same thing; send one of them",
                        );
                        return None;
                    }
                    (k, a) => k.or(a),
                };
                let kind = match picked {
                    None => default_kind,
                    Some(Value::String(k)) if self.schema.capture_kinds().contains(&k.as_str()) => {
                        k.clone()
                    }
                    Some(k) => {
                        let allowed = self.schema.capture_kinds().join(", ");
                        self.problems.push(
                            Problem::new(
                                format!("{path}/kind"),
                                "invalid_argument",
                                format!("{k} is not a kind a capture can make"),
                            )
                            .fix(format!(
                                "kind is one of: {allowed} (default {default_kind})"
                            )),
                        );
                        return None;
                    }
                };
                let req: Vec<String> = self
                    .schema
                    .kind(&kind)
                    .map(|k| {
                        k.fields
                            .iter()
                            .filter(|f| f.required)
                            .map(|f| f.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                // the optional extras the kind really has (body, tags) and a parent
                let extras: Vec<&str> = CAPTURE_EXTRAS
                    .iter()
                    .copied()
                    .filter(|e| {
                        !req.iter().any(|r| r == e)
                            && self
                                .schema
                                .kind(&kind)
                                .is_some_and(|k| k.field(e).is_some())
                    })
                    .collect();
                // a note's text is its body: a capture's one line (subject)
                // is taken as the body when no body is sent (FT-861)
                let moved;
                let o = if !req.iter().any(|r| r == "subject")
                    && req.iter().any(|r| r == "body")
                    && !o.contains_key("body")
                    && let Some(s) = o.get("subject")
                {
                    let mut m = o.clone();
                    m.insert("body".into(), s.clone());
                    m.remove("subject");
                    moved = m;
                    &moved
                } else {
                    o
                };
                let mut allowed: Vec<&str> = vec!["op", "kind", "as", "parent"];
                allowed.extend(req.iter().map(String::as_str));
                allowed.extend(extras.iter().copied());
                self.only_keys(o, &allowed, path);
                let mut fields = FieldMap::new();
                for f in &req {
                    match o.get(f) {
                        Some(v) => {
                            // a text too long for its field is a clear
                            // refusal, never a cut-down capture
                            let max = self.schema.kind(&kind).and_then(|k| match k.field(f) {
                                Some(crate::schema::FieldSpec {
                                    ty: FieldType::Text { max },
                                    ..
                                }) => Some(*max),
                                _ => None,
                            });
                            if let (Some(max), Some(s)) = (max, v.as_str())
                                && s.chars().count() > max
                            {
                                let rest = if extras.contains(&"body") {
                                    "; put the rest in body"
                                } else {
                                    ""
                                };
                                self.bad(
                                    &format!("{path}/{f}"),
                                    format!("{f} is at most {max} characters{rest}"),
                                );
                            }
                            fields.insert(f.clone(), v.clone());
                        }
                        None => self.bad(&format!("{path}/{f}"), format!("{f} is required")),
                    }
                }
                for e in &extras {
                    if let Some(v) = o.get(*e) {
                        fields.insert((*e).to_owned(), v.clone());
                    }
                }
                let parent = match o.get("parent") {
                    Some(Value::Null) | None => None,
                    Some(Value::String(h)) if h.starts_with('$') => {
                        self.bad(
                            &format!("{path}/parent"),
                            "a capture's parent is an item that exists (an id like FT-12); use create with as for a new parent",
                        );
                        None
                    }
                    Some(p) => self.ref_of(p, &format!("{path}/parent")),
                };
                Op::Create {
                    kind,
                    fields,
                    parent,
                    links: Vec::new(),
                    handle: None,
                    resolution: None,
                }
            }
            "create" => {
                const CREATE_KEYS: [&str; 7] = [
                    "op",
                    "kind",
                    "fields",
                    "parent",
                    "links",
                    "as",
                    "resolution",
                ];
                // FT-797: a field of the kind given at the top level goes
                // into fields (same value in both places is fine)
                let lifted_up;
                // FT-1078: "Task" or "task " is a slip of case or space; the
                // flat fields are read as that kind so the only problem is the kind
                let near = o
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(|k| k.trim().to_lowercase())
                    .filter(|k| self.schema.kind(k).is_some());
                let o = match o.get("kind").and_then(Value::as_str) {
                    Some(k) if self.schema.kind(k).is_some() => {
                        lifted_up = self.fields_up(o, k, &CREATE_KEYS, path);
                        &lifted_up
                    }
                    Some(_) if near.is_some() => {
                        lifted_up =
                            self.fields_up(o, near.as_deref().unwrap_or(""), &CREATE_KEYS, path);
                        &lifted_up
                    }
                    _ => o,
                };
                self.only_keys(o, &CREATE_KEYS, path);
                let kind = match o.get("kind").and_then(Value::as_str) {
                    Some(k) if self.schema.kind(k).is_some() => k.to_owned(),
                    Some(k) if near.is_some() => {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/kind"),
                                "invalid_argument",
                                format!("unknown kind {k:?}"),
                            )
                            .fix(format!(
                                "use \"{}\" (kinds are lower case, no spaces)",
                                near.as_deref().unwrap_or("")
                            )),
                        );
                        String::new()
                    }
                    Some(k) => {
                        let ks: Vec<&str> = self
                            .schema
                            .kinds()
                            .iter()
                            .map(|k| k.name.as_str())
                            .collect();
                        self.problems.push(
                            Problem::new(
                                format!("{path}/kind"),
                                "invalid_argument",
                                format!("unknown kind {k:?}"),
                            )
                            .fix(format!("kinds: {}", ks.join(", "))),
                        );
                        String::new()
                    }
                    None => {
                        self.bad(&format!("{path}/kind"), "kind is required");
                        String::new()
                    }
                };
                let mut fields = self.fields_of(o.get("fields"), &format!("{path}/fields"));
                self.fold_aliases(&kind, &mut fields, &format!("{path}/fields"));
                // a resolution is not a stored field: it closes the new item
                // (given beside fields, or inside them when the kind has no
                // field of that name)
                let mut resolution = None;
                let in_fields = !self
                    .schema
                    .kind(&kind)
                    .is_some_and(|k| k.field("resolution").is_some());
                let raw = match (o.get("resolution"), fields.get("resolution")) {
                    (Some(_), Some(_)) if in_fields => {
                        self.bad(
                            &format!("{path}/resolution"),
                            "resolution is given twice (also in fields)",
                        );
                        None
                    }
                    (Some(r), _) => Some((r.clone(), format!("{path}/resolution"))),
                    (None, Some(r)) if in_fields => {
                        Some((r.clone(), format!("{path}/fields/resolution")))
                    }
                    _ => None,
                };
                if in_fields {
                    fields.remove("resolution");
                }
                match raw {
                    None => {}
                    Some((Value::String(s), _)) if s.chars().count() <= 200 => {
                        resolution = Some(s);
                    }
                    Some((_, at)) => self.bad(&at, RESOLUTION_HINT),
                }
                let parent = match o.get("parent") {
                    Some(Value::Null) | None => None,
                    Some(p) => self.ref_of(p, &format!("{path}/parent")),
                };
                let mut links = Vec::new();
                if let Some(l) = o.get("links") {
                    match l.as_array() {
                        Some(a) => {
                            for (i, e) in a.iter().enumerate() {
                                let lp = format!("{path}/links/{i}");
                                let Some(lo) = e.as_object() else {
                                    self.bad(&lp, "a link is {\"type\":..., \"to\":...}");
                                    continue;
                                };
                                self.only_keys(lo, &["type", "to"], &lp);
                                let ty = lo.get("type").and_then(Value::as_str);
                                let to = lo
                                    .get("to")
                                    .and_then(|t| self.ref_of(t, &format!("{lp}/to")));
                                match (ty, to) {
                                    (Some(t), Some(to)) => links.push((t.to_owned(), to)),
                                    (None, _) => {
                                        self.bad(&format!("{lp}/type"), "type is required")
                                    }
                                    _ => {}
                                }
                            }
                        }
                        None => self.bad(&format!("{path}/links"), "links must be a list"),
                    }
                }
                let handle = match o.get("as") {
                    None => None,
                    Some(Value::String(h)) if valid_handle(h) => Some(h.clone()),
                    Some(_) => {
                        self.bad(
                            &format!("{path}/as"),
                            "as (the handle of the item this op creates) must be a string like \"$e1\": $ then a letter then letters, digits or _",
                        );
                        None
                    }
                };
                Op::Create {
                    kind,
                    fields,
                    parent,
                    links,
                    handle,
                    resolution,
                }
            }
            "update" => {
                self.only_keys(
                    o,
                    &[
                        "op",
                        "id",
                        "expected_version",
                        "set",
                        "unset",
                        "append_body",
                    ],
                    path,
                );
                let new = self.new_target(o, path);
                let (id, expected) = if new.is_some() {
                    (None, None)
                } else {
                    (self.id_of(o, "id", path), self.expected_of(o, path, true))
                };
                let mut set = self.fields_of(o.get("set"), &format!("{path}/set"));
                // the id and version the caller sent, for an example that
                // is theirs to copy (FT-1078)
                let (ex_id, ex_v) = sent_example(o);
                // FT-660: append_body sits beside set, not inside it
                if set.remove("append_body").is_some() {
                    self.problems.push(
                        Problem::new(
                            format!("{path}/set/append_body"),
                            "invalid_argument",
                            "append_body is not a field: it goes beside set, not inside it",
                        )
                        .fix(format!("{{\"op\":\"update\",\"id\":\"{ex_id}\",\"expected_version\":\"{ex_v}\",\"append_body\":\"text to add\"}}")),
                    );
                }
                // FT-995: the parent is not a field; op move changes it
                if set.remove("parent").is_some() {
                    self.problems.push(
                        Problem::new(
                            format!("{path}/set/parent"),
                            "invalid_argument",
                            "parent is not a field: op move changes it",
                        )
                        .fix("{\"op\":\"move\",\"id\":\"<item id>\",\"expected_version\":\"<its v>\",\"parent\":\"<new parent id, or null for none>\"}"),
                    );
                }
                let mut unset = Vec::new();
                match o.get("unset") {
                    None => {}
                    Some(Value::Array(a)) => {
                        for (i, x) in a.iter().enumerate() {
                            match x.as_str() {
                                Some(s) => unset.push(s.to_owned()),
                                None => {
                                    self.bad(&format!("{path}/unset/{i}"), "must be a field name")
                                }
                            }
                        }
                    }
                    Some(_) => self.bad(
                        &format!("{path}/unset"),
                        "unset must be a list of field names",
                    ),
                }
                // null clears an optional field, the same as listing it in unset
                let nulls: Vec<String> = set
                    .iter()
                    .filter(|(k, v)| v.is_null() && k.as_str() != "kind")
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in nulls {
                    set.remove(&k);
                    if !unset.contains(&k) {
                        unset.push(k);
                    }
                }
                let mut append_body = None;
                match o.get("append_body") {
                    None => {}
                    Some(Value::String(t)) if !t.is_empty() => {
                        if new.is_some() {
                            self.bad(
                                &format!("{path}/append_body"),
                                "append_body is for items that already exist; set body in the create",
                            );
                        } else if set.contains_key("body") || unset.iter().any(|u| u == "body") {
                            self.bad(
                                &format!("{path}/append_body"),
                                "append_body cannot be combined with set.body or unset body",
                            );
                        } else {
                            append_body = Some(t.clone());
                        }
                    }
                    Some(_) => self.bad(
                        &format!("{path}/append_body"),
                        "append_body must be a non-empty string",
                    ),
                }
                if set.is_empty()
                    && unset.is_empty()
                    && append_body.is_none()
                    && self.problems.len() == n0
                {
                    self.problems.push(
                        Problem::new(path, "invalid_argument", "an update must set or unset at least one field")
                            .fix(format!("{{\"op\":\"update\",\"id\":\"{ex_id}\",\"expected_version\":\"{ex_v}\",\"set\":{{\"status\":\"doing\"}}}}")),
                    );
                }
                if let Some(k) = set.keys().find(|k| unset.contains(k)) {
                    self.bad(path, format!("field {k} is in both set and unset"));
                }
                if let Some(handle) = new {
                    Op::OnNew {
                        handle,
                        act: NewAct::Update { set, unset },
                    }
                } else {
                    match (id, expected) {
                        (Some(id), Some(expected)) => Op::Update {
                            id,
                            expected,
                            set,
                            unset,
                            append_body,
                        },
                        _ => return None,
                    }
                }
            }
            "move" => {
                self.only_keys(o, &["op", "id", "expected_version", "parent"], path);
                // FT-1060: an item made in this plan gets its parent in its
                // create; one problem that says so, not two that disagree
                if let Some(h) = o
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| s.starts_with('$'))
                {
                    let to = match o.get("parent") {
                        Some(Value::String(p)) => format!("\"parent\":\"{p}\""),
                        _ => "\"parent\":\"<parent>\"".to_owned(),
                    };
                    self.problems.push(
                        Problem::new(
                            format!("{path}/id"),
                            "invalid_argument",
                            format!("{h} is made in this plan: move takes an item that exists, and a new item gets its parent in its create"),
                        )
                        .fix(format!("drop this move and give the create of {h} {to}; create the parent before it in the plan (a $handle works as parent)")),
                    );
                    return None;
                }
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let parent = match o.get("parent") {
                    Some(Value::Null) => None,
                    Some(p) => self.ref_of(p, &format!("{path}/parent")),
                    None => {
                        self.bad(&format!("{path}/parent"), "parent is required: an item id, a $handle, or null to make it top level");
                        None
                    }
                };
                match (id, expected) {
                    (Some(id), Some(expected))
                        if o.contains_key("parent")
                            && (parent.is_some() || o["parent"].is_null()) =>
                    {
                        Op::Move {
                            id,
                            expected,
                            parent,
                        }
                    }
                    _ => return None,
                }
            }
            "link" | "unlink" => {
                self.only_keys(
                    o,
                    &[
                        "op",
                        "from",
                        "id",
                        "expected_version",
                        "type",
                        "to",
                        "link",
                        "note",
                        "anchor",
                        "meta",
                    ],
                    path,
                );
                if name == "unlink" && o.contains_key("link") {
                    // by record: {"op":"unlink","link":"LK-4"}
                    for k in [
                        "id",
                        "from",
                        "expected_version",
                        "type",
                        "to",
                        "note",
                        "anchor",
                        "meta",
                    ] {
                        if o.contains_key(k) {
                            self.bad(
                                &format!("{path}/{k}"),
                                "an unlink by link names only the link, like {\"op\":\"unlink\",\"link\":\"LK-4\"}",
                            );
                        }
                    }
                    let link = self.lk_of(o.get("link"), &format!("{path}/link"))?;
                    Op::UnlinkLk { link }
                } else {
                    let ty = match o.get("type").and_then(Value::as_str) {
                        Some(t) => Some(t.to_owned()),
                        None => {
                            self.bad(&format!("{path}/type"), "type is required");
                            None
                        }
                    };
                    if name == "link" {
                        if o.contains_key("id") {
                            self.problems.push(
                                Problem::new(
                                    format!("{path}/id"),
                                    "invalid_argument",
                                    "a link names its source with from, not id (only unlink uses id)",
                                )
                                .fix("{\"op\":\"link\",\"from\":\"FT-1\",\"type\":\"blocks\",\"to\":\"FT-2\"}"),
                            );
                        }
                        if o.contains_key("link") {
                            self.bad(
                                &format!("{path}/link"),
                                "link is for unlink; a link op names from, type and to",
                            );
                        }
                        let from = match o.get("from") {
                            Some(f) => match self.link_end_of(f, &format!("{path}/from")) {
                                Some(LinkEnd::Ref(r)) => Some(r),
                                Some(LinkEnd::Ext(_)) => {
                                    self.bad(&format!("{path}/from"), "a link starts at an item");
                                    None
                                }
                                None => None,
                            },
                            None => {
                                self.bad(&format!("{path}/from"), "from is required");
                                None
                            }
                        };
                        let to = match o.get("to") {
                            Some(t) => self.link_end_of(t, &format!("{path}/to")),
                            None => {
                                self.bad(&format!("{path}/to"), "to is required");
                                None
                            }
                        };
                        let extra = self.link_extra(o, path, to.as_ref());
                        // a link takes no version: it commutes with other writers
                        let expected = self.expected_of(o, path, false).flatten();
                        if matches!(from, Some(Ref::Handle(_)))
                            && o.contains_key("expected_version")
                        {
                            self.bad(
                                &format!("{path}/expected_version"),
                                "a $handle item is created in this batch and has no version yet",
                            );
                        }
                        match (from, to, ty) {
                            (Some(from), Some(to), Some(ty)) => Op::Link {
                                from,
                                expected,
                                ty,
                                to,
                                extra,
                            },
                            _ => return None,
                        }
                    } else {
                        if o.contains_key("from") {
                            self.problems.push(
                                Problem::new(
                                    format!("{path}/from"),
                                    "invalid_argument",
                                    "id and from name the same end; send one of them",
                                )
                                .fix("{\"op\":\"unlink\",\"id\":\"FT-1\",\"expected_version\":\"v:1\",\"type\":\"blocks\",\"to\":\"FT-2\"} or by record {\"op\":\"unlink\",\"link\":\"LK-4\"}"),
                            );
                        }
                        for k in ["note", "anchor", "meta"] {
                            if o.contains_key(k) {
                                self.bad(
                                    &format!("{path}/{k}"),
                                    "an unlink takes no note, anchor or meta",
                                );
                            }
                        }
                        let id = self.id_of(o, "id", path);
                        let expected = self.expected_of(o, path, false).flatten();
                        let to = self.id_of(o, "to", path);
                        match (id, to, ty) {
                            (Some(id), Some(to), Some(ty)) => Op::Unlink {
                                id,
                                expected,
                                ty,
                                to,
                            },
                            _ => return None,
                        }
                    }
                }
            }
            "attach" => {
                // {"op":"attach","id":"FT-3","blob":"blob:sha256:<hex>",
                //  "filename":"wiring.jpg","caption":"..."}: an `attachment`
                // link from the item to the blob, meta {filename, caption}
                self.only_keys(o, &["op", "id", "blob", "filename", "caption"], path);
                let from = match o.get("id") {
                    Some(v) => self.ref_of(v, &format!("{path}/id")),
                    None => {
                        self.bad(
                            &format!("{path}/id"),
                            "id is required (the item to attach to)",
                        );
                        None
                    }
                };
                let blob = match o.get("blob").and_then(Value::as_str).map(LRef::parse) {
                    Some(Ok(r @ LRef::Blob(_))) => Some(r.to_string()),
                    _ => {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/blob"),
                                "invalid_argument",
                                "blob is the id upload returned, like blob:sha256:<64 hex>",
                            )
                            .fix("upload the file first; it returns the blob id"),
                        );
                        None
                    }
                };
                let mut meta = serde_json::Map::new();
                // the server fills a missing filename from the upload
                // (FT-603); one still missing is one problem, not a second
                // one about the whole meta
                let named = matches!(o.get("filename"), Some(Value::String(_)));
                match o.get("filename") {
                    Some(Value::String(f)) => {
                        meta.insert("filename".into(), json!(f));
                    }
                    _ => self.problems.push(
                        Problem::new(
                            format!("{path}/filename"),
                            "invalid_argument",
                            "filename is required (a string): this blob was not uploaded with a name",
                        )
                        .fix("add \"filename\":\"wiring.jpg\" (one name, no / or \\)"),
                    ),
                }
                match o.get("caption") {
                    None | Some(Value::Null) => {}
                    Some(c) => {
                        meta.insert("caption".into(), c.clone());
                    }
                }
                let n_meta = self.problems.len();
                let mut m = serde_json::Map::new();
                m.insert("meta".into(), Value::Object(meta));
                let to = blob.map(LinkEnd::Ext);
                let mut extra = self.link_extra(&m, path, to.as_ref());
                // name the bad part as the attach op names it
                if !named {
                    let at = format!("{path}/meta");
                    let tail = self.problems.split_off(n_meta);
                    self.problems
                        .extend(tail.into_iter().filter(|p| p.path != at));
                }
                for p in &mut self.problems[n_meta..] {
                    if p.path == format!("{path}/meta") {
                        p.path = format!("{path}/filename");
                        p.message = "filename is one name (no / or \\, at most 255 characters); caption is at most 500 characters; neither may hold control, bidi or invisible characters".into();
                    }
                }
                if extra.meta.is_none() {
                    extra.to_ext = None;
                }
                match (from, to) {
                    (Some(from), Some(to)) => Op::Link {
                        from,
                        expected: None,
                        ty: crate::model::ATTACHMENT.to_owned(),
                        to,
                        extra,
                    },
                    _ => return None,
                }
            }
            "detach" => {
                // {"op":"detach","link":"LK-7"}, or by the item and the
                // file as attach names them: {"op":"detach","id":"FT-3",
                // "blob":"blob:sha256:<hex>"} (or "filename", FT-995)
                if o.contains_key("link") {
                    self.only_keys(o, &["op", "link"], path);
                    let link = self.lk_of(o.get("link"), &format!("{path}/link"))?;
                    Op::Detach { link }
                } else {
                    self.only_keys(o, &["op", "id", "blob", "filename"], path);
                    if !o.contains_key("id") {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/link"),
                                "invalid_argument",
                                "detach names the attachment by link (LK-n), or by id plus blob or filename",
                            )
                            .fix("{\"op\":\"detach\",\"link\":\"LK-7\"} or {\"op\":\"detach\",\"id\":\"FT-3\",\"blob\":\"blob:sha256:<64 hex>\"}"),
                        );
                        return None;
                    }
                    let id = self.id_of(o, "id", path);
                    let blob = match o.get("blob") {
                        None => None,
                        Some(v) => match v.as_str().map(LRef::parse) {
                            Some(Ok(r @ LRef::Blob(_))) => Some(r.to_string()),
                            _ => {
                                self.bad(
                                    &format!("{path}/blob"),
                                    "blob is the id upload returned, like blob:sha256:<64 hex>",
                                );
                                None
                            }
                        },
                    };
                    let filename = o.get("filename").and_then(Value::as_str).map(str::to_owned);
                    if o.get("filename").is_some_and(|v| !v.is_string()) {
                        self.bad(&format!("{path}/filename"), "filename must be text");
                        return None;
                    }
                    if blob.is_none() && filename.is_none() {
                        if !o.contains_key("blob") {
                            self.bad(
                                &format!("{path}/blob"),
                                "say which file: blob (the id upload returned) or filename",
                            );
                        }
                        return None;
                    }
                    Op::DetachFile {
                        id: id?,
                        blob,
                        filename,
                    }
                }
            }
            "revise" => {
                // {"op":"revise","link":"LK-7","from":"blob:sha256:<old>",
                //  "blob":"blob:sha256:<new>"}: the viewer's save
                self.only_keys(o, &["op", "link", "from", "blob"], path);
                let link = self.lk_of(o.get("link"), &format!("{path}/link"));
                let mut blob_of =
                    |k: &str, what: &str| match o.get(k).and_then(Value::as_str).map(LRef::parse) {
                        Some(Ok(r @ LRef::Blob(_))) => Some(r.to_string()),
                        _ => {
                            self.problems.push(
                                Problem::new(
                                    format!("{path}/{k}"),
                                    "invalid_argument",
                                    format!("{k} is {what}, like blob:sha256:<64 hex>"),
                                )
                                .fix("upload the new version first; it returns the blob id"),
                            );
                            None
                        }
                    };
                let from = blob_of("from", "the blob the attachment holds now (as read)");
                let blob = blob_of("blob", "the new version's blob id");
                if let (Some(f), Some(b)) = (&from, &blob)
                    && f == b
                {
                    self.bad(
                        &format!("{path}/blob"),
                        "blob is the same as from: nothing to save",
                    );
                    return None;
                }
                Op::Revise {
                    link: link?,
                    from: from?,
                    blob: blob?,
                }
            }
            "close" | "reopen" => {
                if name == "close" {
                    self.only_keys(
                        o,
                        &["op", "id", "expected_version", "resolution", "status"],
                        path,
                    );
                } else {
                    if o.contains_key("resolution") {
                        self.problems.push(
                            Problem::new(
                                format!("{path}/resolution"),
                                "invalid_argument",
                                "reopen takes no resolution (that is for close); it clears the old one",
                            )
                            .fix("name the open status to go back to with status, or omit it: {\"op\":\"reopen\",\"id\":\"FT-1\",\"expected_version\":\"v:1\"}"),
                        );
                    }
                    let mut o2 = o.clone();
                    o2.remove("resolution");
                    self.only_keys(&o2, &["op", "id", "expected_version", "status"], path);
                }
                let status = match o.get("status") {
                    None => None,
                    Some(Value::String(s)) if s.chars().count() <= 40 => Some(s.clone()),
                    Some(_) => {
                        self.bad(
                            &format!("{path}/status"),
                            "status must be a status name of the item's kind",
                        );
                        None
                    }
                };
                let new = if name == "close" {
                    self.new_target(o, path)
                } else {
                    None
                };
                let (id, expected) = if new.is_some() {
                    (None, None)
                } else {
                    (self.id_of(o, "id", path), self.expected_of(o, path, true))
                };
                let resolution = match o.get("resolution") {
                    None => None,
                    Some(Value::String(s)) if s.chars().count() <= 200 => Some(s.clone()),
                    Some(_) => {
                        self.bad(&format!("{path}/resolution"), RESOLUTION_HINT);
                        None
                    }
                };
                if let Some(handle) = new {
                    return if self.problems.len() > n0 {
                        None
                    } else {
                        Some(Op::OnNew {
                            handle,
                            act: NewAct::Close { resolution, status },
                        })
                    };
                }
                match (id, expected) {
                    (Some(id), Some(expected)) if name == "close" => Op::Close {
                        id,
                        expected,
                        resolution,
                        status,
                    },
                    (Some(id), Some(expected)) => Op::Reopen {
                        id,
                        expected,
                        status,
                    },
                    _ => return None,
                }
            }
            "void" => {
                self.only_keys(o, &["op", "id", "expected_version", "unlink"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let unlink = match o.get("unlink") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        self.bad(
                            &format!("{path}/unlink"),
                            "unlink is true (also remove the item's links) or false",
                        );
                        return None;
                    }
                };
                match (id, expected) {
                    (Some(id), Some(expected)) => Op::Void {
                        id,
                        expected,
                        unlink,
                    },
                    _ => return None,
                }
            }
            "unvoid" => {
                self.only_keys(o, &["op", "id", "expected_version"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                match (id, expected) {
                    (Some(id), Some(expected)) => Op::Unvoid { id, expected },
                    _ => return None,
                }
            }
            "tag" | "untag" => {
                // `add` and `remove` are the names history shows for the same
                // two lists: `add` is tags, `remove` is untag (on an untag op,
                // `remove` is its tags)
                if name == "tag" {
                    self.only_keys(
                        o,
                        &[
                            "op",
                            "id",
                            "expected_version",
                            "tags",
                            "untag",
                            "add",
                            "remove",
                        ],
                        path,
                    );
                } else {
                    self.only_keys(o, &["op", "id", "expected_version", "tags", "remove"], path);
                }
                let new = self.new_target(o, path);
                let id = if new.is_some() {
                    None
                } else {
                    self.id_of(o, "id", path)
                };
                let expected = if new.is_some() {
                    None
                } else {
                    self.expected_of(o, path, false).flatten()
                };
                // which keys carry the two lists
                let tags_key = self.alias(
                    o,
                    "tags",
                    if name == "tag" { "add" } else { "remove" },
                    path,
                );
                let untag_key = if name == "tag" {
                    self.alias(o, "untag", "remove", path)
                } else {
                    "untag"
                };
                let mut untag = Vec::new();
                match o.get(untag_key) {
                    None => {}
                    Some(Value::Array(a)) if a.len() <= 20 => {
                        for (i, x) in a.iter().enumerate() {
                            match x.as_str() {
                                Some(t) => untag.push(t.to_owned()),
                                None => self
                                    .bad(&format!("{path}/{untag_key}/{i}"), "a tag is a string"),
                            }
                        }
                    }
                    Some(_) => self.bad(
                        &format!("{path}/{untag_key}"),
                        format!("{untag_key} must be a list of at most 20 tags"),
                    ),
                }
                let mut tags = Vec::new();
                match o.get(tags_key) {
                    Some(Value::Array(a)) if !a.is_empty() && a.len() <= 20 => {
                        for (i, x) in a.iter().enumerate() {
                            match x.as_str() {
                                Some(t) => tags.push(t.to_owned()),
                                None => {
                                    self.bad(&format!("{path}/{tags_key}/{i}"), "a tag is a string")
                                }
                            }
                        }
                    }
                    // a tag op may only take tags off (untag or remove)
                    None if name == "tag" && !untag.is_empty() => {}
                    _ => self.problems.push(
                        Problem::new(
                            format!("{path}/{tags_key}"),
                            "invalid_argument",
                            format!("{tags_key} must be a list of 1 to 20 tags"),
                        )
                        .fix(format!(
                            "{{\"op\":\"{name}\",\"id\":\"FT-1\",\"tags\":[\"home\"]}}"
                        )),
                    ),
                }
                if let Some(handle) = new {
                    return if self.problems.len() > n0 {
                        None
                    } else {
                        Some(Op::OnNew {
                            handle,
                            act: NewAct::Tag {
                                tags,
                                remove: name == "untag",
                                untag,
                            },
                        })
                    };
                }
                Op::Tag {
                    id: id?,
                    expected,
                    tags,
                    remove: name == "untag",
                    untag,
                }
            }
            "ask" | "answer" if self.schema.questions().is_none() => {
                self.problems.push(Problem::new(
                    format!("{path}/op"),
                    "not_supported",
                    format!("op {name}: this model has no questions"),
                ));
                return None;
            }
            "ask" => {
                let q = self.schema.questions()?;
                let qk = self.schema.kind(&q.kind).cloned();
                let mut allowed: Vec<&str> = vec!["op", "as", "on", "fields"];
                if let Some(k) = &qk {
                    allowed.extend(k.fields.iter().map(|f| f.name.as_str()));
                }
                self.only_keys(o, &allowed, path);
                // the question's fields: `fields`, and any of them given flat
                let mut fields = self.fields_of(o.get("fields"), &format!("{path}/fields"));
                for (k, v) in o {
                    if !["op", "as", "on", "fields"].contains(&k.as_str())
                        && allowed.contains(&k.as_str())
                    {
                        if fields.contains_key(k) {
                            self.bad(
                                &format!("{path}/{k}"),
                                format!("{k} is given twice (also in fields)"),
                            );
                        }
                        fields.insert(k.clone(), v.clone());
                    }
                }
                if fields.contains_key("status") {
                    self.bad(
                        &format!("{path}/status"),
                        format!("ask sets the question's status itself ({})", q.asked),
                    );
                }
                let mut on = Vec::new();
                // FT-1011: one id is taken as a list of one
                let one;
                let on_arg = match o.get("on") {
                    Some(Value::String(id)) => {
                        one = Value::Array(vec![json!(id)]);
                        Some(&one)
                    }
                    other => other,
                };
                match on_arg {
                    None => {}
                    Some(Value::Array(a)) if a.len() <= MAX_ASK_ON => {
                        for (k, x) in a.iter().enumerate() {
                            let p = format!("{path}/on/{k}");
                            match x.as_str() {
                                Some(h) if h.starts_with('$') => self.bad(&p, "ask is about items that exist; a new item can be created waiting instead"),
                                Some(id) => match parse_id(self.schema, id) {
                                    Ok(n) if on.contains(&n) => self.bad(&p, format!("{id} is named twice")),
                                    Ok(n) => on.push(n),
                                    Err(m) => self.bad(&p, m),
                                },
                                None => self.bad(&p, "an item id string"),
                            }
                        }
                    }
                    Some(_) => self.bad(
                        &format!("{path}/on"),
                        format!("on must be an item id or a list of up to {MAX_ASK_ON}"),
                    ),
                }
                let handle = match o.get("as") {
                    None => None,
                    Some(Value::String(h)) if valid_handle(h) => Some(h.clone()),
                    Some(_) => {
                        self.bad(&format!("{path}/as"), "as must be a handle like \"$q\"");
                        None
                    }
                };
                Op::Ask { fields, on, handle }
            }
            "answer" => {
                self.only_keys(o, &["op", "id", "expected_version", "answer"], path);
                let id = self.id_of(o, "id", path);
                let expected = self.expected_of(o, path, true);
                let answer = match o.get("answer") {
                    Some(a) => Some(a.clone()),
                    None => {
                        self.bad(
                            &format!("{path}/answer"),
                            "answer is required (the owner's words, verbatim)",
                        );
                        None
                    }
                };
                match (id, expected, answer) {
                    (Some(id), Some(expected), Some(answer)) => Op::Answer {
                        id,
                        expected,
                        answer,
                    },
                    _ => return None,
                }
            }
            "comment" => {
                // the kernel takes comments out before this parser (FT-467,
                // FT-1665): only a caller of the parser itself lands here
                let id = o.get("id").and_then(Value::as_str).unwrap_or("FT-12");
                let id = if id.starts_with('$') { "FT-12" } else { id };
                self.problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "invalid_argument",
                        "comments alone are not a plan op for the item planner: it takes item ops only; send the same ops straight to apply",
                    )
                    .fix(format!(
                        "apply {{\"ops\":[{{\"op\":\"comment\",\"id\":\"{id}\",\"body\":\"...\"}}],\"idempotency_key\":\"k-<new key>\"}}, or the comment tool: {{\"id\":\"{id}\",\"body\":\"...\",\"idempotency_key\":\"k-<new key>\"}}"
                    )),
                );
                return None;
            }
            // a kind's name sent as the op (FT-987): name the create that
            // makes one
            other if self.schema.kind(other).is_some() => {
                self.problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "invalid_argument",
                        format!(
                            "{other:?} is a kind, not an op; an item of it is made with op create"
                        ),
                    )
                    .fix(format!(
                        "send {{\"op\":\"create\",\"kind\":\"{other}\",\"fields\":{{...}}}}"
                    )),
                );
                return None;
            }
            other => {
                self.problems.push(
                    Problem::new(
                        format!("{path}/op"),
                        "invalid_argument",
                        format!("unknown op {other:?}"),
                    )
                    .fix(format!(
                        "one of: {OP_NAMES}; also, outside the plan parser: {OP_NAMES_ELSEWHERE}"
                    )),
                );
                return None;
            }
        };
        if self.problems.len() > n0 {
            None
        } else {
            Some(op)
        }
    }
}

/// Replace `{i}`, `{value}`, `{prev}` in every string of `v`.
/// The names a for_each template may use in braces; a list holding objects
/// also takes `{value.key}`.
const PLACEHOLDERS: [&str; 3] = ["i", "value", "prev"];

/// Where a template uses `{prev}` (FT-903): it is the previous copy's
/// handle, so it needs `as`.
fn prev_uses(v: &Value, path: &str, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            if template_tokens(s, false).contains(&Tok::Name("prev")) {
                out.push(path.to_owned());
            }
        }
        Value::Array(a) => {
            for (k, x) in a.iter().enumerate() {
                prev_uses(x, &format!("{path}/{k}"), out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let k2 = k.replace('~', "~0").replace('/', "~1");
                prev_uses(x, &format!("{path}/{k2}"), out);
            }
        }
        _ => {}
    }
}

/// Every `{name}` in the template's strings that is not a placeholder, with
/// the pointer of the string it sits in. A name is a letter or `_` and then
/// letters, digits or `_`, so JSON or other braces in a text stay allowed.
fn unknown_placeholders(v: &Value, path: &str, dotted: bool, out: &mut Vec<(String, String)>) {
    match v {
        Value::String(s) => {
            for t in template_tokens(s, dotted) {
                if let Tok::Name(name) = t
                    && !PLACEHOLDERS.contains(&name)
                    && member(name).is_none()
                {
                    out.push((path.to_owned(), name.to_owned()));
                }
            }
        }
        Value::Array(a) => {
            for (k, x) in a.iter().enumerate() {
                unknown_placeholders(x, &format!("{path}/{k}"), dotted, out);
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let k2 = k.replace('~', "~0").replace('/', "~1");
                unknown_placeholders(x, &format!("{path}/{k2}"), dotted, out);
            }
        }
        _ => {}
    }
}

/// One piece of a template string.
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    /// plain text, kept as it is
    Text(&'a str),
    /// `{{word}}`: the literal text `{word}` (FT-781)
    Escaped(&'a str),
    /// `{word}`: a placeholder
    Name(&'a str),
}

fn is_ident(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The `key` of a `value.key` name.
fn member(name: &str) -> Option<&str> {
    name.strip_prefix("value.").filter(|k| is_ident(k))
}

/// A template string as text, escaped words and placeholders, left to
/// right. Only a word in braces (with `dotted`, also `value.key`) is a
/// placeholder; other braces are text.
fn template_tokens(s: &str, dotted: bool) -> Vec<Tok<'_>> {
    let is_name = |n: &str| is_ident(n) || (dotted && member(n).is_some());
    let mut out = Vec::new();
    let mut i = 0;
    let mut lit = 0;
    while let Some(off) = s[i..].find('{') {
        let a = i + off;
        if s[a..].starts_with("{{")
            && let Some(end) = s[a + 2..].find("}}")
            && is_name(&s[a + 2..a + 2 + end])
        {
            out.push(Tok::Text(&s[lit..a]));
            out.push(Tok::Escaped(&s[a + 2..a + 2 + end]));
            i = a + 2 + end + 2;
            lit = i;
            continue;
        }
        if let Some(end) = s[a + 1..].find('}')
            && is_name(&s[a + 1..a + 1 + end])
        {
            out.push(Tok::Text(&s[lit..a]));
            out.push(Tok::Name(&s[a + 1..a + 1 + end]));
            i = a + 1 + end + 1;
            lit = i;
            continue;
        }
        i = a + 1;
    }
    out.push(Tok::Text(&s[lit..]));
    out
}

/// A likely misspelling of `want`: the same letters in another order, one
/// letter more, less or different, or a common synonym.
fn near(got: &str, want: &str) -> bool {
    let g = got.to_ascii_lowercase();
    if g == want {
        return true;
    }
    if matches!(
        (g.as_str(), want),
        ("index" | "n" | "num" | "idx" | "count", "i")
            | ("val" | "v" | "item" | "name", "value")
            | ("previous" | "last", "prev")
    ) {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (g.chars().collect(), want.chars().collect());
    let mut sa = a.clone();
    let mut sb = b.clone();
    sa.sort_unstable();
    sb.sort_unstable();
    if sa == sb {
        return true;
    }
    // edit distance of at most one
    let (s, l) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if l.len() - s.len() > 1 {
        return false;
    }
    let (mut x, mut y, mut edits) = (0, 0, 0);
    while x < s.len() && y < l.len() {
        if s[x] == l[y] {
            x += 1;
            y += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        if s.len() == l.len() {
            x += 1;
        }
        y += 1;
    }
    edits + (l.len() - y) + (s.len() - x) <= 1 && want.len() > 1
}

/// Only a list holding an object takes `{value.key}`: without one the same
/// text stays as written.
fn has_objects(values: &[Value]) -> bool {
    values.iter().any(Value::is_object)
}

/// A string or a number as the text it fills in.
fn scalar(v: &Value) -> Option<std::borrow::Cow<'_, str>> {
    match v {
        Value::String(s) => Some(s.as_str().into()),
        Value::Number(n) => Some(n.to_string().into()),
        _ => None,
    }
}

/// Why `value` cannot fill `template`, if it cannot.
fn value_problem(template: &Value, value: &Value, dotted: bool) -> Option<String> {
    let object = match value {
        Value::String(s) if s.chars().count() > MAX_VALUE_CHARS => {
            return Some(format!(
                "a value is longer than {MAX_VALUE_CHARS} characters"
            ));
        }
        Value::String(_) | Value::Number(_) => false,
        Value::Object(m)
            if !m.is_empty() && m.iter().all(|(k, x)| is_ident(k) && scalar(x).is_some()) =>
        {
            true
        }
        _ => {
            return Some(
                "each value must be a string, a number, or an object of strings and numbers".into(),
            );
        }
    };
    if object && value.to_string().len() > MAX_OBJECT_VALUE_BYTES {
        return Some(format!(
            "an object value is larger than {MAX_OBJECT_VALUE_BYTES} bytes"
        ));
    }
    if !dotted {
        return None;
    }
    let mut filled = 0;
    let misfit = fill_problem(template, value, &mut filled);
    if misfit.is_none() && object && filled > MAX_OBJECT_VALUE_BYTES {
        return Some(format!(
            "the template fills in more than {MAX_OBJECT_VALUE_BYTES} bytes from this value; use each key once"
        ));
    }
    misfit
}

/// The first placeholder of `template` that `value` has nothing for; adds
/// up in `filled` the bytes the others take from it.
fn fill_problem(template: &Value, value: &Value, filled: &mut usize) -> Option<String> {
    match template {
        Value::String(s) => template_tokens(s, true).into_iter().find_map(|t| {
            let Tok::Name(name) = t else { return None };
            let found = match member(name) {
                Some(k) => value.get(k),
                None if name == "value" => Some(value),
                None => return None,
            };
            match found.and_then(scalar) {
                Some(x) => {
                    *filled += x.len();
                    None
                }
                None if name == "value" => {
                    Some("{value} cannot take an object; write {value.key}".into())
                }
                None => Some(format!(
                    "the template uses {{{name}}}; this value has no such key"
                )),
            }
        }),
        Value::Array(a) => a.iter().find_map(|x| fill_problem(x, value, filled)),
        Value::Object(m) => m.values().find_map(|x| fill_problem(x, value, filled)),
        _ => None,
    }
}

fn subst(v: &Value, i: usize, value: &Value, dotted: bool, prev: &str) -> Value {
    match v {
        // one pass: a value holding "{prev}" stays as it is, and
        // `{{word}}` is the literal `{word}` (FT-781)
        Value::String(s) => Value::String(
            template_tokens(s, dotted)
                .into_iter()
                .map(|t| match t {
                    Tok::Text(x) => x.into(),
                    Tok::Escaped(w) => format!("{{{w}}}").into(),
                    Tok::Name("i") => i.to_string().into(),
                    Tok::Name("value") => scalar(value).unwrap_or_default(),
                    Tok::Name("prev") => prev.into(),
                    Tok::Name(w) => match member(w) {
                        Some(k) => value.get(k).and_then(scalar).unwrap_or_default(),
                        None => format!("{{{w}}}").into(),
                    },
                })
                .collect::<Vec<std::borrow::Cow<'_, str>>>()
                .concat(),
        ),
        Value::Array(a) => {
            Value::Array(a.iter().map(|x| subst(x, i, value, dotted, prev)).collect())
        }
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), subst(x, i, value, dotted, prev)))
                .collect(),
        ),
        o => o.clone(),
    }
}

/// The object values of a for_each that carry a key `template` never uses,
/// each with the first such key: a misspelt key would otherwise drop its
/// text without a word (FT-1659). `template` is the whole one as sent, its
/// `note` included.
pub fn unused_value_keys(template: &Value, values: &[Value]) -> Vec<(usize, String)> {
    fn used<'a>(v: &'a Value, out: &mut BTreeSet<&'a str>) {
        match v {
            Value::String(s) => {
                for t in template_tokens(s, true) {
                    if let Tok::Name(name) = t {
                        out.extend(member(name));
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| used(x, out)),
            Value::Object(m) => m.values().for_each(|x| used(x, out)),
            _ => {}
        }
    }
    let mut names = BTreeSet::new();
    used(template, &mut names);
    values
        .iter()
        .take(MAX_OPS)
        .enumerate()
        .filter_map(|(k, v)| {
            let key = v
                .as_object()?
                .keys()
                .find(|x| is_ident(x) && !names.contains(x.as_str()))?;
            Some((k, key.clone()))
        })
        .collect()
}

/// A for_each template piece filled in for `values[k]`, the way the planner
/// does it (FT-1245: the note of a close template is turned into a comment
/// per value before the planner sees the template). `Err` says why that
/// value cannot fill it.
pub fn subst_template(v: &Value, values: &[Value], k: usize) -> Result<Value, String> {
    let dotted = has_objects(values);
    let value = values.get(k).ok_or("no such value")?;
    match value_problem(v, value, dotted) {
        Some(m) => Err(m),
        None => Ok(subst(v, k + 1, value, dotted, "")),
    }
}

/// The copies the `for_each` op `e` at `path` stands for, as the planner
/// makes them, each with the index of its value (FT-1731: the kernel takes a
/// `for_each` of comments out before the planner sees it). `so_far` is how
/// many ops the batch holds already.
pub fn expand_for_each(
    schema: &dyn Schema,
    e: &Value,
    path: &str,
    so_far: usize,
) -> Result<Vec<(usize, Value)>, Vec<Problem>> {
    let mut p = Parser {
        schema,
        scope: None,
        problems: Vec::new(),
        touched: BTreeSet::new(),
        captures: BTreeSet::new(),
        bulk_done: BTreeMap::new(),
    };
    let copies = p.for_each_instances(e, path, so_far).unwrap_or_default();
    if p.problems.is_empty() {
        Ok(copies)
    } else {
        Err(p.problems)
    }
}

/// Expand templates and parse. Returns every problem found. `where` needs
/// the live state; use [`parse_ops_in`] for that.
pub fn parse_ops(schema: &dyn Schema, ops: &Value) -> Result<Vec<SrcOp>, Vec<Problem>> {
    parse_ops_scoped(schema, None, ops)
}

/// Like [`parse_ops`], and `where` selects from `view` as of `now`.
pub fn parse_ops_in(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    ops: &Value,
) -> Result<Vec<SrcOp>, Vec<Problem>> {
    parse_ops_scoped(schema, Some((view, now)), ops)
}

fn parse_ops_scoped(
    schema: &dyn Schema,
    scope: Option<(&View, i64)>,
    ops: &Value,
) -> Result<Vec<SrcOp>, Vec<Problem>> {
    let (out, problems) = parse_ops_partial(schema, scope, ops);
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// Parse as much as is shape-valid: the ops that parsed cleanly, and every
/// shape problem of the rest. A problem at `/ops` itself (not a list, empty,
/// too many ops) is a batch-level one: nothing else is worth checking.
pub fn parse_ops_partial(
    schema: &dyn Schema,
    scope: Option<(&View, i64)>,
    ops: &Value,
) -> (Vec<SrcOp>, Vec<Problem>) {
    let mut p = Parser {
        schema,
        scope,
        problems: Vec::new(),
        touched: BTreeSet::new(),
        captures: BTreeSet::new(),
        bulk_done: BTreeMap::new(),
    };
    let Some(arr) = ops.as_array() else {
        return (
            Vec::new(),
            vec![Problem::new(
                "/ops",
                "invalid_argument",
                "ops must be a list of operations",
            )],
        );
    };
    if arr.is_empty() {
        return (
            Vec::new(),
            vec![
                Problem::new(
                    "/ops",
                    "invalid_argument",
                    "ops is empty; a plan needs at least one operation",
                )
                .fix(
                    "{\"ops\":[{\"op\":\"create\",\"kind\":\"task\",\"fields\":{\"title\":\"...\"}}]}",
                ),
            ],
        );
    }
    let mut out: Vec<SrcOp> = Vec::new();
    for (i, e) in arr.iter().enumerate() {
        let path = format!("/ops/{i}");
        if e.get("op").and_then(Value::as_str) == Some("for_each") {
            let Some(instances) = p.for_each_instances(e, &path, out.len()) else {
                break;
            };
            for (k, inst) in instances {
                let sp = format!("{path}/values/{k}");
                // parse errors point at the template (what the caller wrote),
                // once, however many values hit them; the op keeps its
                // values/k source for plan-time rows
                let n0 = p.problems.len();
                let tp = format!("{path}/template");
                let was_capture = p.captures.contains(&tp);
                let parsed = p.parse_op(&inst, &tp);
                if !was_capture && p.captures.remove(&tp) {
                    // the capture marker follows the op's per-value source
                    p.captures.insert(sp.clone());
                }
                let fresh: Vec<Problem> = p.problems.drain(n0..).collect();
                for pr in fresh {
                    if !p
                        .problems
                        .iter()
                        .any(|q| q.path == pr.path && q.message == pr.message)
                    {
                        p.problems.push(pr);
                    }
                }
                if let Some(op) = parsed {
                    out.push(SrcOp {
                        src: sp,
                        op,
                        bound: None,
                    });
                }
            }
        } else if let Some(o) = e.as_object().filter(|o| {
            o.get("op")
                .and_then(Value::as_str)
                .is_some_and(|n| BULK_OPS.contains(&n))
                && (o.contains_key("targets") || o.contains_key("where"))
        }) {
            let name = o["op"].as_str().unwrap_or("").to_owned();
            let (insts, bound) = p.expand_bulk(o, &name, &path).unwrap_or_default();
            for (src, inst) in insts {
                if let Some(op) = p.parse_op(&inst, &src) {
                    out.push(SrcOp {
                        src,
                        op,
                        bound: bound.clone(),
                    });
                }
                if out.len() > MAX_OPS {
                    break;
                }
            }
        } else if let Some(op) = p.parse_op(e, &path) {
            out.push(SrcOp {
                src: path,
                op,
                bound: None,
            });
        }
        if out.len() > MAX_OPS {
            p.bad(
                "/ops",
                format!("too many operations after expanding templates and where: a plan takes at most {MAX_OPS} ops, of which at most {MAX_CREATES} creates and {MAX_LINKS} links; split the batch"),
            );
            break;
        }
    }
    // `capture` ops and readings (merge-safe creates) are cheap and cannot
    // conflict: they count only against the op limit. A plain `create` always
    // counts (FT-404), even one shaped like a capture.
    let creates = out
        .iter()
        .filter(|o| {
            matches!(o.op, Op::Create { .. } | Op::Ask { .. })
                && !is_merge_safe_create(schema, &o.op)
                && !(p.captures.contains(&o.src) && is_capture_shape(schema, &o.op))
        })
        .count();
    let links: usize = out
        .iter()
        .map(|o| match &o.op {
            Op::Create { links, .. } => links.len(),
            Op::Ask { on, .. } => on.len(),
            Op::Link { .. } => 1,
            _ => 0,
        })
        .sum();
    if creates > MAX_CREATES || links > MAX_LINKS {
        let mut what = Vec::new();
        if creates > MAX_CREATES {
            what.push(format!("too many creates: {creates} (limit {MAX_CREATES})"));
        }
        if links > MAX_LINKS {
            what.push(format!("too many links: {links} (limit {MAX_LINKS})"));
        }
        p.problems.push(
            Problem::new("/ops", "invalid_argument", what.join("; "))
                .fix(format!(
                    "split the batch: at most {MAX_CREATES} creates and {MAX_LINKS} links per plan"
                ))
                .extra(json!({
                    "limit": {"creates": MAX_CREATES, "links": MAX_LINKS},
                    "got": {"creates": creates, "links": links},
                })),
        );
    }
    (out, p.problems)
}

/// Plan what parsed, and fold the shape problems of the rest in, so one call
/// reports shape and semantic problems together. Semantic checks need a
/// shape-valid op, so they run on every op that parsed. A batch-level problem
/// (path `/ops`) stops there: the ops list itself is unusable.
#[allow(clippy::too_many_arguments)]
pub fn plan_partial(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    owner: bool,
    presented: Option<&Presented>,
    ops: &Value,
    parsed: (Vec<SrcOp>, Vec<Problem>),
) -> Result<Planned, Refused> {
    let (good, shape) = parsed;
    if shape.is_empty() {
        return plan_parsed_as(schema, view, now, actor, owner, presented, good);
    }
    let mut problems = shape;
    if good.is_empty() || problems.iter().any(|p| p.path == "/ops") {
        return Err(Refused {
            problems,
            ..Default::default()
        });
    }
    // A handle declared by an op that failed its shape check is unknown to
    // the simulation; do not report its users as "not defined".
    let mut declared = BTreeSet::new();
    collect_handles(ops, &mut declared);
    for so in &good {
        if let Some(h) = op_handle(&so.op) {
            declared.remove(h);
        }
    }
    let (sem, conflicts) = match plan_parsed_as(schema, view, now, actor, owner, presented, good) {
        Ok(_) => (Vec::new(), Vec::new()),
        Err(r) => (r.problems, r.conflicts),
    };
    problems.extend(sem.into_iter().filter(|p| {
        !declared
            .iter()
            .any(|h| p.message.starts_with(&format!("handle {h} is not defined")))
    }));
    // shape and semantic problems read best in op order (stable)
    let idx = |p: &Problem| {
        p.path
            .strip_prefix("/ops/")
            .and_then(|r| r.split('/').next())
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(usize::MAX)
    };
    problems.sort_by_key(idx);
    Err(Refused {
        problems,
        conflicts,
        lead: None,
    })
}

fn collect_handles(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(h) = m.get("as").and_then(Value::as_str) {
                out.insert(h.to_owned());
            }
            m.values().for_each(|x| collect_handles(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| collect_handles(x, out)),
        _ => {}
    }
}

fn op_handle(op: &Op) -> Option<&str> {
    match op {
        Op::Create { handle, .. } | Op::Ask { handle, .. } => handle.as_deref(),
        _ => None,
    }
}

// ------------------------------------------------------------- simulation

/// What a batch last wrote into an item's history, as far as the FT-1063
/// pairing cares ([`crate::model::rides_with`], over effects).
#[derive(Clone, Copy)]
enum Half {
    Patch,
    Close,
    Reopen,
    Other,
}

struct Sim<'a> {
    schema: &'a dyn Schema,
    view: &'a View,
    now: i64,
    presented: Option<&'a Presented>,
    presented_ok: Option<bool>,
    cur: BTreeMap<u64, ItemState>,
    new: Vec<NewItem>,
    handles: BTreeMap<String, usize>,
    /// handles whose create was refused: a later op naming one adds no
    /// "not defined" problem of its own (FT-1013)
    failed_handles: BTreeSet<String>,
    /// open_children warnings (op path, parent): judged again at the end,
    /// so a child voided or closed later in the plan is not named (FT-903)
    kid_warnings: Vec<(String, u64)>,
    reads: BTreeMap<u64, u32>,
    /// the version of each existing item after the earlier ops of this plan
    /// (read version plus one per write); a later op may omit its version
    inplan: BTreeMap<u64, u32>,
    /// the version each such item was read at (the first op's guard); a
    /// later op that repeats it keeps working, as before
    inplan_read: BTreeMap<u64, u32>,
    effects: Vec<Effect>,
    /// for each effect, the index of the op that produced it
    effect_op: Vec<usize>,
    preview: Vec<Value>,
    warnings: Vec<Warning>,
    counts: BTreeMap<&'static str, usize>,
    /// Skip the legacy claim gate: the shared engine checks holds itself.
    ungated: bool,
    r: Refused,
    /// the op being run came from a `where`: no merge-safe tolerance, because
    /// the set it was picked from is only as fresh as its versions
    strict: bool,
    table: LinkTable,
    ns: Namespaces,
    /// the link changes of this batch, in order (item ends only), for the
    /// cycle and cardinality checks at the end
    lchanges: Vec<Change<Tgt>>,
    /// the items (overlay) and new items' links as they stood before this run
    base_items: BTreeMap<u64, ItemState>,
    base_new: Vec<Vec<(String, Tgt)>>,
    /// link records removed so far in this batch
    unlinked: BTreeSet<u64>,
    /// links removed by id, type and target so far (FT-971): the same one
    /// twice is one unlink with a warning, not a refusal
    unlinked_pairs: BTreeSet<(u64, String, u64)>,
    /// for each link effect (by index), the existing item whose history gets
    /// the record; a new item's is not kept (it has no version to hint)
    link_src: BTreeMap<usize, u64>,
    /// per kind, the open items' subjects as word sets, built at the first
    /// create of that kind: the view does not change during a plan
    open_words: BTreeMap<String, Vec<(u64, DupText)>>,
    /// stale ops planned again on the head
    replanned: Vec<Replanned>,
    /// the caller is the owner (TRON's verified principal, never the ops)
    owner: bool,
    /// new items (`Tgt::New` indexes) this batch has closed
    new_closed: BTreeSet<usize>,
    /// items this batch closed, with the status each had just before
    closed_from: BTreeMap<u64, Option<String>>,
}

/// An item created earlier in the batch (not in the view yet).
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub kind: String,
    pub fields: FieldMap,
    pub parent: Option<Tgt>,
    pub links: Vec<(String, Tgt)>,
    pub handle: Option<String>,
}

/// What earlier steps of a batch already did, for checking one step on its
/// own (the shared engine's staged view). Items created earlier come first
/// (`Tgt::New(i)` indexes `new`); `items` holds existing items as earlier
/// steps left them.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    pub new: Vec<NewItem>,
    pub items: BTreeMap<u64, ItemState>,
}

/// What a single-step check leaves behind, for the next step's overlay.
#[derive(Clone, Debug)]
pub struct Stepped {
    pub planned: Planned,
    pub new: Vec<NewItem>,
    pub cur: BTreeMap<u64, ItemState>,
}

/// What an `ask` did to a ticket, read back from its patch in the ledger.
struct AskWait {
    /// the waiting status the ask set (`None`: the status was left as it was)
    set_status: Option<String>,
    /// the status before the ask, when the ask changed it
    status: Option<String>,
    /// `waiting_on` before the ask, when it had one
    waiting_on: Option<Value>,
}

/// The outcome of planning a kind change.
struct KindPlan {
    spec: KindSpec,
    /// the whole field map the item has under the new kind
    fields: FieldMap,
    moved: FieldMap,
    restored: Vec<String>,
    status: Option<(String, String)>,
}

/// Do two sets of JSON Pointers touch the same place? One touches the
/// other's place when they are equal or one contains the other.
fn overlaps(a: &[String], b: &[String]) -> bool {
    let inside = |outer: &str, inner: &str| {
        outer == inner
            || inner
                .strip_prefix(outer)
                .is_some_and(|r| r.starts_with('/'))
    };
    a.iter()
        .any(|x| b.iter().any(|y| inside(x, y) || inside(y, x)))
}

impl<'a> Sim<'a> {
    fn err(&mut self, path: impl Into<String>, code: &'static str, msg: impl Into<String>) {
        self.r.problems.push(Problem::new(path, code, msg));
    }
    fn errp(&mut self, p: Problem) {
        self.r.problems.push(p);
    }

    fn id_s(&self, id: u64) -> String {
        fmt_id(self.schema, self.view, id)
    }

    fn state(&mut self, id: u64) -> Option<&ItemState> {
        if !self.cur.contains_key(&id) {
            let s = self.view.items.get(&id)?.clone();
            self.cur.insert(id, s);
        }
        self.cur.get(&id)
    }

    /// Existing, not voided. Records the read.
    fn exists(&mut self, id: u64, path: &str) -> bool {
        self.exists_r(id, path, true)
    }

    /// Existing, not voided; records the read only when `record` is set. An
    /// op that takes no version (a tag, a link) depends on the item being
    /// there, not on what version it is at.
    fn exists_r(&mut self, id: u64, path: &str, record: bool) -> bool {
        if self.cur.get(&id).is_some_and(|c| c.voided) {
            self.err(
                path,
                "not_found",
                format!("{} was voided earlier in this plan", self.id_s(id)),
            );
            return false;
        }
        let Some(it) = self.view.items.get(&id) else {
            self.errp(
                Problem::new(
                    path,
                    "not_found",
                    format!("{} does not exist", self.id_s(id)),
                )
                .fix("find {\"text\":\"...\"} to look it up"),
            );
            return false;
        };
        // one an earlier op of this plan brought back is there again, so
        // that the undo of a void can put its links back
        if it.voided && !self.cur.get(&id).is_some_and(|c| !c.voided) {
            // voided, not undone: its history still reads (FT-1003)
            self.errp(
                Problem::new(
                    path,
                    "not_found",
                    format!(
                        "{} is voided: hidden, and no op changes it; its history still reads",
                        self.id_s(id)
                    ),
                )
                .fix("undo the void within 15 minutes of it, or ask Flynn to bring it back"),
            );
            return false;
        }
        if record {
            self.reads.insert(id, it.version);
        }
        true
    }

    fn resolve(&mut self, r: &Ref, path: &str, before: usize) -> Option<Tgt> {
        self.resolve_r(r, path, before, true)
    }

    fn resolve_r(&mut self, r: &Ref, path: &str, before: usize, record: bool) -> Option<Tgt> {
        match r {
            Ref::Id(id) => {
                if self.exists_r(*id, path, record) {
                    Some(Tgt::Item(*id))
                } else {
                    None
                }
            }
            Ref::Handle(h) => match self.handles.get(h) {
                Some(i) => Some(Tgt::New(*i)),
                // its create was refused, and says why: no echo here
                None if self.failed_handles.contains(h) && !self.r.problems.is_empty() => None,
                None => {
                    let msg = if before == usize::MAX {
                        format!("handle {h} is not defined in this batch")
                    } else {
                        format!(
                            "handle {h} is not defined before this operation; define it with \"as\" in an earlier create{}",
                            self.handles_so_far()
                        )
                    };
                    self.err(path, "invalid_argument", msg);
                    None
                }
            },
        }
    }

    /// The handles defined so far, for a "not defined" message (FT-616):
    /// a for_each `$t{i}` makes `$t1`, `$t2`, ... as `{i}` counts from 1.
    fn handles_so_far(&self) -> String {
        if self.handles.is_empty() {
            return String::new();
        }
        let mut names: Vec<&str> = self.handles.keys().map(String::as_str).collect();
        let more = names.len().saturating_sub(10);
        names.truncate(10);
        format!(
            "; defined so far: {}{} (a for_each {{i}} counts from 1)",
            names.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        )
    }

    fn kind_of(&self, t: Tgt) -> String {
        match t {
            Tgt::Item(id) => self
                .cur
                .get(&id)
                .or_else(|| self.view.items.get(&id))
                .map(|i| i.kind.clone())
                .unwrap_or_default(),
            Tgt::New(i) => self.new[i].kind.clone(),
        }
    }

    /// The parent as this plan leaves it so far. `cur` cannot hold a new
    /// item as a parent, so a move made earlier in the plan answers first
    /// (FT-1583).
    fn parent_of(&self, t: Tgt) -> Option<Tgt> {
        if let Tgt::Item(id) = t
            && let Some(to) = self.effects.iter().rev().find_map(|e| match e {
                Effect::Move { id: x, to } if *x == id => Some(*to),
                _ => None,
            })
        {
            return to;
        }
        match t {
            Tgt::Item(id) => self
                .cur
                .get(&id)
                .or_else(|| self.view.items.get(&id))
                .and_then(|i| i.parent)
                .map(Tgt::Item),
            Tgt::New(i) => self.new[i].parent,
        }
    }

    /// The open_children warnings again, after every op: a child voided or
    /// closed later in the plan is left out, and a warning with none left
    /// goes (FT-903).
    fn recheck_kid_warnings(&mut self) {
        for (path, parent) in std::mem::take(&mut self.kid_warnings) {
            let open: Vec<String> = self
                .view
                .children
                .get(&parent)
                .map(|s| {
                    s.iter()
                        .filter(|c| {
                            self.view.is_open(**c)
                                && !self.closed(**c)
                                && !self.cur.get(c).is_some_and(|x| x.voided)
                                // moved elsewhere by this plan (FT-2006)
                                && self.parent_of(Tgt::Item(**c)) == Some(Tgt::Item(parent))
                        })
                        .map(|c| self.id_s(*c))
                        .collect()
                })
                .unwrap_or_default();
            // the preview row says the same
            for row in self.preview.iter_mut() {
                if row["at"] == path.as_str() && row.get("open_children").is_some() {
                    row["open_children"] = json!(open);
                }
            }
            let Some(n) = self
                .warnings
                .iter()
                .position(|w| w.code == "open_children" && w.path == path)
            else {
                continue;
            };
            if open.is_empty() {
                self.warnings.remove(n);
                continue;
            }
            let tail = if self.warnings[n].message.ends_with("hidden parent") {
                "they stay, hidden parent"
            } else {
                "they stay open"
            };
            let shown: Vec<String> = open.iter().take(5).cloned().collect();
            self.warnings[n].message = format!(
                "{} has {} open children ({}); {tail}",
                self.id_s(parent),
                open.len(),
                shown.join(", ")
            );
        }
    }

    fn closed(&self, id: u64) -> bool {
        self.cur
            .get(&id)
            .or_else(|| self.view.items.get(&id))
            .is_some_and(|i| i.closed.is_some())
    }

    fn name_t(&self, t: Tgt) -> String {
        match t {
            Tgt::Item(id) => self.id_s(id),
            Tgt::New(i) => self.new[i]
                .handle
                .clone()
                .unwrap_or_else(|| format!("(new item #{})", i + 1)),
        }
    }

    fn claim_ok(&mut self) -> bool {
        if self.ungated {
            return true;
        }
        match (self.presented, self.presented_ok) {
            (_, Some(b)) => b,
            (None, None) => true,
            (Some(p), None) => {
                let ok = match self.view.claims.get(&p.claim) {
                    None => {
                        self.err(
                            "/claim",
                            "claim_not_found",
                            format!("claim cl-{} does not exist", p.claim),
                        );
                        false
                    }
                    Some(c) if c.token_hash != crate::canon::sha256_hex(p.token.as_bytes()) => {
                        self.errp(
                            Problem::new(
                                "/claim/token",
                                "not_permitted",
                                "the claim token does not match",
                            )
                            .fix("pass the token exactly as claim returned it; lost it? the same claim call (same ids, ttl_s and idempotency_key) returns it again while the lease is live"),
                        );
                        false
                    }
                    Some(_) => true,
                };
                self.presented_ok = Some(ok);
                ok
            }
        }
    }

    /// Lease and generation fence for a write to existing item `id`.
    fn gate(&mut self, id: u64, path: &str) -> bool {
        if self.ungated {
            return true;
        }
        if !self.claim_ok() {
            return false;
        }
        let v = self.view;
        if let Some(c) = v.live_claim(id, self.now) {
            let mine = self.presented.is_some_and(|p| p.claim == c.no);
            if mine {
                return true;
            }
            // a claim of ours that was superseded is the more useful answer
            if let Some(pc) = self.presented
                && let Some(oc) = v.claims.get(&pc.claim)
                && let Some(g) = oc.items.get(&id)
                && v.item_gen.get(&id) != Some(g)
            {
                // the caller took it again itself: present the new claim
                if c.holder.agent == oc.holder.agent && c.holder.session == oc.holder.session {
                    self.errp(Problem::new(
                        path,
                        "stale_generation",
                        format!("claim cl-{} no longer holds {}: your newer claim cl-{} does; present that one", oc.no, self.id_s(id), c.no),
                    )
                    .fix(format!("plan again with claim cl-{} and its token", c.no)));
                    return false;
                }
                // FT-1074: the same holder block as locked, so the caller
                // can tell another chat from its own retry
                self.errp(Problem::new(
                    path,
                    "stale_generation",
                    format!("claim cl-{} no longer holds {}: your lease lapsed and it was claimed again since (generation {} now, yours {}), now held by {} (session {}, cl-{}) until t={} ms", oc.no, self.id_s(id), v.item_gen.get(&id).copied().unwrap_or(0), g, c.holder.agent, c.holder.session, c.no, c.expires_ms),
                )
                .fix("do not write over it: read the item (view work) for what the holder changed, comment to the holder, or wait for that lease to end and claim it again")
                .extra(serde_json::json!({"holder": c.holder.agent, "session": c.holder.session, "claim": format!("cl-{}", c.no), "expires_ms": c.expires_ms})));
                return false;
            }
            let mut p = Problem::new(
                path,
                "locked",
                format!(
                    "{} is claimed by {} (session {}) until t={} ms (cl-{})",
                    self.id_s(id), c.holder.agent, c.holder.session, c.expires_ms, c.no
                ),
            )
            .fix("wait for the lease to expire, ask the holder to release, or comment instead (comments are never locked)")
            .extra(serde_json::json!({"holder": c.holder.agent, "session": c.holder.session, "claim": format!("cl-{}", c.no), "expires_ms": c.expires_ms}));
            p.code = "locked";
            self.errp(p);
            return false;
        }
        if let Some(p) = self.presented
            && let Some(c) = v.claims.get(&p.claim)
            && let Some(g) = c.items.get(&id)
        {
            if v.item_gen.get(&id) != Some(g) {
                self.errp(
                            Problem::new(
                                path,
                                "stale_generation",
                                format!("claim cl-{} no longer holds {}: it was claimed again since (generation {} now, yours {})", c.no, self.id_s(id), v.item_gen.get(&id).copied().unwrap_or(0), g),
                            )
                            .fix("read the item again and claim it anew before writing"),
                        );
                return false;
            }
            if !c.live(self.now) {
                self.errp(
                    Problem::new(
                        path,
                        "claim_expired",
                        format!(
                            "claim cl-{} was {}; nobody else holds {} now",
                            c.no,
                            if c.released { "released" } else { "expired" },
                            self.id_s(id)
                        ),
                    )
                    .fix("renew the claim (claim with renew) or claim again, then retry"),
                );
                return false;
            }
        }
        true
    }

    /// Per-field conflicts (tickets spec §2, F-021 #3). A stale
    /// `expected` is planned again on the current version when nothing
    /// changed since touches what the op wants (`changed ∩ wanted = ∅`);
    /// only a real overlap is a `conflict`, with the overlapping fields,
    /// their current values and who wrote them. A kind change since counts
    /// as every field; fields compare whole (no merge inside a text). An op
    /// picked by a `where` is never planned again: its set is only as fresh
    /// as its versions.
    fn conflict(
        &mut self,
        id: u64,
        expected: Option<u32>,
        path: &str,
        wanted: Vec<String>,
    ) -> bool {
        // None = inherit the version an earlier op of this plan read (FT-395)
        let mut expected = expected;
        let Some(it) = self.view.items.get(&id) else {
            return true;
        };
        // set when this op inherits the version an earlier op of the plan read
        let mut inherited = false;
        if let Some(&pv) = self.inplan.get(&id)
            && !self.strict
        {
            // an earlier op of this plan wrote it: its version guards the item
            let read = self.inplan_read.get(&id).copied().unwrap_or(it.version);
            if expected.is_none_or(|e| e == pv || e == read) {
                if read == it.version {
                    return true;
                }
                // The first op was planned again from a stale read (nobody
                // touched its fields). That says nothing about this op's
                // fields: they still have to miss what changed since the
                // read, or this op would overwrite another writer unseen.
                expected = Some(read);
                inherited = true;
            } else {
                self.r.problems.push(
                    Problem::new(
                        format!("{path}/expected_version"),
                        "conflict",
                        format!(
                            "{} is written earlier in this plan; its version after those ops is v:{pv} but you sent v:{}",
                            self.id_s(id),
                            expected.unwrap_or_default()
                        ),
                    )
                    .fix(format!(
                        "omit expected_version on this op (the first op's version guards the item) or send v:{pv} (the version after the earlier ops)"
                    ))
                    .extra(json!({"have": pv, "expected": expected.unwrap_or_default()})),
                );
                self.r.lead = Some("conflict");
                return false;
            }
        }
        let Some(expected) = expected else {
            self.r.problems.push(
                Problem::new(
                    format!("{path}/expected_version"),
                    "version_required",
                    "expected_version is required: no earlier op of this plan wrote this item",
                )
                .fix("get the item by id; it returns v; send it back as expected_version"),
            );
            return false;
        };
        // an earlier op of this plan writes the item: one that guarded it
        // (its version is known) or one that took no version, like a tag
        // (read before the entry below makes this op the first guarded one)
        let earlier = self.inplan.get(&id).copied();
        let earlier_write = earlier.is_some()
            || self.effects.iter().any(|e| match e {
                Effect::Patch { id: x, .. }
                | Effect::Move { id: x, .. }
                | Effect::Close { id: x, .. }
                | Effect::Reopen { id: x }
                | Effect::KindChange { id: x, .. }
                | Effect::Tag { id: x, .. }
                | Effect::Void { id: x }
                | Effect::Unvoid { id: x } => *x == id,
                _ => false,
            });
        if let std::collections::btree_map::Entry::Vacant(e) = self.inplan.entry(id) {
            e.insert(it.version);
            self.inplan_read.insert(id, expected);
        }
        if it.version == expected {
            return true;
        }
        // A version the item has not reached, sent after an earlier op of
        // this same plan wrote it: nobody else wrote it, so the message must
        // not blame another writer, and there is no range of changes since
        // (FT-405).
        if earlier_write && expected > it.version {
            let (what, fix) = match earlier {
                Some(pv) => (
                    format!("omit expected_version (or send v:{pv})"),
                    format!(
                        "omit expected_version on this op or send v:{pv} (the version after the earlier ops)"
                    ),
                ),
                None => (
                    format!(
                        "send the version you read, v:{} (not the version after it)",
                        it.version
                    ),
                    format!(
                        "send expected_version v:{} on the first op that needs a version",
                        it.version
                    ),
                ),
            };
            self.r.problems.push(
                Problem::new(
                    format!("{path}/expected_version"),
                    "conflict",
                    format!(
                        "an earlier op in this plan writes {}; {what}",
                        self.id_s(id)
                    ),
                )
                .fix(fix),
            );
            self.r.lead = Some("conflict");
            return false;
        }
        // FT-622: a version the item never reached is the caller's mistake
        // (a typo, or a claim generation sent as the version), not another
        // writer: no conflict, no changed_by, no re-plan that hides it
        if expected > it.version {
            let gen_hint = if self.view.item_gen.get(&id) == Some(&expected) {
                format!(
                    "; v:{expected} is its claim generation, not its version (claim generations are under data.generations)"
                )
            } else {
                String::new()
            };
            self.r.problems.push(
                Problem::new(
                    format!("{path}/expected_version"),
                    "invalid_argument",
                    format!(
                        "{} is at v:{} but you sent v:{expected}, a version it has not reached{gen_hint}; nothing was written",
                        self.id_s(id),
                        it.version
                    ),
                )
                .fix(format!(
                    "read {} again (get) and send expected_version v:{}",
                    self.id_s(id),
                    it.version
                ))
                .extra(json!({"have": it.version, "expected": expected})),
            );
            return false;
        }
        let newer: Vec<_> = it
            .history
            .iter()
            .filter(|h| h.version > expected && is_change(h))
            .collect();
        let mut changed: Vec<String> = newer.iter().flat_map(|h| changes_of(&h.ev)).collect();
        if newer
            .iter()
            .any(|h| matches!(h.ev, crate::model::Event::KindChanged { .. }))
        {
            changed.extend(all_fields());
        }
        changed.sort();
        changed.dedup();
        // one we cannot see the changes since
        let readable = !newer.is_empty();
        if !self.strict && readable && !overlaps(&changed, &wanted) {
            self.reads.insert(id, it.version);
            if inherited {
                // the earlier op already reported this item as planned again
                return true;
            }
            self.replanned.push(Replanned {
                id,
                from: expected,
                to: it.version,
                others_changed: changed.iter().map(|c| field_name(c)).collect(),
            });
            return true;
        }
        let last = newer.last().map(|h| &h.meta).unwrap_or(&it.updated);
        let mut changed_by = json!({
            "agent": last.agent, "session": last.session, "t": last.t, "receipt": format!("rc-{}", last.rc)
        });
        // the item is ahead of the version sent (a version from the future
        // was refused above): the range of changes since
        changed_by["versions"] = json!(if expected + 1 == it.version {
            format!("v:{}", it.version)
        } else {
            format!("v:{}..v:{}", expected + 1, it.version)
        });
        let overlap = self.overlap_of(it, &newer, &changed, &wanted);
        let both: Vec<String> = overlap
            .iter()
            .filter_map(|o| o["field"].as_str().map(str::to_owned))
            .collect();
        let msg = if path.contains("/where/") {
            // no version was sent here: the where read the item (FT-901)
            format!(
                "{} is at v:{} but the where read it at v:{expected}; it changed since (by {}); plan the same ops again to select it afresh; nothing was written",
                self.id_s(id),
                it.version,
                last.agent
            )
        } else if both.is_empty() || self.strict {
            format!(
                "{} is at v:{} but you sent v:{expected}; it changed since you read it (by {}); nothing was written",
                self.id_s(id),
                it.version,
                last.agent
            )
        } else {
            format!(
                "{} is at v:{} but you sent v:{expected}; {} changed {} since, which this op also changes; nothing was written",
                self.id_s(id),
                it.version,
                last.agent,
                both.join(", ")
            )
        };
        self.r.problems.push(
            Problem::new(format!("{path}/expected_version"), "conflict", msg)
                .fix(format!(
                    "the current state is in conflicts[]; read {} again before writing",
                    self.id_s(id)
                ))
                .extra(json!({"have": it.version, "expected": expected})),
        );
        self.r.conflicts.push(Conflict {
            id,
            path: path.to_owned(),
            expected,
            current: it.version,
            changed_by,
            changed,
            wanted,
            overlap,
        });
        self.r.lead = Some("conflict");
        false
    }

    /// The fields both the changes since `newer` and the op touch, each with
    /// its current value (masked when sensitive) and its last writer.
    fn overlap_of(
        &self,
        it: &ItemState,
        newer: &[&crate::model::HistEntry],
        changed: &[String],
        wanted: &[String],
    ) -> Vec<Value> {
        let kind = self.schema.kind(&it.kind);
        let mut out = Vec::new();
        for c in changed {
            if !overlaps(std::slice::from_ref(c), wanted) {
                continue;
            }
            let name = field_name(c);
            let value = match c.strip_prefix("/fields/") {
                Some(f) => {
                    let hide = kind
                        .and_then(|k| k.field(f))
                        .is_some_and(|fs| crate::schema::is_sensitive(&fs.ty));
                    match it.fields.get(f) {
                        Some(_) if hide => json!(crate::schema::MASK),
                        Some(v) => v.clone(),
                        None => Value::Null,
                    }
                }
                None => match c.as_str() {
                    "/kind" => json!(it.kind),
                    "/parent" => it
                        .parent
                        .map_or(Value::Null, |p| json!(crate::ids::display(p))),
                    "/closed" => json!(it.closed.is_some()),
                    "/voided" => json!(it.voided),
                    _ => Value::Null,
                },
            };
            let by = newer
                .iter()
                .rev()
                .find(|h| {
                    let ch = changes_of(&h.ev);
                    ch.contains(c)
                        || matches!(h.ev, crate::model::Event::KindChanged { .. })
                })
                .map(|h| json!({"agent": h.meta.agent, "session": h.meta.session, "receipt": format!("rc-{}", h.meta.rc), "v": format!("v:{}", h.version)}))
                .unwrap_or(Value::Null);
            out.push(json!({"field": name, "value": value, "by": by}));
        }
        out
    }

    /// The refusal of a change to a closed item (FT-1064): why the rule
    /// stands, and the exact reopen call as a machine-readable `reopen`.
    fn closed_refusal(&mut self, id: u64, path: &str) -> Problem {
        let label = self.id_s(id);
        let v = self.state(id).map(|s| s.version).unwrap_or(0);
        let reopen = json!({"op": "reopen", "id": label, "expected_version": format!("v:{v}")});
        Problem::new(
            format!("{path}/id"),
            "illegal_state",
            format!(
                "{label} is closed and cannot be changed: a closed item keeps its close time and resolution, so only a reopen lifts the lock"
            ),
        )
        .fix(format!(
            "reopen it first (plan {{\"ops\":[{reopen}]}}), make the change, then close it again"
        ))
        .extra(json!({"reopen": reopen}))
    }

    /// Guard for an op that takes no version: exists, writable, nothing read.
    fn target_free(&mut self, id: u64, path: &str, allow_closed: bool) -> bool {
        if !self.exists_r(id, &format!("{path}/id"), false) {
            return false;
        }
        let _ = self.state(id);
        if !allow_closed && self.closed(id) {
            let p = self.closed_refusal(id, path);
            self.errp(p);
            return false;
        }
        self.gate(id, &format!("{path}/id"))
    }

    /// Standard guard for ops on an existing item: exists, fresh, writable.
    fn target(
        &mut self,
        id: u64,
        expected: Option<u32>,
        path: &str,
        wanted: Vec<String>,
        allow_closed: bool,
    ) -> bool {
        if !self.exists(id, &format!("{path}/id")) {
            return false;
        }
        let _ = self.state(id);
        if !self.conflict(id, expected, path, wanted) {
            return false;
        }
        if !allow_closed && self.closed(id) {
            let p = self.closed_refusal(id, path);
            self.errp(p);
            return false;
        }
        self.gate(id, &format!("{path}/id"))
    }

    fn descendants(&self, id: u64) -> usize {
        self.view.descendants(id).len()
    }

    fn add_count(&mut self, k: &'static str) {
        *self.counts.entry(k).or_insert(0) += 1;
    }

    fn run(&mut self, ops: &[SrcOp]) {
        // what the links looked like before this batch (earlier steps of an
        // engine overlay included), for the batch checks at the end
        self.base_items = self.cur.clone();
        self.base_new = self.new.iter().map(|n| n.links.clone()).collect();
        // what each item's history last got, for the FT-1063 pairing
        let mut tail: BTreeMap<u64, Half> = BTreeMap::new();
        for (i, so) in ops.iter().enumerate() {
            let path = so.src.as_str();
            self.strict = so.bound.is_some();
            let first_effect = self.effects.len();
            match &so.op {
                Op::Create {
                    kind,
                    fields,
                    parent,
                    links,
                    handle,
                    resolution,
                } => self.create(i, path, kind, fields, parent, links, handle, resolution),
                Op::OnNew { handle, act } => self.on_new(i, path, handle, act),
                Op::Update {
                    id,
                    expected,
                    set,
                    unset,
                    append_body,
                } => self.update(i, path, *id, *expected, set, unset, append_body.as_deref()),
                Op::Move {
                    id,
                    expected,
                    parent,
                } => self.mv(i, path, *id, *expected, parent),
                Op::Link {
                    from,
                    expected,
                    ty,
                    to,
                    extra,
                } => self.link(i, path, from, *expected, ty, to, extra),
                Op::UnlinkLk { link } => self.unlink_lk(i, path, *link),
                Op::Detach { link } => self.detach(i, path, *link),
                Op::DetachFile { id, blob, filename } => {
                    self.detach_file(i, path, *id, blob.as_deref(), filename.as_deref())
                }
                Op::Revise { link, from, blob } => self.revise(i, path, *link, from, blob),
                Op::Unlink {
                    id,
                    expected,
                    ty,
                    to,
                } => self.unlink(i, path, *id, *expected, ty, *to),
                Op::Close {
                    id,
                    expected,
                    resolution,
                    status,
                } => self.close(i, path, *id, *expected, resolution, status),
                Op::Reopen {
                    id,
                    expected,
                    status,
                } => self.reopen(i, path, *id, *expected, status),
                Op::Void {
                    id,
                    expected,
                    unlink,
                } => self.void(i, path, *id, *expected, *unlink),
                Op::Unvoid { id, expected } => self.unvoid(i, path, *id, *expected),
                Op::Tag {
                    id,
                    expected,
                    tags,
                    remove,
                    untag,
                } => self.tag(i, path, *id, *expected, tags, *remove, untag),
                Op::Ask { fields, on, handle } => self.ask(i, path, fields, on, handle),
                Op::Answer {
                    id,
                    expected,
                    answer,
                } => self.answer(i, path, *id, *expected, answer),
            }
            self.effect_op.resize(self.effects.len(), i);
            // one version per write on an item this plan has guarded, counted
            // as the fold counts it: a status patch with its close or reopen
            // is one, unless a link record of the item lies between
            for (k, e) in self.effects.iter().enumerate().skip(first_effect) {
                let (id, half) = match e {
                    Effect::Patch { id, .. } => (*id, Half::Patch),
                    Effect::Close { id, .. } => (*id, Half::Close),
                    Effect::Reopen { id } => (*id, Half::Reopen),
                    Effect::Move { id, .. }
                    | Effect::KindChange { id, .. }
                    | Effect::Tag { id, .. }
                    | Effect::Void { id }
                    | Effect::Unvoid { id } => (*id, Half::Other),
                    Effect::Link { .. } | Effect::Unlink { .. } => {
                        if let Some(src) = self.link_src.get(&k) {
                            tail.insert(*src, Half::Other);
                        }
                        continue;
                    }
                    _ => continue,
                };
                let rides = matches!(
                    (tail.insert(id, half), half),
                    (Some(Half::Patch), Half::Close) | (Some(Half::Reopen), Half::Patch)
                );
                if !rides && let Some(v) = self.inplan.get_mut(&id) {
                    *v += 1;
                }
            }
        }
        self.finish_links();
        self.recheck_kid_warnings();
        let last = ops.len().saturating_sub(1);
        self.effect_op.resize(self.effects.len(), last);
        self.answer_is_the_owners(ops);
        self.asked_only_by_ask(ops);
    }

    /// A question is `asked` only through `ask` (tickets spec §8.2), which
    /// also blocks the tickets it is about and sets them waiting on the
    /// owner. A caller TRON did not verify as the owner that sets the asked
    /// status any other way (a create, an update, a kind change) is refused
    /// `not_permitted` at that op, with `ask` as the fix.
    fn asked_only_by_ask(&mut self, ops: &[SrcOp]) {
        if self.owner {
            return;
        }
        let Some(q) = self.schema.questions() else {
            return;
        };
        let asked =
            |set: &FieldMap| set.get("status").and_then(Value::as_str) == Some(q.asked.as_str());
        let mut hits = Vec::new();
        for (k, e) in self.effects.iter().enumerate() {
            let op = ops.get(self.effect_op[k]);
            if op.is_some_and(|o| matches!(o.op, Op::Ask { .. })) {
                continue;
            }
            let hit = match e {
                Effect::Create { kind, fields, .. } => *kind == q.kind && asked(fields),
                Effect::Patch { id, set, .. } => {
                    self.cur.get(id).is_some_and(|i| i.kind == q.kind) && asked(set)
                }
                Effect::KindChange { to, set, .. } => *to == q.kind && asked(set),
                _ => false,
            };
            if hit {
                let at = op.map(|o| o.src.clone()).unwrap_or_default();
                if !hits.contains(&at) {
                    hits.push(at);
                }
            }
        }
        for at in hits {
            self.errp(
                Problem::new(
                    format!("{at}/status"),
                    "not_permitted",
                    format!("a question becomes {} only through ask", q.asked),
                )
                .fix("{\"op\":\"ask\",\"on\":[\"FT-n\"],\"fields\":{\"subject\":\"...\",\"choices\":[\"a\",\"b\"]}}"),
            );
        }
    }

    /// F-025: a question's `answer` is the owner's, the one protected
    /// field. Whatever op writes it (an update's set or unset, a create, a
    /// kind change into or out of a question, a for_each template, a bulk
    /// `where`), a caller TRON did not verify as the owner is refused
    /// `not_permitted` at that op.
    fn answer_is_the_owners(&mut self, ops: &[SrcOp]) {
        if self.owner {
            return;
        }
        let Some(q) = self.schema.questions() else {
            return;
        };
        let touches = |set: &FieldMap, unset: &[String]| {
            set.contains_key("answer") || unset.iter().any(|u| u == "answer")
        };
        let mut hits = Vec::new();
        for (k, e) in self.effects.iter().enumerate() {
            let hit = match e {
                Effect::Create { kind, fields, .. } => {
                    *kind == q.kind && fields.contains_key("answer")
                }
                Effect::Patch { id, set, unset } => {
                    let was = self.view.items.get(id).map(|i| i.kind.as_str());
                    let now = self.cur.get(id).map(|i| i.kind.as_str());
                    (was == Some(q.kind.as_str()) || now == Some(q.kind.as_str()))
                        && touches(set, unset)
                }
                Effect::KindChange { id, to, set, unset } => {
                    let was = self.view.items.get(id).map(|i| i.kind.as_str());
                    (was == Some(q.kind.as_str()) || *to == q.kind) && touches(set, unset)
                }
                _ => false,
            };
            if hit {
                let src = ops
                    .get(self.effect_op[k])
                    .map(|o| o.src.clone())
                    .unwrap_or_default();
                let sub = match e {
                    Effect::Create { .. } => "fields/answer",
                    Effect::Patch { set, .. } | Effect::KindChange { set, .. }
                        if set.contains_key("answer") =>
                    {
                        "set/answer"
                    }
                    _ => "unset",
                };
                let at = format!("{src}/{sub}");
                if !hits.contains(&at) {
                    hits.push(at);
                }
            }
        }
        for at in hits {
            self.errp(
                Problem::new(
                    at,
                    "not_permitted",
                    "a question's answer is the owner's own words: only the owner writes it (F-025)",
                )
                .fix("ask the owner (op ask), or comment on the question"),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(
        &mut self,
        i: usize,
        path: &str,
        kind: &str,
        fields: &FieldMap,
        parent: &Option<Ref>,
        links: &[(String, Ref)],
        handle: &Option<String>,
        resolution: &Option<String>,
    ) {
        self.add_count("create");
        // failed until the handle is defined below
        if let Some(h) = handle {
            self.failed_handles.insert(h.clone());
        }
        let Some(ks) = self.schema.kind(kind).cloned() else {
            return;
        };
        // FT-798, FT-1642: common words become the kind's own
        let mut fields_in = fields.clone();
        let mapped = self.common_words(&ks, &mut fields_in);
        let fields = &fields_in;
        // the status the caller named, before the kind's defaults fill in
        let given_status = fields
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // the kind's defaults for what the op leaves out
        let mut with_defaults = self.schema.create_defaults(&ks);
        if with_defaults.is_empty() {
            with_defaults = fields.clone();
        } else {
            for (k, v) in fields {
                with_defaults.insert(k.clone(), v.clone());
            }
        }
        crate::schema::canon_refs(&ks, &mut with_defaults);
        self.schema.fill(&ks, None, &mut with_defaults);
        let filled =
            self.schema
                .fill_at(&ks, self.now, &mut with_defaults, &format!("{path}/fields"));
        self.warnings.extend(filled);
        let fields = &with_defaults;
        let n0 = self.r.problems.len();
        // FT-959: a field naming an item this batch created earlier by its
        // handle is checked as the id that item would get; the stored field
        // keeps the handle, which the commit turns into the real id
        let mut checked = fields.clone();
        for v in checked.values_mut() {
            if let Value::String(s) = v
                && s.starts_with('$')
                && let Some(&k) = self.handles.get(s.as_str())
                && let Some(n) = self.would_assign(k)
            {
                *s = crate::ids::display(n);
            }
        }
        let probs = validate_fields(self.schema, &ks, &checked, &format!("{path}/fields"), true);
        self.r.problems.extend(probs);
        if let Some(h) = handle
            && self.handles.contains_key(h)
        {
            self.err(
                format!("{path}/as"),
                "invalid_argument",
                format!("handle {h} is already defined by an earlier create"),
            );
        }
        let mut ptgt = None;
        if let Some(p) = parent {
            ptgt = self.resolve(p, &format!("{path}/parent"), i);
            if let Some(t) = ptgt {
                let pk = self.kind_of(t);
                if !ks.parent_kinds.contains(&pk) {
                    let msg = if ks.parent_kinds.is_empty() {
                        format!("kind {kind} cannot have a parent")
                    } else {
                        format!(
                            "kind {kind} can only sit under {} (this is a {pk})",
                            ks.parent_kinds.join(" or ")
                        )
                    };
                    self.err(format!("{path}/parent"), "invalid_argument", msg);
                } else if let Tgt::Item(pid) = t
                    && self.closed(pid)
                {
                    let msg = if self.closed_from.contains_key(&pid) {
                        format!(
                            "{} is closed earlier in this plan; put the create before the close, or choose another parent",
                            self.id_s(pid)
                        )
                    } else {
                        format!(
                            "{} is closed; reopen it or choose another parent",
                            self.id_s(pid)
                        )
                    };
                    self.err(format!("{path}/parent"), "illegal_state", msg);
                }
            }
        }
        let mut ltgt = Vec::new();
        let from_ref = LRef::Item {
            prefix: ks.prefix.clone(),
            num: NEW_BASE + self.new.len() as u64,
        };
        for (li, (ty, to)) in links.iter().enumerate() {
            let lp = format!("{path}/links/{li}");
            let early = flynnos_links::check::check_type(&self.table, &lp, ty);
            if !early.is_empty() {
                self.link_problems(early);
                continue;
            }
            let Some(t) = self.resolve(to, &format!("{lp}/to"), i) else {
                continue;
            };
            let Some(to_ref) = self.end_ref(t) else {
                continue;
            };
            let probs = flynnos_links::check::check_shape(
                &self.table,
                &self.ns,
                &lp,
                ty,
                &from_ref,
                &to_ref,
                Extras::default(),
            );
            if !probs.is_empty() {
                self.link_problems(probs);
                continue;
            }
            ltgt.push((ty.clone(), t));
        }
        if self.r.problems.len() > n0 {
            return;
        }
        // warnings: duplicates (against open items and earlier creates), schema notes
        if let Some(key) = self.schema.text_key(&ks, fields) {
            let mut best: Option<(f64, String)> = None;
            let text = DupText::new(&key, fields);
            if !self.open_words.contains_key(kind) {
                let open = self
                    .view
                    .items
                    .values()
                    .filter(|x| x.kind == kind && x.closed.is_none() && !x.voided)
                    .filter_map(|it| {
                        let k2 = self.schema.text_key(&ks, &it.fields)?;
                        Some((it.id, DupText::new(&k2, &it.fields)))
                    })
                    .collect();
                self.open_words.insert(kind.to_owned(), open);
            }
            for (id, other) in self.open_words.get(kind).into_iter().flatten() {
                let s = text.score(other);
                if s >= DUPLICATE_THRESHOLD && best.as_ref().is_none_or(|b| s > b.0) {
                    best = Some((s, self.id_s(*id)));
                }
            }
            for (j, n) in self.new.iter().enumerate() {
                if n.kind == kind
                    && let Some(k2) = self.schema.text_key(&ks, &n.fields)
                {
                    let s = text.score(&DupText::new(&k2, &n.fields));
                    if s >= DUPLICATE_THRESHOLD && best.as_ref().is_none_or(|b| s > b.0) {
                        best = Some((s, self.name_t(Tgt::New(j))));
                    }
                }
            }
            if let Some((score, other)) = best {
                self.warnings.push(Warning {
                    path: path.to_owned(),
                    code: "likely_duplicate",
                    message: format!(
                        "looks like {other} (similarity {score:.2}); check before creating"
                    ),
                    score: Some(score),
                    rule: None,
                    gem: None,
                });
            }
        }
        self.warnings.extend(
            self.schema
                .create_warnings(&ks, fields, &format!("{path}/fields")),
        );
        self.warnings
            .extend(date_order_warnings(fields, &format!("{path}/fields")));
        // a due date far in the future is probably a typo or a placeholder
        for key in ["due", "planned", "start"] {
            if let Some(d) = fields.get(key).and_then(Value::as_str)
                && let Some(y) = d.get(0..4).and_then(|y| y.parse::<u32>().ok())
                && y >= FAR_YEAR
            {
                self.warnings.push(Warning {
                    path: format!("{path}/fields/{key}"),
                    code: "far_future_date",
                    message: format!("{key} {d} is far in the future; check the year"),
                    score: None,
                    rule: None,
                    gem: None,
                });
            }
        }
        self.warnings.extend(self.schema.view_warnings(
            self.view,
            &ks,
            fields,
            &format!("{path}/fields"),
        ));
        let new_tags = tag_list(fields.get("tags"));
        if !new_tags.is_empty() {
            let tw =
                self.schema
                    .tag_warnings(self.view, &ks, &new_tags, &format!("{path}/fields/tags"));
            self.warnings.extend(tw);
        }
        let idx = self.new.len();
        self.new.push(NewItem {
            kind: kind.to_owned(),
            fields: fields.clone(),
            parent: ptgt,
            links: ltgt.clone(),
            handle: handle.clone(),
        });
        if let Some(h) = handle {
            self.handles.insert(h.clone(), idx);
            self.failed_handles.remove(h);
        }
        let from_text = self.text_links(&ks, fields, path);
        for (li, (ty, t)) in ltgt.iter().enumerate() {
            self.lchanges.push(Change::Add {
                at: format!("{path}/links/{li}"),
                from: Tgt::New(idx),
                ty: ty.clone(),
                to: *t,
            });
        }
        let by_hand = ltgt.clone();
        self.effects.push(Effect::Create {
            idx,
            kind: kind.to_owned(),
            fields: fields.clone(),
            parent: ptgt,
            links: ltgt,
        });
        for (ty, to) in from_text {
            let t = Tgt::Item(to);
            // one the op asked for by hand stays a hand-made link
            if !by_hand.iter().any(|(y, x)| y == ty && *x == t) {
                self.add_text_link(path, Tgt::New(idx), ty, t);
            }
        }
        // made closed: a resolution, or a status of the kind's done or
        // canceled group, closes the item in the same op (FT-346)
        let closing = match (resolution, &given_status) {
            (Some(_), st) => Some((resolution.clone(), st.clone())),
            (None, Some(st))
                if self
                    .schema
                    .close_status(&ks, fields, None, Some(st))
                    .is_ok_and(|r| r.is_some()) =>
            {
                Some((None, Some(st.clone())))
            }
            _ => None,
        };
        let closed_as = closing.and_then(|(res, st)| self.close_new(path, idx, &res, &st));
        // FT-894: a long text (a body) is the caller's own words; echoing
        // it back in every create row doubles the answer, so say how long
        let mut shown = crate::schema::mask_fields(&ks, &self.new[idx].fields, false);
        let long: serde_json::Map<String, Value> = shown
            .iter()
            .filter_map(|(k, v)| {
                let n = v.as_str()?.chars().count();
                (n > PREVIEW_TEXT_CHARS).then(|| (k.clone(), json!(n)))
            })
            .collect();
        for k in long.keys() {
            shown.remove(k);
        }
        let mut row = json!({
            "i": i, "op": "create", "at": path, "kind": kind, "handle": handle,
            "parent": ptgt.map(|t| self.name_t(t)),
            "fields": Value::Object(shown),
            "id": "assigned at apply"
        });
        if !long.is_empty() {
            row["chars"] = Value::Object(long);
        }
        if let Some(id) = self.would_assign(idx) {
            row["would_assign"] = json!(crate::ids::display(id));
            row["advisory"] = json!(true);
        }
        if let Some(res) = closed_as {
            row["closed"] = json!(res);
        }
        if !mapped.is_empty() {
            row["mapped"] = json!(mapped);
        }
        self.preview.push(row);
    }

    /// The id the new item `idx` would get if the plan were applied now: the
    /// view's next number of its prefix, plus the earlier new items of that
    /// prefix. Advisory: another writer may take the number first.
    fn would_assign(&self, idx: usize) -> Option<u64> {
        let prefix = self.schema.kind(&self.new.get(idx)?.kind)?.prefix.clone();
        let before = self.new[..idx]
            .iter()
            .filter(|n| {
                self.schema
                    .kind(&n.kind)
                    .is_some_and(|k| k.prefix == prefix)
            })
            .count() as u64;
        crate::ids::make_id(&prefix, self.view.next_number(&prefix) + before)
    }

    /// Close the new item `idx` as the kind's rules say (the status it lands
    /// in and the resolution), recording a [`Effect::CloseNew`]. Returns the
    /// resolution it closed with, or `None` after reporting a problem.
    fn close_new(
        &mut self,
        path: &str,
        idx: usize,
        resolution: &Option<String>,
        status: &Option<String>,
    ) -> Option<Option<String>> {
        let ks = self.schema.kind(&self.new[idx].kind).cloned()?;
        let mut res = resolution.clone();
        let mut to_status = None;
        match self.schema.close_status(
            &ks,
            &self.new[idx].fields,
            resolution.as_deref(),
            status.as_deref(),
        ) {
            Err(mut p) => {
                p.path = if p.path.is_empty() {
                    path.to_owned()
                } else {
                    format!("{path}/{}", p.path)
                };
                self.errp(p);
                return None;
            }
            Ok(Some((st, r))) => {
                res = Some(r);
                to_status = Some(st);
            }
            Ok(None) if status.is_some() => {
                self.err(
                    format!("{path}/status"),
                    "invalid_argument",
                    "this kind has no statuses to close into",
                );
                return None;
            }
            Ok(None) => {}
        }
        if let Some(st) = to_status
            && self.new[idx].fields.get("status").and_then(Value::as_str) != Some(st.as_str())
        {
            let mut set = FieldMap::new();
            set.insert("status".into(), Value::String(st));
            let mut after = self.new[idx].fields.clone();
            self.clear_stale_wait(&ks, &mut after, &set, &[]);
            after.extend(set);
            self.store_new_fields(path, idx, after)?;
        }
        // as `known_at_close` does for an item that already exists
        if res.as_deref() == Some("done") && ks.field("known").is_some() {
            let how = if self.owner { "confirmed" } else { "said" };
            let mut after = self.new[idx].fields.clone();
            let mut known = after
                .get("known")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let typed = known.get("how").and_then(Value::as_str);
            if typed != Some(how) {
                // the word is replaced before the rules look (TK-020), so
                // say so here, as a close of an existing item does
                if let Some(t) = typed.filter(|t| !self.owner && *t != "said") {
                    self.warnings.push(Warning {
                        path: path.to_owned(),
                        code: "how_is_the_servers",
                        message: format!(
                            "this create and close writes known how said, not {t}: a caller only says so; FlynnOS writes ran and seen, and confirmed is Flynn's"
                        ),
                        score: None,
                        rule: None,
                        gem: None,
                    });
                }
                known.insert("how".into(), Value::String(how.into()));
                after.insert("known".into(), Value::Object(known));
                self.store_new_fields(path, idx, after)?;
            }
        }
        self.new_closed.insert(idx);
        self.effects.push(Effect::CloseNew {
            idx,
            resolution: res.clone(),
        });
        Some(res)
    }

    /// Replace the fields of the new item `idx`, in the item and in its
    /// create effect (a later op in the batch edits what that create makes).
    fn store_new_fields(&mut self, path: &str, idx: usize, fields: FieldMap) -> Option<()> {
        for e in &mut self.effects {
            if let Effect::Create {
                idx: j, fields: f, ..
            } = e
                && *j == idx
            {
                *f = fields.clone();
                self.new[idx].fields = fields;
                return Some(());
            }
        }
        self.err(
            path,
            "not_supported",
            "this item was created by an earlier step, which this check cannot edit; give its final fields in the create",
        );
        None
    }

    /// An op on an item this batch creates, named by its handle.
    fn on_new(&mut self, i: usize, path: &str, handle: &str, act: &NewAct) {
        let Some(&idx) = self.handles.get(handle) else {
            if self.failed_handles.contains(handle) && !self.r.problems.is_empty() {
                return;
            }
            self.err(
                format!("{path}/id"),
                "invalid_argument",
                format!(
                    "handle {handle} is not defined before this operation; define it with \"as\" in an earlier create{}",
                    self.handles_so_far()
                ),
            );
            return;
        };
        let name = match act {
            NewAct::Update { .. } => "update",
            NewAct::Close { .. } => "close",
            NewAct::Tag { remove: true, .. } => "untag",
            NewAct::Tag { .. } => "tag",
        };
        self.add_count(match name {
            "update" => "update",
            "close" => "close",
            "untag" => "untag",
            _ => "tag",
        });
        // like an existing closed item, a closed new one still takes tags
        if self.new_closed.contains(&idx) && !matches!(act, NewAct::Tag { .. }) {
            self.errp(
                Problem::new(
                    format!("{path}/id"),
                    "illegal_state",
                    format!("{handle} is closed earlier in this plan and cannot be changed"),
                )
                .fix("put the change before the close"),
            );
            return;
        }
        let Some(ks) = self.schema.kind(&self.new[idx].kind).cloned() else {
            return;
        };
        let before = self.new[idx].fields.clone();
        match act {
            NewAct::Close { resolution, status } => {
                if let Some(res) = self.close_new(path, idx, resolution, status) {
                    let mut row =
                        json!({"i": i, "op": "close", "at": path, "id": handle, "resolution": res});
                    let to = self.new[idx].fields.get("status").cloned();
                    if to != before.get("status").cloned() {
                        row["status"] = json!({"from": before.get("status"), "to": to});
                    }
                    self.preview.push(row);
                }
            }
            NewAct::Update { set, unset } => {
                if set.contains_key("kind") {
                    self.err(
                        format!("{path}/set/kind"),
                        "invalid_argument",
                        "the kind of an item made in this plan is set in its create",
                    );
                    return;
                }
                let mut set = set.clone();
                let mapped = self.common_words(&ks, &mut set);
                // FT-1593: the short forms create takes, before the type check
                crate::schema::canon_refs(&ks, &mut set);
                let set = &set;
                let n0 = self.r.problems.len();
                let probs = validate_fields(self.schema, &ks, set, &format!("{path}/set"), false);
                self.r.problems.extend(probs);
                for u in unset {
                    match ks.field(u) {
                        None => self.errp(Problem::new(
                            format!("{path}/unset"),
                            "invalid_argument",
                            format!("unknown field {u} for kind {}", ks.name),
                        )),
                        Some(f) if f.required => self.err(
                            format!("{path}/unset"),
                            "invalid_argument",
                            format!("{u} is required and cannot be unset"),
                        ),
                        _ => {}
                    }
                }
                let mut merged = before.clone();
                merged.extend(set.clone());
                crate::schema::canon_refs(&ks, &mut merged);
                for u in unset {
                    merged.remove(u);
                }
                self.schema.fill(&ks, None, &mut merged);
                self.clear_stale_wait(&ks, &mut merged, set, unset);
                if self.r.problems.len() == n0 {
                    let probs = self.schema.validate(&ks, &merged, &format!("{path}/set"));
                    self.r.problems.extend(probs);
                }
                if self.r.problems.len() > n0 {
                    return;
                }
                let shown = |k: &str, v: &Value| -> Value {
                    if ks
                        .field(k)
                        .is_some_and(|f| crate::schema::is_sensitive(&f.ty))
                    {
                        json!(crate::schema::MASK)
                    } else {
                        v.clone()
                    }
                };
                let mut changes = Vec::new();
                for (k, v) in &merged {
                    if before.get(k) != Some(v) {
                        changes.push(json!({"field": k, "from": before.get(k).map_or(Value::Null, |x| shown(k, x)), "to": shown(k, v)}));
                    }
                }
                for (k, v) in &before {
                    if !merged.contains_key(k) {
                        changes.push(json!({"field": k, "from": shown(k, v), "to": Value::Null}));
                    }
                }
                if changes.is_empty() {
                    self.preview.push(
                        json!({"i": i, "op": "update", "at": path, "id": handle, "no_change": true}),
                    );
                    return;
                }
                if self.store_new_fields(path, idx, merged).is_some() {
                    let mut row = json!({"i": i, "op": "update", "at": path, "id": handle, "changes": changes});
                    if !mapped.is_empty() {
                        row["mapped"] = json!(mapped);
                    }
                    self.preview.push(row);
                }
            }
            NewAct::Tag {
                tags,
                remove,
                untag,
            } => {
                let Some(spec) = ks.field("tags").filter(|f| {
                    let mut t = &f.ty;
                    while let FieldType::Sensitive(inner) = t {
                        t = inner;
                    }
                    matches!(t, FieldType::TextList { .. } | FieldType::SlugList { .. })
                }) else {
                    self.errp(
                        Problem::new(
                            format!("{path}/id"),
                            "invalid_argument",
                            format!("kind {} has no tags field", ks.name),
                        )
                        .fix("tags go on kinds that define a tags list"),
                    );
                    return;
                };
                let have: Vec<Value> = before
                    .get("tags")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (add, rem, merged) = merge_tags(&have, tags, *remove, untag);
                if add.is_empty() && rem.is_empty() {
                    self.warnings.push(Warning {
                        path: path.to_owned(),
                        code: "no_change",
                        message: format!("{handle} already has this tag set"),
                        score: None,
                        rule: None,
                        gem: None,
                    });
                    self.preview.push(
                        json!({"i": i, "op": name, "at": path, "id": handle, "no_change": true}),
                    );
                    return;
                }
                if !merged.is_empty() {
                    let probs =
                        check_value(spec, &Value::Array(merged.clone()), &format!("{path}/tags"));
                    if !probs.is_empty() {
                        self.r.problems.extend(probs);
                        return;
                    }
                }
                let mut after = before.clone();
                if merged.is_empty() {
                    after.remove("tags");
                } else {
                    after.insert("tags".into(), Value::Array(merged));
                }
                if self.store_new_fields(path, idx, after).is_some() {
                    let tw = self.schema.tag_warnings(self.view, &ks, &add, path);
                    self.warnings.extend(tw);
                    let nw = self.schema.new_tag_warnings(self.view, &ks, &add, path);
                    self.warnings.extend(nw);
                    self.preview.push(
                        json!({"i": i, "op": name, "at": path, "id": handle, "add": add, "remove": rem}),
                    );
                }
            }
        }
    }

    /// An item that stops waiting waits on nothing: when this write moves
    /// `status` to a status that is not waiting and says nothing about
    /// `waiting_on`, drop the stale `waiting_on` from `merged`. True when it
    /// did.
    fn clear_stale_wait(
        &self,
        ks: &KindSpec,
        merged: &mut FieldMap,
        set: &FieldMap,
        unset: &[String],
    ) -> bool {
        if ks.field("waiting_on").is_none()
            || set.contains_key("waiting_on")
            || unset.iter().any(|u| u == "waiting_on")
        {
            return false;
        }
        let Some(to) = set.get("status").and_then(Value::as_str) else {
            return false;
        };
        !self.schema.is_waiting_status(ks, to) && merged.remove("waiting_on").is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn update(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        expected: Option<u32>,
        set_in: &FieldMap,
        unset: &[String],
        append_body: Option<&str>,
    ) {
        self.add_count("update");
        let mut set = set_in.clone();
        let kind_val = set.remove("kind");
        let mut wanted: Vec<String> = set
            .keys()
            .chain(unset.iter())
            .map(|k| format!("/fields/{k}"))
            .collect();
        if append_body.is_some() {
            wanted.push("/fields/body".into());
        }
        // a status change may clear waiting_on (FT-380): a concurrent change
        // to it must conflict, not be cleared unseen
        let can_wait = self
            .view
            .items
            .get(&id)
            .and_then(|it| self.schema.kind(&it.kind))
            .is_some_and(|k| k.field("waiting_on").is_some());
        if can_wait
            && set.contains_key("status")
            && !wanted.iter().any(|w| w == "/fields/waiting_on")
        {
            wanted.push("/fields/waiting_on".into());
        }
        if kind_val.is_some() {
            // setting kind wants every field
            wanted.extend(all_fields());
        }
        // a note added to a closed item (append_body alone) leaves it closed
        // and changes nothing else, so it needs no reopen (FT-564)
        let note_only = append_body.is_some() && set_in.is_empty() && unset.is_empty();
        if !self.target(id, expected, path, wanted, note_only) {
            // a stale version: the values are still checked, so a bad one
            // comes back with the conflict, not one call later (FT-901)
            if self.r.conflicts.iter().any(|c| c.id == id)
                && let Some(ks) = self
                    .view
                    .items
                    .get(&id)
                    .and_then(|it| self.schema.kind(&it.kind))
                    .cloned()
            {
                let mut set = set.clone();
                self.common_words(&ks, &mut set);
                crate::schema::canon_refs(&ks, &mut set);
                let probs = validate_fields(self.schema, &ks, &set, &format!("{path}/set"), false);
                self.r.problems.extend(probs);
            }
            return;
        }
        let it = self.state(id).cloned().unwrap();
        let Some(mut ks) = self.schema.kind(&it.kind).cloned() else {
            return;
        };
        if let Some(t) = append_body {
            let old = it.fields.get("body").and_then(Value::as_str).unwrap_or("");
            let new = if old.is_empty() {
                t.to_owned()
            } else {
                format!("{old}\n{t}")
            };
            set.insert("body".into(), Value::String(new));
        }
        let old_ks = ks.clone();
        let mut base = it.fields.clone();
        let mut kc: Option<KindPlan> = None;
        match &kind_val {
            None => {}
            Some(Value::String(k)) if *k == it.kind => {}
            Some(Value::String(k)) => {
                let Some(p) = self.plan_kind_change(path, &it, &ks, k) else {
                    return;
                };
                ks = p.spec.clone();
                base = p.fields.clone();
                kc = Some(p);
            }
            Some(_) => {
                self.err(
                    format!("{path}/set/kind"),
                    "invalid_argument",
                    "kind must be a kind name",
                );
                return;
            }
        }
        let mapped = self.common_words(&ks, &mut set);
        // FT-1593: the short forms create takes, before the type check
        crate::schema::canon_refs(&ks, &mut set);
        let n0 = self.r.problems.len();
        // type-check only what is being set; required fields may not be unset
        let probs = validate_fields(self.schema, &ks, &set, &format!("{path}/set"), false);
        self.r.problems.extend(probs);
        for u in unset {
            match ks.field(u) {
                None => self.errp(Problem::new(
                    format!("{path}/unset"),
                    "invalid_argument",
                    format!("unknown field {u} for kind {}", ks.name),
                )),
                Some(f) if f.required => self.err(
                    format!("{path}/unset"),
                    "invalid_argument",
                    format!("{u} is required and cannot be unset"),
                ),
                _ => {}
            }
        }
        let mut merged = base.clone();
        for (k, v) in &set {
            merged.insert(k.clone(), v.clone());
        }
        crate::schema::canon_refs(&ks, &mut merged);
        for u in unset {
            merged.remove(u);
        }
        self.schema.fill(&ks, Some(&it), &mut merged);
        // moving off a waiting status ends the wait
        if kc.is_none() {
            self.clear_stale_wait(&ks, &mut merged, &set, unset);
        } else if let Some(to) = merged.get("status").cloned() {
            // FT-1590: a kind change can move the status too
            let was_waiting = it
                .fields
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| self.schema.is_waiting_status(&old_ks, s));
            if was_waiting || set.contains_key("status") {
                let mut moved = set.clone();
                moved.insert("status".into(), to);
                self.clear_stale_wait(&ks, &mut merged, &moved, unset);
            }
        }
        if kc.is_some() {
            for f in ks.fields.iter().filter(|f| f.required) {
                if !merged.contains_key(&f.name) {
                    self.errp(
                        Problem::new(
                            format!("{path}/set/{}", f.name),
                            "invalid_argument",
                            format!("{} is required for kind {}", f.name, ks.name),
                        )
                        .fix(format!(
                            "set {} in the same update as the kind change",
                            f.name
                        )),
                    );
                }
            }
        }
        // FT-798: one pass; a path already reported is not reported twice
        for p in self.schema.validate(&ks, &merged, &format!("{path}/set")) {
            if !self.r.problems[n0..].iter().any(|q| q.path == p.path) {
                self.r.problems.push(p);
            }
        }
        if self.r.problems.len() > n0 {
            return;
        }
        self.warnings.extend(
            self.schema
                .update_warnings(&ks, &merged, &format!("{path}/set")),
        );
        // start after due, planned outside start..due: a warning (FT-964)
        if ["start", "planned", "due"]
            .iter()
            .any(|f| set.contains_key(*f))
        {
            self.warnings
                .extend(date_order_warnings(&merged, &format!("{path}/set")));
        }
        // a sensitive value never shows in a preview, whichever kind has it
        let shown = |k: &str, v: &Value| -> Value {
            let hide = [&old_ks, &ks].iter().any(|s| {
                s.field(k)
                    .is_some_and(|f| crate::schema::is_sensitive(&f.ty))
            });
            if hide {
                json!(crate::schema::MASK)
            } else {
                v.clone()
            }
        };
        if !self.owner && kc.is_none() {
            self.schema.retract(&ks, &it.fields, &mut merged);
        }
        let mut changes = Vec::new();
        let mut eff_set = FieldMap::new();
        for (k, v) in &merged {
            if it.fields.get(k) != Some(v) {
                changes.push(json!({"field": k, "from": it.fields.get(k).map_or(Value::Null, |x| shown(k, x)), "to": shown(k, v)}));
                eff_set.insert(k.clone(), v.clone());
            }
        }
        let mut eff_unset = Vec::new();
        for (k, v) in &it.fields {
            if !merged.contains_key(k) {
                changes.push(json!({"field": k, "from": shown(k, v), "to": Value::Null}));
                eff_unset.push(k.clone());
            }
        }
        if changes.is_empty() && kc.is_none() {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!(
                    "{} already has these values; this op changes nothing",
                    self.id_s(id)
                ),
                score: None,
                rule: None,
                gem: None,
            });
            self.preview.push(
                json!({"i": i, "op": "update", "at": path, "id": self.id_s(id), "no_change": true}),
            );
            return;
        }
        if append_body.is_none()
            && let (Some(Value::String(new)), Some(Value::String(old))) =
                (set.get("body"), it.fields.get("body"))
        {
            let (n, o) = (new.chars().count(), old.chars().count());
            if o > 0 && n * 2 < o {
                self.warnings.push(Warning {
                    path: format!("{path}/set/body"),
                    code: "body_shrinks",
                    message: format!(
                        "set.body replaces the whole body of {}: {o} characters become {n}; to add text use append_body",
                        self.id_s(id)
                    ),
                    score: None,
                    rule: None,
                    gem: None,
                });
            }
        }
        // FT-939: set.claims replaces the whole list; say how many go
        if let (Some(Value::Array(new)), Some(Value::Array(old))) =
            (set.get("claims"), it.fields.get("claims"))
        {
            fn text(c: &Value) -> Option<&str> {
                c.get("text").and_then(Value::as_str).map(str::trim)
            }
            let mut keep: Vec<_> = new.iter().map(text).collect();
            let dropped = old
                .iter()
                .filter(|c| match keep.iter().position(|k| *k == text(c)) {
                    Some(i) => {
                        keep.swap_remove(i);
                        false
                    }
                    None => true,
                })
                .count();
            if dropped > 0 {
                self.warnings.push(Warning {
                    path: format!("{path}/set/claims"),
                    code: "claims_dropped",
                    message: format!(
                        "set.claims replaces every claim of {}: {dropped} of {} claims are removed; to add one use add_claim",
                        self.id_s(id),
                        old.len()
                    ),
                    score: None,
                    rule: None,
                    gem: None,
                });
            }
        }
        // FT-1073: starting work on a ticket that open work still blocks
        if let Some(Value::String(st)) = set.get("status")
            && matches!(
                st.as_str(),
                "doing" | "in_progress" | "fixing" | "exploring" | "researching" | "active"
            )
            && it.fields.get("status") != set.get("status")
        {
            let blockers: Vec<String> = self
                .view
                .open_blockers(id)
                .into_iter()
                .filter(|b| !self.closed(*b))
                .map(|b| self.id_s(b))
                .collect();
            if !blockers.is_empty() {
                self.warnings.push(Warning {
                    path: format!("{path}/set/status"),
                    code: "still_blocked",
                    message: format!(
                        "{} goes {st} while {} still blocks it; it will read blocked",
                        self.id_s(id),
                        blockers.join(", ")
                    ),
                    score: None,
                    rule: None,
                    gem: None,
                });
            }
        }
        if let Some(t) = set.get("tags") {
            let had = tag_list(it.fields.get("tags"));
            let added: Vec<String> = tag_list(Some(t))
                .into_iter()
                .filter(|x| !had.contains(x))
                .collect();
            if !added.is_empty() {
                let tw =
                    self.schema
                        .tag_warnings(self.view, &ks, &added, &format!("{path}/set/tags"));
                self.warnings.extend(tw);
            }
        }
        let c = self.cur.get_mut(&id).unwrap();
        c.fields = merged;
        if let Some(p) = &kc {
            c.kind = p.spec.name.clone();
            self.effects.push(Effect::KindChange {
                id,
                to: p.spec.name.clone(),
                set: eff_set,
                unset: eff_unset,
            });
            self.preview.push(json!({
                "i": i, "op": "update", "at": path, "id": self.id_s(id), "from_version": format!("v:{}", expected.unwrap_or(0)),
                "kind": {"from": it.kind, "to": p.spec.name},
                "moved_to_extra": Value::Object(p.moved.clone()),
                "restored_from_extra": p.restored,
                "status": p.status.as_ref().map(|(a, b)| json!({"from": a, "to": b})),
                "changes": changes
            }));
            if let (false, Some(row)) = (mapped.is_empty(), self.preview.last_mut()) {
                row["mapped"] = json!(mapped);
            }
            // FT-1018: the old status stays in extra on purpose; say why
            if let (Some((old_s, _)), Some(row)) = (&p.status, self.preview.last_mut()) {
                row["extra_note"] = json!(format!(
                    "the old status {old_s} is kept in extra.status so a change back restores it"
                ));
            }
        } else {
            self.effects.push(Effect::Patch {
                id,
                set: eff_set,
                unset: eff_unset,
            });
            self.sync_text_links(path, id, &ks, &it.fields);
            let mut row = json!({"i": i, "op": "update", "at": path, "id": self.id_s(id), "from_version": format!("v:{}", expected.unwrap_or(0)), "changes": changes});
            if !mapped.is_empty() {
                row["mapped"] = json!(mapped);
            }
            self.preview.push(row);
        }
    }

    /// What an item's own fields name, of the items that exist and are not
    /// voided, at most [`MAX_TEXT_LINKS`], with a warning when more are
    /// named.
    fn text_links(
        &mut self,
        ks: &KindSpec,
        fields: &FieldMap,
        path: &str,
    ) -> Vec<(&'static str, u64)> {
        let (out, named) = named_among(self.schema, ks, fields, |n| self.there(n));
        if named > out.len() {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "links_capped",
                message: format!(
                    "the text names {named} items; the first {MAX_TEXT_LINKS} are linked, the rest are not (the text is unchanged)"
                ),
                score: None,
                rule: None,
                gem: None,
            });
        }
        out
    }

    /// Is item `id` not voided, as the plan has it so far?
    fn there(&self, id: u64) -> bool {
        self.cur
            .get(&id)
            .or_else(|| self.view.items.get(&id))
            .is_some_and(|x| !x.voided)
    }

    /// Whether the text of the existing item `from` names `to` as a link of
    /// type `ty`: only such a link may say it was made from the text.
    fn text_names(&self, from: Tgt, ty: &str, to: Tgt) -> bool {
        let (Tgt::Item(f), Tgt::Item(t)) = (from, to) else {
            return false;
        };
        // the fields as the plan has them so far: an undo reverts the text in
        // an op before the link's own
        let Some(it) = self.cur.get(&f).or_else(|| self.view.items.get(&f)) else {
            return false;
        };
        let Some(ks) = self.schema.kind(&it.kind) else {
            return false;
        };
        if self.there(t) {
            return named_among(self.schema, ks, &it.fields, |n| self.there(n))
                .0
                .iter()
                .any(|(y, n)| *y == ty && *n == t);
        }
        // a voided item the text names: an undo puts such a link back
        self.view.items.contains_key(&t)
            && self
                .schema
                .derived_links(ks, &it.fields)
                .iter()
                .any(|(y, to)| *y == ty && parse_id(self.schema, to).is_ok_and(|n| n == t))
    }

    fn add_text_link(&mut self, path: &str, from: Tgt, ty: &str, to: Tgt) {
        match from {
            Tgt::Item(id) => {
                if let Some(c) = self.cur.get_mut(&id)
                    && let Tgt::Item(n) = to
                {
                    c.links.push(Link {
                        ty: ty.to_owned(),
                        to: n,
                    });
                }
                self.link_src.insert(self.effects.len(), id);
            }
            Tgt::New(n) => self.new[n].links.push((ty.to_owned(), to)),
        }
        self.lchanges.push(Change::Add {
            at: path.to_owned(),
            from,
            ty: ty.to_owned(),
            to,
        });
        self.effects.push(Effect::Link {
            from,
            ty: ty.to_owned(),
            to,
            extra: LinkExtra {
                meta: Some(json!({ TEXT_LINK_KEY: TEXT_LINK_VALUE })),
                ..LinkExtra::default()
            },
        });
    }

    /// Keep a changed item's text links in step with what it names now:
    /// add the new ones, and remove those this made that are no longer
    /// named. Does nothing when what is named has not changed. A text link
    /// somebody removed does not come back while the text keeps naming its
    /// item; taking the id out and writing it again does bring it back.
    fn sync_text_links(&mut self, path: &str, id: u64, ks: &KindSpec, before: &FieldMap) {
        let Some(fields) = self.cur.get(&id).map(|c| c.fields.clone()) else {
            return;
        };
        let written = self.schema.derived_links(ks, &fields);
        if self.schema.derived_links(ks, before) == written {
            return;
        }
        let want = self.text_links(ks, &fields, path);
        let had = named_among(self.schema, ks, before, |n| self.there(n)).0;
        let removed: BTreeSet<(String, u64)> = ref_of_id(id)
            .map(|r| {
                self.view
                    .links
                    .records()
                    .filter(|l| l.from == r && l.from_text())
                    .filter(|l| !l.live() || self.unlinked.contains(&l.no))
                    .filter_map(|l| Some((l.ty.clone(), id_of_ref(&l.to)?)))
                    .collect()
            })
            .unwrap_or_default();
        // a voided item the text still names keeps its link, for when it is
        // back
        let voided: Vec<(&str, u64)> = written
            .iter()
            .filter_map(|(ty, to)| Some((*ty, parse_id(self.schema, to).ok()?)))
            .filter(|(_, n)| self.view.items.contains_key(n) && !self.there(*n))
            .collect();
        let stale: Vec<(u64, String, u64)> = ref_of_id(id)
            .map(|r| {
                self.view
                    .links
                    .out_of(&r)
                    .into_iter()
                    .filter(|l| l.live() && !self.unlinked.contains(&l.no) && l.from_text())
                    .filter_map(|l| Some((l.no, l.ty.clone(), id_of_ref(&l.to)?)))
                    .filter(|(_, ty, to)| {
                        let same = |(y, n): &(&str, u64)| *y == ty.as_str() && n == to;
                        !want.iter().any(same) && !voided.iter().any(same)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (no, ty, to) in stale {
            self.unlinked.insert(no);
            if let Some(c) = self.cur.get_mut(&id) {
                c.links.retain(|l| !(l.ty == ty && l.to == to));
            }
            self.lchanges.push(Change::Remove {
                at: path.to_owned(),
                from: Tgt::Item(id),
                ty: ty.clone(),
                to: Tgt::Item(to),
            });
            self.link_src.insert(self.effects.len(), id);
            self.effects.push(Effect::Unlink {
                id,
                ty,
                to,
                lk: crate::ids::make_id(flynnos_links::LINK_PREFIX, no),
            });
        }
        for (ty, to) in want {
            let (f, t) = (Tgt::Item(id), Tgt::Item(to));
            let taken_off = had.contains(&(ty, to)) && removed.contains(&(ty.to_owned(), to));
            if to != id && !taken_off && !self.link_exists(f, ty, t, None) {
                self.add_text_link(path, f, ty, t);
            }
        }
    }

    /// Common words in `fields` become the kind's own: a status word (todo,
    /// doing, done, blocked..., FT-798), and `medium` for the priority or
    /// severity `normal` (FT-1642). Read here, after templates are expanded,
    /// so every path takes them alike. The notes for the preview, like
    /// "status doing → fixing for a bug".
    fn common_words(&self, ks: &KindSpec, fields: &mut FieldMap) -> Vec<String> {
        let mut notes = Vec::new();
        let status = fields.get("status").and_then(Value::as_str);
        if let Some(w) = status.map(str::to_owned)
            && let Some(to) = self.schema.status_word(ks, &w)
        {
            fields.insert("status".into(), json!(to));
            notes.push(format!(
                "status {w} → {to} for {} {}",
                a_or_an(&ks.name),
                ks.name
            ));
        }
        for name in ["priority", "severity"] {
            let takes_normal = matches!(
                ks.field(name).map(|f| &f.ty),
                Some(FieldType::Enum(v))
                    if v.iter().any(|x| x == "normal") && !v.iter().any(|x| x == "medium")
            );
            if takes_normal
                && fields
                    .get(name)
                    .and_then(Value::as_str)
                    .is_some_and(|w| w.trim().eq_ignore_ascii_case("medium"))
            {
                fields.insert(name.into(), json!("normal"));
                notes.push(format!("{name} medium → normal"));
            }
        }
        notes
    }

    /// Work out a kind change: which fields stay, which move to `extra`,
    /// which come back from it, and the status the new kind starts in.
    fn plan_kind_change(
        &mut self,
        path: &str,
        it: &ItemState,
        old: &KindSpec,
        to: &str,
    ) -> Option<KindPlan> {
        let at = format!("{path}/set/kind");
        let Some(new) = self.schema.kind(to).cloned() else {
            let ks: Vec<&str> = self
                .schema
                .kinds()
                .iter()
                .map(|k| k.name.as_str())
                .collect();
            self.errp(
                Problem::new(at, "invalid_argument", format!("unknown kind {to:?}"))
                    .fix(format!("kinds: {}", ks.join(", "))),
            );
            return None;
        };
        if new.prefix != old.prefix {
            self.errp(
                Problem::new(
                    at,
                    "invalid_argument",
                    format!(
                        "{} is {}-n and {} is {}-n: a kind change stays within one id prefix",
                        old.name, old.prefix, new.name, new.prefix
                    ),
                )
                .fix("create the new item and link it instead"),
            );
            return None;
        }
        let n0 = self.r.problems.len();
        if let Some(p) = it.parent {
            let pk = self.kind_of(Tgt::Item(p));
            if !new.parent_kinds.contains(&pk) {
                self.err(
                    at.clone(),
                    "invalid_argument",
                    format!(
                        "{} sits under a {pk}, which a {} cannot; move it first",
                        self.id_s(it.id),
                        new.name
                    ),
                );
            }
        }
        let kids: Vec<u64> = self
            .view
            .children
            .get(&it.id)
            .map(|c| c.iter().copied().collect())
            .unwrap_or_default();
        // a voided child is hidden everywhere and cannot be moved, so it
        // never holds a kind change back (FT-642)
        let kids = kids.into_iter().filter(|c| {
            !(self.view.items.get(c).is_some_and(|x| x.voided)
                || self.cur.get(c).is_some_and(|x| x.voided))
        });
        let kids: Vec<u64> = kids.collect();
        for c in kids {
            let ck = self.kind_of(Tgt::Item(c));
            let ok = self
                .schema
                .kind(&ck)
                .is_some_and(|k| k.parent_kinds.contains(&new.name));
            if !ok {
                self.err(
                    at.clone(),
                    "invalid_argument",
                    format!(
                        "child {} is {} {ck}, which cannot sit under {} {}; move it first",
                        self.id_s(c),
                        a_or_an(&ck),
                        a_or_an(&new.name),
                        new.name
                    ),
                );
            }
        }
        if self.r.problems.len() > n0 {
            return None;
        }
        let mut fields = FieldMap::new();
        let mut moved = FieldMap::new();
        let mut extra: FieldMap = it
            .fields
            .get("extra")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut status = None;
        let mut sensitive_stuck: Vec<String> = Vec::new();
        for (k, v) in &it.fields {
            if k == "extra" {
                continue;
            }
            match new.field(k) {
                Some(spec) if check_value(spec, v, path).is_empty() => {
                    fields.insert(k.clone(), v.clone());
                }
                Some(spec) if k == "status" => {
                    // The old status does not fit. Prefer the status the item
                    // held under this kind before (kept in extra.status), else
                    // the kind's mapping (its first status). The old value
                    // stays in extra.status so a change back can restore it.
                    let prior = extra
                        .get("status")
                        .filter(|x| check_value(spec, x, path).is_empty())
                        .cloned();
                    let mapped = prior.or_else(|| {
                        v.as_str()
                            .and_then(|s| self.schema.map_status(old, &new, s))
                            .map(Value::String)
                            .filter(|m| check_value(spec, m, path).is_empty())
                    });
                    match mapped {
                        Some(m) => {
                            status = Some((
                                v.as_str().unwrap_or("").to_owned(),
                                m.as_str().unwrap_or("").to_owned(),
                            ));
                            fields.insert(k.clone(), m);
                            extra.insert("status".into(), v.clone());
                        }
                        None => {
                            moved.insert(k.clone(), v.clone());
                            extra.insert(k.clone(), v.clone());
                        }
                    }
                }
                // not a field of the new kind, or a value that does not fit it
                _ => {
                    // extra is plain: a sensitive value must not land in it
                    if old
                        .field(k)
                        .is_some_and(|f| crate::schema::is_sensitive(&f.ty))
                    {
                        sensitive_stuck.push(k.clone());
                        continue;
                    }
                    moved.insert(k.clone(), v.clone());
                    extra.insert(k.clone(), v.clone());
                }
            }
        }
        for k in &sensitive_stuck {
            self.errp(
                Problem::new(
                    at.clone(),
                    "invalid_argument",
                    format!(
                        "{k} is sensitive and a {} has no place for it; the change would move it into extra, which is not masked",
                        new.name
                    ),
                )
                .fix(format!(
                    "unset {k} in a separate update first (this erases it), or keep a kind that has {k}"
                )),
            );
        }
        if !sensitive_stuck.is_empty() {
            return None;
        }
        let mut restored = Vec::new();
        for (k, v) in extra.clone() {
            if let Some(spec) = new.field(&k)
                && !fields.contains_key(&k)
                && check_value(spec, &v, path).is_empty()
            {
                fields.insert(k.clone(), v);
                extra.remove(&k);
                restored.push(k);
            }
        }
        if !extra.is_empty() {
            fields.insert("extra".into(), Value::Object(extra));
        }
        Some(KindPlan {
            spec: new,
            fields,
            moved,
            restored,
            status,
        })
    }

    /// A void taken back (FT-1003): the item must be voided now, and the
    /// version check is the usual one. Who may is TRON's call.
    fn unvoid(&mut self, i: usize, path: &str, id: u64, expected: Option<u32>) {
        self.add_count("unvoid");
        let at = format!("{path}/id");
        let voided = match self.view.items.get(&id) {
            None => {
                self.errp(
                    Problem::new(
                        &at,
                        "not_found",
                        format!("{} does not exist", self.id_s(id)),
                    )
                    .fix("find {\"text\":\"...\"} to look it up"),
                );
                return;
            }
            Some(it) => it.voided,
        };
        if !voided || self.cur.get(&id).is_some_and(|c| !c.voided) {
            self.err(
                &at,
                "illegal_state",
                format!("{} is not voided", self.id_s(id)),
            );
            return;
        }
        let _ = self.state(id);
        if !self.conflict(id, expected, path, all_fields()) || !self.gate(id, &at) {
            return;
        }
        if let Some(it) = self.view.items.get(&id) {
            self.reads.insert(id, it.version);
        }
        self.cur.get_mut(&id).unwrap().voided = false;
        self.effects.push(Effect::Unvoid { id });
        self.preview
            .push(json!({"i": i, "op": "unvoid", "at": path, "id": self.id_s(id)}));
    }

    fn void(&mut self, i: usize, path: &str, id: u64, expected: Option<u32>, unlink: bool) {
        self.add_count("void");
        if !self.target(id, expected, path, all_fields(), true) {
            return;
        }
        // before the apply that cannot be taken back; TRON keeps one per
        // plan and drops those of an undo's own voids
        self.warnings.push(Warning {
            path: path.to_owned(),
            code: "void_is_final",
            message: "a void hides the item: undo takes it back within 15 minutes (the owner can any time); check the items in the preview first".into(),
            score: None,
            rule: None,
            gem: None,
        });
        let open_children: Vec<String> = self
            .view
            .children
            .get(&id)
            .map(|s| {
                s.iter()
                    .filter(|c| {
                        self.view.is_open(**c) && !self.cur.get(c).is_some_and(|x| x.voided)
                    })
                    .map(|c| self.id_s(*c))
                    .collect()
            })
            .unwrap_or_default();
        if !open_children.is_empty() {
            self.kid_warnings.push((path.to_owned(), id));
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "open_children",
                message: format!(
                    "{} has {} open children ({}); they stay, hidden parent",
                    self.id_s(id),
                    open_children.len(),
                    open_children
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                score: None,
                rule: None,
                gem: None,
            });
        }
        self.cur.get_mut(&id).unwrap().voided = true;
        self.effects.push(Effect::Void { id });
        // links stay stored and are listed as dangling until unlinked
        let live: Vec<(u64, bool, String)> = self
            .view
            .links_out(id)
            .into_iter()
            .chain(self.view.backlinks(id))
            .filter(|r| !self.unlinked.contains(&r.no))
            .map(|r| {
                let row = format!("LK-{} {} {} {}", r.no, r.from, r.ty, r.to);
                (r.no, r.from_text(), row)
            })
            .collect();
        let at = self.preview.len();
        self.preview.push(json!({"i": i, "op": "void", "at": path, "id": self.id_s(id), "open_children": open_children}));
        let mut unlinked = Vec::new();
        let mut dangling = Vec::new();
        for (no, from_text, row) in live {
            // an attachment link goes too: left behind it would dangle in
            // every brief; the file stays stored (FT-1057)
            if unlink {
                // the same recorded unlink as {"op":"unlink","link":"LK-n"},
                // shown as its own preview row (FT-559)
                self.unlink_lk(i, path, no);
                unlinked.push(row);
            } else if !from_text {
                // a text link is derived: hidden with the item, back with it
                dangling.push(row);
            }
        }
        let note = if unlink {
            "hidden, not erased; its links, attachment links included, are removed in this write, each one recorded in history; the files stay stored"
        } else {
            "hidden, not erased; its links stay stored and are listed as dangling until unlinked; void with unlink:true removes them in the same write"
        };
        // the note once per plan, on the first void row that needs it (FT-894)
        let said = self.preview[..at].iter().any(|r| r["note"] == note);
        let mut row = self.preview[at].take();
        // FT-1589: a voided question can no longer be answered
        self.question_gone(path, id, &mut row);
        row["dangling"] = json!(dangling);
        if unlink {
            row["unlinked"] = json!(unlinked);
        }
        if !said {
            row["note"] = json!(note);
        }
        self.preview[at] = row;
    }

    /// When `id` is a question that is being closed or voided, end the waits
    /// its `ask` set and say so in the op's preview `row`.
    fn question_gone(&mut self, path: &str, id: u64, row: &mut Value) {
        let Some(q) = self.schema.questions() else {
            return;
        };
        if self.state(id).is_none_or(|it| it.kind != q.kind) {
            return;
        }
        let (knock, still, kept) = self.end_waits(path, id, &q.kind);
        for (key, rows) in [
            ("knock_ons", knock),
            ("still_waiting", still),
            ("kept", kept),
        ] {
            if !rows.is_empty() {
                row[key] = json!(rows);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tag(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        expected: Option<u32>,
        tags: &[String],
        remove: bool,
        untag: &[String],
    ) {
        let op = if remove { "untag" } else { "tag" };
        self.add_count(op);
        let ok = match expected {
            Some(e) => self.target(
                id,
                Some(e).filter(|e| *e != 0),
                path,
                vec!["/fields/tags".into()],
                true,
            ),
            None => self.target_free(id, path, true),
        };
        if !ok {
            return;
        }
        let it = self.state(id).cloned().unwrap();
        let Some(ks) = self.schema.kind(&it.kind).cloned() else {
            return;
        };
        let spec = ks.field("tags").filter(|f| {
            let mut t = &f.ty;
            while let FieldType::Sensitive(inner) = t {
                t = inner;
            }
            matches!(t, FieldType::TextList { .. } | FieldType::SlugList { .. })
        });
        let Some(spec) = spec else {
            self.errp(
                Problem::new(
                    format!("{path}/id"),
                    "invalid_argument",
                    format!("kind {} has no tags field", ks.name),
                )
                .fix("tags go on kinds that define a tags list"),
            );
            return;
        };
        let have: Vec<Value> = it
            .fields
            .get("tags")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let (add, rem, merged) = merge_tags(&have, tags, remove, untag);
        if add.is_empty() && rem.is_empty() {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: if remove && untag.is_empty() {
                    format!(
                        "{} does not carry {}: nothing to take off",
                        self.id_s(id),
                        if tags.len() == 1 {
                            "that tag"
                        } else {
                            "those tags"
                        }
                    )
                } else {
                    format!("{} already has this tag set", self.id_s(id))
                },
                score: None,
                rule: None,
                gem: None,
            });
            self.preview.push(
                json!({"i": i, "op": op, "at": path, "id": self.id_s(id), "no_change": true}),
            );
            return;
        }
        if !merged.is_empty() {
            let probs = check_value(spec, &Value::Array(merged.clone()), &format!("{path}/tags"));
            if !probs.is_empty() {
                self.r.problems.extend(probs);
                return;
            }
        }
        let c = self.cur.get_mut(&id).unwrap();
        if merged.is_empty() {
            c.fields.remove("tags");
        } else {
            c.fields.insert("tags".into(), Value::Array(merged));
        }
        let tw = self.schema.tag_warnings(self.view, &ks, &add, path);
        self.warnings.extend(tw);
        let nw = self.schema.new_tag_warnings(self.view, &ks, &add, path);
        self.warnings.extend(nw);
        self.effects.push(Effect::Tag {
            id,
            add: add.clone(),
            remove: rem.clone(),
        });
        self.preview.push(
            json!({"i": i, "op": op, "at": path, "id": self.id_s(id), "add": add, "remove": rem}),
        );
    }

    fn mv(&mut self, i: usize, path: &str, id: u64, expected: Option<u32>, parent: &Option<Ref>) {
        self.add_count("move");
        // a closed item may be filed under a parent (FT-1064): the close time
        // and resolution stay
        if !self.target(id, expected, path, vec!["/parent".into()], true) {
            return;
        }
        let it = self.state(id).cloned().unwrap();
        let Some(ks) = self.schema.kind(&it.kind).cloned() else {
            return;
        };
        let mut to = None;
        if let Some(p) = parent {
            let Some(t) = self.resolve(p, &format!("{path}/parent"), i) else {
                return;
            };
            let pk = self.kind_of(t);
            if !ks.parent_kinds.contains(&pk) {
                let msg = if ks.parent_kinds.is_empty() {
                    format!("kind {} cannot have a parent", ks.name)
                } else {
                    format!(
                        "kind {} can only sit under {}",
                        ks.name,
                        ks.parent_kinds.join(" or ")
                    )
                };
                self.err(format!("{path}/parent"), "invalid_argument", msg);
                return;
            }
            // a parent made in this plan can sit under the item too (FT-1583)
            if self.reaches_parent(t, id) {
                self.err(
                    format!("{path}/parent"),
                    "cycle",
                    format!(
                        "moving {} under {} would make it its own ancestor",
                        self.id_s(id),
                        self.name_t(t)
                    ),
                );
                return;
            }
            if let Tgt::Item(pid) = t
                && self.closed(pid)
            {
                // closed by this very plan: the read shows it open (FT-1064)
                let (msg, fix) = if self.closed_from.contains_key(&pid) {
                    (
                        format!("{} is closed earlier in this plan", self.id_s(pid)),
                        "put the move before the close, or choose another parent",
                    )
                } else {
                    (
                        format!("{} is closed", self.id_s(pid)),
                        "reopen it or choose another parent",
                    )
                };
                self.errp(Problem::new(format!("{path}/parent"), "illegal_state", msg).fix(fix));
                return;
            }
            to = Some(t);
        }
        if it.parent.map(Tgt::Item) == to {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!("{} is already there", self.id_s(id)),
                score: None,
                rule: None,
                gem: None,
            });
            self.preview.push(
                json!({"i": i, "op": "move", "at": path, "id": self.id_s(id), "no_change": true}),
            );
            return;
        }
        let from = it.parent.map(|p| self.id_s(p));
        self.cur.get_mut(&id).unwrap().parent =
            to.and_then(|t| if let Tgt::Item(x) = t { Some(x) } else { None });
        self.effects.push(Effect::Move { id, to });
        let sub = self.descendants(id);
        self.preview.push(json!({
            "i": i, "op": "move", "at": path, "id": self.id_s(id), "from_parent": from,
            "to_parent": to.map(|t| self.name_t(t)), "carries_descendants": sub
        }));
    }

    fn reaches_parent(&self, start: Tgt, target: u64) -> bool {
        let mut cur = Some(start);
        let mut guard = 0;
        while let Some(t) = cur {
            if t == Tgt::Item(target) {
                return true;
            }
            guard += 1;
            if guard > 10_000 {
                return true;
            }
            cur = self.parent_of(t);
        }
        false
    }

    /// The link end of a target, for the link checks. A new item has no
    /// number yet: it gets a stand-in far above any real one.
    fn end_ref(&self, t: Tgt) -> Option<LRef> {
        match t {
            Tgt::Item(id) => ref_of_id(id),
            Tgt::New(i) => {
                let prefix = self.schema.kind(&self.new[i].kind)?.prefix.clone();
                Some(LRef::Item {
                    prefix,
                    num: NEW_BASE + i as u64,
                })
            }
        }
    }

    fn link_problems(&mut self, probs: Vec<flynnos_links::LinkProblem>) {
        for p in probs {
            // a new item has a placeholder id: name its handle instead (FT-701)
            let mut message = p.message;
            let mut fix = p.fix;
            for i in 0..self.new.len() {
                if let Some(k) = self.schema.kind(&self.new[i].kind) {
                    let ph = format!("{}-{}", k.prefix, NEW_BASE + i as u64);
                    if message.contains(&ph) || fix.as_deref().is_some_and(|f| f.contains(&ph)) {
                        let name = self.name_t(Tgt::New(i));
                        message = message.replace(&ph, &name);
                        fix = fix.map(|f| f.replace(&ph, &name));
                    }
                }
            }
            let mut pr = Problem::new(p.at, p.code, message);
            if let Some(f) = fix {
                pr = pr.fix(f);
            }
            self.errp(pr);
        }
    }

    /// Is this link already live (or already added earlier in this batch)?
    /// A symmetric type counts both orders.
    fn link_exists(&self, f: Tgt, ty: &str, t: Tgt, ext: Option<&str>) -> bool {
        let symmetric = self.table.get(ty).is_some_and(|r| r.symmetric);
        // the batch's last word on this pair wins: a link added and then
        // unlinked is not there, and can be linked again
        let in_batch = self.effects.iter().rev().find_map(|e| match e {
            Effect::Link {
                from,
                ty: t2,
                to,
                extra,
            } if t2 == ty
                && extra.to_ext.as_deref() == ext
                && ((*from == f && *to == t)
                    || (ext.is_none() && symmetric && *from == t && *to == f)) =>
            {
                Some(true)
            }
            Effect::Unlink { id, ty: t2, to, .. }
                if t2 == ty
                    && ext.is_none()
                    && ((Tgt::Item(*id) == f && Tgt::Item(*to) == t)
                        || (symmetric && Tgt::Item(*id) == t && Tgt::Item(*to) == f)) =>
            {
                Some(false)
            }
            _ => None,
        });
        if let Some(there) = in_batch {
            return there;
        }
        let has = |id: u64, other: u64| {
            self.cur
                .get(&id)
                .or_else(|| self.view.items.get(&id))
                .is_some_and(|s| s.links.iter().any(|l| l.ty == ty && l.to == other))
        };
        match (f, t, ext) {
            (Tgt::Item(fid), _, Some(e)) => {
                let (Some(fr), Ok(er)) = (ref_of_id(fid), LRef::parse(e)) else {
                    return false;
                };
                self.view
                    .links
                    .find(&fr, ty, &er)
                    .is_some_and(|r| !self.unlinked.contains(&r.no))
            }
            (Tgt::Item(fid), Tgt::Item(tid), None) => has(fid, tid) || (symmetric && has(tid, fid)),
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn link(
        &mut self,
        i: usize,
        path: &str,
        from: &Ref,
        expected: Option<u32>,
        ty: &str,
        to: &LinkEnd,
        extra: &LinkExtra,
    ) {
        self.add_count("link");
        let early = flynnos_links::check::check_type(&self.table, path, ty);
        if !early.is_empty() {
            self.link_problems(early);
            return;
        }
        let n0 = self.r.problems.len();
        let f = match from {
            Ref::Id(id) => {
                // an item this same plan closes (open in the store) still
                // takes links: a plan's order must not matter, and a close
                // as duplicate wants its duplicates link (FT-611)
                // a closed item takes links too (FT-1064); a file is not
                // attached to an item this plan closed first: for it the
                // plan's order counts (FT-1005)
                let takes = !(ty == crate::model::ATTACHMENT && self.closed(*id));
                let ok = match expected {
                    Some(e) => self.target(
                        *id,
                        Some(e).filter(|e| *e != 0),
                        path,
                        vec!["/links".into()],
                        takes,
                    ),
                    None => self.target_free(*id, path, takes),
                };
                if ok { Some(Tgt::Item(*id)) } else { None }
            }
            Ref::Handle(_) => self.resolve(from, &format!("{path}/from"), i),
        };
        // the text-link mark is not an attachment's meta: it is taken only
        // for a link the source's own text names
        let marked = extra
            .meta
            .as_ref()
            .is_some_and(flynnos_links::index::is_text_link_meta);
        // the target of a link is referenced, not changed: its version is not read
        let t = match to {
            // an undo puts a text link back on an item voided since; what
            // the text names is checked below
            LinkEnd::Ref(Ref::Id(n))
                if marked && self.view.items.contains_key(n) && !self.there(*n) =>
            {
                Some(Tgt::Item(*n))
            }
            LinkEnd::Ref(r) => self.resolve_r(r, &format!("{path}/to"), i, false),
            // outside the store: nothing to resolve; the source stands in
            LinkEnd::Ext(_) => f,
        };
        let (Some(f), Some(t)) = (f, t) else { return };
        if self.r.problems.len() > n0 {
            return;
        }
        let ext = extra.to_ext.as_deref();
        if ext.is_none() && f == t {
            self.err(path, "cycle", "an item cannot link to itself");
            return;
        }
        let Some(from_ref) = self.end_ref(f) else {
            return;
        };
        let to_ref = match ext {
            Some(e) => match LRef::parse(e) {
                Ok(r) => r,
                Err(m) => {
                    self.err(format!("{path}/to"), "invalid_argument", m.to_string());
                    return;
                }
            },
            None => match self.end_ref(t) {
                Some(r) => r,
                None => return,
            },
        };
        if marked && (ext.is_some() || !self.text_names(f, ty, t)) {
            self.err(
                format!("{path}/meta"),
                "invalid_argument",
                "only a link the item's own text names can say it was made from the text",
            );
            return;
        }
        let probs = flynnos_links::check::check_shape(
            &self.table,
            &self.ns,
            path,
            ty,
            &from_ref,
            &to_ref,
            Extras {
                note: extra.note.as_deref(),
                has_anchor: extra.anchor.is_some(),
                meta_filename: extra
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("filename"))
                    .and_then(Value::as_str),
                has_meta: extra.meta.is_some() && !marked,
            },
        );
        if !probs.is_empty() {
            self.link_problems(probs);
            return;
        }
        if let LRef::Blob(h) = &to_ref
            && !self.view.blobs.contains_key(h)
        {
            self.errp(
                Problem::new(
                    format!("{path}/to"),
                    "not_found",
                    format!("{to_ref} was never uploaded"),
                )
                .fix("upload the file first; attach the blob id it returns"),
            );
            return;
        }
        if let LRef::Blob(h) = &to_ref
            && let Some(m) = self.view.forgotten_refusal(h)
        {
            self.errp(Problem::new(format!("{path}/to"), "invalid_argument", m));
            return;
        }
        if self.link_exists(f, ty, t, ext) {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "no_change",
                message: format!("{} already has this {ty} link", self.name_t(f)),
                score: None,
                rule: None,
                gem: None,
            });
            self.preview
                .push(json!({"i": i, "op": "link", "at": path, "no_change": true}));
            return;
        }
        // two different files of one name on one ticket both stay; on a
        // Codex page the same name is a new version (FT-1005)
        if ty == crate::model::ATTACHMENT
            && let Some(name) = extra
                .meta
                .as_ref()
                .and_then(|m| m.get("filename"))
                .and_then(Value::as_str)
            && let Tgt::Item(fid) = f
            && self
                .view
                .items
                .get(&fid)
                .is_some_and(|x| x.kind != "article")
            && let Some(fr) = ref_of_id(fid)
        {
            let new_to = ext.map(str::to_owned);
            let clash = self.view.links.out_of(&fr).into_iter().any(|l| {
                l.live()
                    && !self.unlinked.contains(&l.no)
                    && l.ty == ty
                    && l.meta
                        .as_ref()
                        .and_then(|m| m.get("filename"))
                        .and_then(Value::as_str)
                        == Some(name)
                    && Some(l.to.to_string()) != new_to
            });
            if clash {
                self.warnings.push(Warning {
                    path: path.to_owned(),
                    code: "same_filename",
                    message: format!(
                        "{} already has a different file named {name}; both stay attached: rename this one (a Codex page takes a same name as a new version)",
                        self.name_t(f)
                    ),
                    score: None,
                    rule: None,
                    gem: None,
                });
            }
        }
        // FT-1012: a blocks link at a closed ticket holds nothing back: a
        // closed blocker blocks nothing, and a closed ticket is not blocked
        if ty == "blocks"
            && let (Tgt::Item(fid), Tgt::Item(tid)) = (f, t)
        {
            for (end, id, what) in [
                ("from", fid, "it blocks nothing until it is reopened"),
                ("to", tid, "it is already done, so nothing is held back"),
            ] {
                if self.view.items.get(&id).is_some_and(|x| x.closed.is_some()) || self.closed(id) {
                    self.warnings.push(Warning {
                        path: format!("{path}/{end}"),
                        code: "blocks_closed",
                        message: format!("{} is closed: {what}", self.id_s(id)),
                        score: None,
                        rule: None,
                        gem: None,
                    });
                }
            }
        }
        if ext.is_none() {
            if let (Tgt::Item(fid), Tgt::Item(tid)) = (f, t) {
                // a symmetric link is stored on the lower end: that end gets
                // the record, so that end's claim gates it and its snapshot
                // changes
                let (src, dst) =
                    if self.table.get(ty).is_some_and(|r| r.symmetric) && to_ref < from_ref {
                        (tid, fid)
                    } else {
                        (fid, tid)
                    };
                if src != fid && !self.gate(src, path) {
                    return;
                }
                let _ = self.state(src);
                if let Some(s) = self.cur.get_mut(&src) {
                    s.links.push(Link {
                        ty: ty.to_owned(),
                        to: dst,
                    });
                }
            } else if let Tgt::New(ni) = f {
                self.new[ni].links.push((ty.to_owned(), t));
            }
            self.lchanges.push(Change::Add {
                at: path.to_owned(),
                from: f,
                ty: ty.to_owned(),
                to: t,
            });
        }
        // a symmetric link's record goes on the lower end (as above)
        let symmetric = ext.is_none() && self.table.get(ty).is_some_and(|r| r.symmetric);
        if let Tgt::Item(src) = if symmetric && to_ref < from_ref { t } else { f } {
            self.link_src.insert(self.effects.len(), src);
        }
        // linked again: a later unlink of this pair is not a repeat
        if let (Tgt::Item(fid), Tgt::Item(tid), None) = (f, t, ext) {
            self.unlinked_pairs.remove(&(fid, ty.to_owned(), tid));
            if symmetric {
                self.unlinked_pairs.remove(&(tid, ty.to_owned(), fid));
            }
        }
        self.effects.push(Effect::Link {
            from: f,
            ty: ty.to_owned(),
            to: t,
            extra: extra.clone(),
        });
        let to_name = match ext {
            Some(e) => e.to_owned(),
            None => self.name_t(t),
        };
        let mut row = json!({"i": i, "op": "link", "at": path, "from": self.name_t(f), "type": ty, "to": to_name});
        if let Some(n) = &extra.note {
            row["note"] = json!(n);
        }
        if ext.is_some() {
            // an attachment of an uploaded file reads as an attach, with
            // its file name, and is checked against the store (FT-995)
            let known_blob = ty == crate::model::ATTACHMENT
                && ext.is_some_and(|e| match LRef::parse(e) {
                    Ok(LRef::Blob(h)) => self.view.blobs.contains_key(&h),
                    _ => false,
                });
            if ty == crate::model::ATTACHMENT && extra.to_ext.is_some() {
                row["op"] = json!("attach");
                if let Some(f) = extra
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("filename"))
                    .and_then(Value::as_str)
                {
                    row["filename"] = json!(f);
                }
            }
            if !known_blob {
                row["unverified"] = json!(true);
            }
        }
        // the name an attach will show the file under (FT-783)
        if ty == crate::model::ATTACHMENT
            && let Some(n) = extra
                .meta
                .as_ref()
                .and_then(|m| m.get("filename"))
                .and_then(Value::as_str)
        {
            row["filename"] = json!(n);
        }
        self.preview.push(row);
    }

    fn unlink(&mut self, i: usize, path: &str, id: u64, expected: Option<u32>, ty: &str, to: u64) {
        self.add_count("unlink");
        // links are records with no version of their own; a version sent for
        // the source item is checked, as for a link, never ignored (FT-610)
        let ok = match expected.filter(|e| *e != 0) {
            Some(e) => self.target(id, Some(e), path, vec!["/links".into()], true),
            None => self.target_free(id, path, true),
        };
        if !ok {
            return;
        }
        let symmetric = self.table.get(ty).is_some_and(|r| r.symmetric);
        // the same unlink twice in one plan is one unlink (FT-971)
        if self.unlinked_pairs.contains(&(id, ty.to_owned(), to))
            || (symmetric && self.unlinked_pairs.contains(&(to, ty.to_owned(), id)))
        {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "duplicate_op",
                message: format!(
                    "{} {ty} {} is already removed by an earlier op of this plan; this one does nothing",
                    self.id_s(id),
                    self.id_s(to)
                ),
                score: None,
                rule: None,
                gem: None,
            });
            return;
        }
        let has = self
            .cur
            .get(&id)
            .is_some_and(|s| s.links.iter().any(|l| l.ty == ty && l.to == to));
        // a symmetric link is stored once, in the order of the two ids
        let reversed = !has
            && symmetric
            && self
                .cur
                .get(&to)
                .or_else(|| self.view.items.get(&to))
                .is_some_and(|s| s.links.iter().any(|l| l.ty == ty && l.to == id));
        if !has && !reversed {
            self.err(
                path,
                "not_found",
                format!("{} has no {ty} link to {}", self.id_s(id), self.id_s(to)),
            );
            return;
        }
        let (src, dst) = if reversed { (to, id) } else { (id, to) };
        // the record sits on `src`: that end's claim gates it too
        if reversed && self.view.items.contains_key(&src) && !self.gate(src, path) {
            return;
        }
        let _ = self.state(src);
        if let Some(s) = self.cur.get_mut(&src) {
            s.links.retain(|l| !(l.ty == ty && l.to == dst));
        }
        self.lchanges.push(Change::Remove {
            at: path.to_owned(),
            from: Tgt::Item(src),
            ty: ty.to_owned(),
            to: Tgt::Item(dst),
        });
        // name the record this removes, when it is stored already (FT-971)
        let found = ref_of_id(src).and_then(|r| {
            self.view
                .links
                .out_of(&r)
                .into_iter()
                .find(|l| {
                    l.live()
                        && !self.unlinked.contains(&l.no)
                        && l.ty == ty
                        && id_of_ref(&l.to) == Some(dst)
                })
                .map(|l| (l.no, l.display()))
        });
        self.unlinked_pairs.insert((id, ty.to_owned(), to));
        if let Some((no, _)) = &found {
            self.unlinked.insert(*no);
        }
        let lk = found.map(|(_, d)| d);
        self.link_src.insert(self.effects.len(), src);
        self.effects.push(Effect::Unlink {
            id,
            ty: ty.to_owned(),
            to,
            lk: None,
        });
        let mut row = json!({"i": i, "op": "unlink", "at": path, "id": self.id_s(id), "type": ty, "to": self.id_s(to)});
        if let Some(lk) = lk {
            row["link"] = json!(lk);
        }
        self.preview.push(row);
    }

    /// Remove a link by its record. Needs no version: links are immutable,
    /// so `LK-n` names exactly one thing. A link whose end was voided can be
    /// removed too; that is how a dangling link is cleared.
    /// `detach`: the unlink of an `attachment` link record. Any other link
    /// type is refused (that is what `unlink` is for).
    fn detach(&mut self, i: usize, path: &str, no: u64) {
        if let Some(rec) = self.view.links.get(no)
            && rec.ty != crate::model::ATTACHMENT
        {
            self.errp(
                Problem::new(
                    format!("{path}/link"),
                    "invalid_argument",
                    format!("LK-{no} is a {} link, not an attachment", rec.ty),
                )
                .fix(format!("use {{\"op\":\"unlink\",\"link\":\"LK-{no}\"}}")),
            );
            return;
        }
        let before = self.preview.len();
        self.unlink_lk(i, path, no);
        for row in &mut self.preview[before..] {
            row["op"] = json!("detach");
        }
    }

    /// `detach` by the item and the file (FT-995): find the one live
    /// attachment of `id` that holds `blob` (or is named `filename`) and
    /// detach it. Two matches by filename are refused with their LK ids.
    fn detach_file(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        blob: Option<&str>,
        filename: Option<&str>,
    ) {
        if !self.view.items.contains_key(&id) {
            self.errp(Problem::new(
                format!("{path}/id"),
                "not_found",
                format!("{} does not exist", self.id_s(id)),
            ));
            return;
        }
        let found: Vec<u64> = ref_of_id(id)
            .map(|r| {
                self.view
                    .links
                    .out_of(&r)
                    .into_iter()
                    .filter(|l| {
                        l.live()
                            && l.ty == crate::model::ATTACHMENT
                            && !self.unlinked.contains(&l.no)
                            && blob.is_none_or(|b| l.to.to_string() == b)
                            && filename.is_none_or(|f| {
                                l.meta
                                    .as_ref()
                                    .and_then(|m| m.get("filename"))
                                    .and_then(Value::as_str)
                                    == Some(f)
                            })
                    })
                    .map(|l| l.no)
                    .collect()
            })
            .unwrap_or_default();
        let what = blob.or(filename).unwrap_or("that file");
        match found.as_slice() {
            [] => self.errp(
                Problem::new(
                    format!("{path}/id"),
                    "not_found",
                    format!("{} has no attachment {what}", self.id_s(id)),
                )
                .fix("get the item: its attachments list each LK id; or detach by link"),
            ),
            [one] => self.detach(i, path, *one),
            many => {
                let lks: Vec<String> = many.iter().map(|n| format!("LK-{n}")).collect();
                self.errp(
                    Problem::new(
                        format!("{path}/id"),
                        "invalid_argument",
                        format!(
                            "{} has {} attachments matching {what}: {}",
                            self.id_s(id),
                            many.len(),
                            lks.join(", ")
                        ),
                    )
                    .fix("detach one by its link, {\"op\":\"detach\",\"link\":\"LK-n\"}"),
                );
            }
        }
    }

    /// `revise`: detach `no` and attach `blob` in its place, if `no` still
    /// holds `from`.
    fn revise(&mut self, i: usize, path: &str, no: u64, from: &str, blob: &str) {
        let n0 = self.r.problems.len();
        let live = self
            .view
            .links
            .get(no)
            .filter(|r| r.live() && !self.unlinked.contains(&no))
            .cloned();
        if let Some(rec) = &live
            && rec.ty == crate::model::ATTACHMENT
            && rec.to.to_string() != from
        {
            self.errp(
                Problem::new(
                    format!("{path}/from"),
                    "conflict",
                    format!(
                        "LK-{no} now holds {}, not {from}: the file changed since it was read",
                        rec.to
                    ),
                )
                .fix("read the file again and make the edit on the current version"),
            );
            return;
        }
        // phase 1 revises text with text: the new version must be the same
        // kind of file as the one it replaces
        let mime = |b: &str| match LRef::parse(b) {
            Ok(LRef::Blob(h)) => self.view.blobs.get(&h).map(|x| x.mime.clone()),
            _ => None,
        };
        if let (Some(old), Some(new)) = (mime(from), mime(blob))
            && (old != "text/plain" || new != "text/plain")
        {
            self.errp(
                Problem::new(
                    format!("{path}/blob"),
                    "invalid_argument",
                    format!("revise replaces text with text for now; this is {old} to {new}"),
                )
                .fix("attach the new file with attach (and detach the old one) instead"),
            );
            return;
        }
        if let Some(rec) = &live
            && id_of_ref(&rec.from).is_none()
        {
            self.errp(Problem::new(
                format!("{path}/link"),
                "invalid_argument",
                format!("LK-{no} is not attached to an item"),
            ));
            return;
        }
        let before = self.preview.len();
        // refuses a removed, missing or non-attachment link
        self.detach(i, path, no);
        let Some(rec) = live else { return };
        if self.r.problems.len() > n0 {
            return;
        }
        let Some(item) = id_of_ref(&rec.from) else {
            return;
        };
        let extra = LinkExtra {
            to_ext: Some(blob.to_owned()),
            note: rec.note.clone(),
            anchor: rec.anchor.clone(),
            meta: rec.meta.clone(),
        };
        self.link(
            i,
            path,
            &Ref::Id(item),
            None,
            crate::model::ATTACHMENT,
            &LinkEnd::Ext(blob.to_owned()),
            &extra,
        );
        for row in &mut self.preview[before..] {
            row["op"] = json!("revise");
            row["revises"] = json!(from);
        }
    }

    fn unlink_lk(&mut self, i: usize, path: &str, no: u64) {
        self.add_count("unlink");
        let at = format!("{path}/link");
        // the same LK twice in one plan is one unlink (FT-971)
        if self.unlinked.contains(&no) {
            self.warnings.push(Warning {
                path: at,
                code: "duplicate_op",
                message: format!("LK-{no} is already removed by an earlier op of this plan; this one does nothing"),
                score: None,
                rule: None,
                gem: None,
            });
            return;
        }
        let Some(rec) = self
            .view
            .links
            .get(no)
            .filter(|r| r.live() && !self.unlinked.contains(&no))
            .cloned()
        else {
            // A link that was made and is gone (removed by another writer, or
            // earlier in this batch) is a conflict, like the same unlink at
            // commit; a number that never was a link is not found.
            let was = self.view.links.get(no).is_some() || self.unlinked.contains(&no);
            self.errp(
                Problem::new(
                    at,
                    if was { "conflict" } else { "not_found" },
                    if was {
                        format!("link LK-{no} is already removed")
                    } else {
                        format!("link LK-{no} does not exist")
                    },
                )
                .fix("get the item (any view): its links list each LK id, under lk"),
            );
            return;
        };
        let Some(fid) = id_of_ref(&rec.from) else {
            return;
        };
        if self.view.items.contains_key(&fid) && !self.gate(fid, &at) {
            return;
        }
        self.unlinked.insert(no);
        let tid = id_of_ref(&rec.to);
        if let Some(tid) = tid {
            let _ = self.state(fid);
            if let Some(s) = self.cur.get_mut(&fid) {
                s.links.retain(|l| !(l.ty == rec.ty && l.to == tid));
            }
            self.lchanges.push(Change::Remove {
                at: path.to_owned(),
                from: Tgt::Item(fid),
                ty: rec.ty.clone(),
                to: Tgt::Item(tid),
            });
        }
        self.link_src.insert(self.effects.len(), fid);
        self.effects.push(Effect::Unlink {
            id: fid,
            ty: rec.ty.clone(),
            to: tid.unwrap_or(0),
            lk: crate::ids::make_id(flynnos_links::LINK_PREFIX, no),
        });
        self.preview.push(json!({"i": i, "op": "unlink", "at": path, "link": format!("LK-{no}"), "from": rec.from.to_string(), "type": rec.ty, "to": rec.to.to_string()}));
    }

    /// The checks that judge the batch's net effect on the links: a loop in
    /// an acyclic type (each added edge on a loop is reported at its own
    /// op), and the cardinality of each type. Pure functions of
    /// `flynnos-links` over the links as they stood before the batch.
    fn finish_links(&mut self) {
        if self.lchanges.is_empty() {
            return;
        }
        let probs = {
            let base_out = |ty: &str, n: &Tgt| -> Vec<Tgt> {
                match n {
                    Tgt::Item(id) => self
                        .base_items
                        .get(id)
                        .or_else(|| self.view.items.get(id))
                        .map(|s| {
                            s.links
                                .iter()
                                .filter(|l| l.ty == ty)
                                .map(|l| Tgt::Item(l.to))
                                .collect()
                        })
                        .unwrap_or_default(),
                    Tgt::New(i) => self
                        .base_new
                        .get(*i)
                        .map(|ls| {
                            ls.iter()
                                .filter(|(t, _)| t == ty)
                                .map(|(_, to)| *to)
                                .collect()
                        })
                        .unwrap_or_default(),
                }
            };
            let base_in = |ty: &str, n: &Tgt| -> Vec<Tgt> {
                match n {
                    Tgt::Item(id) => self
                        .view
                        .inbound
                        .get(id)
                        .map(|s| {
                            s.iter()
                                .filter(|(t, _)| t == ty)
                                .map(|(_, f)| Tgt::Item(*f))
                                .collect()
                        })
                        .unwrap_or_default(),
                    Tgt::New(_) => Vec::new(),
                }
            };
            let name = |t: &Tgt| self.name_t(*t);
            flynnos_links::check::check_batch(
                &self.table,
                &base_out,
                &base_in,
                &self.lchanges,
                &name,
            )
        };
        self.link_problems(probs);
    }

    /// What a done close writes into `known` (how the outcome is known), for
    /// a kind that has the field; `None` when nothing is to be written. A
    /// caller only ever says so (`said`; the owner `confirmed`): a stronger
    /// word the caller typed is written back as that, with a warning. What
    /// FlynnOS settled since the last reopen is kept, and what Flynn wrote is
    /// never rewritten (TK-019 warns at the write that types a word).
    fn known_at_close(
        &mut self,
        path: &str,
        id: u64,
        resolution: &Option<String>,
    ) -> Option<Value> {
        if resolution.as_deref() != Some("done") {
            return None;
        }
        let it = self.cur.get(&id)?;
        self.schema.kind(&it.kind)?.field("known")?;
        let held = it.fields.get("known").cloned();
        // who wrote the value the ledger holds, when no earlier step of this
        // plan changed it, and whether a reopen came after (this plan's own
        // reopen included)
        let stored = self.view.items.get(&id);
        let mut reopened = stored.is_some_and(|s| s.closed.is_some());
        let writer = stored
            .filter(|s| s.fields.get("known") == held.as_ref())
            .and_then(|s| {
                for h in s.history.iter().rev() {
                    match &h.ev {
                        crate::model::Event::Reopened { .. } => {
                            reopened = true;
                            continue;
                        }
                        crate::model::Event::Created { fields, .. }
                            if fields.contains_key("known") => {}
                        crate::model::Event::Patched { set, .. }
                        | crate::model::Event::KindChanged { set, .. }
                            if set.contains_key("known") => {}
                        _ => continue,
                    }
                    let blob = &self.view.journal.get(&h.meta.rc)?.blob;
                    let get = |k: &str| blob.get(k).and_then(Value::as_str);
                    return Some((get("role")?, get("channel")));
                }
                None
            });
        if let Some((role, channel)) = writer {
            let flynn = role == "owner" || (role == "human" && channel == Some("web"));
            if !reopened && ((flynn && !self.owner) || role == "connector") {
                return None;
            }
        }
        let how = if self.owner { "confirmed" } else { "said" };
        let mut new = serde_json::Map::new();
        new.insert("how".into(), Value::String(how.into()));
        if let Some(r) = held.as_ref().and_then(|k| k.get("ref")) {
            new.insert("ref".into(), r.clone());
        }
        let new = Value::Object(new);
        if held.as_ref() == Some(&new) {
            return None;
        }
        let typed = held
            .as_ref()
            .and_then(|k| k.get("how"))
            .and_then(Value::as_str);
        // a value FlynnOS wrote before a reopen is only stale, not typed
        let from_flynnos = writer.is_some_and(|(role, _)| role == "connector");
        if !self.owner && !from_flynnos && typed.is_some_and(|t| t != "said") {
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "how_is_the_servers",
                message: format!(
                    "{} closes with known how said, not {}: a caller only says so; FlynnOS writes ran and seen, and confirmed is Flynn's",
                    self.id_s(id),
                    typed.unwrap_or_default()
                ),
                score: None,
                rule: None,
                gem: None,
            });
        }
        Some(new)
    }

    fn close(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        expected: Option<u32>,
        resolution_in: &Option<String>,
        status: &Option<String>,
    ) {
        self.add_count("close");
        if !self.target(id, expected, path, close_wants(), false) {
            return;
        }
        // the kind decides the status the close lands in and the resolution
        let mut resolution = resolution_in.clone();
        let mut status_set: Option<(Option<Value>, String)> = None;
        if let Some(it) = self.state(id).cloned()
            && let Some(ks) = self.schema.kind(&it.kind).cloned()
        {
            // FT-798: "done" or "closed" names the kind's own done status
            let status = status
                .as_ref()
                .map(|w| self.schema.status_word(&ks, w).unwrap_or_else(|| w.clone()));
            match self.schema.close_status(
                &ks,
                &it.fields,
                resolution_in.as_deref(),
                status.as_deref(),
            ) {
                Err(mut p) => {
                    p.path = if p.path.is_empty() {
                        path.to_owned()
                    } else {
                        format!("{path}/{}", p.path)
                    };
                    self.errp(p);
                    return;
                }
                Ok(Some((st, res))) => {
                    // FT-1058: a bare close lands on the kind's first done
                    // status; when that word claims something the close
                    // cannot show (an idea "promoted", a purchase
                    // "received"), say so
                    if status.is_none()
                        && resolution_in.is_none()
                        && !matches!(st.as_str(), "done" | "fixed" | "answered")
                    {
                        self.warnings.push(Warning {
                            path: path.to_owned(),
                            code: "close_status_picked",
                            message: format!(
                                "{} closes with status {st}, the {} kind's done status, because no status or resolution was sent; if {st} is not what happened, send status (the {} statuses are in get @kinds) or resolution wont_do, duplicate or obsolete",
                                self.id_s(id),
                                ks.name,
                                ks.name
                            ),
                            score: None,
                            rule: None,
                            gem: None,
                        });
                    }
                    resolution = Some(res);
                    if it.fields.get("status").and_then(Value::as_str) != Some(st.as_str()) {
                        status_set = Some((it.fields.get("status").cloned(), st));
                    }
                }
                Ok(None) => {}
            }
        } else if status.is_some() {
            self.err(
                format!("{path}/status"),
                "invalid_argument",
                "this kind has no statuses to close into",
            );
            return;
        }
        let resolution = &resolution;
        let open_children: Vec<String> = self
            .view
            .children
            .get(&id)
            .map(|s| {
                s.iter()
                    .filter(|c| self.view.is_open(**c) && !self.closed(**c))
                    .map(|c| self.id_s(*c))
                    .collect()
            })
            .unwrap_or_default();
        if !open_children.is_empty() {
            self.kid_warnings.push((path.to_owned(), id));
            self.warnings.push(Warning {
                path: path.to_owned(),
                code: "open_children",
                message: format!(
                    "{} has {} open children ({}); they stay open",
                    self.id_s(id),
                    open_children.len(),
                    open_children
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                score: None,
                rule: None,
                gem: None,
            });
        }
        // dependants that become unblocked
        let mut unblocks = Vec::new();
        for l in self
            .view
            .items
            .get(&id)
            .map(|x| x.links.clone())
            .unwrap_or_default()
        {
            if l.ty == "blocks" && self.view.is_open(l.to) && !self.closed(l.to) {
                let others = self
                    .view
                    .open_blockers(l.to)
                    .into_iter()
                    .filter(|b| *b != id)
                    .count();
                if others == 0 {
                    unblocks.push(self.id_s(l.to));
                }
            }
        }
        // the status it had just before this close, for a reopen later in
        // the plan (FT-769): a status set earlier in the plan counts
        let had = self
            .cur
            .get(&id)
            .and_then(|c| c.fields.get("status"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.closed_from.insert(id, had);
        let known = self.known_at_close(path, id, resolution);
        if let Some((_, st)) = &status_set {
            let ks = self
                .cur
                .get(&id)
                .and_then(|c| self.schema.kind(&c.kind))
                .cloned();
            let mut set = FieldMap::new();
            set.insert("status".into(), Value::String(st.clone()));
            // a closed ticket waits on nothing
            let mut unset = Vec::new();
            if let Some(ks) = &ks {
                let mut f = self.cur[&id].fields.clone();
                if self.clear_stale_wait(ks, &mut f, &set, &[]) {
                    unset.push("waiting_on".to_owned());
                }
            }
            let c = self.cur.get_mut(&id).unwrap();
            c.fields.insert("status".into(), Value::String(st.clone()));
            for u in &unset {
                c.fields.remove(u);
            }
            if let Some(k) = &known {
                c.fields.insert("known".into(), k.clone());
                set.insert("known".into(), k.clone());
            }
            self.effects.push(Effect::Patch { id, set, unset });
        } else if let Some(k) = known {
            self.cur
                .get_mut(&id)
                .unwrap()
                .fields
                .insert("known".into(), k.clone());
            let set = FieldMap::from_iter([("known".to_owned(), k)]);
            self.effects.push(Effect::Patch {
                id,
                set,
                unset: Vec::new(),
            });
        }
        self.cur.get_mut(&id).unwrap().closed = Some(crate::model::Closed {
            resolution: resolution.clone(),
            t: self.now,
            agent: String::new(),
        });
        self.effects.push(Effect::Close {
            id,
            resolution: resolution.clone(),
        });
        let mut row = json!({"i": i, "op": "close", "at": path, "id": self.id_s(id), "resolution": resolution, "open_children": open_children, "unblocks": unblocks});
        if let Some((from, to)) = status_set {
            row["status"] = json!({"from": from, "to": to});
        }
        // FT-1589: a question closed any way ends the waits it set
        self.question_gone(path, id, &mut row);
        self.preview.push(row);
    }

    fn reopen(
        &mut self,
        i: usize,
        path: &str,
        id: u64,
        expected: Option<u32>,
        status: &Option<String>,
    ) {
        self.add_count("reopen");
        if !self.exists(id, &format!("{path}/id"))
            || !self.conflict(id, expected, path, close_wants())
        {
            return;
        }
        if !self.closed(id) {
            self.err(
                format!("{path}/id"),
                "illegal_state",
                format!("{} is not closed", self.id_s(id)),
            );
            return;
        }
        let it = self.state(id).cloned();
        let ks = it
            .as_ref()
            .and_then(|it| self.schema.kind(&it.kind))
            .cloned();
        let open = ks
            .as_ref()
            .map(|k| self.schema.reopen_statuses(k))
            .unwrap_or_default();
        // a status the caller names must be one reopen can land on (FT-623)
        if let Some(st) = status
            && !open.contains(st)
        {
            let kind = it.as_ref().map(|x| x.kind.as_str()).unwrap_or("item");
            let p = Problem::new(
                format!("{path}/status"),
                "invalid_argument",
                format!("{st:?} is not a status a {kind} can be reopened into"),
            );
            self.errp(if open.is_empty() {
                p.fix(format!("a {kind} keeps no status: drop status"))
            } else {
                p.fix(format!(
                    "status one of {}; to make it wait, add an update with status and waiting_on",
                    open.join(", ")
                ))
            });
            return;
        }
        if !self.gate(id, &format!("{path}/id")) {
            return;
        }
        self.cur.get_mut(&id).unwrap().closed = None;
        self.effects.push(Effect::Reopen { id });
        let mut row = json!({"i": i, "op": "reopen", "at": path, "id": self.id_s(id)});
        // a reopened "done" was wrong: `confirmed` goes with it, and only
        // Flynn's own close sets it again
        let unconfirmed = it
            .as_ref()
            .and_then(|it| it.fields.get("known"))
            .filter(|k| k.get("how").and_then(Value::as_str) == Some("confirmed"))
            .cloned()
            .map(|mut k| {
                k["how"] = json!("said");
                k
            });
        // back to the named status, else the open status it had before the
        // close, else the kind's own reopen status
        let target = status
            .clone()
            .or_else(|| self.status_before_close(id).filter(|s| open.contains(s)))
            .or_else(|| {
                let (it, ks) = (it.as_ref()?, ks.as_ref()?);
                self.schema.reopen_status(ks, &it.fields)
            });
        let mut set = FieldMap::new();
        if let Some(it) = it
            && let Some(st) = target
            && it.fields.get("status").and_then(Value::as_str) != Some(st.as_str())
        {
            let from = it.fields.get("status").cloned();
            set.insert("status".into(), Value::String(st.clone()));
            row["status"] = json!({"from": from, "to": st});
        }
        if let Some(k) = unconfirmed {
            set.insert("known".into(), k);
        }
        if !set.is_empty() {
            self.cur.get_mut(&id).unwrap().fields.extend(set.clone());
            self.effects.push(Effect::Patch {
                id,
                set,
                unset: Vec::new(),
            });
        }
        self.preview.push(row);
    }

    /// The status `id` had just before its last close: the stored status
    /// when the close is only in this plan, else the `before` of the status
    /// change written with the close (none when the close kept the status).
    fn status_before_close(&self, id: u64) -> Option<String> {
        use crate::model::Event;
        if let Some(had) = self.closed_from.get(&id) {
            return had.clone();
        }
        let it = self.view.items.get(&id)?;
        let status = |m: &FieldMap| m.get("status").and_then(Value::as_str).map(str::to_owned);
        if it.closed.is_none() {
            return status(&it.fields);
        }
        let rc = it
            .history
            .iter()
            .rev()
            .find(|h| matches!(h.ev, Event::Closed { .. }))?
            .meta
            .rc;
        it.history.iter().rev().find_map(|h| match &h.ev {
            Event::Patched { set, before, .. } if h.meta.rc == rc && set.contains_key("status") => {
                status(before)
            }
            _ => None,
        })
    }

    /// `ask` (tickets spec §8.2): a question that `blocks` each `on` ticket;
    /// each of them that is open and can wait is set to its waiting status
    /// with `waiting_on = owner`, in the same batch. The status each had is
    /// kept by the ledger (the patch's `before`), for the answer.
    fn ask(
        &mut self,
        i: usize,
        path: &str,
        fields: &FieldMap,
        on: &[u64],
        handle: &Option<String>,
    ) {
        let Some(q) = self.schema.questions() else {
            return;
        };
        let n0 = self.r.problems.len();
        for (k, id) in on.iter().enumerate() {
            // located at the op's `on`, and the version it was read at kept
            let _ = self.exists(*id, &format!("{path}/on/{k}"));
        }
        if self.r.problems.len() > n0 {
            return;
        }
        let mut f = fields.clone();
        f.insert("status".into(), json!(q.asked));
        // FT-1011: the question takes the category and parent of the first
        // ticket it is about, unless it names its own
        let first = on.first().and_then(|id| self.state(*id)).cloned();
        let qks = self.schema.kind(&q.kind).cloned();
        if let (Some(t), Some(qks)) = (&first, &qks)
            && qks.field("category").is_some()
            && !f.contains_key("category")
            && let Some(c) = t.fields.get("category")
            && c.as_str().is_some_and(|code| self.live_category(code))
        {
            f.insert("category".into(), c.clone());
        }
        // a closed parent would refuse the ask: then the question has none
        let parent = first
            .as_ref()
            .and_then(|t| t.parent)
            .filter(|p| !self.closed(*p))
            .map(Ref::Id);
        let links: Vec<(String, Ref)> = on
            .iter()
            .map(|id| ("blocks".to_owned(), Ref::Id(*id)))
            .collect();
        self.create(i, path, &q.kind, &f, &parent, &links, handle, &None);
        // a link problem points at the ticket it is about
        let links_at = format!("{path}/links/");
        for p in &mut self.r.problems[n0..] {
            if let Some(rest) = p.path.strip_prefix(&links_at) {
                let k = rest.split('/').next().unwrap_or("0");
                p.path = format!("{path}/on/{k}");
            }
        }
        if self.r.problems.len() > n0 {
            return;
        }
        let mut waits = Vec::new();
        for (k, id) in on.iter().enumerate() {
            let at = format!("{path}/on/{k}");
            let Some(it) = self.state(*id).cloned() else {
                continue;
            };
            if it.closed.is_some() {
                continue;
            }
            let Some(ks) = self.schema.kind(&it.kind).cloned() else {
                continue;
            };
            let Some(ws) = self.schema.waiting_status(&ks) else {
                continue;
            };
            if ks.field("waiting_on").is_none() {
                continue;
            }
            let mut set = FieldMap::new();
            if it.fields.get("status").and_then(Value::as_str) != Some(ws.as_str()) {
                set.insert("status".into(), json!(ws));
            }
            // FT-1011: a waiting_on it replaces is named in the preview
            let replaced = it
                .fields
                .get("waiting_on")
                .and_then(Value::as_str)
                .filter(|w| *w != WAITING_OWNER)
                .map(str::to_owned);
            if it.fields.get("waiting_on").and_then(Value::as_str) != Some(WAITING_OWNER) {
                set.insert("waiting_on".into(), json!(WAITING_OWNER));
            }
            if set.is_empty() {
                waits.push(json!({"id": self.id_s(*id), "already_waiting": WAITING_OWNER}));
                continue;
            }
            if !self.gate(*id, &at) {
                continue;
            }
            let probs = validate_fields(self.schema, &ks, &set, &at, false);
            if !probs.is_empty() {
                self.r.problems.extend(probs);
                continue;
            }
            let from = it.fields.get("status").cloned().unwrap_or(Value::Null);
            let c = self.cur.get_mut(id).unwrap();
            for (fk, v) in &set {
                c.fields.insert(fk.clone(), v.clone());
            }
            self.effects.push(Effect::Patch {
                id: *id,
                set: set.clone(),
                unset: vec![],
            });
            let mut row = json!({"id": self.id_s(*id), "status": {"from": from, "to": ws}, "waiting_on": WAITING_OWNER,
                "text": format!("{} {}→{}({WAITING_OWNER})", self.id_s(*id), from.as_str().unwrap_or("-"), ws)});
            if let Some(old) = replaced {
                row["waiting_on_was"] = json!(old);
                row["text"] = json!(format!(
                    "{}; waiting_on was {old:?} and is replaced",
                    row["text"].as_str().unwrap_or("")
                ));
            }
            waits.push(row);
        }
        if !waits.is_empty() {
            self.preview
                .push(json!({"i": i, "op": "ask", "at": path, "waiting": waits}));
        }
    }

    /// Is `code` a category an item may carry now (FT-1011): `unsorted`, or
    /// a category record that is neither voided nor archived.
    fn live_category(&self, code: &str) -> bool {
        code == "unsorted"
            || self.view.items.values().any(|c| {
                c.kind == "category"
                    && !c.voided
                    && c.fields.get("code").and_then(Value::as_str) == Some(code)
                    && c.fields.get("archived").and_then(Value::as_bool) != Some(true)
            })
    }

    /// `answer` (tickets spec §8.2.1): set the answer, close the question
    /// as answered and, in the same batch, for each ticket it `blocks` that
    /// waits on the owner because of an `ask`: unset `waiting_on` and put
    /// the status back to the one before the ask (from the ledger; the
    /// kind's first todo status if there is none). A ticket another open
    /// question still blocks stays waiting; one set to wait on the owner by
    /// hand is not touched. Every knock-on is in the preview. The knock-ons
    /// are not stopped by a claim on the ticket: the answer is the owner's
    /// (TRON checks), and the owner beats claims.
    fn answer(&mut self, i: usize, path: &str, id: u64, expected: Option<u32>, answer: &Value) {
        self.add_count("answer");
        let Some(q) = self.schema.questions() else {
            return;
        };
        // owner only, wherever the op sits (a for_each template too); the
        // role is the one TRON verified, never anything in the request
        if !self.owner {
            self.errp(
                Problem::new(
                    format!("{path}/op"),
                    "not_permitted",
                    "op answer is for the owner (the owner's words, verbatim)",
                )
                .fix("only the owner answers a question; comment on it instead"),
            );
            return;
        }
        let wanted = vec![
            "/fields/answer".to_owned(),
            "/fields/status".to_owned(),
            "/closed".to_owned(),
        ];
        if !self.target(id, expected, path, wanted, false) {
            return;
        }
        let it = self.state(id).cloned().unwrap();
        if it.kind != q.kind {
            self.errp(
                Problem::new(
                    format!("{path}/id"),
                    "invalid_argument",
                    format!("{} is a {}, not a {}", self.id_s(id), it.kind, q.kind),
                )
                .fix("answer a question; to change another item use update"),
            );
            return;
        }
        let Some(ks) = self.schema.kind(&q.kind).cloned() else {
            return;
        };
        let mut set = FieldMap::new();
        set.insert("answer".into(), answer.clone());
        set.insert("status".into(), json!(q.answered));
        let probs = validate_fields(self.schema, &ks, &set, path, false);
        if !probs.is_empty() {
            self.r.problems.extend(probs);
            return;
        }
        let mut eff = FieldMap::new();
        for (k, v) in &set {
            if it.fields.get(k) != Some(v) {
                eff.insert(k.clone(), v.clone());
            }
        }
        let from = it.fields.get("status").cloned().unwrap_or(Value::Null);
        {
            let c = self.cur.get_mut(&id).unwrap();
            for (k, v) in &set {
                c.fields.insert(k.clone(), v.clone());
            }
            c.closed = Some(crate::model::Closed {
                resolution: Some("done".into()),
                t: self.now,
                agent: String::new(),
            });
        }
        if !eff.is_empty() {
            self.effects.push(Effect::Patch {
                id,
                set: eff,
                unset: vec![],
            });
        }
        self.effects.push(Effect::Close {
            id,
            resolution: Some("done".into()),
        });
        let mut knock = vec![
            json!({"id": self.id_s(id), "status": {"from": from, "to": q.answered},
            "text": format!("{} {}→{}", self.id_s(id), from.as_str().unwrap_or("-"), q.answered)}),
        ];
        let (after, still, kept) = self.end_waits(path, id, &q.kind);
        knock.extend(after);
        let mut row = json!({"i": i, "op": "answer", "at": path, "id": self.id_s(id), "from_version": format!("v:{}", expected.unwrap_or(0)),
            "answer": answer, "knock_ons": knock});
        if !still.is_empty() {
            row["still_waiting"] = json!(still);
        }
        if !kept.is_empty() {
            row["kept"] = json!(kept);
        }
        self.preview.push(row);
    }

    /// The knock-on of question `id` ending (answered, closed by any path,
    /// or voided): each ticket it was asked on that waits on the owner
    /// because of an `ask` stops waiting, unless another open question still
    /// blocks it. Returns the preview's rows: what changed, what still
    /// waits, and what was set to wait by hand.
    fn end_waits(
        &mut self,
        path: &str,
        id: u64,
        qkind: &str,
    ) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let mut knock = Vec::new();
        let mut still = Vec::new();
        let mut kept = Vec::new();
        // the tickets this question was asked on: every `blocks` record from
        // it, a removed one too (its ask's wait is still its to clear)
        let qref = crate::model::ref_of_id(id);
        let mut blocked: Vec<u64> = self
            .view
            .links
            .records()
            .filter(|r| r.ty == "blocks" && Some(&r.from) == qref.as_ref())
            .filter_map(|r| crate::model::id_of_ref(&r.to))
            .collect();
        blocked.sort();
        blocked.dedup();
        for t in blocked {
            if !self.view.items.get(&t).is_some_and(|x| !x.voided)
                || self.cur.get(&t).is_some_and(|x| x.voided)
                || self.closed(t)
            {
                continue;
            }
            // the knock-on depends on the ticket as it is now
            let _ = self.exists(t, path);
            let ts = self.state(t).cloned().unwrap();
            let others: Vec<u64> = self
                .view
                .open_blockers(t)
                .into_iter()
                .filter(|b| {
                    *b != id && !self.closed(*b) && !self.cur.get(b).is_some_and(|x| x.voided)
                })
                .collect();
            let still_blocks = self.view.open_blockers(t).contains(&id);
            let waits_owner =
                ts.fields.get("waiting_on").and_then(Value::as_str) == Some(WAITING_OWNER);
            if !waits_owner {
                if still_blocks && others.is_empty() {
                    knock.push(json!({"id": self.id_s(t), "unblocked": true, "text": format!("{} unblocked", self.id_s(t))}));
                }
                continue;
            }
            let open_q: Vec<String> = others
                .iter()
                .filter(|b| self.kind_of(Tgt::Item(**b)) == qkind)
                .map(|b| self.id_s(*b))
                .collect();
            if !open_q.is_empty() {
                still.push(json!({"id": self.id_s(t), "waiting_on": WAITING_OWNER, "because": open_q,
                    "text": format!("{} stays waiting: still blocked by {}", self.id_s(t), open_q.join(", "))}));
                continue;
            }
            let Some(before) = self.ask_wait(t, qkind) else {
                kept.push(json!({"id": self.id_s(t), "waiting_on": WAITING_OWNER,
                    "text": format!("{} waits on the owner by hand, not by a question; left as it is", self.id_s(t))}));
                continue;
            };
            let Some(tks) = self.schema.kind(&ts.kind).cloned() else {
                continue;
            };
            // owner beats claims; anyone else's knock-on respects them
            if !self.owner && !self.gate(t, &format!("{path}/id")) {
                continue;
            }
            let cur_status = ts.fields.get("status").and_then(Value::as_str);
            let mut tset = FieldMap::new();
            let mut tunset = Vec::new();
            // the status goes back only while it is still the waiting status
            // the ask set; a status someone changed since is theirs
            if let Some(asked) = &before.set_status
                && cur_status == Some(asked.as_str())
            {
                match before
                    .status
                    .clone()
                    .or_else(|| self.schema.todo_status(&tks))
                {
                    Some(r) if Some(r.as_str()) != cur_status => {
                        tset.insert("status".into(), json!(r));
                    }
                    _ => {}
                }
            }
            // waiting_on goes back to what it was before the ask (a "parts"
            // wait survives), or is unset
            match &before.waiting_on {
                Some(w) => {
                    tset.insert("waiting_on".into(), w.clone());
                }
                None => tunset.push("waiting_on".to_owned()),
            }
            let probs = validate_fields(self.schema, &tks, &tset, &format!("{path}/id"), false);
            if !probs.is_empty() {
                self.r.problems.extend(probs);
                continue;
            }
            let tfrom = ts.fields.get("status").cloned().unwrap_or(Value::Null);
            {
                let c = self.cur.get_mut(&t).unwrap();
                for (k, v) in &tset {
                    c.fields.insert(k.clone(), v.clone());
                }
                for k in &tunset {
                    c.fields.remove(k);
                }
            }
            let to = tset.get("status").cloned().unwrap_or(tfrom.clone());
            let wto = tset.get("waiting_on").cloned().unwrap_or(Value::Null);
            self.effects.push(Effect::Patch {
                id: t,
                set: tset,
                unset: tunset.clone(),
            });
            let text = match wto.as_str() {
                Some(w) => format!(
                    "{} {}({WAITING_OWNER})→{}({w})",
                    self.id_s(t),
                    tfrom.as_str().unwrap_or("-"),
                    to.as_str().unwrap_or("-")
                ),
                None => format!(
                    "{} {}({WAITING_OWNER})→{}",
                    self.id_s(t),
                    tfrom.as_str().unwrap_or("-"),
                    to.as_str().unwrap_or("-")
                ),
            };
            knock.push(json!({"id": self.id_s(t), "status": {"from": tfrom, "to": to}, "waiting_on": {"from": WAITING_OWNER, "to": wto}, "text": text}));
            if still_blocks && others.is_empty() {
                knock.push(json!({"id": self.id_s(t), "unblocked": true, "text": format!("{} unblocked", self.id_s(t))}));
            }
        }
        (knock, still, kept)
    }

    /// Whether ticket `t` waits on the owner because of an `ask`: the last
    /// write that set its `waiting_on` to the owner was in the batch that
    /// created a question (`qkind`) with a `blocks` record to it (live or
    /// removed since). Then what the ask changed and what was there before
    /// (the ask patch's `before`); `None` when the wait was set by hand.
    /// An undo that put the wait back stands for the write it restored.
    fn ask_wait(&self, t: u64, qkind: &str) -> Option<AskWait> {
        use crate::model::Event;
        let it = self.view.items.get(&t)?;
        let owner =
            |m: &FieldMap| m.get("waiting_on").and_then(Value::as_str) == Some(WAITING_OWNER);
        let name = crate::ids::display(t);
        let mut until = u64::MAX;
        let h = loop {
            let h = it.history.iter().rev().find(|h| {
                h.seq < until
                    && match &h.ev {
                        Event::Patched { set, .. } | Event::KindChanged { set, .. } => owner(set),
                        Event::Created { fields, .. } => owner(fields),
                        _ => false,
                    }
            })?;
            // the undo's engine record lists what it put back under
            // `restored` as [item, pointer, receipt undone]: whoever set the
            // wait did so before that receipt
            let undone = self
                .view
                .journal
                .get(&h.meta.rc)
                .and_then(|j| j.blob.get("restored"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|r| {
                    r.get(0).and_then(Value::as_str) == Some(name.as_str())
                        && r.get(1).and_then(Value::as_str) == Some("/fields/waiting_on")
                })
                .and_then(|r| r.get(2))
                .and_then(Value::as_u64)
                .and_then(|rc| self.view.journal.get(&rc));
            match undone {
                Some(u) if u.first_seq < until => until = u.first_seq,
                _ => break h,
            }
        };
        let Event::Patched { set, before, .. } = &h.ev else {
            return None;
        };
        let tref = crate::model::ref_of_id(t)?;
        let asked = self
            .view
            .links
            .records()
            .filter(|r| r.ty == "blocks" && r.to == tref)
            .filter_map(|r| crate::model::id_of_ref(&r.from))
            .filter_map(|q| self.view.items.get(&q))
            .any(|q| q.kind == qkind && q.created.rc == h.meta.rc);
        asked.then(|| AskWait {
            set_status: set.get("status").and_then(Value::as_str).map(str::to_owned),
            status: before
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_owned),
            waiting_on: before.get("waiting_on").cloned(),
        })
    }
}

fn op_json(schema: &dyn Schema, o: &Op) -> Value {
    let r = |x: &Ref| match x {
        Ref::Id(id) => json!(format!("#{id}")),
        Ref::Handle(h) => json!(h),
    };
    let _ = schema;
    match o {
        Op::Create {
            kind,
            fields,
            parent,
            links,
            handle,
            resolution,
        } => {
            let mut j = json!({"op":"create","kind":kind,"fields":fields,"parent":parent.as_ref().map(r),"links":links.iter().map(|(t,x)| json!([t, r(x)])).collect::<Vec<_>>(),"as":handle});
            if let Some(res) = resolution {
                j["resolution"] = json!(res);
            }
            j
        }
        Op::OnNew { handle, act } => match act {
            NewAct::Update { set, unset } => {
                json!({"op":"update","id":handle,"set":set,"unset":unset})
            }
            NewAct::Close { resolution, status } => {
                json!({"op":"close","id":handle,"resolution":resolution,"status":status})
            }
            NewAct::Tag {
                tags,
                remove,
                untag,
            } => {
                json!({"op": if *remove {"untag"} else {"tag"},"id":handle,"tags":tags,"untag":untag})
            }
        },
        Op::Update {
            id,
            expected,
            set,
            unset,
            append_body,
        } => {
            let mut j =
                json!({"op":"update","id":id,"v":expected.unwrap_or(0),"set":set,"unset":unset});
            if let Some(t) = append_body {
                j["append_body"] = json!(t);
            }
            j
        }
        Op::Move {
            id,
            expected,
            parent,
        } => json!({"op":"move","id":id,"v":expected.unwrap_or(0),"parent":parent.as_ref().map(r)}),
        Op::Link {
            from,
            expected,
            ty,
            to,
            extra,
        } => {
            let to_j = match to {
                LinkEnd::Ref(x) => r(x),
                LinkEnd::Ext(t) => json!(t),
            };
            json!({"op":"link","from":r(from),"v":expected,"type":ty,"to":to_j,"extra":extra})
        }
        Op::UnlinkLk { link } => json!({"op":"unlink","link":link}),
        Op::Detach { link } => json!({"op":"detach","link":link}),
        Op::DetachFile { id, blob, filename } => {
            json!({"op":"detach","id":id,"blob":blob,"filename":filename})
        }
        Op::Revise { link, from, blob } => {
            json!({"op":"revise","link":link,"from":from,"blob":blob})
        }
        Op::Unlink {
            id,
            expected,
            ty,
            to,
        } => json!({"op":"unlink","id":id,"v":expected,"type":ty,"to":to}),
        Op::Close {
            id,
            expected,
            resolution,
            status,
        } => {
            let mut j =
                json!({"op":"close","id":id,"v":expected.unwrap_or(0),"resolution":resolution});
            if let Some(st) = status {
                j["status"] = json!(st);
            }
            j
        }
        Op::Reopen {
            id,
            expected,
            status,
        } => {
            let mut j = json!({"op":"reopen","id":id,"v":expected.unwrap_or(0)});
            if let Some(st) = status {
                j["status"] = json!(st);
            }
            j
        }
        Op::Void {
            id,
            expected,
            unlink,
        } => {
            let mut j = json!({"op":"void","id":id,"v":expected.unwrap_or(0)});
            if *unlink {
                j["unlink"] = json!(true);
            }
            j
        }
        Op::Unvoid { id, expected } => json!({"op":"unvoid","id":id,"v":expected.unwrap_or(0)}),
        Op::Tag {
            id,
            expected,
            tags,
            remove,
            untag,
        } => {
            let mut j =
                json!({"op": if *remove {"untag"} else {"tag"},"id":id,"v":expected,"tags":tags});
            if !untag.is_empty() {
                j["untag"] = json!(untag);
            }
            j
        }
        Op::Ask { fields, on, handle } => {
            json!({"op":"ask","fields":fields,"on":on,"as":handle})
        }
        Op::Answer {
            id,
            expected,
            answer,
        } => json!({"op":"answer","id":id,"v":expected.unwrap_or(0),"answer":answer}),
    }
}

/// One preview row per `targets` or `where` op: what it expanded to, with
/// the version each item was read at (the versions apply will check).
fn bulk_rows(schema: &dyn Schema, ops: &[SrcOp]) -> Vec<Value> {
    type Row = (String, &'static str, Vec<(String, String)>);
    let mut rows: Vec<Row> = Vec::new();
    for so in ops {
        let Some((at, rest)) = so
            .src
            .split_once("/targets/")
            .map(|(a, r)| (a, ("targets", r)))
            .or_else(|| so.src.split_once("/where/").map(|(a, r)| (a, ("where", r))))
        else {
            continue;
        };
        let (id, ver) = match &so.op {
            Op::Unlink { expected: None, .. } => continue,
            Op::Update { id, expected, .. }
            | Op::Move { id, expected, .. }
            | Op::Unlink { id, expected, .. }
            | Op::Close { id, expected, .. }
            | Op::Reopen { id, expected, .. }
            | Op::Void { id, expected, .. }
            | Op::Unvoid { id, expected } => (*id, *expected),
            Op::Tag { id, expected, .. } => (*id, *expected),
            _ => continue,
        };
        let entry = (
            fmt_id_kind(schema, "", id),
            ver.map(|v| format!("v:{v}")).unwrap_or_default(),
        );
        match rows.iter_mut().find(|r| r.0 == at) {
            Some(r) => r.2.push(entry),
            None => rows.push((at.to_owned(), rest.0, vec![entry])),
        }
    }
    rows.into_iter()
        .map(|(at, via, items)| {
            json!({
                "op": "bulk", "at": at, "via": via, "count": items.len(),
                "targets": Value::Object(items.into_iter().map(|(k, v)| (k, Value::String(v))).collect())
            })
        })
        .collect()
}

/// Does any op in `ops` carry a `where`? Only then does parsing need the
/// live state (and so the store lock).
pub fn needs_view(ops: &Value) -> bool {
    ops.as_array().is_some_and(|a| {
        a.iter()
            .any(|o| o.as_object().is_some_and(|o| o.contains_key("where")))
    })
}

/// Run every `where` of `ops` again against the live `view`. A plan names
/// the items a `where` picked; if the live state would pick other items now
/// (one no longer matches, another newly does, whether through its own
/// fields or through other items' links, children and claims), the plan is
/// stale and nothing may be written.
pub fn recheck_bound(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    ops: &[SrcOp],
) -> Result<(), Refused> {
    let mut seen: Vec<&std::sync::Arc<Bound>> = Vec::new();
    let mut r = Refused::default();
    for so in ops {
        let Some(b) = &so.bound else { continue };
        if seen.iter().any(|x| std::sync::Arc::ptr_eq(x, b)) {
            continue;
        }
        seen.push(b);
        let live = b.w.select_in(schema, view, now);
        let picked: BTreeMap<u64, u32> = b.picked.iter().copied().collect();
        let mut stale: Vec<(u64, u32, u32, &str)> = Vec::new();
        for (id, v0) in &picked {
            if !live.iter().any(|(l, _)| l == id) {
                let cur = view.items.get(id).map_or(0, |i| i.version);
                stale.push((*id, *v0, cur, "no longer matches"));
            }
        }
        for (id, ver) in &live {
            if !picked.contains_key(id) {
                stale.push((*id, 0, *ver, "now matches and was not in the plan"));
            }
        }
        for (id, expected, current, why) in stale {
            let last = view
                .items
                .get(&id)
                .and_then(|i| i.history.iter().rev().find(|h| is_change(h)))
                .map(|h| json!({"agent": h.meta.agent, "session": h.meta.session, "t": h.meta.t, "receipt": format!("rc-{}", h.meta.rc)}))
                .unwrap_or(Value::Null);
            r.problems.push(
                Problem::new(
                    format!("{}/where", b.at),
                    "conflict",
                    format!(
                        "{} {why} since the plan was made; nothing was written",
                        crate::ids::display(id)
                    ),
                )
                .fix("plan again: the where picks its items when the plan is made"),
            );
            r.conflicts.push(Conflict {
                id,
                path: format!("{}/where", b.at),
                expected,
                current,
                changed_by: last,
                changed: vec!["/where".into()],
                wanted: vec![],
                overlap: vec![],
            });
        }
    }
    if r.problems.is_empty() {
        Ok(())
    } else {
        r.lead = Some("conflict");
        Err(r)
    }
}

/// The previewed effects of `planned` less what the live `view` already holds
/// of its tags, untags and links by id (FT-1666): another writer doing part of
/// one of those first is a merge, not a conflict. Every other effect, and one
/// of an op sent with `expected_version`, stays as previewed.
pub(crate) fn effects_still_to_do(
    schema: &dyn Schema,
    view: &View,
    planned: &Planned,
) -> Vec<Effect> {
    let table = schema.link_table();
    let mut tags: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
    // links the batch itself added or removed by the time of a later effect
    let mut links: BTreeMap<(u64, String, String), bool> = BTreeMap::new();
    let tags_now = |id: u64| -> BTreeSet<String> {
        let list = view.items.get(&id).and_then(|i| i.fields.get("tags"));
        tag_list(list).into_iter().collect()
    };
    let mut out = Vec::new();
    for (k, e) in planned.effects.iter().enumerate() {
        let op = planned.effect_op.get(k).and_then(|&i| planned.ops.get(i));
        let merges = op.is_some_and(|o| {
            matches!(
                o.op,
                Op::Tag {
                    expected: None | Some(0),
                    ..
                } | Op::Link {
                    expected: None | Some(0),
                    ..
                }
            )
        });
        match e {
            Effect::Tag { id, add, remove } => {
                let have = tags.entry(*id).or_insert_with(|| tags_now(*id));
                let (mut add, mut remove) = (add.clone(), remove.clone());
                if merges {
                    add.retain(|t| !have.contains(t));
                    remove.retain(|t| have.contains(t));
                }
                have.retain(|t| !remove.contains(t));
                have.extend(add.iter().cloned());
                if !(add.is_empty() && remove.is_empty()) {
                    out.push(Effect::Tag {
                        id: *id,
                        add,
                        remove,
                    });
                }
                continue;
            }
            Effect::Patch { id, set, unset } => {
                if set.contains_key("tags") || unset.iter().any(|f| f == "tags") {
                    let new = tag_list(set.get("tags")).into_iter().collect();
                    tags.insert(*id, new);
                }
            }
            Effect::Unlink { id, ty, to, .. } => {
                links.insert((*id, ty.clone(), crate::ids::display(*to)), false);
                if table.get(ty).is_some_and(|r| r.symmetric) {
                    links.insert((*to, ty.clone(), crate::ids::display(*id)), false);
                }
            }
            Effect::Link {
                from: Tgt::Item(from),
                ty,
                to,
                extra,
            } => {
                let symmetric = table.get(ty).is_some_and(|r| r.symmetric);
                let has = |a: u64, b: u64| {
                    view.items
                        .get(&a)
                        .is_some_and(|s| s.links.iter().any(|l| l.ty == *ty && l.to == b))
                };
                let (key, there) = match (&extra.to_ext, to) {
                    (Some(ext), _) => {
                        let there = ref_of_id(*from)
                            .zip(LRef::parse(ext).ok())
                            .is_some_and(|(f, t)| view.links.find(&f, ty, &t).is_some());
                        (Some(ext.clone()), there)
                    }
                    (None, Tgt::Item(to)) => (
                        Some(crate::ids::display(*to)),
                        has(*from, *to) || (symmetric && has(*to, *from)),
                    ),
                    (None, Tgt::New(_)) => (None, false),
                };
                if let Some(key) = key {
                    let key = (*from, ty.clone(), key);
                    let there = links.get(&key).copied().unwrap_or(there);
                    if merges && there {
                        continue;
                    }
                    links.insert(key, true);
                }
            }
            _ => {}
        }
        out.push(e.clone());
    }
    out
}

/// Plan a batch against `view`. Changes nothing.
pub fn plan(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    presented: Option<&Presented>,
    ops: &Value,
) -> Result<Planned, Refused> {
    let parsed = parse_ops_partial(schema, None, ops);
    plan_partial(schema, view, now, actor, false, presented, ops, parsed)
}

/// Plan already parsed (expanded) ops, as `apply` does with a stored plan.
pub fn plan_parsed(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    presented: Option<&Presented>,
    ops: Vec<SrcOp>,
) -> Result<Planned, Refused> {
    plan_inner(schema, view, now, actor, false, presented, ops, None).map(|s| s.planned)
}

/// [`plan_parsed`] for a caller TRON verified as the owner (`owner`), or
/// not. The role is never read from the ops: owner-only ops (`answer`) are
/// refused for anyone else wherever they sit in the batch, `for_each`
/// templates included.
pub fn plan_parsed_as(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    owner: bool,
    presented: Option<&Presented>,
    ops: Vec<SrcOp>,
) -> Result<Planned, Refused> {
    plan_inner(schema, view, now, actor, owner, presented, ops, None).map(|s| s.planned)
}

/// Check `ops` as the shared engine does: no legacy claim gate (holds are the
/// engine's), starting from what earlier steps of the batch left behind.
pub fn plan_overlay(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    ops: Vec<SrcOp>,
    overlay: Overlay,
) -> Result<Stepped, Refused> {
    plan_inner(schema, view, now, actor, false, None, ops, Some(overlay))
}

#[allow(clippy::too_many_arguments)]
fn plan_inner(
    schema: &dyn Schema,
    view: &View,
    now: i64,
    actor: &Actor,
    owner: bool,
    presented: Option<&Presented>,
    ops: Vec<SrcOp>,
    overlay: Option<Overlay>,
) -> Result<Stepped, Refused> {
    let ungated = overlay.is_some();
    let overlay = overlay.unwrap_or_default();
    let handles = overlay
        .new
        .iter()
        .enumerate()
        .filter_map(|(i, n)| n.handle.clone().map(|h| (h, i)))
        .collect();
    let mut s = Sim {
        schema,
        view,
        now,
        presented,
        presented_ok: None,
        cur: overlay.items,
        new: overlay.new,
        handles,
        failed_handles: BTreeSet::new(),
        kid_warnings: Vec::new(),
        reads: BTreeMap::new(),
        inplan: BTreeMap::new(),
        inplan_read: BTreeMap::new(),
        effects: Vec::new(),
        effect_op: Vec::new(),
        preview: Vec::new(),
        warnings: Vec::new(),
        counts: BTreeMap::new(),
        ungated,
        r: Refused::default(),
        strict: false,
        table: schema.link_table(),
        ns: schema.namespaces(),
        lchanges: Vec::new(),
        base_items: BTreeMap::new(),
        base_new: Vec::new(),
        unlinked: BTreeSet::new(),
        unlinked_pairs: BTreeSet::new(),
        link_src: BTreeMap::new(),
        open_words: BTreeMap::new(),
        replanned: Vec::new(),
        owner,
        new_closed: BTreeSet::new(),
        closed_from: BTreeMap::new(),
    };
    s.run(&ops);
    if !s.r.problems.is_empty() {
        return Err(s.r);
    }
    let digest = hash_value(&json!({
        "schema": schema.name(),
        "agent": actor.agent,
        "ops": ops.iter().map(|o| op_json(schema, &o.op)).collect::<Vec<_>>(),
        "reads": s.reads.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
    }));
    let created_kinds = s.new.iter().map(|n| n.kind.clone()).collect();
    let would_assign = (0..s.new.len()).filter_map(|i| s.would_assign(i)).collect();
    let mut preview = bulk_rows(schema, &ops);
    preview.extend(s.preview);
    let planned = Planned {
        ops,
        reads: s.reads,
        effects: s.effects,
        preview,
        warnings: s.warnings,
        counts: s.counts,
        digest,
        handles: s.handles,
        created_kinds,
        would_assign,
        effect_op: s.effect_op,
        replanned: s.replanned,
        owner,
    };
    Ok(Stepped {
        planned,
        new: s.new,
        cur: s.cur,
    })
}

/// "a" or "an" before a kind name ("an idea", "a task").
use crate::schema::a_or_an;

#[cfg(test)]
mod tests {
    #[test]
    fn ops_list_matches_the_fix_text_and_the_parser() {
        let names: Vec<&str> = super::OPS.iter().map(|(n, _)| *n).collect();
        let parsed: Vec<&str> = names
            .iter()
            .copied()
            .filter(|n| !super::OUTSIDE_THE_PARSER.contains(n))
            .collect();
        // add_category is a tickets-plugin op the kernel routes before this
        // parser, so it is listed in the fix text but not in OPS (FT-359)
        assert_eq!(
            format!("{}, add_category", parsed.join(", ")),
            super::OP_NAMES
        );
        let s = TestSchema::default();
        for n in &names {
            let e = parse_ops(&s, &json!([{ "op": n }]))
                .err()
                .unwrap_or_default();
            let unknown = e.iter().any(|p| p.message.contains("unknown op"));
            // the ops outside the parser are the ones it does not know, and
            // `comment` says how to comment instead
            assert_eq!(
                unknown,
                super::OUTSIDE_THE_PARSER.contains(n) && *n != "comment",
                "{n}"
            );
        }
        for n in super::OUTSIDE_THE_PARSER {
            assert!(names.contains(&n), "{n} is not in OPS");
        }
        let e = parse_ops(&s, &json!([{ "op": "no_such_op" }])).unwrap_err();
        assert!(e.iter().any(|p| p.message.contains("unknown op")));
    }

    use super::*;
    use crate::model::{ItemsProjection, Meta};
    use crate::schema::TestSchema;
    use trail::Projection;

    fn actor() -> Actor {
        Actor {
            agent: "a".into(),
            session: "s".into(),
        }
    }

    #[test]
    fn friction_batch_9_hints() {
        let s = TestSchema::default();
        let one = |op: Value| parse_ops(&s, &json!([op])).unwrap_err().remove(0);
        // FT-609: say which end each op names
        let p = one(json!({"op":"link","id":"FT-1","type":"blocks","to":"FT-2"}));
        assert!(p.message.contains("not id") && p.fix.is_some());
        parse_ops(
            &s,
            &json!([{"op":"unlink","from":"FT-1","type":"blocks","to":"FT-2"}]),
        )
        .unwrap();
        let p = one(json!({"op":"unlink","id":"FT-1","from":"FT-3","type":"blocks","to":"FT-2"}));
        assert!(p.message.contains("same end") && p.fix.is_some());
        // FT-638: the unknown-op hint names the ops outside the parser too
        let p = one(json!({"op":"no_such_op"}));
        let fix = p.fix.unwrap();
        assert!(fix.contains("undo") && fix.contains("comment") && fix.contains("device"));
        // FT-660: append_body goes beside set
        let p = one(
            json!({"op":"update","id":"FT-1","expected_version":"v:1","set":{"append_body":"x"}}),
        );
        assert!(p.message.contains("beside set"));
        // FT-740: reopen takes no resolution, and says so
        let p =
            one(json!({"op":"reopen","id":"FT-1","expected_version":"v:1","resolution":"done"}));
        assert!(p.message.contains("reopen takes no resolution"));
        // FT-759: a bad resolution names the words
        let p = one(json!({"op":"close","id":"FT-1","expected_version":"v:1","resolution":7}));
        assert!(p.message.contains("wont_do") && p.message.contains("comment"));
    }

    #[test]
    fn parse_collects_every_problem() {
        let s = TestSchema::default();
        let r = parse_ops(
            &s,
            &json!([
                {"op":"create","kind":"nope","fields":{}},
                {"op":"update","id":"FT-1","set":{"status":"done"}},
                {"op":"update","id":"X-1","expected_version":"v:1","set":{}},
                {"op":"frob"},
                {"op":"create","kind":"task","extra":1,"fields":{"title":"x"}}
            ]),
        )
        .unwrap_err();
        let paths: Vec<&str> = r.iter().map(|p| p.path.as_str()).collect();
        assert!(paths.contains(&"/ops/0/kind"));
        assert!(paths.contains(&"/ops/1/expected_version"));
        assert!(paths.contains(&"/ops/2/id"));
        assert!(paths.contains(&"/ops/3/op"));
        assert!(paths.contains(&"/ops/4/extra"));
    }

    #[test]
    fn version_required_fix_names_the_ops_own_item() {
        let s = TestSchema::default();
        let fix = |op: Value| {
            let e = parse_ops(&s, &json!([op])).unwrap_err();
            e.iter()
                .find(|p| p.code == "version_required")
                .and_then(|p| p.fix.as_deref().map(str::to_owned))
                .expect("a version_required problem with a fix")
        };
        let f = fix(json!({"op":"update","id":"FT-4","set":{"status":"done"}}));
        assert_eq!(
            f,
            "get {\"ids\":[\"FT-4\"]} returns v; send it back as expected_version"
        );
        let f = fix(json!({"op":"close","id":"FT-77","resolution":"done"}));
        assert!(f.contains("FT-77") && !f.contains("FT-1\""), "{f}");
        // update, close, tag and untag take a $handle (FT-346); void does not
        let f = fix(json!({"op":"void","id":"$e1"}));
        assert!(
            f.contains("$e1") && f.contains("needs no expected_version"),
            "{f}"
        );
        assert!(!f.contains("get {"), "{f}");
    }

    #[test]
    fn handle_ops_parse_without_a_version() {
        let s = TestSchema::default();
        let ops = parse_ops(
            &s,
            &json!([
                {"op":"update","id":"$e1","set":{"status":"done","note":null}},
                {"op":"close","id":"$e1","resolution":"done"},
                {"op":"tag","id":"$e1","add":["a"],"remove":["b"]},
                {"op":"untag","id":"$e1","remove":["a"]}
            ]),
        )
        .unwrap();
        assert!(ops.iter().all(|o| matches!(o.op, Op::OnNew { .. })));
        assert!(matches!(
            &ops[0].op,
            Op::OnNew { act: NewAct::Update { set, unset }, .. }
                if set.len() == 1 && unset == &["note".to_owned()]
        ));
        let e = parse_ops(
            &s,
            &json!([{"op":"close","id":"$e1","expected_version":"v:1"}]),
        )
        .unwrap_err();
        assert_eq!(e[0].path, "/ops/0/expected_version");
    }

    #[test]
    fn plan_reports_shape_and_semantic_problems_together() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let e = plan(
            &s,
            &v,
            0,
            &actor(),
            None,
            &json!([
                {"op":"create","kind":"nope","fields":{}},
                {"op":"create","kind":"task","fields":{"title":"ok","description":"d"}},
                {"op":"update","id":"FT-9","expected_version":"v:1","set":{"status":"done"}},
                {"op":"update","id":"FT-4","set":{"status":"done"}},
                {"op":"create","kind":"task","fields":{"title":"bad","description":"d","status":"bogus"}},
                {"op":"close","id":"FT-8","expected_version":"v:1","resolution":"done"},
                {"op":"frob"}
            ]),
        )
        .unwrap_err();
        let paths: Vec<&str> = e.problems.iter().map(|p| p.path.as_str()).collect();
        // shape problems (ops 0, 3, 6) ...
        assert!(paths.contains(&"/ops/0/kind"), "{paths:?}");
        assert!(paths.contains(&"/ops/3/expected_version"), "{paths:?}");
        assert!(paths.contains(&"/ops/6/op"), "{paths:?}");
        // ... and semantic ones (unknown ids, bad status) in the same call
        assert!(paths.iter().any(|p| p.starts_with("/ops/2")), "{paths:?}");
        assert!(paths.iter().any(|p| p.starts_with("/ops/4")), "{paths:?}");
        assert!(paths.iter().any(|p| p.starts_with("/ops/5")), "{paths:?}");
        // the good op (1) has no problem, and the list is in op order
        assert!(!paths.iter().any(|p| p.starts_with("/ops/1/")), "{paths:?}");
        let idx: Vec<usize> = paths
            .iter()
            .filter_map(|p| p.split('/').nth(2)?.parse().ok())
            .collect();
        assert!(idx.windows(2).all(|w| w[0] <= w[1]), "{paths:?}");
    }

    #[test]
    fn handle_of_a_shape_bad_op_is_not_reported_as_undefined() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let e = plan(
            &s,
            &v,
            0,
            &actor(),
            None,
            &json!([
                {"op":"create","kind":"nope","as":"$e","fields":{}},
                {"op":"create","kind":"task","parent":"$e","fields":{"title":"x","description":"d"}}
            ]),
        )
        .unwrap_err();
        assert!(
            e.problems
                .iter()
                .all(|p| !p.message.contains("is not defined")),
            "{:?}",
            e.problems
        );
        assert!(e.problems.iter().any(|p| p.path == "/ops/0/kind"));
    }

    #[test]
    fn for_each_parse_errors_point_at_the_template_once() {
        let s = TestSchema::default();
        let e = parse_ops(
            &s,
            &json!([{"op":"for_each","values":["a","b"],"template":{"op":"tag","id":"FT-1","bogus":1}}]),
        )
        .unwrap_err();
        assert!(
            e.iter().all(|p| p.path.starts_with("/ops/0/template")),
            "{e:?}"
        );
        assert!(!e.is_empty());
        let n = e
            .iter()
            .filter(|p| p.path == e[0].path && p.message == e[0].message)
            .count();
        assert_eq!(n, 1, "{e:?}");
    }

    /// FT-400: an op on an item an earlier op wrote may omit its version;
    /// that is `None` (inherit), not a 0 sentinel.
    #[test]
    fn omitted_version_after_an_earlier_write_is_none() {
        let s = TestSchema::default();
        let ops = parse_ops(
            &s,
            &json!([
                {"op":"update","id":"FT-1","expected_version":"v:3","set":{"title":"a"}},
                {"op":"update","id":"FT-1","set":{"title":"b"}}
            ]),
        )
        .unwrap();
        assert!(matches!(
            ops[0].op,
            Op::Update {
                expected: Some(3),
                ..
            }
        ));
        assert!(matches!(ops[1].op, Op::Update { expected: None, .. }));
    }

    /// A for_each of captures counts only against the op limit: past
    /// MAX_CREATES values it is not refused as too many creates. The tags
    /// make each op a capture shape that only a `capture` op (not a plain
    /// create) may leave out of the create count.
    #[test]
    fn for_each_of_more_than_fifty_captures_is_not_too_many_creates() {
        let s = TestSchema::default().with_capture();
        let n = MAX_CREATES + 10;
        let values: Vec<String> = (0..n).map(|i| format!("note {i}")).collect();
        let (ops, problems) = parse_ops_partial(
            &s,
            None,
            &json!([{"op":"for_each","values":values,
                "template":{"op":"capture","title":"{value}","tags":["inbox"]}}]),
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(ops.len(), n);
        assert!(
            ops.iter()
                .all(|o| !is_capture(&s, &o.op) && is_capture_shape(&s, &o.op))
        );
        // the same ops written as plain creates still count
        let (_, problems) = parse_ops_partial(
            &s,
            None,
            &json!([{"op":"for_each","values":values,
                "template":{"op":"create","kind":"task","fields":{"title":"{value}","tags":["inbox"]}}}]),
        );
        assert!(
            problems
                .iter()
                .any(|p| p.message.contains("too many creates")),
            "{problems:?}"
        );
    }

    #[test]
    fn for_each_expands_with_handles() {
        let s = TestSchema::default();
        let ops = parse_ops(
            &s,
            &json!([
                {"op":"create","kind":"epic","as":"$e","fields":{"title":"Epic"}},
                {"op":"for_each","values":["a","b","c"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}"}}}
            ]),
        )
        .unwrap();
        assert_eq!(ops.len(), 4);
        assert_eq!(ops[3].src, "/ops/1/values/2");
        let v = ItemsProjection::empty();
        let p = plan(&s, &v, 0, &actor(), None, &json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Epic"}},
            {"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"task","as":"$t{i}","parent":"$e","fields":{"title":"Do {value}","description":"d"}}}
        ])).unwrap();
        assert_eq!(p.effects.len(), 3);
        assert_eq!(p.handles.len(), 3);
        assert!(p.reads.is_empty());
    }

    #[test]
    fn an_undefined_handle_lists_the_ones_defined_so_far() {
        // FT-616: {i} counts from 1, so $t0 is not one of them
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let e = plan(&s, &v, 0, &actor(), None, &json!([
            {"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"epic","as":"$t{i}","fields":{"title":"Do {value}"}}},
            {"op":"create","kind":"task","parent":"$t0","fields":{"title":"x"}}
        ]))
        .unwrap_err();
        let p = e
            .problems
            .iter()
            .find(|p| p.path == "/ops/1/parent")
            .unwrap();
        assert!(
            p.message.contains("defined so far: $t1, $t2"),
            "{}",
            p.message
        );
        assert!(p.message.contains("counts from 1"), "{}", p.message);
    }

    #[test]
    fn a_misspelt_placeholder_is_refused_where_it_sits() {
        // FT-617
        let s = TestSchema::default();
        let e = parse_ops(&s, &json!([
            {"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"task","fields":{"title":"fe {valeu} {index}","description":"JSON {\"a\":1} and {} stay"}}}
        ]))
        .unwrap_err();
        assert_eq!(e.len(), 2, "{e:?}");
        assert!(e.iter().all(|p| p.path == "/ops/0/template/fields/title"));
        assert!(e[0].message.contains("{valeu}") && e[0].message.contains("{prev}"));
        assert_eq!(
            e[0].fix.as_deref(),
            Some("did you mean {value}? For the literal text {valeu}, write {{valeu}}")
        );
        assert!(
            e[1].fix
                .as_deref()
                .unwrap()
                .starts_with("did you mean {i}?")
        );
        assert!(near("vlaue", "value") && near("prv", "prev") && !near("x", "i"));
    }

    #[test]
    fn double_braces_keep_a_literal_word_in_for_each_text() {
        // FT-781: {{word}} is the literal {word}, never a placeholder
        let s = TestSchema::default();
        let ops = parse_ops(&s, &json!([
            {"op":"for_each","values":["a","b{prev}"],"template":{"op":"create","kind":"task","fields":{"title":"{i}: {value} uses {{name}} and {{value}}"}}}
        ]))
        .unwrap();
        let titles: Vec<String> = ops
            .iter()
            .map(|o| match &o.op {
                Op::Create { fields, .. } => fields["title"].as_str().unwrap().to_owned(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            titles,
            [
                "1: a uses {name} and {value}",
                "2: b{prev} uses {name} and {value}"
            ]
        );
        // an unknown word in single braces is still refused, with the escape
        let e = parse_ops(&s, &json!([
            {"op":"for_each","values":["a"],"template":{"op":"create","kind":"task","fields":{"title":"{zzz}"}}}
        ]))
        .unwrap_err();
        assert_eq!(
            e[0].fix.as_deref(),
            Some("for the literal text {zzz}, write {{zzz}}")
        );
    }

    #[test]
    fn forward_handle_and_wrong_parent_are_located() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let e = plan(
            &s,
            &v,
            0,
            &actor(),
            None,
            &json!([
                {"op":"create","kind":"task","parent":"$later","fields":{"title":"x"}},
                {"op":"create","kind":"epic","as":"$later","fields":{"title":"y"}},
                {"op":"create","kind":"epic","fields":{"title":"z"},"parent":"$later"}
            ]),
        )
        .unwrap_err();
        assert!(e.problems.iter().any(|p| p.path == "/ops/0/parent"));
        assert!(
            e.problems
                .iter()
                .any(|p| p.path == "/ops/2/parent" && p.message.contains("cannot have a parent"))
        );
    }

    #[test]
    fn duplicate_warning_in_batch() {
        let s = TestSchema::default();
        let v = ItemsProjection::empty();
        let p = plan(&s, &v, 0, &actor(), None, &json!([
            {"op":"create","kind":"task","fields":{"title":"Fix the login bug","description":"d"}},
            {"op":"create","kind":"task","fields":{"title":"fix login bug","description":"d"}}
        ])).unwrap();
        let w: Vec<_> = p
            .warnings
            .iter()
            .filter(|w| w.code == "likely_duplicate")
            .collect();
        assert_eq!(w.len(), 1);
        assert!(w[0].score.unwrap() >= 0.6);
    }

    #[allow(dead_code)]
    fn _meta() -> Meta {
        Meta {
            rc: 1,
            t: 0,
            agent: "a".into(),
            session: "s".into(),
            wv: 0,
        }
    }

    #[test]
    fn ids_parse_with_old_prefixes_and_refuse_nonsense() {
        let s = TestSchema::default();
        assert_eq!(parse_id(&s, "FT-12"), parse_id(&s, "T-12"));
        assert_eq!(parse_id(&s, "FT-12"), parse_id(&s, "E-12"));
        assert_eq!(parse_id(&s, "FT-12"), Ok(12));
        for bad in [
            "",
            "FT",
            "FT-",
            "FT-0",
            "FT-012",
            "FT-1x",
            "AS-1",
            "FT--1",
            "FT-9999999999999999",
        ] {
            assert!(parse_id(&s, bad).is_err(), "{bad}");
        }
        // case and stray spaces are not an error (FT-940)
        assert_eq!(parse_id(&s, "ft-12"), Ok(12));
        assert_eq!(parse_id(&s, " ft-12 "), Ok(12));
        assert_eq!(fmt_id_kind(&s, "task", 12), "FT-12");
    }

    #[test]
    fn bulk_parse_alone_expands_targets_but_not_where() {
        let s = TestSchema::default();
        let ops = parse_ops(
            &s,
            &json!([{"op":"close","targets":{"FT-10":"v:2","FT-2":"v:1"}}]),
        )
        .unwrap();
        // in id order, each with its own version and its place
        assert_eq!(ops.len(), 2);
        assert_eq!(ops[0].src, "/ops/0/targets/FT-2");
        assert!(matches!(
            ops[0].op,
            Op::Close {
                id: 2,
                expected: Some(1),
                ..
            }
        ));
        assert!(matches!(
            ops[1].op,
            Op::Close {
                id: 10,
                expected: Some(2),
                ..
            }
        ));
        let e = parse_ops(&s, &json!([{"op":"close","where":{"kinds":["task"]}}])).unwrap_err();
        assert_eq!(e[0].code, "not_supported");
        // targets over the cap
        let many: serde_json::Map<String, Value> = (1..=201)
            .map(|i| (format!("FT-{i}"), json!("v:1")))
            .collect();
        let e = parse_ops(&s, &json!([{"op":"close","targets":many}])).unwrap_err();
        assert_eq!(e[0].code, "too_many");
        // FT-401: the numbers are machine-readable
        let x = e[0].to_json();
        assert_eq!(x["limit"], json!(MAX_TARGETS));
        assert_eq!(x["got"], json!(201));
        // bad entries are each located
        let e = parse_ops(
            &s,
            &json!([{"op":"close","targets":{"nope":"v:1","FT-1":3}}]),
        )
        .unwrap_err();
        assert_eq!(e.len(), 2);
    }

    #[test]
    fn only_a_where_needs_the_live_state_to_parse() {
        assert!(needs_view(&json!([{"op":"close","where":{}}])));
        assert!(!needs_view(
            &json!([{"op":"close","targets":{"FT-1":"v:1"}}])
        ));
        assert!(!needs_view(
            &json!([{"op":"create","kind":"task","fields":{}}])
        ));
        assert!(!needs_view(&json!("nope")));
    }
}
