//! The tool-surface checks (F-023), all offline and free: the token budget
//! against the committed snapshot, the description lints, the overlap lint
//! and the BM25 retrieval test. The snapshot is refreshed by
//! `cargo run -p flynnos-mcp --features dev-tools --bin tool-budget -- refresh`.

use flynnos_mcp::budget::{self, Snapshot};
use flynnos_mcp::{server_instructions, tools};

fn snapshot() -> Snapshot {
    let text = std::fs::read_to_string(budget::snapshot_path()).expect("tool-tokens.json");
    Snapshot::parse(&text).expect("tool-tokens.json parses")
}

#[test]
fn token_budget_holds_and_snapshot_is_fresh() {
    let catalog = tools::catalog();
    let r = budget::check(&catalog, &server_instructions(), &snapshot());
    for w in &r.warnings {
        eprintln!("warning: {w}");
    }
    eprintln!(
        "always-loaded {} tokens, catalogue {} tokens",
        r.always_loaded, r.catalogue
    );
    assert!(r.errors.is_empty(), "tool budget: {:#?}", r.errors);
}

#[test]
fn estimate_is_at_least_the_exact_counts() {
    // R7 guard for the calibration (2026-12-09): each pair is the rendered
    // character count of a tool and its exact count_tokens result. An
    // estimate below an exact count let the refresh workflow fail on find
    // after the offline check had passed. Fixed-length sample text keeps the
    // pin independent of the tool descriptions, which change.
    for (chars, exact) in [(1304_usize, 639_u64), (1219, 607)] {
        let sample = "a".repeat(chars);
        let est = budget::estimate_tokens(&sample);
        assert!(
            est >= exact,
            "{chars} chars estimate {est} tokens, below the exact {exact}"
        );
        // headroom stays small: no more than 10% over
        assert!(
            est * 10 <= exact * 11,
            "estimate {est} too far above {exact}"
        );
    }
}

#[test]
fn limits_are_enforced() {
    // The checker itself: break each limit on a copy and see it fail.
    assert_eq!(budget::TOOL_MAX, 650, "FT-384: per-tool cap is 650 tokens");
    let catalog = tools::catalog();
    let instr = server_instructions();
    let good = Snapshot::estimate(&catalog, &instr);
    assert!(budget::check(&catalog, &instr, &good).errors.is_empty());

    let mut stale = good.clone();
    stale.hash = "0".repeat(64);
    assert!(budget::check(&catalog, &instr, &stale).errors[0].contains("stale"));

    // Exact counts and estimates both fail above 650: the estimate is
    // calibrated to be at least the exact count (see the calibration test).
    let mut fat = good.clone();
    fat.estimated = false;
    fat.tools[0].1 = budget::TOOL_MAX + 1;
    assert!(
        budget::check(&catalog, &instr, &fat)
            .errors
            .iter()
            .any(|e| e.contains("max 650"))
    );
    fat.tools[0].1 = budget::TOOL_MAX;
    assert!(budget::check(&catalog, &instr, &fat).errors.is_empty());
    let mut est = good.clone();
    est.tools[0].1 = budget::TOOL_MAX_ESTIMATED + 1;
    assert!(
        budget::check(&catalog, &instr, &est)
            .errors
            .iter()
            .any(|e| e.contains("max 650"))
    );
    est.tools[0].1 = budget::TOOL_MAX_ESTIMATED;
    assert!(budget::check(&catalog, &instr, &est).errors.is_empty());

    let mut always = good.clone();
    always.instructions_tokens = budget::ALWAYS_FAIL + 1;
    assert!(
        budget::check(&catalog, &instr, &always)
            .errors
            .iter()
            .any(|e| e.contains("always-loaded"))
    );
    always.instructions_tokens = budget::ALWAYS_WARN + 1;
    let r = budget::check(&catalog, &instr, &always);
    assert!(r.errors.is_empty() && r.warnings.iter().any(|w| w.contains("always-loaded")));

    let long = "x".repeat(budget::INSTRUCTIONS_MAX_CHARS + 1);
    let mut s = good.clone();
    s.hash = budget::surface_hash(&catalog, &long);
    assert!(
        budget::check(&catalog, &long, &s)
            .errors
            .iter()
            .any(|e| e.contains("instructions"))
    );
}

#[test]
fn first_sentence_lint() {
    for d in tools::catalog() {
        let first = budget::first_sentence(&d.description);
        assert!(!first.trim().is_empty(), "{}: empty first sentence", d.name);
        assert!(
            first.chars().count() <= budget::FIRST_SENTENCE_MAX,
            "{}: first sentence is {} chars",
            d.name,
            first.chars().count()
        );
    }
    assert_eq!(budget::first_sentence("Find it. Then more."), "Find it.");
}

