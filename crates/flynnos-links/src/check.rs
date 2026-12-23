//! The link checks, as pure functions.
//!
//! Each check takes a read view of the links that exist (a closure) and the
//! batch of changes a write wants to make, and returns problems; it never
//! writes and never reads a clock. That is the shape the rules layer (K-2)
//! wants: a rule is a function over the live state plus the net effect of a
//! batch. The cycle and cardinality checks judge the **net** graph (live links,
//! minus the batch's removals, plus the batch's additions), so a loop made
//! across two ops of one plan is found, and is reported at every op that
//! adds an edge of the loop.

use crate::refs::{Namespaces, Ref};
use crate::rules::{End, LinkRule, LinkTable, SetBy};
use crate::{MAX_FILENAME, MAX_NOTE};
use std::collections::{BTreeMap, BTreeSet};

/// One refusal, located by JSON Pointer into the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkProblem {
    pub at: String,
    /// `invalid_argument`, `not_supported`, `not_permitted`, `cycle` or `illegal_state`
    pub code: &'static str,
    pub message: String,
    pub fix: Option<String>,
}

impl LinkProblem {
    fn new(at: impl Into<String>, code: &'static str, message: impl Into<String>) -> Self {
        LinkProblem {
            at: at.into(),
            code,
            message: message.into(),
            fix: None,
        }
    }
    fn fix(mut self, f: impl Into<String>) -> Self {
        self.fix = Some(f.into());
        self
    }
}

/// One link change in a batch. `N` is how the caller names an end (an item
/// id, or a handle for an item the batch creates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change<N> {
    Add {
        at: String,
        from: N,
        ty: String,
        to: N,
    },
    Remove {
        at: String,
        from: N,
        ty: String,
        to: N,
    },
}

/// The optional parts of a link, for the shape check.
#[derive(Clone, Copy, Debug, Default)]
pub struct Extras<'a> {
    pub note: Option<&'a str>,
    pub has_anchor: bool,
    pub meta_filename: Option<&'a str>,
    pub has_meta: bool,
}

/// Check that a link type exists and that the `link` op may write it. A
/// `parent` is set with `move` (or `create.parent`), a server-owned type is
/// never written by a caller.
pub fn check_type(table: &LinkTable, at: &str, ty: &str) -> Vec<LinkProblem> {
    let Some(rule) = table.get(ty) else {
        return vec![
            LinkProblem::new(
                format!("{at}/type"),
                "invalid_argument",
                format!("unknown link type {ty:?}"),
            )
            .fix(format!("link types: {}", table.names().join(", "))),
        ];
    };
    match rule.set_by {
        SetBy::MoveOnly => vec![
            LinkProblem::new(
                format!("{at}/type"),
                "invalid_argument",
                "a parent is not set with link: an item has one parent and it moves with move",
            )
            .fix(
                "use {\"op\":\"move\",\"id\":\"<child>\",\"expected_version\":\"v:N\",\"parent\":\"<parent>\"}, or give create a \"parent\"",
            ),
        ],
        SetBy::Server => vec![
            LinkProblem::new(
                format!("{at}/type"),
                "not_permitted",
                format!("{ty} links are written by the server, not with link"),
            )
            .fix("they appear when the thing that owns them is changed"),
        ],
        SetBy::Link => Vec::new(),
    }
}

