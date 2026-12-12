//! The one place that turns `flynnos-mirror`'s plain structs into
//! `flynnos-records` field maps (and, for the round-trip check, back).
//!
//! Nothing here talks to a server. Every conversion keeps the verbatim text
//! of a section whole; anything that does not fit a record field is a
//! [`Blocker`] (the apply refuses to run while one exists) or, where the
//! verbatim text survives elsewhere, a warning.

use crate::source::Source;
use crate::util::{chars, clip, sha_hex, valid_date};
use flynnos_mirror::parse::head::parse_f_heading;
use flynnos_mirror::parse::head::print_f_heading;
use flynnos_mirror::parse::{
    Outcome, SeriesId, parse_d_file, parse_f_file, parse_instructions, parse_pending,
    parse_rules_draft, scan_d_file, scan_f_file,
};
use flynnos_mirror::render::render_rule_row;
use flynnos_mirror::{
    AddKind, DAddendum, DFile, FAddendum, FDecision, FFile, InstrFile, Instruction, LegacyDecision,
    OwnedKind, ParseError, Stamp, Strength, classify,
};
use flynnos_records::kinds as rk;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Key alias of the private design repo.
pub const REPO_EA: &str = "ea";
/// Key alias of the public repo (the F series).
pub const REPO_FO: &str = "fo";
/// Where the D series lives in the private repo.
pub const D_PATH: &str = "docs/decisions.md";
/// The most characters a word part holds (before the byte split).
pub const MAX_PART_BYTES: usize = 768 * 1024;

/// The home time zone the `decided_at` datetimes are written in (F-013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    /// `-07:00`
    pub offset: String,
    /// `America/Phoenix`
    pub name: String,
}

impl Default for Zone {
    fn default() -> Self {
        Zone {
            offset: "-07:00".into(),
            name: "America/Phoenix".into(),
        }
    }
}

/// The source a record counts under in the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    LegacyDecisions,
    Decisions,
    Words,
    Instructions,
    Rules,
    Archive,
    Components,
    Logs,
    Questions,
    Links,
}

impl Group {
    pub const ALL: [Group; 10] = [
        Group::LegacyDecisions,
        Group::Decisions,
        Group::Words,
        Group::Instructions,
        Group::Rules,
        Group::Archive,
        Group::Components,
        Group::Logs,
        Group::Questions,
        Group::Links,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::LegacyDecisions => "D decisions (docs/decisions.md)",
            Group::Decisions => "F decisions (public docs/decisions.md)",
            Group::Words => "owner words (docs/source)",
            Group::Instructions => "instruction sections",
            Group::Rules => "rules (rules draft)",
            Group::Archive => "archive articles (header, pending, open questions)",
            Group::Components => "components (docs/components)",
            Group::Logs => "log days (docs/log)",
            Group::Questions => "open questions (tickets)",
            Group::Links => "links",
        }
    }
}

/// A reason the apply refuses to run. Never carries source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    /// Where: a path, and an id or line when there is one.
    pub at: String,
    /// What: a short class (`title too long`, `parse error`).
    pub what: String,
}

/// One record the importer wants to exist.
#[derive(Debug, Clone)]
pub struct Rec {
    pub group: Group,
    pub kind: &'static str,
    /// `<repo>:<path>#<anchor>` (§8.3).
    pub key: String,
    /// sha256 of the section's bytes.
    pub hash: String,
    /// A short label for the appendix.
    pub title: String,
    /// The series number of a D or F decision.
    pub num: Option<u32>,
    pub fields: Map<String, Value>,
    /// Fields only a create sets (an update never touches them).
    pub create_only: &'static [&'static str],
    /// Optional fields an update clears when the new conversion has none.
    pub optional: &'static [&'static str],
}

impl Rec {
    /// What an update sets.
    pub fn update_set(&self) -> Map<String, Value> {
        self.fields
            .iter()
            .filter(|(k, _)| !self.create_only.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// What an update clears.
    pub fn update_unset(&self) -> Vec<&'static str> {
        self.optional
            .iter()
            .copied()
            .filter(|f| !self.fields.contains_key(*f))
            .collect()
    }
}

/// A link to add once both ends exist (batch 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkWant {
    pub from: String,
    pub ty: &'static str,
    pub to: String,
    pub note: Option<String>,
}

impl LinkWant {
    /// The identity of the link in the state file.
    pub fn id(&self) -> String {
        format!("{}|{}|{}", self.from, self.ty, self.to)
    }
}

/// An owner-words file.
#[derive(Debug, Clone)]
pub struct WordsFile {
    pub key: String,
    /// The file name (`2026-12-07-plugins.md`).
    pub file: String,
    pub title: String,
    pub said_on: Option<String>,
    pub text: String,
}

/// Everything the sources convert to.
#[derive(Debug, Clone, Default)]
pub struct Converted {
    pub recs: Vec<Rec>,
    pub words: Vec<WordsFile>,
    pub links: Vec<LinkWant>,
    pub blockers: Vec<Blocker>,
    /// Parse notes and shortened fields, by source.
    pub warnings: Vec<(Group, String)>,
    /// Lines for the "look at these" list (hints not linked, unresolved
    /// words pointers, open questions found).
    pub look: Vec<String>,
}

impl Converted {
    fn block(&mut self, at: impl Into<String>, what: impl Into<String>) {
        self.blockers.push(Blocker {
            at: at.into(),
            what: what.into(),
        });
    }

