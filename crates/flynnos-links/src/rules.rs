//! The rules table: one row per link type.

use crate::refs::Ref;

/// What may sit at one end of a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// any item, whatever its prefix
    Any,
    /// an item of this prefix (`FT`)
    Prefix(String),
    /// the same prefix as the other end (`parent`, `supersedes`)
    SameAsFrom,
    /// any item, when the link starts at an item of this prefix (a note is
    /// `about` anything, FT-860)
    AnyFrom(String),
    Url,
    Gh,
    Blob,
}

impl End {
    /// The end in words, for an error that says what fits.
    pub fn words(&self) -> String {
        match self {
            End::Any => "any item".to_owned(),
            End::Prefix(p) => format!("a {p} item"),
            End::SameAsFrom => "an item of the same kind as the other end".to_owned(),
            End::AnyFrom(p) => format!("any item, from a {p} item"),
            End::Url => "url:https://... (an outside page)".to_owned(),
            End::Gh => "gh:owner/repo#N (a GitHub issue or PR)".to_owned(),
            End::Blob => "blob:sha256:<hex> (an uploaded file)".to_owned(),
        }
    }

    fn accepts(&self, r: &Ref, from: Option<&Ref>) -> bool {
        match (self, r) {
            (End::Any, Ref::Item { .. }) => true,
            (End::Prefix(p), Ref::Item { prefix, .. }) => p == prefix,
            (End::SameAsFrom, Ref::Item { prefix, .. }) => {
                matches!(from, Some(Ref::Item { prefix: fp, .. }) if fp == prefix)
            }
            (End::AnyFrom(p), Ref::Item { .. }) => {
                matches!(from, Some(Ref::Item { prefix: fp, .. }) if fp == p)
            }
            (End::Url, Ref::Url(_)) | (End::Gh, Ref::Gh { .. }) | (End::Blob, Ref::Blob(_)) => true,
            _ => false,
        }
    }
}

/// Who may write a link of this type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetBy {
    /// the `link` op
    Link,
    /// `create.parent` and `move` only; `link type=parent` is refused
    MoveOnly,
    /// the server writes it (spawned copies); the `link` op is refused
    Server,
}

/// How one link type behaves. Wording in both directions lives here, not in
/// the link record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRule {
    pub name: String,
    pub outward: String,
    pub inward: String,
    pub from: Vec<End>,
    pub to: Vec<End>,
    /// stored once with `from < to`; reads the same from both ends
    pub symmetric: bool,
    /// a loop through links of this type is refused (batch edges included)
    pub acyclic: bool,
    /// most live links of this type out of one item
    pub max_out: Option<u32>,
    /// most live links of this type into one end
    pub max_in: Option<u32>,
    /// an `anchor` (page or quote) is allowed
    pub anchor: bool,
    /// `meta` is allowed (attachments: filename, caption)
    pub meta: bool,
    pub set_by: SetBy,
    /// A requirement a plugin rule pack enforces (`maintenance` needs an
    /// `about` link). Shown in the rules list; this crate does not check it.
    pub requires: Option<String>,
    pub description: String,
    /// Where a plugin rule pack lets this type start and end, when that is
    /// narrower than `from`/`to` (projects: `needs` joins stages, `tracks`
    /// starts at a step). Empty means the same as `from`/`to`. Only the
    /// "types that fit" hint reads it (FT-971); the pack's rule enforces it.
    pub hint_from: Vec<End>,
    pub hint_to: Vec<End>,
}

impl LinkRule {
    /// The words for this link seen from one end.
    pub fn phrase(&self, from_the_far_end: bool) -> &str {
        if from_the_far_end && !self.symmetric {
            &self.inward
        } else {
            &self.outward
        }
    }

    pub fn accepts_from(&self, r: &Ref) -> bool {
        self.from.iter().any(|e| e.accepts(r, None))
    }

    pub fn accepts_to(&self, r: &Ref, from: &Ref) -> bool {
        self.to.iter().any(|e| e.accepts(r, Some(from)))
    }

    /// The order a symmetric link is stored in (`from < to`); other types
    /// keep the order given.
    pub fn canonical_ends(&self, from: Ref, to: Ref) -> (Ref, Ref) {
        if self.symmetric && to < from {
            (to, from)
        } else {
            (from, to)
        }
    }