/// What fits a refused end (FT-701): where this type may start or end, and
/// the types that do fit these two ends.
fn ends_fix(
    table: &LinkTable,
    ty: &str,
    rule: &LinkRule,
    from: &Ref,
    to: &Ref,
    from_end: bool,
) -> String {
    // the pack's narrower ends, when it has them, are what passes
    let pick = |hint: &[End], all: &[End]| {
        if hint.is_empty() {
            all.to_vec()
        } else {
            hint.to_vec()
        }
    };
    let ends = if from_end {
        pick(&rule.hint_from, &rule.from)
    } else {
        pick(&rule.hint_to, &rule.to)
    };
    // an end that only opens from another start ("any item, from a NT
    // item") says nothing to this start: leave it out (FT-971)
    let words: Vec<String> = ends
        .iter()
        .filter(|e| !matches!(e, End::AnyFrom(p) if !matches!(from, Ref::Item { prefix, .. } if prefix == p)))
        .map(End::words)
        .collect();
    let a = if ty.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    };
    let fits: Vec<&str> = table
        .rules()
        .iter()
        .filter(|r| r.fits(from, to))
        .map(|r| r.name.as_str())
        .collect();
    let side = if from_end { "starts at" } else { "ends at" };
    let mut s = format!("{a} {ty} link {side}: {}", words.join(", "));
    if fits.is_empty() {
        s.push_str("; no link type fits these two ends");
    } else {
        s.push_str(&format!(
            "; types that fit these two ends: {}",
            fits.join(", ")
        ));
    }
    s
}

/// Check one link on its own: the type, who may write it, the namespaces and
/// ends it points between, a self link, and its optional parts. `at` is the
/// pointer of the op (or of the create's `links/i`).
pub fn check_shape(
    table: &LinkTable,
    ns: &Namespaces,
    at: &str,
    ty: &str,
    from: &Ref,
    to: &Ref,
    extras: Extras<'_>,
) -> Vec<LinkProblem> {
    let bad_type = check_type(table, at, ty);
    if !bad_type.is_empty() {
        return bad_type;
    }
    let Some(rule) = table.get(ty) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (end, key) in [(from, "from"), (to, "to")] {
        if let Err(e) = ns.check(end) {
            out.push(
                LinkProblem::new(format!("{at}/{key}"), "not_supported", e.message)
                    .fix("link to a registered namespace, or url:/gh: for something outside"),
            );
        }
    }
    if !out.is_empty() {
        return out;
    }
    if !rule.accepts_from(from) {
        out.push(
            LinkProblem::new(
                format!("{at}/from"),
                "invalid_argument",
                format!("a {ty} link cannot start at {from}"),
            )
            .fix(ends_fix(table, ty, rule, from, to, true)),
        );
    }
    if !rule.accepts_to(to, from) {
        out.push(
            LinkProblem::new(
                format!("{at}/to"),
                "invalid_argument",
                format!("a {ty} link cannot end at {to}"),
            )
            .fix(ends_fix(table, ty, rule, from, to, false)),
        );
    }
    if from == to {
        out.push(LinkProblem::new(
            at,
            "cycle",
            "an item cannot link to itself",
        ));
    }
    if let Some(n) = extras.note
        && (n.is_empty() || n.chars().count() > MAX_NOTE)
    {
        out.push(LinkProblem::new(
            format!("{at}/note"),
            "invalid_argument",
            format!("a note is 1 to {MAX_NOTE} characters"),
        ));
    }
    if extras.has_anchor && !rule.anchor {
        out.push(
            LinkProblem::new(
                format!("{at}/anchor"),
                "invalid_argument",
                format!("a {ty} link takes no anchor"),
            )
            .fix("anchors go on references and sparked links"),
        );
    }
    if extras.has_meta && !rule.meta {
        out.push(LinkProblem::new(
            format!("{at}/meta"),
            "invalid_argument",
            format!("a {ty} link takes no meta"),
        ));
    }
    if rule.meta
        && let Some(f) = extras.meta_filename
        && (f.is_empty() || f.chars().count() > MAX_FILENAME)
    {
        out.push(LinkProblem::new(
            format!("{at}/meta/filename"),
            "invalid_argument",
            format!("a filename is 1 to {MAX_FILENAME} characters"),
        ));
    }
    out
}

/// The net edges of one link type after a batch: what is live, minus what
/// the batch removes, plus what it adds, replayed in order so an add then a
/// remove of the same edge cancels.
struct Net<N> {
    added: BTreeSet<(N, N)>,
    removed: BTreeSet<(N, N)>,
}