#[test]
fn always_load_marks_and_deterministic_list() {
    let a = tools::catalog();
    let b = tools::catalog();
    let render = |c: &[tools::ToolDef]| {
        serde_json::to_string(&c.iter().map(|d| d.to_tool()).collect::<Vec<_>>()).unwrap()
    };
    assert_eq!(render(&a), render(&b), "tools/list differs between runs");
    let marked: Vec<&str> = a
        .iter()
        .filter(|d| {
            serde_json::to_value(d.to_tool()).unwrap()["_meta"]["anthropic/alwaysLoad"]
                == serde_json::json!(true)
        })
        .map(|d| d.name)
        .collect();
    assert_eq!(
        marked,
        [
            "brief",
            "find",
            "get",
            "plan",
            "apply",
            "device",
            "home_assistant"
        ]
    );
    assert_eq!(budget::surface_hash(&a, "i"), budget::surface_hash(&b, "i"));
}

#[test]
fn descriptions_do_not_overlap() {
    let c = tools::catalog();
    eprintln!(
        "largest description overlap: {:.2}",
        budget::max_overlap(&c)
    );
    let bad = budget::overlaps(&c, budget::OVERLAP_MAX);
    assert!(
        bad.is_empty(),
        "descriptions too alike (Jaccard > {}): {bad:?}",
        budget::OVERLAP_MAX
    );
    assert!(
        !budget::overlaps(&c, -1.0).is_empty(),
        "the lint must see pairs"
    );
}

#[test]
fn retrieval_finds_the_tool_in_the_top_five() {
    let c = tools::catalog();
    let sets = [("requests", include_str!("../fixtures/tool-requests.tsv"))];
    let (mut total, mut hit, mut top1) = (0, 0, 0);
    let mut misses = Vec::new();
    let mut per_tool = std::collections::BTreeMap::<&str, usize>::new();
    for (set, text) in sets {
        let (mut n, mut h) = (0, 0);
        for line in text
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (tool, req) = line.split_once('\t').expect("tool<TAB>request");
            assert!(
                c.iter().any(|d| d.name == tool),
                "unknown tool {tool} in fixtures"
            );
            *per_tool.entry(tool).or_default() += 1;
            let ranked = budget::bm25_scores(&c, req);
            n += 1;
            // a hit needs a real match: score above zero, within the top 5
            if ranked.iter().take(5).any(|(t, s)| t == tool && *s > 0.0) {
                h += 1;
            } else {
                misses.push(format!("[{set}] {tool}: {req} -> {:?}", &ranked[..5]));
            }
            if ranked[0].0 == tool && ranked[0].1 > 0.0 {
                top1 += 1;
            }
        }
        eprintln!("retrieval {set}: top-5 {h}/{n}");
        total += n;
        hit += h;
    }
    for d in &c {
        assert!(
            per_tool.get(d.name).copied().unwrap_or(0) >= 3,
            "tool {} needs 3+ sample requests",
            d.name
        );
    }
    assert!(total >= 80, "only {total} sample requests");
    let rate = hit as f64 / total as f64;
    eprintln!("retrieval: top-5 {hit}/{total}, top-1 {top1}/{total}");
    for m in &misses {
        eprintln!("retrieval miss: {m}");
    }
    assert!(
        rate >= budget::RETRIEVAL_MIN,
        "top-5 rate {rate:.3}; misses: {misses:#?}"
    );
}

#[test]
fn overlap_lint_fails_on_a_duplicated_description() {
    let mut c = tools::catalog();
    let d = c[0].description.clone();
    c[1].description = d;
    let bad = budget::overlaps(&c, budget::OVERLAP_MAX);
    assert!(
        bad.iter()
            .any(|(a, b, j)| a == "brief" && b == "find" && *j > 0.99),
        "{bad:?}"
    );
}

#[test]
fn no_schema_uses_refs_or_combinators() {
    // Some MCP clients do not resolve $ref/$defs or allOf-style keywords, and
    // the argument validator does not either; schemas stay plain.
    fn walk(v: &serde_json::Value, at: &str, bad: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    if [
                        "$ref",
                        "$defs",
                        "allOf",
                        "anyOf",
                        "oneOf",
                        "unevaluatedProperties",
                    ]
                    .contains(&k.as_str())
                    {
                        bad.push(format!("{at}/{k}"));
                    }
                    walk(x, &format!("{at}/{k}"), bad);
                }
            }
            serde_json::Value::Array(a) => a
                .iter()
                .enumerate()
                .for_each(|(i, x)| walk(x, &format!("{at}/{i}"), bad)),
            _ => {}
        }
    }
    let mut bad = Vec::new();
    for d in tools::catalog() {
        walk(&d.schema, d.name, &mut bad);
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// FT-973: an example pasted as it is must not replay or name a thing that
/// is not there: no literal idempotency key (a second paste would replay
/// the first), no made-up device, no field the model does not have.
#[test]
fn description_examples_paste_safely() {
    for t in tools::catalog() {
        let d = &t.description;
        let mut rest = d.as_str();
        while let Some(at) = rest.find("\"idempotency_key\":\"k-") {
            let after = &rest[at + "\"idempotency_key\":\"k-".len()..];
            assert!(
                after.starts_with('<'),
                "{}: a literal idempotency key in an example: {}",
                t.name,
                &after[..after.len().min(20)]
            );
            rest = after;
        }
        assert!(
            !d.contains("\"device\":\"bench\""),
            "{}: device bench",
            t.name
        );
        assert!(
            !d.contains("\"fields\":[\"title\""),
            "{}: tickets have subject, not title",
            t.name
        );
    }
}
