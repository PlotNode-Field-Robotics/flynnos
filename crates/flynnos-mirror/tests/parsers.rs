//! What each parser reads out of the synthetic fixture repo.

mod common;

use common::fx;
use flynnos_mirror::model::*;
use flynnos_mirror::parse::head::{parse_d_heading, parse_f_heading, print_f_heading};
use flynnos_mirror::parse::words::words_refs;
use flynnos_mirror::parse::{
    parse_d_file, parse_f_file, parse_instructions, parse_pending, parse_rules_draft,
};

#[test]
fn d_file_sections_in_file_order_with_members() {
    let src = fx("docs/decisions.md");
    let d = parse_d_file(&src).unwrap();
    assert_eq!(
        d.preamble,
        "# Decision log\n\nNewest at the bottom. Invented sample for tests.\n\n"
    );
    let ids: Vec<u32> = d.decisions.iter().map(|r| r.n).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5, 6, 7, 8, 12, 9, 10, 11]);
    assert!(d.warnings.is_empty());

    let by = |n: u32| d.decisions.iter().find(|r| r.n == n).unwrap();
    // The five heading forms.
    let d1 = by(1);
    assert_eq!(d1.title, "Greenhouse started");
    let st = d1.stamp.as_ref().unwrap();
    assert_eq!(st.date.as_deref(), Some("2026-01-02"));
    assert_eq!(st.who.as_deref(), Some("Mara"));
    assert_eq!(by(2).stamp.as_ref().unwrap().time(), Some("09:30"));
    assert_eq!(by(3).title, "Water schedule");
    assert_eq!(by(3).stamp.as_ref().unwrap().who, None);
    assert_eq!(by(4).title, "Fan size (the 80 mm one)");
    // Out-of-order sections keep their ordinal.
    assert_eq!(by(12).file_pos, 6);
    assert_eq!(by(9).file_pos, 8);
    // A non-decision `##` heading and a fenced fake heading stay in D-005.
    let d5 = by(5);
    assert!(d5.md.contains("## Follow-up plan"));
    assert!(d5.md.contains("## D-099: not a heading"));
    assert_eq!(d5.addenda.len(), 1);
    assert_eq!(
        d5.addenda[0].heading,
        "## D-005 status update (2026-01-05 10:30): shelves built"
    );
    assert_eq!(d5.addenda[0].file_pos, 7);
    // Bullet group.
    let g = by(6);
    assert_eq!(g.group_last, Some(8));
    assert_eq!(g.title, "Three bench rules");
    assert_eq!(g.stamp.as_ref().unwrap().when, "~09:00-09:10 UTC");
    assert!(g.md.contains("- **D-007:** Pots are labelled."));
    let m7 = by(7);
    assert_eq!(m7.group_of, Some(6));
    assert_eq!(
        m7.md,
        "- **D-007:** Pots are labelled.\n  Labels use pencil.\n"
    );
    assert_eq!(m7.title, "Pots are labelled.");
    assert_eq!(by(8).md, "- **D-008:** Nothing stands on the floor.\n");
    // Table group.
    let t = by(10);
    assert_eq!(t.group_of, Some(9));
    assert_eq!(t.title, "sensor-wire");
    assert!(t.md.starts_with("| D-010 |"));
    assert_eq!(by(9).group_last, Some(11));
}

#[test]
fn d_file_errors() {
    // Duplicate id.
    let dup = "## D-001: a (2026-01-01, X)\nx\n## D-001: b (2026-01-01, X)\ny\n";
    assert!(matches!(
        parse_d_file(dup),
        Err(ParseError::Duplicate { line: 3, .. })
    ));
    // Orphan status update.
    let orphan = "## D-002 status update (2026-01-01): late\nx\n";
    assert!(matches!(
        parse_d_file(orphan),
        Err(ParseError::Orphan { line: 1, .. })
    ));
    // A heading at the very end with no newline cannot be rendered back.
    let eof = "## D-001: a (2026-01-01, X)";
    assert!(matches!(
        parse_d_file(eof),
        Err(ParseError::HeadingAtEof { line: 1 })
    ));
    // A group whose member row is missing gets a warning.
    let gap = "## D-001 .. D-003: g (2026-01-01, X)\n| D-002 | a | b |\n";
    let d = parse_d_file(gap).unwrap();
    assert_eq!(d.warnings.len(), 1);
}