    fn warn(&mut self, g: Group, msg: impl Into<String>) {
        self.warnings.push((g, msg.into()));
    }

    fn add_link(&mut self, l: LinkWant) {
        let id = l.id();
        if !self.links.iter().any(|x| x.id() == id) {
            self.links.push(l);
        }
    }

    /// A text field that may not be cut: over its limit is a blocker.
    fn fit(&mut self, at: &str, field: &str, s: &str, max: usize) -> bool {
        if chars(s) > max {
            self.block(at, format!("{field} is over {max} characters"));
            false
        } else {
            true
        }
    }
}

/// A short, text-free name for a parse error.
pub fn parse_class(e: &ParseError) -> String {
    match e {
        ParseError::Heading { line, .. } => format!("unparsed heading at line {line}"),
        ParseError::Orphan { line, .. } => format!("addendum without its decision at line {line}"),
        ParseError::Duplicate { line, .. } => format!("duplicate decision at line {line}"),
        ParseError::HeadingAtEof { line } => format!("heading without a newline at line {line}"),
        ParseError::UnknownFile(_) => "unknown instruction file".into(),
        ParseError::NotOwned(_) => "not an owned path".into(),
    }
}

// ---------------------------------------------------------------- keys

/// `ea:docs/decisions.md#D-084`
pub fn d_key(n: u32) -> String {
    format!("{REPO_EA}:{D_PATH}#D-{n:03}")
}

/// `fo:docs/decisions.md#F-058`
pub fn f_key(n: u32) -> String {
    format!("{REPO_FO}:{}#F-{n:03}", crate::source::PUBLIC_F)
}

fn series_key(id: SeriesId) -> String {
    if id.series == 'F' {
        f_key(id.n)
    } else {
        d_key(id.n)
    }
}

/// The key of a repo file with no anchor.
pub fn file_key(path: &str) -> String {
    format!("{REPO_EA}:{path}")
}

// ------------------------------------------------------- dates and addenda

/// `decided_at` and `when_text` for a heading stamp. A clean `HH:MM` becomes
/// a datetime in the home zone; a range or a zone name stays text.
pub fn stamp_fields(st: &Stamp, z: &Zone) -> (Option<String>, Option<String>) {
    let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
    match st.date.as_deref() {
        Some(d) if valid_date(d) => match st.time() {
            Some(t) => (Some(format!("{d}T{t}{}[{}]", z.offset, z.name)), None),
            None => (Some(d.to_string()), st.when_text().map(str::to_string)),
        },
        Some(d) => (None, text(format!("{d} {}", st.when).trim())),
        None => (None, text(&st.when)),
    }
}

/// The stamp back from `decided_at`, `when_text` and `who`.
pub fn stamp_of(f: &Map<String, Value>) -> Option<Stamp> {
    let at = f.get("decided_at").and_then(Value::as_str);
    let wt = f.get("when_text").and_then(Value::as_str);
    let who = f.get("who").and_then(Value::as_str).map(str::to_string);
    if at.is_none() && wt.is_none() {
        return None;
    }
    let (date, clock) = match at {
        Some(a) if a.len() > 10 => (a.get(..10), a.get(11..16)),
        Some(a) => (a.get(..10), None),
        None => (None, None),
    };
    Some(Stamp {
        date: date.map(str::to_string),
        when: wt.or(clock).unwrap_or("").to_string(),
        who,
    })
}

/// The date of an addendum's `at` (a plain date: when it was added).
fn at_of(st: &Option<Stamp>) -> Option<String> {
    st.as_ref()
        .and_then(|s| s.date.clone())
        .filter(|d| valid_date(d))
}

/// An addendum's title carries its position and its heading line, so the
/// copy can put it back where it was: `@<pos> <heading line>`.
pub fn encode_addendum_title(pos: Option<u32>, heading: &str) -> String {
    match pos {
        Some(p) => format!("@{p} {heading}"),
        None => format!("@- {heading}"),
    }
}

/// The short `title` of an addendum whose position and heading have their
/// own fields: the parsed title, else the heading, clipped to the field.
fn add_title(title: &str, heading: &str) -> String {
    let t = title.trim();
    clip(if t.is_empty() { heading } else { t }, 200)
}

/// Read an addendum object back: its `pos` and verbatim `heading`. Records
/// written before those fields existed carry both in `title`
/// ([`encode_addendum_title`]); that form still decodes.
pub fn addendum_parts(x: &Value) -> Option<(Option<u32>, String)> {
    if let Some(h) = x.get("heading").and_then(Value::as_str) {
        let pos = x
            .get("pos")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok());
        return Some((pos, h.to_string()));
    }
    let (pos, h) = decode_addendum_title(x.get("title")?.as_str()?)?;
    Some((pos, h.to_string()))
}

/// Inverse of [`encode_addendum_title`].
pub fn decode_addendum_title(t: &str) -> Option<(Option<u32>, &str)> {
    let rest = t.strip_prefix('@')?;
    let (p, heading) = rest.split_once(' ')?;
    let pos = if p == "-" {
        None
    } else {
        Some(p.parse().ok()?)
    };
    Some((pos, heading))
}

// --------------------------------------------------------------- D series