    /// A type a plugin declared by name only. Its outward words are the name;
    /// the projects plugin's two read as English from the far end too.
    fn legacy(name: &str, acyclic: bool, description: &str) -> LinkRule {
        let inward = match name {
            "needs" => "needed by".to_owned(),
            "tracks" => "tracked by".to_owned(),
            "follows" => "followed by".to_owned(),
            _ => format!("{name} (inward)"),
        };
        // the projects pack's rules: PJ-002 (stage to stage), PJ-003 (a step
        // tracks a ticket, epic, article or asset)
        let pre = |p: &str| End::Prefix(p.to_owned());
        let (hint_from, hint_to) = match name {
            "needs" => (vec![pre("ST")], vec![pre("ST")]),
            "tracks" => (vec![pre("SP")], vec![pre("FT"), pre("CDX"), pre("AS")]),
            "follows" => (vec![pre("SU")], vec![pre("SU")]),
            _ => (Vec::new(), Vec::new()),
        };
        LinkRule {
            name: name.to_owned(),
            outward: name.to_owned(),
            inward,
            from: vec![End::Any],
            to: vec![End::Any],
            symmetric: false,
            acyclic,
            max_out: None,
            max_in: None,
            anchor: false,
            meta: false,
            set_by: SetBy::Link,
            requires: None,
            description: description.to_owned(),
            hint_from,
            hint_to,
        }
    }

    /// Would a link of this type from `from` to `to` pass, as far as the
    /// table and the pack's narrower ends say (FT-971)?
    pub fn fits(&self, from: &Ref, to: &Ref) -> bool {
        let ends = |hint: &[End], all: &[End], r: &Ref, f: Option<&Ref>| {
            let list = if hint.is_empty() { all } else { hint };
            list.iter().any(|e| e.accepts(r, f))
        };
        self.set_by == SetBy::Link
            && ends(&self.hint_from, &self.from, from, None)
            && ends(&self.hint_to, &self.to, to, Some(from))
    }
}

/// The table of link types.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LinkTable {
    rules: Vec<LinkRule>,
}

fn p(s: &str) -> End {
    End::Prefix(s.to_owned())
}

fn rule(
    name: &str,
    outward: &str,
    inward: &str,
    from: Vec<End>,
    to: Vec<End>,
    description: &str,
) -> LinkRule {
    LinkRule {
        name: name.to_owned(),
        outward: outward.to_owned(),
        inward: inward.to_owned(),
        from,
        to,
        symmetric: false,
        acyclic: false,
        max_out: None,
        max_in: None,
        anchor: false,
        meta: false,
        set_by: SetBy::Link,
        requires: None,
        description: description.to_owned(),
        hint_from: Vec::new(),
        hint_to: Vec::new(),
    }
}

impl LinkTable {
    pub fn empty() -> Self {
        LinkTable::default()
    }

    /// The thirteen link types of the tickets spec (section 3), and
    /// `corrects` (FT-1913).
    pub fn standard() -> Self {
        let mut parent = rule(
            "parent",
            "parent of",
            "child of",
            vec![p("FT"), p("AS"), p("PL")],
            vec![End::SameAsFrom],
            "set by create.parent or move only; one parent; acyclic",
        );
        parent.acyclic = true;
        parent.max_out = Some(1);
        parent.set_by = SetBy::MoveOnly;

        let mut blocks = rule(
            "blocks",
            "blocks",
            "blocked by",
            vec![p("FT")],
            vec![p("FT")],
            "from must finish before to can start; acyclic, batch edges included",
        );
        blocks.acyclic = true;

        let mut relates = rule(
            "relates",
            "relates to",
            "relates to",
            vec![End::Any],
            vec![End::Any],
            "a loose relation, symmetric, stored once with from < to",
        );
        relates.symmetric = true;

        let duplicates = rule(
            "duplicates",
            "duplicates",
            "duplicated by",
            vec![p("FT")],
            vec![p("FT")],
            "closing with resolution=duplicate requires one",
        );

        // a plain relation: closing the fix does not close what it fixes
        let fixes = rule(
            "fixes",
            "fixes",
            "fixed by",
            vec![p("FT")],
            vec![p("FT")],
            "the work that repairs another ticket; closes nothing by itself",
        );

        let supersedes = rule(
            "supersedes",
            "supersedes",
            "superseded by",
            vec![End::Any],
            vec![End::SameAsFrom],
            "replaces another item of the same family",
        );

        // what a wrong statement was put right by; the old one stays as it is
        let corrects = rule(
            "corrects",
            "corrects",
            "corrected by",
            vec![End::Any],
            vec![End::Any],
            "puts right something the other item says; changes and closes nothing by itself",
        );

        let mut sparked = rule(
            "sparked",
            "sparked",
            "sparked by",
            vec![End::Any],
            vec![p("FT")],
            "where an idea or ticket came from",
        );
        // the line of a note a ticket was made from, as a quote (FT-866)
        sparked.anchor = true;

        let mut references = rule(
            "references",
            "references",
            "referenced by",
            vec![End::Any],
            vec![End::Any, End::Url, End::Gh, End::Blob],
            "points at a document, page or issue; an anchor is allowed",
        );
        references.anchor = true;

        let mut about = rule(
            "about",
            "is about",
            "subject of",
            vec![p("FT"), p("RS"), p("NT"), p("CP")],
            vec![
                p("AS"),
                p("PL"),
                End::AnyFrom("NT".into()),
                End::AnyFrom("CP".into()),
            ],
            "what a ticket or series is about; a note or a handoff may be about any item",
        );
        about.requires =
            Some("a maintenance ticket needs at least one about link to an asset".into());

        let mut in_project = rule(
            "in_project",
            "in project",
            "holds",
            vec![p("FT")],
            vec![p("PJ")],
            "at most one project per ticket",
        );
        in_project.max_out = Some(1);

        let mut instance_of = rule(
            "instance_of",
            "instance of",
            "has instances",
            vec![p("FT")],
            vec![p("RS")],
            "a spawned copy of a series",
        );
        instance_of.set_by = SetBy::Server;

        let scheduled_as = rule(
            "scheduled_as",
            "scheduled as",
            "schedules",
            vec![p("FT")],
            vec![p("EV"), p("RM")],
            "waits for the calendar plugin",
        );

        let mut attachment = rule(
            "attachment",
            "has attachment",
            "attached to",
            vec![End::Any],
            vec![End::Blob],
            "a file attached to an item; meta {filename, caption}",
        );
        attachment.meta = true;

        LinkTable {
            rules: vec![
                parent,
                blocks,
                relates,
                duplicates,
                fixes,
                supersedes,
                corrects,
                sparked,
                references,
                about,
                in_project,
                instance_of,
                scheduled_as,
                attachment,
            ],
        }
    }