#[test]
fn f_file_decisions_addenda_and_words() {
    let src = fx("docs/decisions-flynnos.md");
    let f = parse_f_file(&src).unwrap();
    assert_eq!(
        f.preamble,
        "# Decisions (private copy, synthetic sample)\n\nGenerated header. Invented text for tests.\n\n"
    );
    let ids: Vec<u32> = f.decisions.iter().map(|d| d.n).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5, 6]);
    let by = |n: u32| f.decisions.iter().find(|d| d.n == n).unwrap();
    assert_eq!(by(1).title, "use a small greenhouse");
    assert_eq!(by(2).stamp.as_ref().unwrap().time(), Some("08:30"));
    // A range is not a When: it becomes when_text.
    let s3 = by(3).stamp.as_ref().unwrap();
    assert_eq!(s3.time(), None);
    assert_eq!(s3.when_text(), Some("21:07-21:12"));
    assert_eq!(by(6).title, "spare parts list: kept short");
    // Positions follow the file, addenda included.
    assert_eq!(by(6).file_pos, Some(7));
    assert_eq!(by(4).addenda.len(), 1);
    assert_eq!(by(4).addenda[0].kind, AddKind::Addendum);
    assert_eq!(by(4).addenda[0].file_pos, Some(5));
    assert_eq!(by(5).addenda[0].kind, AddKind::Clarification);
    assert_eq!(by(5).addenda[0].title, "");
    assert_eq!(by(5).addenda[0].stamp.as_ref().unwrap().when, "11:20");
    // A fenced fake heading stays in the body.
    assert!(by(5).body.contains("## F-099"));
    // Words pointers, including "same source".
    let w = |file: &str, a: &[&str]| WordsRef {
        file: file.to_string(),
        anchors: a.iter().map(|s| s.to_string()).collect(),
    };
    assert_eq!(
        by(1).words,
        vec![w("2026-01-03-garden-1.md", &["09:10", "09:15"])]
    );
    assert!(by(2).words.is_empty());
    assert_eq!(by(3).words, vec![w("2026-01-03-garden-1.md", &["09:15"])]);
    assert_eq!(by(4).words, vec![w("2026-01-04-sensors.md", &["13:00"])]);
}

#[test]
fn f_file_errors() {
    let dup = "## F-001 (2026-01-01): a\nx\n## F-001 (2026-01-01): b\ny\n";
    assert!(matches!(
        parse_f_file(dup),
        Err(ParseError::Duplicate { .. })
    ));
    let orphan = "## F-009 addendum (2026-01-01): a\nx\n";
    assert!(matches!(
        parse_f_file(orphan),
        Err(ParseError::Orphan { .. })
    ));
    let bad = "## F-001 no colon here\nx\n";
    assert!(matches!(
        parse_f_file(bad),
        Err(ParseError::Heading { line: 1, .. })
    ));
}

#[test]
fn f_headings_parse_and_print_canonically() {
    let h = parse_f_heading("F-58 (2026-12-05): title").unwrap();
    assert_eq!(h.n, 58);
    assert_eq!(
        print_f_heading(h.n, h.kind, h.stamp.as_ref(), &h.title),
        "F-058 (2026-12-05): title"
    );
    let c = parse_f_heading("F-053 clarification (2026-12-07 17:52)").unwrap();
    assert_eq!(c.kind, Some(AddKind::Clarification));
    assert_eq!(c.title, "");
    let loose = parse_f_heading("F-58(2026-12-05) : title").unwrap();
    assert_eq!(loose, h);
    let no_stamp = parse_f_heading("F-070: just a title").unwrap();
    assert_eq!(no_stamp.stamp, None);
    assert_eq!(no_stamp.title, "just a title");
    assert!(parse_f_heading("F-001 title with no colon").is_none());
    assert!(parse_f_heading("G-001 (2026-01-01): x").is_none());
    assert!(parse_f_heading("F-x").is_none());
}