fn d_hash(d: &LegacyDecision) -> String {
    let mut s = format!("{}\n{}", d.heading, d.md);
    for a in &d.addenda {
        s.push_str(&format!("{}\n{}", a.heading, a.md));
    }
    sha_hex(s.as_bytes())
}

fn d_rec(c: &mut Converted, d: &LegacyDecision, z: &Zone) {
    let at = format!("{D_PATH} D-{:03}", d.n);
    let mut f = Map::new();
    let mut title = d.title.trim().to_string();
    if title.is_empty() {
        title = format!("D-{:03}", d.n);
    }
    if chars(&title) > 200 {
        // the heading keeps the whole line; the title is only a label
        c.warn(Group::LegacyDecisions, format!("{at}: title shortened"));
        title = clip(&title, 200);
    }
    f.insert("title".into(), json!(title));
    if let Some(st) = &d.stamp {
        let (decided, when_text) = stamp_fields(st, z);
        if let Some(a) = decided {
            f.insert("decided_at".into(), json!(a));
        }
        if let Some(w) = when_text {
            if chars(&w) <= 40 {
                f.insert("when_text".into(), json!(w));
            } else {
                c.warn(Group::LegacyDecisions, format!("{at}: time text dropped"));
            }
        }
        if let Some(w) = &st.who {
            if chars(w) <= 40 {
                f.insert("who".into(), json!(w));
            } else {
                c.warn(Group::LegacyDecisions, format!("{at}: author dropped"));
            }
        }
    }
    if !d.heading.is_empty() && c.fit(&at, "heading", &d.heading, 300) {
        f.insert("heading".into(), json!(d.heading));
    }
    if c.fit(&at, "md", &d.md, 64 * 1024) {
        f.insert("md".into(), json!(d.md));
    }
    if let Some(g) = d.group_of {
        f.insert("group_of".into(), json!(format!("D-{g}")));
    }
    if !d.addenda.is_empty() {
        if d.addenda.len() > 10 {
            c.block(&at, "more than 10 status updates");
        }
        let mut items = Vec::new();
        for a in &d.addenda {
            let t = add_title(&a.title, &a.heading);
            let ok = c.fit(&at, "status update heading", &a.heading, 300)
                & c.fit(&at, "status update", &a.md, 16 * 1024);
            if ok {
                let mut o = Map::new();
                if let Some(d) = at_of(&a.stamp) {
                    o.insert("at".into(), json!(d));
                }
                o.insert("title".into(), json!(t));
                o.insert("pos".into(), json!(a.file_pos));
                o.insert("heading".into(), json!(a.heading));
                o.insert("body".into(), json!(a.md));
                items.push(Value::Object(o));
            }
        }
        f.insert("addenda".into(), Value::Array(items));
    }
    f.insert("file_pos".into(), json!(d.file_pos));
    let hash = d_hash(d);
    f.insert("import_key".into(), json!(d_key(d.n)));
    f.insert("import_hash".into(), json!(hash));
    c.recs.push(Rec {
        group: Group::LegacyDecisions,
        kind: rk::LEGACY_DECISION,
        key: d_key(d.n),
        hash,
        title,
        num: Some(d.n),
        fields: f,
        create_only: &[],
        optional: &["decided_at", "when_text", "who", "addenda"],
    });
}

// --------------------------------------------------------------- F series

fn f_head(d: &FDecision) -> String {
    print_f_heading(d.n, None, d.stamp.as_ref(), &d.title)
}

fn f_add_head(n: u32, a: &FAddendum) -> String {
    print_f_heading(n, Some(a.kind), a.stamp.as_ref(), &a.title)
}

fn f_hash(d: &FDecision) -> String {
    let mut s = format!("{}\n{}", f_head(d), d.body);
    for a in &d.addenda {
        s.push_str(&format!("{}\n{}", f_add_head(d.n, a), a.body));
    }
    sha_hex(s.as_bytes())
}

fn f_rec(c: &mut Converted, d: &FDecision, z: &Zone, amends: &[String]) {
    let at = format!("{} F-{:03}", crate::source::PUBLIC_F, d.n);
    let mut f = Map::new();
    if d.title.trim().is_empty() {
        c.block(&at, "heading has no title");
    }
    c.fit(&at, "title", &d.title, 200);
    f.insert("title".into(), json!(d.title));
    f.insert("status".into(), json!("decided"));
    if let Some(st) = &d.stamp {
        let (decided, when_text) = stamp_fields(st, z);
        if let Some(a) = decided {
            f.insert("decided_at".into(), json!(a));
        }
        if let Some(w) = when_text
            && c.fit(&at, "time text", &w, 40)
        {
            f.insert("when_text".into(), json!(w));
        }
    }
    if c.fit(&at, "body", &d.body, 64 * 1024) {
        f.insert("body".into(), json!(d.body));
    }
    if !d.addenda.is_empty() {
        if d.addenda.len() > 10 {
            c.block(&at, "more than 10 addenda");
        }
        let mut items = Vec::new();
        for a in &d.addenda {
            let head = format!("## {}", f_add_head(d.n, a));
            let t = add_title(&a.title, &head);
            let ok = c.fit(&at, "addendum heading", &head, 300)
                & c.fit(&at, "addendum", &a.body, 16 * 1024);
            if ok {
                let mut o = Map::new();
                if let Some(day) = at_of(&a.stamp) {
                    o.insert("at".into(), json!(day));
                }
                o.insert("title".into(), json!(t));
                if let Some(p) = a.file_pos {
                    o.insert("pos".into(), json!(p));
                }
                o.insert("heading".into(), json!(head));
                o.insert("body".into(), json!(a.body));
                items.push(Value::Object(o));
            }
        }
        f.insert("addenda".into(), Value::Array(items));
    }
    if !amends.is_empty() {
        f.insert("amends".into(), json!(amends));
    }
    f.insert(
        "source".into(),
        json!(format!("import {REPO_FO}:{}", crate::source::PUBLIC_F)),
    );
    if let Some(p) = d.file_pos {
        f.insert("file_pos".into(), json!(p));
    }
    let hash = f_hash(d);
    f.insert("import_key".into(), json!(f_key(d.n)));
    f.insert("import_hash".into(), json!(hash));
    c.recs.push(Rec {
        group: Group::Decisions,
        kind: rk::DECISION,
        key: f_key(d.n),
        hash,
        title: d.title.clone(),
        num: Some(d.n),
        fields: f,
        create_only: &["status", "source"],
        optional: &["decided_at", "when_text", "amends", "addenda"],
    });
}