impl<N: Clone + Ord> Net<N> {
    fn of(batch: &[Change<N>], ty: &str) -> Net<N> {
        let mut n = Net {
            added: BTreeSet::new(),
            removed: BTreeSet::new(),
        };
        for c in batch {
            match c {
                Change::Add {
                    from, ty: t, to, ..
                } if t == ty => {
                    n.removed.remove(&(from.clone(), to.clone()));
                    n.added.insert((from.clone(), to.clone()));
                }
                Change::Remove {
                    from, ty: t, to, ..
                } if t == ty => {
                    // removing what the batch itself added cancels it; the
                    // removal still stands, as the edge may have been live
                    // before the batch added it back
                    let key = (from.clone(), to.clone());
                    n.added.remove(&key);
                    n.removed.insert(key);
                }
                _ => {}
            }
        }
        n
    }

    fn out(&self, base: &dyn Fn(&str, &N) -> Vec<N>, ty: &str, n: &N) -> Vec<N> {
        let mut v: Vec<N> = base(ty, n)
            .into_iter()
            .filter(|t| !self.removed.contains(&(n.clone(), t.clone())))
            .collect();
        for (f, t) in &self.added {
            if f == n && !v.contains(t) {
                v.push(t.clone());
            }
        }
        v
    }
}

fn types_of<N>(batch: &[Change<N>]) -> BTreeSet<String> {
    batch
        .iter()
        .map(|c| match c {
            Change::Add { ty, .. } | Change::Remove { ty, .. } => ty.clone(),
        })
        .collect()
}

/// Find every added link that closes a loop in an acyclic link type.
/// `base` gives the live out-links of a node for a type. Each add that lies
/// on a loop is one problem, at its own location, so a loop made across two
/// ops is reported at both.
pub fn check_cycles<N: Clone + Ord>(
    table: &LinkTable,
    base: &dyn Fn(&str, &N) -> Vec<N>,
    batch: &[Change<N>],
    name: &dyn Fn(&N) -> String,
) -> Vec<LinkProblem> {
    let mut out = Vec::new();
    for ty in types_of(batch) {
        if !table.get(&ty).is_some_and(|r| r.acyclic) {
            continue;
        }
        let net = Net::of(batch, &ty);
        for c in batch {
            let Change::Add {
                at,
                from,
                ty: t,
                to,
            } = c
            else {
                continue;
            };
            if *t != ty || !net.added.contains(&(from.clone(), to.clone())) {
                continue;
            }
            // is `from` reachable from `to` in the net graph?
            let mut seen = BTreeSet::new();
            let mut stack = vec![to.clone()];
            let mut loops = false;
            while let Some(n) = stack.pop() {
                if n == *from {
                    loops = true;
                    break;
                }
                if seen.insert(n.clone()) {
                    stack.extend(net.out(base, &ty, &n));
                }
            }
            if loops {
                out.push(
                    LinkProblem::new(
                        at.clone(),
                        "cycle",
                        format!(
                            "a {ty} link from {} to {} would make a cycle",
                            name(from),
                            name(to)
                        ),
                    )
                    .fix("drop one link of the loop in the same plan, or use relates"),
                );
            }
        }
    }
    out
}

