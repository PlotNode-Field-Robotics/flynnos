//! Round trips: parse(render(x)) == x, and render(parse(file)) is the file.

mod common;

use common::{Rng, fx, root};
use flynnos_mirror::check::{Verdict, c1_chain_fidelity, c2_parser_fidelity};
use flynnos_mirror::model::*;
use flynnos_mirror::parse::{parse_d_file, parse_f_file, parse_instructions, parse_rules_draft};
use flynnos_mirror::render::*;
use flynnos_mirror::tree::{read_tree, verify_tree};

const OWNED_FIXTURES: [&str; 12] = [
    "RULES.md",
    "STANDING-ORDERS.md",
    "AGENTS.md",
    "CLAUDE.md",
    "docs/decisions.md",
    "docs/decisions-flynnos.md",
    "docs/decisions-pending.md",
    "docs/open-questions.md",
    "docs/source/2026-01-03-garden-1.md",
    "docs/source/2026-01-03-garden-2.md",
    "docs/source/2026-01-04-sensors.md",
    "docs/components/irrigation.md",
];

#[test]
fn every_owned_fixture_renders_back_identically() {
    for p in OWNED_FIXTURES
        .iter()
        .chain(["docs/log/2026-01-05.md"].iter())
    {
        let text = fx(p);
        let v = c2_parser_fidelity(p, &text).unwrap();
        assert_eq!(v, Verdict::Identical, "{p}");
        assert_eq!(render_by_path_ok(p, &text), text, "{p}");
    }
}

fn render_by_path_ok(p: &str, t: &str) -> String {
    flynnos_mirror::render_by_path(p, t).unwrap()
}

#[test]
fn the_tree_reader_finds_owned_paths_only() {
    let tree = read_tree(&root()).unwrap();
    let mut got: Vec<&str> = tree.keys().map(String::as_str).collect();
    got.sort_unstable();
    let mut want: Vec<&str> = OWNED_FIXTURES.to_vec();
    want.push("docs/log/2026-01-05.md");
    want.sort_unstable();
    assert_eq!(got, want);
    assert!(!tree.contains_key("docs/design/other.md"));
    let report = verify_tree(&tree);
    assert!(report.ok());
    assert!(
        report
            .files
            .iter()
            .all(|f| f.verdict == Ok(Verdict::Identical))
    );
}