/// The words pointers of an F decision and its addenda, one entry per file
/// with the anchors joined.
fn f_words(d: &FDecision) -> BTreeMap<String, Vec<String>> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let refs = d
        .words
        .iter()
        .chain(d.addenda.iter().flat_map(|a| &a.words));
    for r in refs {
        let e = m.entry(r.file.clone()).or_default();
        for a in &r.anchors {
            if !e.contains(a) {
                e.push(a.clone());
            }
        }
    }
    m
}

// ------------------------------------------------------------ hints

struct Hinted {
    amends: BTreeMap<u32, Vec<String>>,
}

fn hint_pass(
    c: &mut Converted,
    d: Option<&DFile>,
    f: Option<&FFile>,
    have: &BTreeSet<String>,
) -> Hinted {
    let mut hints = Vec::new();
    if let Some(d) = d {
        hints.extend(scan_d_file(d));
    }
    if let Some(f) = f {
        hints.extend(scan_f_file(f));
    }
    let mut amends: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for h in hints {
        match h.outcome {
            Outcome::Link { newer, older } => {
                let (a, b) = (series_key(newer), series_key(older));
                if have.contains(&a) && have.contains(&b) {
                    c.add_link(LinkWant {
                        from: a,
                        ty: "supersedes",
                        to: b,
                        note: None,
                    });
                } else {
                    c.look.push(format!(
                        "hint {newer} -> {older}: one end is not in the import"
                    ));
                }
            }
            Outcome::Amend { by, target, part } => {
                if by.series == 'F' && have.contains(&series_key(by)) {
                    let part = clip(&part, 40);
                    let e = amends.entry(by.n).or_default();
                    if !e.contains(&part) && e.len() < 20 {
                        e.push(part);
                    }
                } else {
                    c.look.push(format!(
                        "hint {by} amends part of {target}: D records have no amends field"
                    ));
                }
            }
            Outcome::Look { reason } => {
                c.look
                    .push(format!("hint (line {} of {}): {reason}", h.line, h.source));
            }
        }
    }
    Hinted { amends }
}

// ------------------------------------------------------- instructions

fn fit_code(code: &str, used: &mut BTreeSet<String>) -> String {
    let mut s: String = clip(code, 16);
    while s.ends_with('-') {
        s.pop();
    }
    if s.is_empty() {
        s = "section".into();
    }
    if used.contains(&s) {
        let mut n = 2;
        loop {
            let suffix = format!("~{n}");
            let cut = clip(&s, 16 - suffix.len());
            let cand = format!("{cut}{suffix}");
            if !used.contains(&cand) {
                s = cand;
                break;
            }
            n += 1;
        }
    }
    used.insert(s.clone());
    s
}

fn instr_rec(c: &mut Converted, s: &Instruction, code: &str) {
    let at = format!("{} {}", s.file.name(), s.code);
    let mut f = Map::new();
    f.insert("file".into(), json!(s.file.name()));
    f.insert("code".into(), json!(code));
    if c.fit(&at, "md", &s.md, 16 * 1024) {
        f.insert("md".into(), json!(s.md));
    }
    f.insert("file_pos".into(), json!(s.file_pos));
    f.insert("label".into(), json!("relayed"));
    let key = format!("{REPO_EA}:{}#{}", s.file.name(), code);
    let hash = sha_hex(s.md.as_bytes());
    f.insert("import_key".into(), json!(key));
    f.insert("import_hash".into(), json!(hash));
    let first = s.md.lines().next().unwrap_or("").to_string();
    c.recs.push(Rec {
        group: Group::Instructions,
        kind: rk::INSTRUCTION,
        key,
        hash,
        title: format!("{} {}: {}", s.file.name(), code, first),
        num: None,
        fields: f,
        create_only: &["label"],
        optional: &[],
    });
}

// ------------------------------------------------------------- rules