#[test]
fn d_headings_every_form() {
    let a = parse_d_heading("D-001 — Project started (2026-11-30, Mara)").unwrap();
    assert_eq!((a.n, a.title.as_str()), (1, "Project started"));
    let b =
        parse_d_heading("D-008: Budget (register item 5) (2026-11-30 19:59, Mara): yes").unwrap();
    assert_eq!(b.title, "Budget (register item 5)");
    assert_eq!(b.stamp.unwrap().time(), Some("19:59"));
    let c = parse_d_heading("D-009 (2026-01-02): Water").unwrap();
    assert_eq!(c.title, "Water");
    let g = parse_d_heading("D-120 .. D-135: Sixteen answers (2026-12-03 ~19:00-19:10 UTC, Mara)")
        .unwrap();
    assert_eq!((g.n, g.last), (120, Some(135)));
    let s = parse_d_heading("D-084 status update (2026-12-02 18:48): result").unwrap();
    assert!(s.status_update);
    assert_eq!(s.title, "result");
    let long = parse_d_heading(
        "D-146: Lane (replaces D-144) (2026-12-03 ~15:05, Mara, via a team: \"fine\")",
    )
    .unwrap();
    assert_eq!(long.title, "Lane (replaces D-144)");
    assert_eq!(
        long.stamp.unwrap().who.as_deref(),
        Some("Mara, via a team: \"fine\"")
    );
    let none = parse_d_heading("D-200: no date at all").unwrap();
    assert_eq!(none.stamp, None);
    assert_eq!(none.title, "no date at all");
    assert!(parse_d_heading("D-x").is_none());
}

#[test]
fn instruction_files_tile_exactly_with_codes() {
    let cases: [(InstrFile, &str, &[&str]); 4] = [
        (
            InstrFile::Rules,
            "RULES.md",
            &["head", "how-rules-change", "core-rules", "R1", "R2a", "P1"],
        ),
        (
            InstrFile::StandingOrders,
            "STANDING-ORDERS.md",
            &["head", "SO-1", "SO-2"],
        ),
        (
            InstrFile::Agents,
            "AGENTS.md",
            &["head", "AGENTS-1", "AGENTS-2", "AGENTS-3"],
        ),
        (InstrFile::Claude, "CLAUDE.md", &["CLAUDE"]),
    ];
    for (file, path, codes) in cases {
        let src = fx(path);
        let secs = parse_instructions(file, &src);
        let got: Vec<&str> = secs.iter().map(|s| s.code.as_str()).collect();
        assert_eq!(got, codes, "{path}");
        let joined: String = secs.iter().map(|s| s.md.as_str()).collect();
        assert_eq!(joined, src, "{path} must tile");
        for (i, s) in secs.iter().enumerate() {
            assert_eq!(s.file_pos as usize, i);
            assert_eq!(s.file, file);
        }
    }
}

#[test]
fn instruction_sections_hold_their_text() {
    let secs = parse_instructions(InstrFile::Rules, &fx("RULES.md"));
    let r2a = secs.iter().find(|s| s.code == "R2a").unwrap();
    assert!(r2a.md.starts_with("### R2a. Log every cycle\n"));
    // The fenced fake heading did not split.
    assert!(r2a.md.contains("## R9. this heading sits inside a fence"));
    let agents = parse_instructions(InstrFile::Agents, &fx("AGENTS.md"));
    assert!(
        agents[2]
            .md
            .contains("   - exact words go in the source folder;")
    );
    assert!(agents[3].md.ends_with("belongs to the last item.\n"));
    assert!(parse_instructions(InstrFile::Rules, "").is_empty());
}

#[test]
fn duplicate_codes_get_a_suffix() {
    let src = "## SO-1: a\nx\n## SO-1: b\ny\n";
    let secs = parse_instructions(InstrFile::StandingOrders, src);
    let codes: Vec<&str> = secs.iter().map(|s| s.code.as_str()).collect();
    assert_eq!(codes, vec!["SO-1", "SO-1-2"]);
}