#[test]
fn the_summary_json_has_counts_and_no_contents() {
    let tree = read_tree(&root()).unwrap();
    let j = verify_tree(&tree).summary_json();
    assert_eq!(j["format"], "mirror/1");
    assert_eq!(j["ok"], true);
    assert_eq!(j["files"].as_array().unwrap().len(), 13);
    assert_eq!(j["classes"].as_object().unwrap().len(), 0);
    let text = j.to_string();
    assert!(
        !text.contains("greenhouse"),
        "no file contents in the summary"
    );

    let mut bad = tree.clone();
    bad.insert(
        "docs/decisions-flynnos.md".into(),
        "## F-001 no colon\nx\n".into(),
    );
    bad.insert("docs/log/2026-01-05.md".into(), "x\n".into());
    let r = verify_tree(&bad);
    assert!(!r.ok());
    let j = r.summary_json();
    assert_eq!(j["ok"], false);
    let f = j["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "docs/decisions-flynnos.md")
        .unwrap();
    assert_eq!(f["verdict"], "parse_error");
}

#[test]
fn structs_survive_render_and_parse() {
    let f = parse_f_file(&fx("docs/decisions-flynnos.md")).unwrap();
    assert_eq!(parse_f_file(&render_f(&f)).unwrap(), f);
    let d = parse_d_file(&fx("docs/decisions.md")).unwrap();
    assert_eq!(parse_d_file(&render_d(&d)).unwrap(), d);
    for file in InstrFile::ALL {
        let x = parse_instructions(file, &fx(file.name()));
        assert_eq!(parse_instructions(file, &render_instructions(&x)), x);
    }
    let doc = parse_rules_draft(&fx("docs/design/wake/rules-draft.md"));
    assert_eq!(parse_rules_draft(&render_rules_tables(&doc)), doc);
}

#[test]
fn the_d_preamble_is_the_callers_to_supply() {
    let d = parse_d_file(&fx("docs/decisions.md")).unwrap();
    let bare = render_d_file("", &d.decisions);
    assert!(bare.starts_with("## D-001"));
    assert_eq!(format!("{}{}", d.preamble, bare), fx("docs/decisions.md"));
}

#[test]
fn chain_fidelity_is_byte_exact() {
    let p = "docs/decisions-flynnos.md";
    let t = fx(p);
    assert_eq!(c1_chain_fidelity(p, &t, &t).unwrap(), Verdict::Identical);
    let changed = t.replace("Keep wires short", "Keep wires tall");
    let v = c1_chain_fidelity(p, &changed, &t).unwrap();
    assert!(
        matches!(&v, Verdict::Content(d) if d.contains("+- Keep wires tall.")),
        "{v:?}"
    );
    // Even a formatting difference is a difference for C1.
    let spaced = t.replace("Keep wires short.\n", "Keep wires short. \n");
    assert!(matches!(
        c1_chain_fidelity(p, &spaced, &t).unwrap(),
        Verdict::Content(_)
    ));
}

#[test]
fn new_records_render_after_the_positioned_ones() {
    let mut f = parse_f_file(&fx("docs/decisions-flynnos.md")).unwrap();
    f.decisions.push(FDecision {
        n: 7,
        stamp: Some(Stamp {
            date: Some("2026-01-06".into()),
            when: "08:00".into(),
            who: None,
        }),
        title: "new one".into(),
        body: "- New.\n".into(),
        file_pos: None,
        words: vec![],
        addenda: vec![],
    });
    f.decisions[1].addenda.push(FAddendum {
        kind: AddKind::Addendum,
        stamp: None,
        title: "late".into(),
        body: "- Late.\n".into(),
        file_pos: None,
        words: vec![],
    });
    let out = render_f(&f);
    let heads: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("## F-") && !l.starts_with("## F-099"))
        .map(|l| &l[3..8])
        .collect();
    assert_eq!(
        heads,
        vec![
            "F-001", "F-002", "F-002", "F-003", "F-004", "F-005", "F-004", "F-005", "F-006",
            "F-007"
        ]
    );
    assert!(out.contains("## F-002 addendum: late\n- Late.\n"));
    assert!(out.ends_with("## F-007 (2026-01-06 08:00): new one\n- New.\n"));
    // A body with no final newline gets one.
    f.decisions[0].body = "- no newline".into();
    assert!(render_f(&f).contains("- no newline\n## F-002"));
}

#[test]
fn questions_round_trip() {
    let qs = vec![
        QuestionRecord {
            id: "FT-101".into(),
            title: "Is a label printer worth it?".into(),
            answered: false,
            body: "Asked on the bench.\nSecond line.".into(),
            answer: None,
        },
        QuestionRecord {
            id: "FT-102".into(),
            title: "Pencil or marker?".into(),
            answered: true,
            body: "Which one?".into(),
            answer: Some("Pencil.".into()),
        },
    ];
    let text = render_questions(&qs);
    assert_eq!(
        text,
        "# Questions\n\n## FT-101: Is a label printer worth it?\nStatus: open\n\nAsked on the bench.\nSecond line.\n\n## FT-102: Pencil or marker?\nStatus: answered\n\nWhich one?\n\nAnswer:\nPencil.\n\n"
    );
    assert_eq!(parse_questions(&text), Some(qs));
    assert_eq!(parse_questions(&render_questions(&[])), Some(vec![]));
    assert_eq!(parse_questions("not it"), None);
    let p = "docs/questions.md";
    assert_eq!(c2_parser_fidelity(p, &text).unwrap(), Verdict::Identical);
}