fn rule_recs(c: &mut Converted, src: &str, instr: &[(String, String)]) {
    let path = crate::source::RULES_DRAFT;
    let doc = parse_rules_draft(src);
    for w in &doc.warnings {
        c.warn(
            Group::Rules,
            format!("{path} line {}: {}", w.line, w.message),
        );
    }
    let mut seen = BTreeSet::new();
    for r in doc.rules() {
        let at = format!("{path} {}", r.code);
        if !seen.insert(r.code.clone()) {
            c.block(&at, "duplicate rule code");
            continue;
        }
        let mut f = Map::new();
        c.fit(&at, "code", &r.code, 16);
        f.insert("code".into(), json!(r.code));
        let group = r.group.to_string();
        if rk::RULE_GROUPS.contains(&group.as_str()) {
            f.insert("group".into(), json!(group));
        } else {
            c.block(&at, "unknown rule group");
        }
        c.fit(&at, "text", &r.text, 300);
        f.insert("text".into(), json!(r.text));
        match r.strength() {
            Some(Strength::Safety) => f.insert("strength".into(), json!("safety")),
            Some(Strength::Must) => f.insert("strength".into(), json!("must")),
            Some(Strength::Should) => f.insert("strength".into(), json!("should")),
            None => {
                c.block(&at, "unknown strength");
                None
            }
        };
        c.fit(&at, "scope", &r.scope, 40);
        f.insert("scope".into(), json!(r.scope));
        let mut decisions: Vec<String> = r.decisions.clone();
        if decisions.is_empty() {
            c.look.push(format!("rule {} cites no decision", r.code));
        }
        if decisions.len() > 10 {
            c.warn(
                Group::Rules,
                format!("{at}: only the first 10 decisions kept"),
            );
            decisions.truncate(10);
        }
        decisions.retain(|d| chars(d) <= 40);
        f.insert("decisions".into(), json!(decisions));
        let mut sources = r.sources.clone();
        if let Some(o) = &r.open_note {
            sources = format!("{sources} {o}").trim().to_string();
        }
        if c.fit(&at, "sources", &sources, 300) {
            f.insert("sources".into(), json!(sources));
        }
        f.insert("label".into(), json!("relayed"));
        let key = format!("{REPO_EA}:{path}#{}", r.code);
        let hash = sha_hex(render_rule_row(r).as_bytes());
        f.insert("import_key".into(), json!(key));
        f.insert("import_hash".into(), json!(hash));
        // the instruction sections the rule's source cell names
        for tok in r
            .sources
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
            .filter(|t| !t.is_empty())
        {
            if let Some((_, k)) = instr.iter().find(|(code, _)| code == tok) {
                c.add_link(LinkWant {
                    from: key.clone(),
                    ty: "relates",
                    to: k.clone(),
                    note: None,
                });
            }
        }
        c.recs.push(Rec {
            group: Group::Rules,
            kind: rk::RULE,
            key,
            hash,
            title: r.code.clone(),
            num: None,
            fields: f,
            create_only: &["label"],
            optional: &["sources"],
        });
    }
}

// ------------------------------------------------------------ articles

#[allow(clippy::too_many_arguments)]
fn article_rec(
    c: &mut Converted,
    group: Group,
    path: &str,
    key: String,
    title: String,
    kind: &str,
    area: &str,
    body: &str,
) {
    let mut f = Map::new();
    let title = clip(title.trim(), 160);
    let title = if title.is_empty() {
        clip(path, 160)
    } else {
        title
    };
    f.insert("title".into(), json!(title));
    f.insert("type".into(), json!(kind));
    f.insert("area".into(), json!(area));
    if c.fit(path, "body", body, 64 * 1024) {
        f.insert("body".into(), json!(body));
    }
    let hash = sha_hex(body.as_bytes());
    f.insert("import_key".into(), json!(key));
    f.insert("import_hash".into(), json!(hash));
    c.recs.push(Rec {
        group,
        kind: flynnos_codex_article(),
        key,
        hash,
        title,
        num: None,
        fields: f,
        create_only: &["type", "area"],
        optional: &[],
    });
}

/// The Codex article kind name (the Codex crate is not a dependency of the
/// importer: the name is part of the plugin's public surface).
fn flynnos_codex_article() -> &'static str {
    "article"
}

/// The first `# ` heading of a file, or its stem.
fn heading_or_stem(text: &str, path: &str) -> String {
    for l in text.lines() {
        if let Some(h) = l.strip_prefix("# ")
            && !h.trim().is_empty()
        {
            return h.trim().to_string();
        }
    }
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md")
        .to_string()
}

fn question_recs(c: &mut Converted, path: &str, text: &str, archive_key: &str) {
    let doc = parse_pending(text);
    let mut seen: BTreeMap<String, u32> = BTreeMap::new();
    for item in doc.open_questions() {
        let base = match &item.id {
            Some(id) => id.clone(),
            None => format!("t-{}", &sha_hex(item.title.as_bytes())[..10]),
        };
        let n = seen.entry(base.clone()).or_insert(0);
        *n += 1;
        let anchor = if *n == 1 { base } else { format!("{base}~{n}") };
        let key = format!("{REPO_EA}:{path}#{anchor}");
        let at = format!("{path} {anchor}");
        // FT-403: the question's import_key is a text(200) field; a longer key
        // would be refused at apply, so it is a blocker in the dry run
        if !c.fit(&at, "import_key", &key, 200) {
            continue;
        }
        let mut f = Map::new();
        let (subject, body) = question_subject_and_body(&item.title, &item.text);
        f.insert("subject".into(), json!(subject));
        if c.fit(&at, "body", &body, 64 * 1024) {
            f.insert("body".into(), json!(body));
        }
        f.insert("status".into(), json!("open"));
        let hash = sha_hex(item.text.as_bytes());
        f.insert("import_key".into(), json!(key));
        f.insert("import_hash".into(), json!(hash));
        c.look.push(format!("open question found: {path} {anchor}"));
        c.add_link(LinkWant {
            from: key.clone(),
            ty: "references",
            to: archive_key.to_string(),
            note: Some(format!("line {}", item.line_start)),
        });
        c.recs.push(Rec {
            group: Group::Questions,
            kind: "question",
            key,
            hash,
            title: subject,
            num: None,
            fields: f,
            create_only: &["status"],
            optional: &[],
        });
    }
}

