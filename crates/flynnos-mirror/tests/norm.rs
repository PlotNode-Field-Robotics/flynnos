//! The normaliser: one test per formatting class, and what is not forgiven.

mod common;

use common::fx;
use flynnos_mirror::check::{Verdict, compare};
use flynnos_mirror::diff::{classes_between, unified_diff};
use flynnos_mirror::manifest::Fidelity;
use flynnos_mirror::norm::{FormatClass, norm_all, norm_with};

fn only(clean: &str, dirty: &str, class: FormatClass) {
    assert_eq!(
        compare(Fidelity::Formatting, dirty, clean),
        Verdict::Formatting(vec![class]),
        "{class:?}"
    );
    assert_eq!(norm_all(dirty), norm_all(clean), "{class:?}");
    assert_eq!(norm_with(dirty, &[class]), clean, "{class:?}");
}

#[test]
fn crlf() {
    only("a\nb\n", "a\r\nb\r\n", FormatClass::Crlf);
}

#[test]
fn trailing_spaces() {
    only("a\nb\n", "a  \nb\t\n", FormatClass::TrailingSpaces);
}

#[test]
fn table_cells() {
    only(
        "| a | b |\n| --- | --- |\n| 1 | 2 |\n",
        "|a|  b |\n| --- | --- |\n|1 |2|\n",
        FormatClass::TableCells,
    );
}

#[test]
fn table_separator() {
    only(
        "| a | b |\n| --- | --- |\n",
        "| a | b |\n|:---:|----|\n",
        FormatClass::TableSeparator,
    );
}

#[test]
fn blank_runs() {
    only("a\n\nb\n", "a\n\n\n\nb\n", FormatClass::BlankRuns);
}

#[test]
fn final_newline() {
    only("a\n", "a", FormatClass::FinalNewline);
}

#[test]
fn heading_canon() {
    only(
        "## F-058 (2026-12-05): title\nbody\n",
        "## F-58 (2026-12-05): title\nbody\n",
        FormatClass::HeadingCanon,
    );
    assert_eq!(
        norm_all("## F-58(2026-12-05) : title\n"),
        "## F-058 (2026-12-05): title\n"
    );
    // A heading that does not fit the F forms is left alone.
    assert_eq!(norm_all("## F-001 no colon\n"), "## F-001 no colon\n");
    assert_eq!(norm_all("## D-7: x\n"), "## D-7: x\n");
}

#[test]
fn several_classes_at_once() {
    let clean = "## F-001 (2026-01-02): t\n\n| a | b |\n| --- | --- |\n\ntext\n";
    let dirty = "## F-1 (2026-01-02): t  \r\n\r\n\r\n|a|b|\r\n|---|---|\r\n\r\ntext";
    let v = compare(Fidelity::Formatting, dirty, clean);
    let Verdict::Formatting(c) = v else {
        panic!("{v:?}")
    };
    for want in [
        FormatClass::Crlf,
        FormatClass::TableCells,
        FormatClass::FinalNewline,
        FormatClass::HeadingCanon,
    ] {
        assert!(c.contains(&want), "{want:?} in {c:?}");
    }
}

#[test]
fn fenced_blocks_are_left_alone_except_line_endings() {
    let t = "```text\nkeep  \n\n\n|a|b|\n## F-1 (2026-01-02): x\n```\n";
    assert_eq!(norm_all(t), t);
    assert_eq!(norm_all(&t.replace('\n', "\r\n")), t);
}

#[test]
fn normalising_is_idempotent() {
    let dirty = "## F-1 (2026-01-02): t  \r\n\r\n\r\n|a|b|\r\n|:--|--:|\r\ntext  \n\n\n";
    let once = norm_all(dirty);
    assert_eq!(norm_all(&once), once);
    let f = fx("docs/decisions-flynnos.md");
    assert_eq!(norm_all(&f), f);
    assert_eq!(norm_all(""), "");
}

#[test]
fn a_one_word_change_is_a_content_diff() {
    let t = fx("docs/decisions-flynnos.md");
    let changed = t.replace("Keep wires short", "Keep wires tall");
    let v = compare(Fidelity::Formatting, &t, &changed);
    let Verdict::Content(d) = v else {
        panic!("{v:?}")
    };
    assert!(d.contains("-- Keep wires short."), "{d}");
    assert!(d.contains("+- Keep wires tall."), "{d}");
    // Formatting noise on top does not hide it.
    let noisy = changed.replace('\n', "\r\n");
    assert!(matches!(
        compare(Fidelity::Formatting, &t, &noisy),
        Verdict::Content(_)
    ));
}

#[test]
fn byte_exact_files_forgive_nothing() {
    assert_eq!(
        compare(Fidelity::ByteExact, "a\n", "a\n"),
        Verdict::Identical
    );
    for other in ["a \n", "a\r\n", "a", "a\n\n"] {
        assert!(
            matches!(
                compare(Fidelity::ByteExact, "a\n", other),
                Verdict::Content(_)
            ),
            "{other:?}"
        );
    }
    assert!(Verdict::Identical.is_ok());
    assert!(Verdict::Formatting(vec![]).is_ok());
    assert!(!Verdict::Content(String::new()).is_ok());
    assert_eq!(Verdict::Identical.label(), "identical");
}

#[test]
fn classes_between_lists_what_differs() {
    assert!(classes_between("a\n", "a\n").is_empty());
    let c = classes_between("a  \n\nb\n\n\nc\n", "a\n\nb\n\nc\n");
    assert_eq!(c, vec![FormatClass::TrailingSpaces, FormatClass::BlankRuns]);
    for c in FormatClass::ALL {
        assert!(!c.name().is_empty());
    }
}

#[test]
fn unified_diff_shows_changes_with_context() {
    assert_eq!(unified_diff("a", "b", "x\n", "x\n"), "");
    let d = unified_diff("old", "new", "a\nb\nc\n", "a\nB\nc\n");
    assert!(d.starts_with("--- old\n+++ new\n@@ -1,4 +1,4 @@\n"), "{d}");
    assert!(d.contains(" a\n-b\n+B\n c\n"), "{d}");
    // Two far-apart changes make two hunks.
    let a: String = (0..40).map(|i| format!("line {i}\n")).collect();
    let b = a
        .replace("line 2\n", "line two\n")
        .replace("line 37\n", "line thirty-seven\n");
    let d = unified_diff("a", "b", &a, &b);
    assert_eq!(d.matches("@@ ").count(), 2, "{d}");
    // Pure insertion at the end.
    let d = unified_diff("a", "b", "a\n", "a\nb\n");
    assert!(d.contains("+b\n"), "{d}");
    // A very long diff is cut.
    let big_a: String = (0..500).map(|i| format!("a{i}\n")).collect();
    let big_b: String = (0..500).map(|i| format!("b{i}\n")).collect();
    let d = unified_diff("a", "b", &big_a, &big_b);
    assert!(d.contains("... (diff cut)"));
}
