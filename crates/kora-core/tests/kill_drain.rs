//! Tests aimed at the cargo-mutants survivors in `drain.rs` (FT-1170): the
//! choice of the best cluster, the tree path, the token cap and the state
//! check. Synthetic lines only.

use kora_core::drain::{Change, Drain, DrainConfig, WILDCARD, template_id};

fn drain(depth: usize, sim: f64) -> Drain {
    Drain::new(DrainConfig {
        depth,
        sim_threshold: sim,
        max_children: 100,
        max_clusters: 10_000,
        max_tokens: 128,
    })
}

#[test]
fn a_template_id_is_stable_and_depends_on_the_text() {
    let a = template_id("one two <*>");
    assert!(a.starts_with("t-"), "{a}");
    assert!(a.len() > 6, "{a}");
    assert_eq!(a, template_id("one two <*>"));
    assert_ne!(a, template_id("one two three"));
    assert_ne!(template_id("a"), template_id("b"));
    // The id a cluster reports is the id of its template text.
    let mut d = drain(4, 0.4);
    let m = d.add("started unit alpha");
    assert_eq!(m.id, template_id(&m.template));
    assert_eq!(d.clusters()[0].id(), m.id);
}

#[test]
fn a_token_with_a_digit_goes_down_the_wildcard_branch() {
    // `err1` and `err2` have a digit (the mask leaves them, no word edge
    // before the digit), so they share a leaf and the lines join.
    let mut d = drain(4, 0.4);
    d.add("err1 disk full now");
    d.add("err2 disk full now");
    assert_eq!(d.clusters().len(), 1, "{:?}", d.clusters());
    assert_eq!(d.clusters()[0].template(), "<*> disk full now");
}

#[test]
fn a_token_without_a_digit_keeps_its_own_branch() {
    // Same shape, no digit: the first token chooses the branch, so these
    // do not meet in one leaf even though 2 of 3 tokens agree.
    let mut d = drain(4, 0.4);
    d.add("alpha disk full");
    d.add("beta disk full");
    assert_eq!(d.clusters().len(), 2);
}

#[test]
fn the_tree_has_depth_minus_two_token_levels() {
    // Depth 6: four leading tokens choose the branch. The fourth differs,
    // so these are two clusters (with 3 levels they would share a leaf and
    // join at 5 of 6).
    let mut d = drain(6, 0.4);
    d.add("aa bb cc xx rest more");
    d.add("aa bb cc yy rest more");
    assert_eq!(d.clusters().len(), 2);
}

#[test]
fn lines_that_share_a_leaf_but_not_enough_tokens_stay_apart() {
    let mut d = drain(3, 0.4);
    let a = d.add("svc aa bb cc dd ee");
    let b = d.add("svc ff gg hh ii jj");
    assert_eq!(a.change, Change::New);
    assert_eq!(b.change, Change::New);
    assert_ne!(a.id, b.id);
    assert_eq!(d.clusters().len(), 2);
    // And the similarity is the share of equal tokens: 4 of 6 joins.
    let c = d.add("svc aa bb cc zz ee");
    assert_eq!(c.change, Change::Updated);
    assert_eq!(c.template, "svc aa bb cc <*> ee");
    assert_eq!(d.clusters().len(), 2);
}

#[test]
fn a_line_longer_than_max_tokens_keeps_the_rest_in_the_last_token() {
    let mut d = Drain::new(DrainConfig {
        max_tokens: 3,
        ..DrainConfig::default()
    });
    d.add("aa bb cc dd ee");
    let toks = &d.clusters()[0].tokens;
    assert_eq!(toks.len(), 3, "{toks:?}");
    assert_eq!(toks[2], "cc dd ee");
    // A line of exactly max_tokens is left as it is.
    let mut d = Drain::new(DrainConfig {
        max_tokens: 3,
        ..DrainConfig::default()
    });
    d.add("aa bb cc");
    assert_eq!(d.clusters()[0].tokens, ["aa", "bb", "cc"]);
}

#[test]
fn past_max_children_new_tokens_go_down_the_wildcard_branch() {
    let mut d = Drain::new(DrainConfig {
        depth: 3,
        max_children: 2,
        ..DrainConfig::default()
    });
    d.add("aa xx yy");
    d.add("bb xx yy");
    d.add("cc xx yy");
    assert_eq!(d.clusters().len(), 3);
    // `dd` has no branch of its own; it finds the wildcard leaf of `cc`.
    let m = d.match_line("dd xx yy").expect("wildcard leaf");
    assert_eq!(m.template, "cc xx yy");
    // `aa` and `bb` kept their own.
    assert_eq!(d.match_line("aa xx yy").expect("own").template, "aa xx yy");
    assert!(d.to_json().expect("json").contains("\"<*>\""));
}

#[test]
fn past_max_clusters_a_line_is_reported_and_not_stored() {
    let mut d = Drain::new(DrainConfig {
        depth: 3,
        max_clusters: 1,
        ..DrainConfig::default()
    });
    d.add("aa xx yy");
    let m = d.add("bb xx yy");
    assert_eq!(m.change, Change::Overflow);
    assert_eq!(m.template, "bb xx yy");
    assert_eq!(m.id, template_id("bb xx yy"));
    assert_eq!(d.clusters().len(), 1);
    // The line went down the wildcard branch, not a branch of its own.
    let json = d.to_json().expect("json");
    assert!(json.contains("\"<*>\""), "{json}");
    assert!(!json.contains("\"bb\""), "{json}");
}