// ---------------------------------------------------------------- words

/// Split the bytes of a words file into parts of at most
/// [`MAX_PART_BYTES`], at line ends where there is one.
pub fn split_parts(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() <= MAX_PART_BYTES {
            out.push(rest);
            break;
        }
        let mut cut = MAX_PART_BYTES;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(nl) = rest[..cut].rfind('\n') {
            cut = nl + 1;
        }
        let (a, b) = rest.split_at(cut);
        out.push(a);
        rest = b;
    }
    out
}

fn said_on(file: &str) -> Option<String> {
    let d = file.get(..10)?;
    valid_date(d).then(|| d.to_string())
}

// ------------------------------------------------------------ everything

/// Convert every source. Parse failures become blockers and the file is
/// skipped; nothing here fails the whole call.
pub fn convert_all(src: &Source, zone: &Zone) -> Converted {
    let mut c = Converted::default();

    // parse first: the hints need both series
    let dfile = match src.tree.get(D_PATH) {
        Some(t) => match parse_d_file(t) {
            Ok(f) => Some(f),
            Err(e) => {
                c.block(D_PATH, parse_class(&e));
                None
            }
        },
        None => None,
    };
    let ffile = match &src.public_f {
        Some(t) => match parse_f_file(t) {
            Ok(f) => Some(f),
            Err(e) => {
                c.block(crate::source::PUBLIC_F, parse_class(&e));
                None
            }
        },
        None => None,
    };

    let mut have: BTreeSet<String> = BTreeSet::new();
    if let Some(d) = &dfile {
        have.extend(d.decisions.iter().map(|x| d_key(x.n)));
    }
    if let Some(f) = &ffile {
        have.extend(f.decisions.iter().map(|x| f_key(x.n)));
    }
    let hinted = hint_pass(&mut c, dfile.as_ref(), ffile.as_ref(), &have);

    // D series, and its header (no record owns it: an archive article)
    if let Some(d) = &dfile {
        for w in &d.warnings {
            c.warn(
                Group::LegacyDecisions,
                format!("{D_PATH} line {}: {}", w.line, w.message),
            );
        }
        if !d.preamble.is_empty() {
            article_rec(
                &mut c,
                Group::Archive,
                D_PATH,
                format!("{REPO_EA}:{D_PATH}#preamble"),
                "Archive: header of the D decision log".into(),
                "reference",
                "flynnos.archive",
                &d.preamble,
            );
        }
        let mut sorted: Vec<&LegacyDecision> = d.decisions.iter().collect();
        sorted.sort_by_key(|x| x.n);
        for x in sorted {
            d_rec(&mut c, x, zone);
        }
    }

    // F series
    if let Some(f) = &ffile {
        for w in &f.warnings {
            c.warn(
                Group::Decisions,
                format!("{} line {}: {}", crate::source::PUBLIC_F, w.line, w.message),
            );
        }
        let mut sorted: Vec<&FDecision> = f.decisions.iter().collect();
        sorted.sort_by_key(|x| x.n);
        for x in sorted {
            let am = hinted.amends.get(&x.n).cloned().unwrap_or_default();
            f_rec(&mut c, x, zone, &am);
            for (file, anchors) in f_words(x) {
                let to = file_key(&format!("docs/source/{file}"));
                if src.tree.contains_key(&format!("docs/source/{file}")) {
                    c.add_link(LinkWant {
                        from: f_key(x.n),
                        ty: "references",
                        to,
                        note: (!anchors.is_empty()).then(|| clip(&anchors.join(", "), 200)),
                    });
                } else {
                    c.look.push(format!(
                        "F-{:03} points at a words file that is not in docs/source",
                        x.n
                    ));
                }
            }
        }
    }

    // words
    for (path, text) in &src.tree {
        if classify(path) != Some(OwnedKind::Words) {
            continue;
        }
        let file = path.trim_start_matches("docs/source/").to_string();
        c.words.push(WordsFile {
            key: file_key(path),
            title: clip(&heading_or_stem(text, path), 160),
            said_on: said_on(&file),
            file,
            text: text.clone(),
        });
    }

    // instructions
    let mut instr_index: Vec<(String, String)> = Vec::new();
    for f in InstrFile::ALL {
        let Some(text) = src.tree.get(f.name()) else {
            continue;
        };
        let secs = parse_instructions(f, text);
        let mut used = BTreeSet::new();
        for s in &secs {
            let code = fit_code(&s.code, &mut used);
            if code != s.code {
                c.warn(
                    Group::Instructions,
                    format!("{} {}: code shortened", f.name(), s.code),
                );
            }
            instr_rec(&mut c, s, &code);
            instr_index.push((s.code.clone(), format!("{REPO_EA}:{}#{}", f.name(), code)));
        }
    }

    // rules
    if let Some(r) = &src.rules_draft {
        rule_recs(&mut c, r, &instr_index);
    }

    // archive, components, log, questions
    for (path, text) in &src.tree {
        match classify(path) {
            Some(OwnedKind::Pending) | Some(OwnedKind::OpenQuestions) => {
                let key = file_key(path);
                article_rec(
                    &mut c,
                    Group::Archive,
                    path,
                    key.clone(),
                    format!("Archive: {}", path.rsplit('/').next().unwrap_or(path)),
                    "reference",
                    "flynnos.archive",
                    text,
                );
                question_recs(&mut c, path, text, &key);
            }
            Some(OwnedKind::Component) => article_rec(
                &mut c,
                Group::Components,
                path,
                file_key(path),
                heading_or_stem(text, path),
                "reference",
                "flynnos.components",
                text,
            ),
            Some(OwnedKind::Log) => article_rec(
                &mut c,
                Group::Logs,
                path,
                file_key(path),
                heading_or_stem(text, path),
                "note",
                "flynnos.log",
                text,
            ),
            _ => {}
        }
    }

    // keys must be unique
    let mut keys = BTreeSet::new();
    for r in &c.recs {
        if !keys.insert(r.key.clone()) {
            c.blockers.push(Blocker {
                at: r.key.clone(),
                what: "two records with one import key".into(),
            });
        }
    }
    c
}