/// Refuse a batch that leaves an item with more live links of a type than
/// the type allows (`max_out` from the source, `max_in` into the target).
/// Reported at the adds that go over the limit.
///
/// Before and after (kernel spec section 3.2, new violations only): an item
/// is reported only if it was within the limit before the batch and is over
/// it after. An item already over the limit (data older than the rule) does
/// not block a batch that touches it, even one that adds another link.
pub fn check_cardinality<N: Clone + Ord>(
    table: &LinkTable,
    base_out: &dyn Fn(&str, &N) -> Vec<N>,
    base_in: &dyn Fn(&str, &N) -> Vec<N>,
    batch: &[Change<N>],
    name: &dyn Fn(&N) -> String,
) -> Vec<LinkProblem> {
    let mut out = Vec::new();
    for ty in types_of(batch) {
        let Some(rule) = table.get(&ty) else { continue };
        if rule.max_out.is_none() && rule.max_in.is_none() {
            continue;
        }
        let net = Net::of(batch, &ty);
        // (blamed end, far end) of each add the batch nets to, in batch order
        let adds = |key: &dyn Fn(&N, &N) -> (N, N)| -> BTreeMap<N, Vec<(String, N)>> {
            let mut by: BTreeMap<N, Vec<(String, N)>> = BTreeMap::new();
            for c in batch {
                if let Change::Add {
                    at,
                    from,
                    ty: t,
                    to,
                } = c
                    && *t == ty
                    && net.added.contains(&(from.clone(), to.clone()))
                {
                    let (k, far) = key(from, to);
                    let v = by.entry(k).or_default();
                    // the same edge added twice is one edge
                    if !v.iter().any(|(_, f)| *f == far) {
                        v.push((at.clone(), far));
                    }
                }
            }
            by
        };
        // `base` is the node's live far ends; `after` the far ends once the
        // batch is applied (live minus removed, union added). Only adds of a
        // far end that is not live already are new; the first new ones fill
        // the room left, and the rest are blamed.
        let mut judge =
            |node: &N, base: Vec<N>, after: usize, mine: &[(String, N)], max: u32, dir: &str| {
                let max = max as usize;
                if base.len() > max || after <= max {
                    return;
                }
                let new: Vec<&(String, N)> =
                    mine.iter().filter(|(_, f)| !base.contains(f)).collect();
                let room = max.saturating_sub(after - new.len());
                for (at, _) in new.into_iter().skip(room) {
                    out.push(
                    LinkProblem::new(
                        at.clone(),
                        "illegal_state",
                        format!(
                            "{} may have at most {max} {ty} link(s) {dir}; this would make {after}",
                            name(node)
                        ),
                    )
                    .fix("unlink the existing one in the same plan, or keep it"),
                );
                }
            };
        if let Some(max) = rule.max_out {
            for (from, mine) in adds(&|f, t| (f.clone(), t.clone())) {
                let after = net.out(base_out, &ty, &from).len();
                judge(&from, base_out(&ty, &from), after, &mine, max, "going out");
            }
        }
        if let Some(max) = rule.max_in {
            for (to, mine) in adds(&|f, t| (t.clone(), f.clone())) {
                let base = base_in(&ty, &to);
                let mut after: Vec<N> = base
                    .iter()
                    .filter(|f| !net.removed.contains(&((*f).clone(), to.clone())))
                    .cloned()
                    .collect();
                for (_, f) in &mine {
                    if !after.contains(f) {
                        after.push(f.clone());
                    }
                }
                judge(&to, base, after.len(), &mine, max, "coming in");
            }
        }
    }
    out
}

