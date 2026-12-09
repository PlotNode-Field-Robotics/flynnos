//! Manifest, hints and the remaining small pieces.

mod common;

use common::fx;
use flynnos_mirror::manifest::{Fidelity, OwnedKind, classify, is_owned};
use flynnos_mirror::model::InstrFile;
use flynnos_mirror::parse::hints::{Hint, Outcome, SeriesId, scan};
use flynnos_mirror::parse::{parse_d_file, parse_f_file, scan_d_file, scan_f_file};

fn sid(series: char, n: u32) -> SeriesId {
    SeriesId { series, n }
}

#[test]
fn the_manifest_owns_exactly_the_listed_paths() {
    let owned = [
        ("RULES.md", OwnedKind::Instruction(InstrFile::Rules)),
        (
            "STANDING-ORDERS.md",
            OwnedKind::Instruction(InstrFile::StandingOrders),
        ),
        ("AGENTS.md", OwnedKind::Instruction(InstrFile::Agents)),
        ("CLAUDE.md", OwnedKind::Instruction(InstrFile::Claude)),
        ("docs/decisions.md", OwnedKind::LegacyDecisions),
        ("docs/decisions-flynnos.md", OwnedKind::FlynnDecisions),
        ("docs/decisions-pending.md", OwnedKind::Pending),
        ("docs/open-questions.md", OwnedKind::OpenQuestions),
        ("docs/questions.md", OwnedKind::Questions),
        ("docs/source/2026-01-03-garden-1.md", OwnedKind::Words),
        ("docs/source/sub/dir/x.md", OwnedKind::Words),
        ("docs/components/irrigation.md", OwnedKind::Component),
        ("docs/log/2026-01-05.md", OwnedKind::Log),
    ];
    for (p, k) in owned {
        assert_eq!(classify(p), Some(k), "{p}");
        assert!(is_owned(p));
    }
    for p in [
        "docs/design/other.md",
        "docs/design/wake/rules-draft.md",
        "docs/research/x.md",
        "docs/external-review/x.md",
        "docs/plans/x.md",
        "docs/ideas-ledger.md",
        "docs/import/2026-01-05-report.md",
        "README.md",
        "docs/source",
        "docs/sourcex/y.md",
        "docs/decisions.md.bak",
        "sub/RULES.md",
        "../RULES.md",
        "docs/source/../../x.md",
        "docs/source/./x.md",
        "docs//log/x.md",
        "/RULES.md",
        "docs\\log\\x.md",
        "",
    ] {
        assert_eq!(classify(p), None, "{p:?}");
        assert!(!is_owned(p));
    }
}

#[test]
fn only_the_f_series_copy_forgives_formatting() {
    assert_eq!(OwnedKind::FlynnDecisions.fidelity(), Fidelity::Formatting);
    for k in [
        OwnedKind::LegacyDecisions,
        OwnedKind::Pending,
        OwnedKind::OpenQuestions,
        OwnedKind::Questions,
        OwnedKind::Words,
        OwnedKind::Component,
        OwnedKind::Log,
        OwnedKind::Instruction(InstrFile::Rules),
    ] {
        assert_eq!(k.fidelity(), Fidelity::ByteExact);
    }
}

fn outcomes(h: &[Hint]) -> Vec<Outcome> {
    h.iter().map(|x| x.outcome.clone()).collect()
}

#[test]
fn hints_whole_part_and_look() {
    let text = "- This replaces D-003.\n- It supersedes D-004 item 2 only.\n- Also replaces D-001 and D-002 together.\n";
    let h = scan(sid('D', 12), text);
    assert_eq!(h.len(), 3, "{h:?}");
    assert_eq!(
        h[0].outcome,
        Outcome::Link {
            newer: sid('D', 12),
            older: sid('D', 3)
        }
    );
    assert_eq!(h[0].line, 1);
    assert_eq!(
        h[1].outcome,
        Outcome::Amend {
            by: sid('D', 12),
            target: sid('D', 4),
            part: "D-004 item 2".into()
        }
    );
    assert!(matches!(h[2].outcome, Outcome::Look { .. }));
    assert_eq!(h[2].line, 3);
}