// -------------------------------------------------- the way back (checks)

/// A `legacy_decision` field map back to the mirror's struct.
pub fn d_from_fields(n: u32, f: &Map<String, Value>) -> LegacyDecision {
    let text = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let heading = text("heading");
    let (last, title, stamp) = match flynnos_mirror::parse::head::parse_d_heading(
        heading.strip_prefix("## ").unwrap_or(""),
    ) {
        Some(h) => (h.last, h.title, h.stamp),
        None => (None, text("title"), stamp_of(f)),
    };
    let addenda = f
        .get("addenda")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let (pos, heading) = addendum_parts(x)?;
                    let h = flynnos_mirror::parse::head::parse_d_heading(
                        heading.strip_prefix("## ").unwrap_or(""),
                    );
                    Some(DAddendum {
                        heading,
                        md: x.get("body")?.as_str()?.to_string(),
                        title: h.as_ref().map(|h| h.title.clone()).unwrap_or_default(),
                        stamp: h.and_then(|h| h.stamp),
                        file_pos: pos.unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    LegacyDecision {
        n,
        heading,
        md: text("md"),
        title,
        stamp,
        group_last: last,
        group_of: f
            .get("group_of")
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("D-"))
            .and_then(|s| s.parse().ok()),
        addenda,
        file_pos: f
            .get("file_pos")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0),
    }
}