/// All batch checks, problems in the order of the batch.
pub fn check_batch<N: Clone + Ord>(
    table: &LinkTable,
    base_out: &dyn Fn(&str, &N) -> Vec<N>,
    base_in: &dyn Fn(&str, &N) -> Vec<N>,
    batch: &[Change<N>],
    name: &dyn Fn(&N) -> String,
) -> Vec<LinkProblem> {
    let mut out = check_cycles(table, base_out, batch, name);
    out.extend(check_cardinality(table, base_out, base_in, batch, name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    type N = u32;

    fn add(at: &str, f: N, ty: &str, t: N) -> Change<N> {
        Change::Add {
            at: at.into(),
            from: f,
            ty: ty.into(),
            to: t,
        }
    }
    fn rm(at: &str, f: N, ty: &str, t: N) -> Change<N> {
        Change::Remove {
            at: at.into(),
            from: f,
            ty: ty.into(),
            to: t,
        }
    }
    fn live(edges: &'static [(u32, &'static str, u32)]) -> impl Fn(&str, &N) -> Vec<N> {
        move |ty, n| {
            edges
                .iter()
                .filter(|(f, t, _)| f == n && *t == ty)
                .map(|(_, _, to)| *to)
                .collect()
        }
    }
    fn live_in(edges: &'static [(u32, &'static str, u32)]) -> impl Fn(&str, &N) -> Vec<N> {
        move |ty, n| {
            edges
                .iter()
                .filter(|(_, t, to)| to == n && *t == ty)
                .map(|(f, _, _)| *f)
                .collect()
        }
    }
    fn nm(n: &N) -> String {
        format!("n{n}")
    }

    #[test]
    fn a_loop_made_across_two_ops_is_reported_at_both() {
        let t = LinkTable::standard();
        let p = check_cycles(
            &t,
            &live(&[]),
            &[add("/ops/0", 1, "blocks", 2), add("/ops/1", 2, "blocks", 1)],
            &nm,
        );
        let at: Vec<&str> = p.iter().map(|p| p.at.as_str()).collect();
        assert_eq!(at, ["/ops/0", "/ops/1"]);
        assert!(p.iter().all(|p| p.code == "cycle"));
    }

    #[test]
    fn a_loop_through_live_edges_is_found_and_a_removal_in_the_batch_breaks_it() {
        let t = LinkTable::standard();
        static LIVE: [(u32, &str, u32); 2] = [(2, "blocks", 3), (3, "blocks", 1)];
        let p = check_cycles(&t, &live(&LIVE), &[add("/ops/0", 1, "blocks", 2)], &nm);
        assert_eq!(p.len(), 1);
        let p = check_cycles(
            &t,
            &live(&LIVE),
            &[rm("/ops/0", 3, "blocks", 1), add("/ops/1", 1, "blocks", 2)],
            &nm,
        );
        assert!(p.is_empty(), "{p:?}");
        // an add then remove of the same edge leaves nothing to refuse
        let p = check_cycles(
            &t,
            &live(&[]),
            &[
                add("/ops/0", 1, "blocks", 2),
                add("/ops/1", 2, "blocks", 1),
                rm("/ops/2", 2, "blocks", 1),
            ],
            &nm,
        );
        assert!(p.is_empty(), "{p:?}");
    }

    #[test]
    fn only_acyclic_types_are_checked() {
        let t = LinkTable::standard();
        let p = check_cycles(
            &t,
            &live(&[]),
            &[add("/a", 1, "relates", 2), add("/b", 2, "relates", 1)],
            &nm,
        );
        assert!(p.is_empty());
    }

    #[test]
    fn cardinality_counts_the_batch_and_what_it_removes() {
        let t = LinkTable::standard();
        static LIVE: [(u32, &str, u32); 1] = [(1, "in_project", 10)];
        let out = live(&LIVE);
        let inn = live_in(&LIVE);
        let p = check_cardinality(&t, &out, &inn, &[add("/ops/0", 1, "in_project", 11)], &nm);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].at, "/ops/0");
        assert_eq!(p[0].code, "illegal_state");
        // swapping the project in one plan is fine
        let p = check_cardinality(
            &t,
            &out,
            &inn,
            &[
                rm("/ops/0", 1, "in_project", 10),
                add("/ops/1", 1, "in_project", 11),
            ],
            &nm,
        );
        assert!(p.is_empty(), "{p:?}");
        // two adds for a fresh item: the second goes over
        let p = check_cardinality(
            &t,
            &out,
            &inn,
            &[
                add("/ops/0", 2, "in_project", 10),
                add("/ops/1", 2, "in_project", 11),
            ],
            &nm,
        );
        assert_eq!(
            p.iter().map(|p| p.at.as_str()).collect::<Vec<_>>(),
            ["/ops/1"]
        );
    }

    #[test]
    fn cardinality_refuses_only_a_new_violation() {
        let t = LinkTable::standard();
        // n1 is already in two projects (data older than the rule)
        static LIVE: [(u32, &str, u32); 2] = [(1, "in_project", 10), (1, "in_project", 11)];
        let out = live(&LIVE);
        let inn = live_in(&LIVE);
        // adding a third does not create the violation: it was there before
        let p = check_cardinality(&t, &out, &inn, &[add("/ops/0", 1, "in_project", 12)], &nm);
        assert!(p.is_empty(), "{p:?}");
        // an item within the limit before is still refused when it goes over
        let p = check_cardinality(
            &t,
            &out,
            &inn,
            &[
                add("/ops/0", 2, "in_project", 10),
                add("/ops/1", 2, "in_project", 11),
            ],
            &nm,
        );
        assert_eq!(
            p.iter().map(|p| p.at.as_str()).collect::<Vec<_>>(),
            ["/ops/1"]
        );
        // max_in, before and after: a type with at most one link coming in
        let mut t2 = LinkTable::standard();
        let mut r = t2.get("duplicates").unwrap().clone();
        r.name = "one_in".into();
        r.max_in = Some(1);
        t2.add(r).unwrap();
        static BL: [(u32, &str, u32); 2] = [(1, "one_in", 9), (2, "one_in", 9)];
        let (o2, i2) = (live(&BL), live_in(&BL));
        // n9 already has two coming in: one more is not a new violation
        let p = check_cardinality(&t2, &o2, &i2, &[add("/ops/0", 3, "one_in", 9)], &nm);
        assert!(p.is_empty(), "{p:?}");
        // n8 has none: two coming in goes over at the second
        let p = check_cardinality(
            &t2,
            &o2,
            &i2,
            &[add("/ops/0", 3, "one_in", 8), add("/ops/1", 4, "one_in", 8)],
            &nm,
        );
        assert_eq!(
            p.iter().map(|p| p.at.as_str()).collect::<Vec<_>>(),
            ["/ops/1"]
        );
    }

    #[test]
    fn cardinality_counts_an_edge_once_and_blames_the_new_one() {
        let t = LinkTable::standard();
        static LIVE: [(u32, &str, u32); 1] = [(1, "in_project", 10)];
        let (out, inn) = (live(&LIVE), live_in(&LIVE));
        // re-adding the live edge is not a second link
        let p = check_cardinality(&t, &out, &inn, &[add("/ops/0", 1, "in_project", 10)], &nm);
        assert!(p.is_empty(), "{p:?}");
        // a repeat of the live edge first, then a new one: the new one is blamed
        let p = check_cardinality(
            &t,
            &out,
            &inn,
            &[
                add("/ops/0", 1, "in_project", 10),
                add("/ops/1", 1, "in_project", 11),
            ],
            &nm,
        );
        assert_eq!(
            p.iter().map(|p| p.at.as_str()).collect::<Vec<_>>(),
            ["/ops/1"]
        );
        // max_in counts the union of live and added edges
        let mut t2 = LinkTable::standard();
        let mut r = t2.get("duplicates").unwrap().clone();
        r.name = "one_in".into();
        r.max_in = Some(1);
        t2.add(r).unwrap();
        static BL: [(u32, &str, u32); 1] = [(1, "one_in", 9)];
        let (o2, i2) = (live(&BL), live_in(&BL));
        let p = check_cardinality(&t2, &o2, &i2, &[add("/ops/0", 1, "one_in", 9)], &nm);
        assert!(p.is_empty(), "{p:?}");
        let p = check_cardinality(
            &t2,
            &o2,
            &i2,
            &[add("/ops/0", 1, "one_in", 9), add("/ops/1", 2, "one_in", 9)],
            &nm,
        );
        assert_eq!(
            p.iter().map(|p| p.at.as_str()).collect::<Vec<_>>(),
            ["/ops/1"]
        );
    }

    /// FT-971: the "types that fit" hint leaves out what the projects
    /// pack refuses (needs joins stages, tracks starts at a step), and an
    /// end that opens only from another start is not listed.
    #[test]
    fn the_fit_hint_offers_only_types_that_would_pass() {
        let mut t = LinkTable::standard();
        t.declare("needs", true, "x");
        t.declare("tracks", false, "x");
        let mut ns = Namespaces::new();
        for p in ["FT", "AS", "ST", "SP", "NT"] {
            ns.register(p, "x").unwrap();
        }
        let ft1 = Ref::item("FT", 1);
        let ex = Extras::default();
        let p = check_shape(&t, &ns, "/ops/0", "sparked", &ft1, &Ref::item("AS", 1), ex);
        let fix = p[0].fix.clone().unwrap();
        assert!(fix.contains("types that fit"), "{fix}");
        assert!(!fix.contains("needs") && !fix.contains("tracks"), "{fix}");
        // a step may track an asset: offered there
        let p = check_shape(
            &t,
            &ns,
            "/ops/0",
            "sparked",
            &Ref::item("SP", 1),
            &Ref::item("AS", 1),
            ex,
        );
        assert!(p[0].fix.clone().unwrap().contains("tracks"), "{p:?}");
        // about from a ticket: "any item, from a NT item" is not offered
        let p = check_shape(&t, &ns, "/ops/0", "about", &ft1, &Ref::item("FT", 2), ex);
        if let Some(f) = p.first().and_then(|p| p.fix.clone()) {
            assert!(!f.contains("from a NT item"), "{f}");
            assert!(f.starts_with("an about link"), "{f}");
        }
    }

    #[test]
    fn shape_checks_name_the_fix() {
        let t = LinkTable::standard();
        let mut ns = Namespaces::new();
        ns.register("FT", "tickets").unwrap();
        ns.register("PJ", "projects").unwrap();
        let ft1 = Ref::item("FT", 1);
        let ft2 = Ref::item("FT", 2);
        let ex = Extras::default();
        // parent is refused with the move fix
        let p = check_shape(&t, &ns, "/ops/0", "parent", &ft1, &ft2, ex);
        assert_eq!(p[0].at, "/ops/0/type");
        assert!(p[0].fix.as_deref().unwrap().contains("\"op\":\"move\""));
        // unknown namespace
        let p = check_shape(&t, &ns, "/ops/0", "relates", &ft1, &Ref::item("LI", 1), ex);
        assert_eq!(
            (p[0].code, p[0].at.as_str()),
            ("not_supported", "/ops/0/to")
        );
        // wrong end
        let p = check_shape(&t, &ns, "/ops/0", "in_project", &ft1, &ft2, ex);
        assert_eq!(p[0].code, "invalid_argument");
        // server-only
        let p = check_shape(&t, &ns, "/ops/0", "instance_of", &ft1, &ft2, ex);
        assert_eq!(p[0].code, "not_permitted");
        // external ends are fine for references, with an anchor
        let url = Ref::parse("url:https://example.com").unwrap();
        let ex = Extras {
            has_anchor: true,
            ..Extras::default()
        };
        assert!(check_shape(&t, &ns, "/x", "references", &ft1, &url, ex).is_empty());
        let p = check_shape(&t, &ns, "/x", "relates", &ft1, &ft2, ex);
        assert_eq!(p[0].at, "/x/anchor");
        // self link
        let p = check_shape(&t, &ns, "/x", "relates", &ft1, &ft1, Extras::default());
        assert_eq!(p[0].code, "cycle");
    }

    /// FT-1594: an edge added back and removed again stays removed.
    #[test]
    fn a_removal_after_an_add_back_still_removes_the_live_edge() {
        let t = LinkTable::standard();
        static LIVE: [(u32, &str, u32); 1] = [(1, "blocks", 2)];
        let p = check_cycles(
            &t,
            &live(&LIVE),
            &[
                rm("/a", 1, "blocks", 2),
                add("/b", 1, "blocks", 2),
                rm("/c", 1, "blocks", 2),
                add("/d", 2, "blocks", 1),
            ],
            &nm,
        );
        assert!(p.is_empty(), "{p:?}");
    }
}