#[test]
fn hints_in_both_directions_and_shapes() {
    // "superseded by": the other one is the newer.
    let h = scan(
        sid('D', 10),
        "| D-010 | x | SUPERSEDED by D-012 the same day |",
    );
    assert_eq!(
        outcomes(&h),
        vec![Outcome::Link {
            newer: sid('D', 12),
            older: sid('D', 10)
        }]
    );
    let h = scan(sid('D', 5), "*[superseded by D-035: no delay]*");
    assert_eq!(
        outcomes(&h),
        vec![Outcome::Link {
            newer: sid('D', 35),
            older: sid('D', 5)
        }]
    );
    // A dotted part.
    let h = scan(sid('F', 5), "This replaces F-002.3 only.");
    assert_eq!(
        outcomes(&h),
        vec![Outcome::Amend {
            by: sid('F', 5),
            target: sid('F', 2),
            part: "F-002.3".into()
        }]
    );
    // Items listed with "and".
    let h = scan(sid('D', 9), "supersedes D-020 items 3 and 4, and more");
    assert_eq!(
        outcomes(&h),
        vec![Outcome::Amend {
            by: sid('D', 9),
            target: sid('D', 20),
            part: "D-020 items 3 and 4".into()
        }]
    );
    // Things that go on the look list.
    for text in [
        "replaces F-055's Mac app",
        "Superseded by D-174/D-175: everything",
        "supersedes D-001 and D-002",
        "Superseded by F-003 in part (item 1).",
        "replaces D-007 partly",
    ] {
        let h = scan(sid('D', 99), text);
        assert_eq!(h.len(), 1, "{text}");
        assert!(
            matches!(h[0].outcome, Outcome::Look { .. }),
            "{text}: {h:?}"
        );
    }
    // Across series is not a link.
    let h = scan(sid('F', 1), "replaces D-002");
    assert!(matches!(h[0].outcome, Outcome::Look { .. }));
    // No hint: not an id, a self reference, no boundary, no keyword.
    assert!(scan(sid('D', 1), "replaces KS-n in the old note").is_empty());
    assert!(scan(sid('D', 3), "supersedes D-003").is_empty());
    assert!(scan(sid('D', 3), "unsupersedes D-001").is_empty());
    assert!(scan(sid('D', 3), "D-001 is old").is_empty());
    // The same hint twice is reported once.
    assert_eq!(
        scan(sid('D', 3), "replaces D-001. Again: replaces D-001.").len(),
        1
    );
}

#[test]
fn series_ids_print_padded() {
    assert_eq!(sid('D', 7).to_string(), "D-007");
    assert_eq!(sid('F', 58).to_string(), "F-058");
    assert_eq!(sid('F', 1234).to_string(), "F-1234");
}

fn shape(o: &Outcome) -> &'static str {
    match o {
        Outcome::Link { .. } => "link",
        Outcome::Amend { .. } => "amend",
        Outcome::Look { .. } => "look",
    }
}

#[test]
fn hints_over_the_fixture_files() {
    let d = parse_d_file(&fx("docs/decisions.md")).unwrap();
    let got: Vec<(SeriesId, &str)> = scan_d_file(&d)
        .iter()
        .map(|h| (h.source, shape(&h.outcome)))
        .collect();
    // D-012 first (file order); the table group's own record is scanned
    // without its member rows, so D-009 carries no hint of D-010's.
    assert_eq!(
        got,
        vec![
            (sid('D', 12), "link"),
            (sid('D', 12), "amend"),
            (sid('D', 12), "look"),
            (sid('D', 10), "link"),
        ]
    );
    let f = parse_f_file(&fx("docs/decisions-flynnos.md")).unwrap();
    let got: Vec<(SeriesId, &str)> = scan_f_file(&f)
        .iter()
        .map(|h| (h.source, shape(&h.outcome)))
        .collect();
    assert_eq!(
        got,
        vec![
            (sid('F', 3), "link"),
            (sid('F', 5), "amend"),
            (sid('F', 6), "look"),
        ]
    );
}