/// A `decision` field map back to the mirror's struct.
pub fn f_from_fields(n: u32, f: &Map<String, Value>) -> FDecision {
    let text = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let addenda = f
        .get("addenda")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let (pos, heading) = addendum_parts(x)?;
                    let h = parse_f_heading(heading.strip_prefix("## ")?)?;
                    Some(FAddendum {
                        kind: h.kind.unwrap_or(AddKind::Addendum),
                        stamp: h.stamp,
                        title: h.title,
                        body: x.get("body")?.as_str()?.to_string(),
                        file_pos: pos,
                        words: Vec::new(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    FDecision {
        n,
        stamp: stamp_of(f),
        title: text("title"),
        body: text("body"),
        file_pos: f
            .get("file_pos")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok()),
        words: Vec::new(),
        addenda,
    }
}

/// An `instruction` field map back to the mirror's struct.
pub fn instr_from_fields(file: InstrFile, f: &Map<String, Value>) -> Instruction {
    let text = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    Instruction {
        file,
        code: text("code"),
        md: text("md"),
        file_pos: f
            .get("file_pos")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0),
    }
}

/// The most characters in a ticket subject (the tickets plugin's cap).
const SUBJECT_MAX: usize = 80;

/// An imported question's subject (the first line of its title, cut to 80
/// characters) and body (the whole title leads it when it was cut).
fn question_subject_and_body(title: &str, text: &str) -> (String, String) {
    let first = title.lines().next().unwrap_or("").trim();
    let subject = if first.is_empty() {
        "question".to_string()
    } else {
        clip(first, SUBJECT_MAX)
    };
    let body = if chars(first) > SUBJECT_MAX && !text.contains(first) {
        format!("{first}\n\n{text}")
    } else {
        text.to_owned()
    };
    (subject, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FT-403 (R7): a question whose `import_key` is over text(200) is a
    /// blocker in the dry run, not a record the server would refuse later; a
    /// key at the limit is fine.
    #[test]
    fn a_question_key_over_200_chars_is_a_blocker() {
        let text = "- Is the shed door painted?\n";
        let ok_path = "p".repeat(200 - "ea:".len() - "#t-0123456789".len());
        let mut c = Converted::default();
        question_recs(&mut c, &ok_path, text, "ea:archive");
        assert!(c.blockers.is_empty(), "{:?}", c.blockers);
        assert_eq!(c.recs.len(), 1);
        assert_eq!(c.recs[0].key.chars().count(), 200);

        let mut c = Converted::default();
        question_recs(&mut c, &format!("{ok_path}x"), text, "ea:archive");
        assert_eq!(c.blockers.len(), 1);
        assert!(
            c.blockers[0].what.contains("import_key"),
            "{:?}",
            c.blockers
        );
        assert!(c.recs.is_empty());
    }

    #[test]
    fn addendum_titles_round_trip() {
        let t = encode_addendum_title(Some(7), "## D-005 status update (2026-01-05): x");
        assert_eq!(
            decode_addendum_title(&t),
            Some((Some(7), "## D-005 status update (2026-01-05): x"))
        );
        let t = encode_addendum_title(None, "## F-004 addendum");
        assert_eq!(decode_addendum_title(&t), Some((None, "## F-004 addendum")));
        assert_eq!(decode_addendum_title("no at sign"), None);
    }

    /// FT-381b: the position and verbatim heading have their own fields; a
    /// record written with the old `@pos heading` title still reads back.
    #[test]
    fn addenda_read_both_the_new_fields_and_the_old_title() {
        let head = "## D-005 status update (2026-01-05): x";
        let new = json!({"title": "x", "pos": 7, "heading": head, "body": "b"});
        assert_eq!(addendum_parts(&new), Some((Some(7), head.to_string())));
        let old = json!({"title": encode_addendum_title(Some(7), head), "body": "b"});
        assert_eq!(addendum_parts(&old), Some((Some(7), head.to_string())));
        let no_pos = json!({"title": "x", "heading": "## F-004 addendum", "body": "b"});
        assert_eq!(
            addendum_parts(&no_pos),
            Some((None, "## F-004 addendum".to_string()))
        );
        assert_eq!(
            addendum_parts(&json!({"title": "plain", "body": "b"})),
            None
        );
        for item in [new, old] {
            let f = json!({"heading": "## D-005 x", "md": "m", "addenda": [item]});
            let d = d_from_fields(5, f.as_object().unwrap());
            assert_eq!(d.addenda.len(), 1);
            assert_eq!(d.addenda[0].file_pos, 7);
            assert_eq!(d.addenda[0].heading, head);
            assert_eq!(d.addenda[0].md, "b");
        }
    }

    #[test]
    fn a_short_title_stands_in_for_a_long_or_blank_one() {
        assert_eq!(add_title("  ", "## F-1 addendum"), "## F-1 addendum");
        assert_eq!(add_title("T", "## F-1 addendum"), "T");
        assert_eq!(add_title("", &"h".repeat(300)).chars().count(), 200);
    }

    #[test]
    fn stamps_become_datetimes_in_the_home_zone() {
        let z = Zone::default();
        let st = Stamp::parse("2026-01-03 08:30", false);
        let (a, w) = stamp_fields(&st, &z);
        assert_eq!(
            a.as_deref(),
            Some("2026-01-03T08:30-07:00[America/Phoenix]")
        );
        assert_eq!(w, None);
        let st = Stamp::parse("2026-01-03 21:07-21:12", false);
        let (a, w) = stamp_fields(&st, &z);
        assert_eq!(a.as_deref(), Some("2026-01-03"));
        assert_eq!(w.as_deref(), Some("21:07-21:12"));
        let st = Stamp::parse("2026-02-30 08:30", false);
        let (a, w) = stamp_fields(&st, &z);
        assert_eq!(a, None);
        assert!(w.is_some());
    }

    #[test]
    fn stamp_fields_and_back() {
        let z = Zone::default();
        for inner in ["2026-01-03 08:30", "2026-01-03 21:07-21:12", "2026-01-02"] {
            let st = Stamp::parse(inner, false);
            let (a, w) = stamp_fields(&st, &z);
            let mut m = Map::new();
            if let Some(a) = a {
                m.insert("decided_at".into(), json!(a));
            }
            if let Some(w) = w {
                m.insert("when_text".into(), json!(w));
            }
            assert_eq!(stamp_of(&m), Some(st), "{inner}");
        }
    }

    #[test]
    fn codes_are_shortened_and_kept_unique() {
        let mut used = BTreeSet::new();
        let a = fit_code("a-very-long-section-name-indeed", &mut used);
        let b = fit_code("a-very-long-section-name-again", &mut used);
        assert!(chars(&a) <= 16 && chars(&b) <= 16);
        assert_ne!(a, b);
    }

    #[test]
    fn parts_split_at_line_ends_and_join_back() {
        let line = "x".repeat(99) + "\n";
        let text = line.repeat(20_000);
        let parts = split_parts(&text);
        assert!(parts.len() >= 3);
        assert!(parts.iter().all(|p| p.len() <= MAX_PART_BYTES));
        assert!(parts.iter().all(|p| p.ends_with('\n')));
        assert_eq!(parts.concat(), text);
        assert!(split_parts("").is_empty());
    }

    #[test]
    fn a_long_question_title_is_cut_to_80_with_the_whole_title_in_the_body() {
        let title = "q".repeat(150);
        let (subject, body) = question_subject_and_body(&title, "details");
        assert_eq!(subject.chars().count(), 80);
        assert!(body.starts_with(&title) && body.ends_with("details"));
        let (subject, body) = question_subject_and_body("short?", "short? and more");
        assert_eq!(
            (subject.as_str(), body.as_str()),
            ("short?", "short? and more")
        );
    }
}
