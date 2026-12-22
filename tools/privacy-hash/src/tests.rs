//! Unit tests. The "private" entries here are made up.

use super::*;

const SALT: &[u8] = b"0123456789abcdef";

fn blob(list: &str) -> Blob {
    Blob::build(SALT, list).0
}

#[test]
fn words_lowercase_split_on_punctuation_and_count_lines() {
    let w = words("Hello, World-42!\n\n  Zorblax_Quux\tend");
    let got: Vec<(&str, usize)> = w.iter().map(|(a, l)| (a.as_str(), *l)).collect();
    assert_eq!(
        got,
        [
            ("hello", 1),
            ("world", 1),
            ("42", 1),
            ("zorblax", 3),
            ("quux", 3),
            ("end", 3)
        ]
    );
    assert!(words("  ... --- ").is_empty());
}

#[test]
fn hash_is_salted_and_domain_separated() {
    let h = hash_words(b"salt", &["zorblax", "quux"]);
    assert_eq!(h, sha256(b"salt\0zorblax quux"));
    assert_ne!(h, hash_words(b"other", &["zorblax", "quux"]));
    assert_ne!(h, hash_words(b"salt", &["zorblax"]));
    assert_ne!(h, hash_words(b"salt", &["zorblaxquux"]));
}

#[test]
fn one_word_and_many_word_entries_match_through_punctuation() {
    let b = blob("zorblax\n7731 0042 fake\nQuuxington Fakeworth\n");
    let text = "see Zorblax here\nphone: 7731-0042-FAKE, and\nquuxington\nfakeworth!";
    let hits = b.scan(text);
    assert_eq!(
        hits,
        [
            Hit { line: 1, count: 1 },
            Hit { line: 2, count: 1 },
            Hit { line: 3, count: 1 }
        ]
    );
}

#[test]
fn parts_of_a_longer_entry_do_not_match_alone() {
    let b = blob("zorblax quuxington\n");
    assert!(b.scan("zorblax").is_empty());
    assert!(b.scan("quuxington zorblax").is_empty());
    assert!(b.scan("zorblax in quuxington").is_empty());
    assert_eq!(b.scan("zorblax quuxington").len(), 1);
}

#[test]
fn two_entries_on_one_line_count_twice_and_overlaps_work() {
    let b = blob("alpha\nalpha beta\n");
    assert_eq!(b.scan("alpha beta"), [Hit { line: 1, count: 2 }]);
    let b = blob("aa bb\nbb cc\n");
    assert_eq!(b.scan("aa bb cc").len(), 1);
    assert_eq!(b.scan("aa bb cc")[0].count, 2);
}

#[test]
fn a_match_is_whole_words_only() {
    let b = blob("zorblax\n");
    assert!(b.scan("zorblaxes unzorblax zorblax1").is_empty());
}

#[test]
fn unicode_lowercase_is_applied() {
    let b = blob("ÉMILE ZOLAFAKE\n");
    assert_eq!(b.scan("émile zolafake").len(), 1);
}

#[test]
fn build_warns_by_line_number_only() {
    let list = "ok entry\n\n---\nab\n1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17\nfine\n";
    let (b, w) = Blob::build(SALT, list);
    assert_eq!(
        w,
        [
            Warning::Empty { line: 3 },
            Warning::ShortWord { line: 4 },
            Warning::TooLong { line: 5 }
        ]
    );
    // The short word is still included; the empty and too-long lines are not.
    assert_eq!(b.len(), 3);
}

#[test]
fn blob_round_trips_is_stable_and_hides_the_entries() {
    let list = "zorblax quuxington\n7731-0042-fake\n";
    let (b, _) = Blob::build(SALT, list);
    let s = b.encode().unwrap();
    assert!(s.starts_with("PH1:3:30313233343536373839616263646566:"));
    assert!(s.is_ascii() && !s.contains('\n'));
    for secret in ["zorblax", "quuxington", "7731", "0042", "fake"] {
        assert!(!s.to_lowercase().contains(secret), "{secret} leaked");
    }
    assert_eq!(Blob::parse(&s).unwrap(), b);
    assert_eq!(Blob::build(SALT, list).0.encode().unwrap(), s);
    // Another salt gives other hashes.
    assert_ne!(
        Blob::build(b"another salt!!", list).0.encode().unwrap()[30..],
        s[30..]
    );
}