/// FT-1509: ordinary Markdown in a question must not read as the file's own
/// section markers.
#[test]
fn a_question_with_headings_or_an_answer_line_round_trips() {
    let q = |n: u32, body: &str, answer: Option<&str>| QuestionRecord {
        id: format!("FT-{n}"),
        title: "Which one?".into(),
        answered: answer.is_some(),
        body: body.into(),
        answer: answer.map(Into::into),
    };
    let qs = vec![
        q(1, "a\n\n## Options\n- x", None),
        q(2, "## Options\n- x\n## Not after a blank", Some("## Yes")),
        q(
            3,
            "a\n\nAnswer:\nnot the answer",
            Some("b\n\n## Why\n\nAnswer:\nc"),
        ),
        q(4, "a\n\nAnswer:", Some("b")),
        q(5, "a\n\n\\## typed with a slash\n\n\\\\Answer:", None),
        q(6, "", None),
        q(7, "", Some("b")),
        q(8, "", None),
    ];
    let text = render_questions(&qs);
    assert!(text.contains("a\n\n\\## Options\n- x\n"), "{text}");
    assert_eq!(parse_questions(&text), Some(qs.clone()));
    let p = "docs/questions.md";
    assert_eq!(c2_parser_fidelity(p, &text).unwrap(), Verdict::Identical);
    // each on its own too: the last section is cut differently
    for one in qs {
        let text = render_questions(std::slice::from_ref(&one));
        assert_eq!(parse_questions(&text), Some(vec![one]));
    }
}

#[test]
fn log_days_get_checkpoint_sections() {
    let body = fx("docs/log/2026-01-05.md");
    let out = render_log_day(
        &body,
        &[LogSection {
            hhmm: "09:30".into(),
            summary: "mechanical: 3 writes, 2 items".into(),
            agent: "sextant".into(),
        }],
    );
    assert_eq!(
        out,
        format!("{body}\n## 09:30 mechanical: 3 writes, 2 items (sextant)\n")
    );
    assert_eq!(render_log_day(&body, &[]), body);
}

#[test]
fn words_parts_join_byte_exact() {
    let t = fx("docs/source/2026-01-03-garden-2.md");
    let i = t.find("## 23:18").unwrap();
    assert_eq!(render_words(&[&t[..i], &t[i..]]), t);
}

// ---- generated cases -------------------------------------------------

const TITLES: [&str; 5] = [
    "alpha beta",
    "valves: timers",
    "greenhouse (small)",
    "x",
    "",
];
const D_TITLES: [&str; 3] = ["Alpha", "Beta gamma", "Delta (small)"];
const LINES: [&str; 6] = [
    "- item one",
    "text line",
    "",
    "| a | b |",
    "1. numbered",
    "  - nested",
];

fn gen_body(r: &mut Rng) -> String {
    let n = r.below(4);
    (0..n).map(|_| format!("{}\n", r.pick(&LINES))).collect()
}

fn gen_stamp(r: &mut Rng) -> Option<Stamp> {
    let date = format!("2026-01-{:02}", 1 + r.below(28));
    match r.below(5) {
        0 => None,
        1 => Some(Stamp {
            date: Some(date),
            when: String::new(),
            who: None,
        }),
        2 => Some(Stamp {
            date: Some(date),
            when: "09:10".into(),
            who: None,
        }),
        3 => Some(Stamp {
            date: Some(date),
            when: "21:07-21:12".into(),
            who: None,
        }),
        _ => Some(Stamp {
            date: None,
            when: "21:07".into(),
            who: None,
        }),
    }
}

fn gen_f(r: &mut Rng) -> FFile {
    let total = 1 + r.below(10);
    let mut decisions: Vec<FDecision> = Vec::new();
    for pos in 0..total {
        let pos = pos as u32;
        if decisions.is_empty() || r.below(3) > 0 {
            decisions.push(FDecision {
                n: decisions.len() as u32 + 1,
                stamp: gen_stamp(r),
                title: r.pick(&TITLES).to_string(),
                body: gen_body(r),
                file_pos: Some(pos),
                words: vec![],
                addenda: vec![],
            });
        } else {
            let k = r.below(decisions.len());
            let kind = if r.below(2) == 0 {
                AddKind::Addendum
            } else {
                AddKind::Clarification
            };
            decisions[k].addenda.push(FAddendum {
                kind,
                stamp: gen_stamp(r),
                title: r.pick(&TITLES).to_string(),
                body: gen_body(r),
                file_pos: Some(pos),
                words: vec![],
            });
        }
    }
    FFile {
        preamble: "# Head\n\n".into(),
        decisions,
        warnings: vec![],
    }
}