// Two clusters in one leaf (depth 3: the branch is the line length and the
// first token), 6 tokens each, threshold 0.5.
//   P  = svc pa pb pc pd pe
//   Q  = svc qa qb qc qd qe          (becomes svc qa qb qc qd <*> when wild)
fn two_clusters(first_p: bool, q_wild: bool) -> Drain {
    let mut d = drain(3, 0.5);
    let p = "svc pa pb pc pd pe";
    let q = "svc qa qb qc qd qe";
    let order = if first_p { [p, q] } else { [q, p] };
    for line in order {
        d.add(line);
        if line == q && q_wild {
            d.add("svc qa qb qc qd zz");
        }
    }
    assert_eq!(d.clusters().len(), 2, "{:?}", d.clusters());
    d
}

/// The template of the cluster a line is matched to, by `match_line` and by
/// `add` on a copy (`None` for a line that starts a new cluster).
fn chosen(d: &Drain, line: &str) -> (Option<String>, Option<String>) {
    let by_match = d.match_line(line).map(|m| m.template);
    let mut copy = d.clone();
    let m = copy.add(line);
    let by_add = (m.change != Change::New).then_some(m.template);
    (by_match, by_add)
}

#[test]
fn a_tie_goes_to_the_cluster_with_more_wildcards() {
    // L matches 3 of 6 in both: P by svc pa pb, Q by svc qc qd. Q holds a
    // wildcard, so Q wins.
    let line = "svc pa pb qc qd nn";
    for first_p in [true, false] {
        let d = two_clusters(first_p, true);
        let (m, a) = chosen(&d, line);
        assert_eq!(
            m.as_deref(),
            Some("svc qa qb qc qd <*>"),
            "first_p {first_p}"
        );
        assert_eq!(
            a.as_deref(),
            Some("svc <*> <*> qc qd <*>"),
            "first_p {first_p}"
        );
    }
}

#[test]
fn a_tie_with_equal_wildcards_goes_to_the_earlier_cluster() {
    let line = "svc pa pb qc qd nn";
    let d = two_clusters(true, false);
    let (m, a) = chosen(&d, line);
    assert_eq!(m.as_deref(), Some("svc pa pb pc pd pe"));
    assert_eq!(a.as_deref(), Some("svc pa pb <*> <*> <*>"));
    // Same with the other order: still the earlier one.
    let d = two_clusters(false, false);
    let (m, a) = chosen(&d, line);
    assert_eq!(m.as_deref(), Some("svc qa qb qc qd qe"));
    assert_eq!(a.as_deref(), Some("svc <*> <*> qc qd <*>"));
}

#[test]
fn a_later_cluster_with_a_higher_similarity_wins() {
    // L matches Q in 4 of 6 (svc qa qb qc) and P in 2 (svc pd).
    let line = "svc qa qb qc pd nn";
    let d = two_clusters(true, false);
    let (m, a) = chosen(&d, line);
    assert_eq!(m.as_deref(), Some("svc qa qb qc qd qe"));
    assert_eq!(a.as_deref(), Some("svc qa qb qc <*> <*>"));
}

#[test]
fn an_earlier_cluster_with_a_higher_similarity_beats_a_later_one_with_more_wildcards() {
    // L matches P in 4 of 6 and the wild Q in 1.
    let line = "svc pa pb pc nn nn";
    let d = two_clusters(true, true);
    let (m, a) = chosen(&d, line);
    assert_eq!(m.as_deref(), Some("svc pa pb pc pd pe"));
    assert_eq!(a.as_deref(), Some("svc pa pb pc <*> <*>"));
    // And the reverse order of learning gives the same answer.
    let d = two_clusters(false, true);
    let (m, a) = chosen(&d, line);
    assert_eq!(m.as_deref(), Some("svc pa pb pc pd pe"));
    assert_eq!(a.as_deref(), Some("svc pa pb pc <*> <*>"));
}

#[test]
fn a_line_below_the_threshold_starts_a_new_cluster() {
    let d = two_clusters(true, false);
    // 2 of 6 for P and 1 of 6 for Q: under 0.5 for both.
    let (m, a) = chosen(&d, "svc pa nn nn nn nn");
    assert_eq!(m, None);
    assert_eq!(a, None);
}

#[test]
fn state_with_a_cluster_index_out_of_range_is_refused() {
    let mut d = Drain::default();
    d.add("started unit alpha");
    let json = d.to_json().expect("json");
    assert!(Drain::from_json(&json).is_ok());
    assert_eq!(json.matches("\"clusters\":[0]").count(), 1, "{json}");
    // One cluster: index 1 is one past the end.
    let bad = json.replace("\"clusters\":[0]", "\"clusters\":[1]");
    assert!(Drain::from_json(&bad).is_err());
    // Index 0 stays valid.
    assert_eq!(WILDCARD, "<*>");
}