#[test]
fn parse_refuses_junk_without_echoing_it() {
    for bad in [
        "",
        "hello",
        "PH2:1:00112233445566778899:aa",
        "PH1:0:0011223344556677:",
        "PH1:1:00:",
        "PH1:1:0011223344556677:zz",
        "PH1:1:0011223344556677:abcd",
    ] {
        let e = Blob::parse(bad).unwrap_err();
        assert!(e.starts_with("not a privacy blob"), "{e}");
        assert!(!bad.is_empty() && !e.contains(bad) || bad.len() < 3);
    }
}

#[test]
fn too_many_entries_do_not_fit_a_secret() {
    let list: String = (0..800).map(|i| format!("entry{i}\n")).collect();
    let (b, _) = Blob::build(SALT, &list);
    assert!(b.encode().unwrap_err().contains("48"));
    let list: String = (0..500).map(|i| format!("entry{i}\n")).collect();
    assert!(Blob::build(SALT, &list).0.encode().is_ok());
}

#[test]
fn an_empty_blob_matches_nothing() {
    let b = Blob::parse("PH1:1:0011223344556677:").unwrap();
    assert!(b.is_empty());
    assert!(b.scan("anything at all").is_empty());
}

#[test]
fn hex_helpers() {
    assert_eq!(from_hex("00ff10"), Some(vec![0, 255, 16]));
    assert_eq!(from_hex("0"), None);
    assert_eq!(from_hex("zz"), None);
    assert_eq!(to_hex(&[0, 255]), "00ff");
}

#[test]
fn labels_are_checked_against_the_known_shapes() {
    use crate::repo::valid_label;
    for ok in [
        "PR #7",
        "PR #7 title+body",
        "issue #12 title+body",
        "comment on #3",
        "review comment on PR #44",
        "review on PR #5",
        "release #9 title+body",
    ] {
        assert!(valid_label(ok), "{ok}");
    }
    for bad in [
        "",
        "PR #",
        "PR #x",
        "PR 7",
        "PR #7 ",
        "PR #7 title",
        "pr #7",
        "PR #7\n",
        "PR #7 title+body!",
        "issue #1 PR #2",
        "comment on #1x",
        "something #1",
        "PR  #1",
        "PR #1 title+body title+body",
    ] {
        assert!(!valid_label(bad), "{bad:?}");
    }
}

#[test]
fn paths_in_a_report_are_escaped() {
    use crate::repo::esc_path;
    assert_eq!(esc_path("a/b.md"), "` a/b.md `");
    let e = esc_path("x\n- fake line\u{7}`y``z");
    assert!(!e.contains('\n') && !e.contains('\u{7}'));
    assert!(e.starts_with("``` ") && e.ends_with(" ```"));
    assert!(e.contains("\\u{a}") && e.contains("\\u{7}"));
}

#[test]
fn bidi_and_zero_width_characters_in_paths_are_written_out() {
    use crate::repo::esc_path;
    let e = esc_path("a\u{202E}b\u{200B}c\u{2066}d\u{FEFF}");
    for bad in ['\u{202E}', '\u{200B}', '\u{2066}', '\u{FEFF}'] {
        assert!(!e.contains(bad));
    }
    assert!(e.contains("\\u{202e}") && e.contains("\\u{200b}") && e.contains("\\u{2066}"));
}

#[test]
fn the_report_is_capped_in_bytes() {
    use crate::repo::{Place, Scan, report};
    let mut scan = Scan::default();
    for i in 0..5000 {
        scan.places.push(Place::Text {
            label: "PR #1 title+body".into(),
            line: i + 1,
            count: 1,
        });
    }
    let r = report(&scan, 4000);
    assert!(r.len() <= 4000, "{}", r.len());
    assert!(r.contains("more place(s) (the report stops at 4000 bytes)"));
    let all = report(&scan, 10_000_000);
    assert!(!all.contains("more place(s)"));
}