#[test]
fn generated_f_files_round_trip() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..300 {
        let x = gen_f(&mut r);
        let text = render_f(&x);
        let back = parse_f_file(&text).unwrap_or_else(|e| panic!("case {case}: {e}\n{text}"));
        assert_eq!(back, x, "case {case}\n{text}");
        // And a second render is the same text.
        assert_eq!(render_f(&back), text, "case {case}");
    }
}

fn gen_d_text(r: &mut Rng) -> String {
    let mut s = String::from("# Log\n\nintro\n\n");
    let mut seen: Vec<u32> = Vec::new();
    let sections = 1 + r.below(8);
    for _ in 0..sections {
        let n = loop {
            let c = 1 + r.below(40) as u32;
            if !seen.contains(&c) {
                break c;
            }
        };
        let t = r.pick(&D_TITLES);
        let heading = match r.below(4) {
            0 => format!("## D-{n:03} — {t} (2026-01-02, Mara)"),
            1 => format!("## D-{n:03}: {t} (2026-01-02 09:30, Mara)"),
            2 => format!("## D-{n:03} (2026-01-02): {t}"),
            _ => {
                if seen.is_empty() {
                    format!("## D-{n:03}: {t}")
                } else {
                    // A status update of an earlier decision (does not take a new id).
                    let p = *r.pick(&seen);
                    s.push_str(&format!(
                        "## D-{p:03} status update (2026-01-03 10:00): {t}\n"
                    ));
                    s.push_str(&gen_body(r));
                    continue;
                }
            }
        };
        seen.push(n);
        s.push_str(&heading);
        s.push('\n');
        s.push_str(&gen_body(r));
        if r.below(4) == 0 {
            s.push_str("## Not a decision heading\nstays inside\n");
        }
    }
    s
}

#[test]
fn generated_d_files_render_back_byte_for_byte() {
    let mut r = Rng(0xD1B5_4A32_D192_ED03);
    for case in 0..300 {
        let text = gen_d_text(&mut r);
        let parsed = parse_d_file(&text).unwrap_or_else(|e| panic!("case {case}: {e}\n{text}"));
        assert_eq!(render_d(&parsed), text, "case {case}");
        assert_eq!(
            parse_d_file(&render_d(&parsed)).unwrap(),
            parsed,
            "case {case}"
        );
    }
}

#[test]
fn generated_instruction_files_tile_and_have_unique_codes() {
    const POOL: [&str; 12] = [
        "# Title",
        "## SO-1: one",
        "## Same heading",
        "### R1. rule",
        "### R1. rule again",
        "1. item",
        "2. item",
        "   - sub",
        "text",
        "",
        "```",
        "## inside maybe a fence",
    ];
    let mut r = Rng(0x1234_5678_9ABC_DEF1);
    for case in 0..300 {
        let n = r.below(14);
        let mut s: String = (0..n).map(|_| format!("{}\n", r.pick(&POOL))).collect();
        if r.below(5) == 0 {
            s.push_str("no final newline");
        }
        for file in InstrFile::ALL {
            let secs = parse_instructions(file, &s);
            let joined: String = secs.iter().map(|x| x.md.as_str()).collect();
            assert_eq!(joined, s, "case {case} {file:?}");
            let mut codes: Vec<&str> = secs.iter().map(|x| x.code.as_str()).collect();
            codes.sort_unstable();
            codes.dedup();
            assert_eq!(codes.len(), secs.len(), "case {case} {file:?}");
            assert_eq!(render_instructions(&secs), s);
        }
    }
}