#[test]
fn rules_draft_group_tables_only() {
    let doc = parse_rules_draft(&fx("docs/design/wake/rules-draft.md"));
    assert!(doc.warnings.is_empty(), "{:?}", doc.warnings);
    let letters: Vec<char> = doc.groups.iter().map(|g| g.letter).collect();
    assert_eq!(letters, vec!['W', 'D', 'H']);
    assert_eq!(doc.groups[0].title, "Working style");
    assert_eq!(doc.rules().count(), 6);
    let by = |c: &str| doc.rules().find(|r| r.code == c).unwrap();
    assert_eq!(by("RULE-W-02").decisions, vec!["D-002", "F-004.1"]);
    assert_eq!(by("RULE-W-02").strength(), Some(Strength::Should));
    let open = by("RULE-W-03");
    assert_eq!(open.sources, "F-001, F-001, D-003");
    assert_eq!(open.open_note.as_deref(), Some("**[open: see C-01]**"));
    assert_eq!(open.decisions, vec!["F-001", "D-003"]);
    assert!(by("RULE-D-01b").text.contains("a pipe | in text"));
    assert_eq!(by("RULE-H-01").strength(), Some(Strength::Safety));
    assert_eq!(by("RULE-H-01").group, 'H');
    // The overlap table and section 2 are not read.
    assert!(
        doc.rules()
            .all(|r| r.code != "RULE-W-77" && r.code != "RULE-W-99")
    );
    // RULE-D-01 in the sources cell is not a decision id.
    assert!(
        by("RULE-D-01")
            .decisions
            .iter()
            .all(|d| d.starts_with("F-"))
    );
}

#[test]
fn rules_row_problems_become_warnings() {
    let src = "### W. x\n\n| RULE-W-01 | only | three |\n| RULE-D-02 | t | all | must | s |\n";
    let doc = parse_rules_draft(src);
    assert_eq!(doc.warnings.len(), 2);
    assert_eq!(doc.rules().count(), 0);
}

#[test]
fn decision_ids_need_three_digits_and_a_clean_edge() {
    use flynnos_mirror::parse::rules::decision_ids;
    assert_eq!(
        decision_ids("F-069.3, D-174; RULE-D-01 xD-123 F-1234 F-005."),
        vec!["F-069.3", "D-174", "F-005"]
    );
}

#[test]
fn pending_register_items() {
    let doc = parse_pending(&fx("docs/decisions-pending.md"));
    let ids: Vec<Option<&str>> = doc.items.iter().map(|i| i.id.as_deref()).collect();
    assert_eq!(
        ids,
        vec![
            Some("#1"),
            Some("#2"),
            Some("Q3"),
            Some("Q4"),
            Some("Q5"),
            None
        ]
    );
    let first = &doc.items[0];
    assert!(first.settled);
    assert_eq!(first.section, "A. Basics");
    assert_eq!(first.line_start, 7);
    assert!(first.text.contains("- (b) Evening only."));
    assert!(doc.items[2].settled);
    let open: Vec<&str> = doc
        .open_questions()
        .map(|i| i.id.as_deref().unwrap())
        .collect();
    assert_eq!(open, vec!["#2", "Q4", "Q5"]);
    let q4 = doc
        .items
        .iter()
        .find(|i| i.id.as_deref() == Some("Q4"))
        .unwrap();
    assert!(q4.text.contains("Claude's suggestion: later."));
    assert_eq!(q4.section, "B. Parked");
    // The plain note is not a question.
    assert!(!doc.items[5].is_question);
}

#[test]
fn open_questions_items() {
    let doc = parse_pending(&fx("docs/open-questions.md"));
    let open: Vec<&str> = doc.open_questions().map(|i| i.title.as_str()).collect();
    assert_eq!(
        open,
        vec![
            "Q1. Is a label printer worth it?",
            "1. Should the pump use the battery bank?",
            "2. Is a small solar panel enough?"
        ]
    );
    assert_eq!(doc.items.iter().filter(|i| i.settled).count(), 1);
}

#[test]
fn words_pointers() {
    let mut last = None;
    let a = words_refs(
        "Owner's words: repo `docs/source/x-1.md` (09:10, 2026-01-01 10:20).\nno pointer here\n",
        &mut last,
    );
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].file, "x-1.md");
    assert_eq!(a[0].anchors, vec!["09:10", "10:20"]);
    let b = words_refs("Owner's words: same source (11:11)\n", &mut last);
    assert_eq!(b[0].file, "x-1.md");
    // No earlier file: "same source" points nowhere.
    let mut none = None;
    assert!(words_refs("words: same source (11:11)", &mut none).is_empty());
    // A source pointer on a line that does not mention words is ignored.
    assert!(words_refs("see docs/source/y.md (10:00)", &mut none).is_empty());
}