    pub fn get(&self, name: &str) -> Option<&LinkRule> {
        self.rules.iter().find(|r| r.name == name)
    }

    pub fn rules(&self) -> &[LinkRule] {
        &self.rules
    }

    pub fn names(&self) -> Vec<&str> {
        self.rules.iter().map(|r| r.name.as_str()).collect()
    }

    /// Add a row. Refuses a name that is already there.
    pub fn add(&mut self, rule: LinkRule) -> Result<(), String> {
        if self.get(&rule.name).is_some() {
            return Err(format!("link type {} is already in the table", rule.name));
        }
        self.rules.push(rule);
        Ok(())
    }

    /// Fold in a link type an older plugin declared by name, an acyclic flag
    /// and a description only. A name the table already has keeps its
    /// wording and cardinality, takes the plugin's acyclic flag, and accepts
    /// any item at both ends (the plugin was written before ends existed); a
    /// new name becomes a row with no limits.
    pub fn declare(&mut self, name: &str, acyclic: bool, description: &str) {
        match self.rules.iter_mut().find(|r| r.name == name) {
            Some(r) => {
                if r.set_by == SetBy::Link {
                    r.acyclic = r.acyclic || acyclic;
                    r.from = vec![End::Any];
                    r.to = vec![End::Any];
                    if r.name == "references" {
                        r.to = vec![End::Any, End::Url, End::Gh, End::Blob];
                    }
                }
            }
            None => self
                .rules
                .push(LinkRule::legacy(name, acyclic, description)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_table_has_the_fourteen_types_with_both_wordings() {
        let t = LinkTable::standard();
        assert_eq!(t.rules().len(), 14);
        let b = t.get("blocks").unwrap();
        assert_eq!((b.phrase(false), b.phrase(true)), ("blocks", "blocked by"));
        assert!(b.acyclic);
        let r = t.get("relates").unwrap();
        assert!(r.symmetric);
        assert_eq!(r.phrase(true), "relates to");
        assert_eq!(t.get("in_project").unwrap().max_out, Some(1));
        assert_eq!(t.get("parent").unwrap().set_by, SetBy::MoveOnly);
    }

    /// `fixes` is a plain relation between two tickets, like `duplicates`.
    #[test]
    fn fixes_joins_two_tickets_and_limits_nothing() {
        let t = LinkTable::standard();
        let f = t.get("fixes").unwrap();
        assert_eq!((f.phrase(false), f.phrase(true)), ("fixes", "fixed by"));
        let (a, b) = (Ref::item("FT", 1), Ref::item("FT", 2));
        assert!(f.accepts_from(&a) && f.accepts_to(&b, &a));
        assert!(!f.accepts_from(&Ref::item("CDX", 1)));
        assert!(!f.accepts_to(&Ref::item("CDX", 1), &a));
        assert!(!f.acyclic && !f.symmetric);
        assert_eq!((f.max_out, f.max_in), (None, None));
        assert_eq!((f.set_by, f.requires.is_none()), (SetBy::Link, true));
    }

    /// FT-1913: `corrects` joins any item to any item, one way round.
    #[test]
    fn corrects_joins_any_item_to_any_item() {
        let t = LinkTable::standard();
        let c = t.get("corrects").unwrap();
        assert_eq!(
            (c.phrase(false), c.phrase(true)),
            ("corrects", "corrected by")
        );
        for from in ["FT", "CDX", "F", "SU", "NT", "AS", "CP"] {
            for to in ["FT", "CDX", "F", "SU", "NT", "AS", "CP"] {
                let (a, b) = (Ref::item(from, 1), Ref::item(to, 2));
                assert!(c.fits(&a, &b), "{from} {to}");
                assert_eq!(c.canonical_ends(b.clone(), a.clone()), (b, a));
            }
        }
        assert!(!c.accepts_to(&Ref::Url("https://x.test".into()), &Ref::item("FT", 1)));
        assert!(!c.acyclic && !c.symmetric);
        assert_eq!((c.max_out, c.max_in, c.set_by), (None, None, SetBy::Link));
    }

    /// FT-860: a note is about any item; a ticket is still about an asset
    /// or a place only.
    #[test]
    fn a_note_is_about_any_item_and_a_ticket_still_is_not() {
        let t = LinkTable::standard();
        let a = t.get("about").unwrap();
        let (nt, ft) = (Ref::item("NT", 1), Ref::item("FT", 2));
        assert!(a.accepts_from(&nt));
        for to in ["FT", "CDX", "AS", "NT", "DV"] {
            assert!(a.accepts_to(&Ref::item(to, 3), &nt), "{to}");
        }
        assert!(a.accepts_to(&Ref::item("AS", 3), &ft));
        assert!(!a.accepts_to(&Ref::item("FT", 3), &ft));
        assert!(!a.accepts_to(&Ref::item("CDX", 3), &ft));
        assert!(!a.accepts_from(&Ref::item("CDX", 3)));
    }

    /// FT-1073: a handoff (a CP record) is about its ticket.
    #[test]
    fn a_handoff_is_about_its_ticket() {
        let t = LinkTable::standard();
        let a = t.get("about").unwrap();
        let cp = Ref::item("CP", 1);
        assert!(a.accepts_from(&cp));
        for to in ["FT", "AS", "CDX", "NT"] {
            assert!(a.accepts_to(&Ref::item(to, 3), &cp), "{to}");
        }
    }

    #[test]
    fn a_projects_link_reads_as_words_from_the_far_end() {
        let mut t = LinkTable::standard();
        t.declare("tracks", false, "x");
        t.declare("needs", true, "x");
        t.declare("follows", false, "x");
        assert_eq!(t.get("follows").unwrap().phrase(true), "followed by");
        assert_eq!(t.get("tracks").unwrap().phrase(true), "tracked by");
        assert_eq!(t.get("needs").unwrap().phrase(true), "needed by");
    }

    #[test]
    fn ends_and_symmetric_order() {
        let t = LinkTable::standard();
        let ft = Ref::item("FT", 1);
        let pj = Ref::item("PJ", 2);
        let r = t.get("in_project").unwrap();
        assert!(r.accepts_from(&ft) && r.accepts_to(&pj, &ft));
        assert!(!r.accepts_to(&ft, &ft));
        let s = t.get("supersedes").unwrap();
        assert!(s.accepts_to(&Ref::item("FT", 9), &ft));
        assert!(!s.accepts_to(&Ref::item("AS", 9), &ft));
        let rel = t.get("relates").unwrap();
        let (a, b) = rel.canonical_ends(Ref::item("FT", 5), Ref::item("FT", 2));
        assert_eq!((a, b), (Ref::item("FT", 2), Ref::item("FT", 5)));
    }

    #[test]
    fn a_legacy_declaration_relaxes_ends_and_adds_new_names() {
        let mut t = LinkTable::standard();
        t.declare("blocks", true, "x");
        assert!(t.get("blocks").unwrap().accepts_from(&Ref::item("AS", 1)));
        t.declare("mentions", false, "loose");
        let m = t.get("mentions").unwrap();
        assert!(!m.acyclic && m.max_out.is_none());
        // a type the server owns is not relaxed
        t.declare("instance_of", false, "");
        assert!(
            !t.get("instance_of")
                .unwrap()
                .accepts_from(&Ref::item("AS", 1))
        );
    }
}
