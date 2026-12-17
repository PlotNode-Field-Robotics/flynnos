//! Tests for `show` (FT-283): the allowlist, the shared case table, and the
//! lock-step with the router and the browser twin.

use crate::show::{
    MAX_LABEL_CHARS, MAX_PARAMS, MAX_PATH_BYTES, MAX_VALUE_BYTES, REFUSED, REFUSED_PREFIXES,
    Refusal, SCREENS, Screen, ShowRequest, VIEWS_KEYS, check, clean_label,
};
use serde_json::Value;

fn read(rel: &str) -> String {
    let p = format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

/// The shared case table: `(allowed, refused)`.
fn cases() -> (Vec<String>, Vec<String>) {
    let v: Value = serde_json::from_str(&read("src/show_cases.json")).unwrap();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array()
            .unwrap_or_else(|| panic!("show_cases.json has no {k}"))
            .iter()
            .map(|s| s.as_str().unwrap().to_string())
            .collect()
    };
    (list("allowed"), list("refused"))
}

#[test]
fn every_allowed_shape_opens_its_screen_as_written() {
    for (path, screen) in [
        ("/", Screen::Home),
        ("/search", Screen::Search),
        ("/assets", Screen::Assets),
        ("/github", Screen::Github),
        ("/views", Screen::Views),
        (
            "/views?kind=task&view=table&sort=updated&dir=desc",
            Screen::Views,
        ),
        (
            "/views?kind=chore&q=pump+history&status=open",
            Screen::Views,
        ),
        ("/views?month=2027-12", Screen::Views),
        ("/i/FT-21", Screen::Item),
    ] {
        let r = check(path).unwrap_or_else(|e| panic!("{path}: {e:?}"));
        assert_eq!(r.screen(), screen, "{path}");
        // nothing is normalised: the route is the text that was checked
        assert_eq!(r.path(), path);
    }
}

#[test]
fn the_shared_case_table_holds() {
    let (allowed, refused) = cases();
    assert!(allowed.len() >= 10, "{}", allowed.len());
    assert!(refused.len() >= 30, "{}", refused.len());
    for p in &allowed {
        let r = check(p).unwrap_or_else(|e| panic!("{p:?} should pass: {e:?}"));
        assert_eq!(r.path(), p);
    }
    for p in &refused {
        assert!(check(p).is_err(), "{p:?} should be refused");
        assert!(!allowed.contains(p), "{p:?} is in both lists");
    }
    let mut seen = refused.clone();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), refused.len(), "a refused case is listed twice");
}

#[test]
fn refusals_say_why() {
    let (_, refused) = cases();
    // the table's last case is an otherwise good path that is too long
    let long = refused.last().unwrap();
    assert!(long.len() > MAX_PATH_BYTES);
    assert_eq!(check(long), Err(Refusal::TooLong));
    for (path, why) in [
        ("", Refusal::Empty),
        ("/%2e%2e/security", Refusal::BadCharacter),
        ("/%73ecurity", Refusal::BadCharacter),
        ("/\\evil.example", Refusal::BadCharacter),
        ("/search\n", Refusal::BadCharacter),
        ("/search ", Refusal::BadCharacter),
        ("/s\u{e9}curity", Refusal::BadCharacter),
        ("/search\u{202e}", Refusal::BadCharacter),
        ("/search#q", Refusal::Fragment),
        ("https://evil.example/", Refusal::NotAPath),
        ("javascript:alert(1)", Refusal::NotAPath),
        ("//evil.example/search", Refusal::NotAPath),
        ("/search//x", Refusal::NotAPath),
        ("search", Refusal::NotAPath),
        ("/../security", Refusal::DotSegment),
        ("/i/../security", Refusal::DotSegment),
        ("/./search", Refusal::DotSegment),
        ("/approve", Refusal::Approval),
        ("/approve/pl-3", Refusal::Approval),
        ("/approvals", Refusal::Approval),
        ("/APPROVAL/x", Refusal::Approval),
        ("/approval/ok?sheet=x", Refusal::Approval),
        ("/views?sheet=install", Refusal::Sheet),
        ("/more?sheet=build", Refusal::Sheet),
        ("/i/FT-1?sheet=comment", Refusal::Sheet),
        ("/views?kind=task&Sheet=x", Refusal::Sheet),
        ("/signin", Refusal::Refused),
        ("/enrol", Refusal::Refused),
        ("/security", Refusal::Refused),
        ("/Security", Refusal::Refused),
        ("/security/", Refusal::Refused),
        ("/capture", Refusal::Refused),
        ("/more", Refusal::Refused),
        ("/i/ft-1", Refusal::BadId),
        ("/i/FT-1/edit", Refusal::BadId),
        ("/i/", Refusal::BadId),
        ("/i/FT-1?x=1", Refusal::BadQuery),
        ("/assets?kind=task", Refusal::BadQuery),
        ("/search?", Refusal::BadQuery),
        ("/views?dir=sideways", Refusal::BadQuery),
        ("/views?month=2027-13", Refusal::BadQuery),
        ("/views?kind=task&kind=idea", Refusal::BadQuery),
        ("/views?Kind=task", Refusal::BadQuery),
        ("/views?kind=<script>", Refusal::BadQuery),
        ("/admin", Refusal::Unknown),
        ("/Search", Refusal::Unknown),
        ("/search/", Refusal::Unknown),
        ("/i", Refusal::Unknown),
    ] {
        assert_eq!(check(path), Err(why), "{path:?}");
    }
}

#[test]
fn views_query_limits_hold_at_the_edge() {
    let value = "a".repeat(MAX_VALUE_BYTES);
    assert!(check(&format!("/views?q={value}")).is_ok());
    assert_eq!(check(&format!("/views?q={value}a")), Err(Refusal::BadQuery));
    let params = |n: usize| {
        (0..n)
            .map(|i| format!("f{i}=x"))
            .collect::<Vec<_>>()
            .join("&")
    };
    assert!(check(&format!("/views?{}", params(MAX_PARAMS))).is_ok());
    assert_eq!(
        check(&format!("/views?{}", params(MAX_PARAMS + 1))),
        Err(Refusal::BadQuery)
    );
    // exactly at the byte cap passes, one more is refused
    let at = format!(
        "/views?q={}",
        "b".repeat(MAX_PATH_BYTES - "/views?q=".len())
    );
    assert_eq!(at.len(), MAX_PATH_BYTES);
    assert_eq!(check(&at), Err(Refusal::BadQuery)); // the value is over 64
    // three good pairs that fill the path to exactly the cap
    let c = |n: usize| "c".repeat(n);
    let edge = format!("/views?f0={}&f1={}&f2={}", c(64), c(64), c(54));
    assert_eq!(edge.len(), MAX_PATH_BYTES);
    assert!(check(&edge).is_ok(), "{edge}");
    assert_eq!(check(&format!("{edge}c")), Err(Refusal::TooLong));
}

/// `id`, path and `show` of every screen file (`web/src/screens/*.json`).
fn screen_files() -> Vec<(String, String, String)> {
    let dir = format!("{}/../../web/src/screens", env!("CARGO_MANIFEST_DIR"));
    let mut rows: Vec<(String, String, String)> = std::fs::read_dir(&dir)
        .expect("the screen files are in the repo")
        .filter_map(|e| {
            let p = e.expect("a readable screen dir").path();
            if p.extension()? != "json" {
                return None;
            }
            // a screen file that does not parse, or lacks a field, fails here:
            // skipping it would let a screen escape the checks below
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let s = |k: &str| {
                v[k].as_str()
                    .unwrap_or_else(|| panic!("{} has no string {k:?}", p.display()))
                    .to_string()
            };
            let show = s("show");
            assert!(
                ["allowed", "refused", "own-rule"].contains(&show.as_str()),
                "{}: show is {show:?}, not allowed, refused or own-rule",
                p.display()
            );
            Some((s("id"), s("path"), show))
        })
        .collect();
    rows.sort();
    assert!(rows.len() >= 10, "{rows:?}");
    rows
}

fn router_paths() -> Vec<(String, String)> {
    screen_files()
        .into_iter()
        .map(|(id, path, _)| (id, path))
        .collect()
}

#[test]
fn the_screen_files_and_the_allowlist_agree() {
    // `allowed` in a screen file is exactly the allowlist, and `refused` is
    // exactly REFUSED (kept by hand in show.rs); own-rule paths carry an id
    let files = screen_files();
    let of = |kind: &str| -> Vec<&str> {
        let mut v: Vec<&str> = files
            .iter()
            .filter(|(_, _, s)| s == kind)
            .map(|(_, p, _)| p.as_str())
            .collect();
        v.sort_unstable();
        v
    };
    let mut allowed: Vec<&str> = SCREENS.to_vec();
    allowed.sort_unstable();
    assert_eq!(of("allowed"), allowed);
    let mut refused: Vec<&str> = REFUSED.iter().map(|(p, _)| *p).collect();
    refused.sort_unstable();
    assert_eq!(of("refused"), refused);
    assert_eq!(of("own-rule"), ["/approve/<id>", "/i/<id>"]);
}

#[test]
fn every_router_screen_is_allowed_or_refused_on_purpose() {
    let rows = router_paths();
    let refused: Vec<&str> = REFUSED.iter().map(|(p, _)| *p).collect();
    for (id, path) in &rows {
        if path == "/i/<id>" {
            assert!(check("/i/FT-1").is_ok(), "item pages are look-only");
            continue;
        }
        if REFUSED_PREFIXES
            .iter()
            .any(|pre| path.to_ascii_lowercase().starts_with(pre))
        {
            // the physical-OK page: refused by prefix, never allowed
            assert_eq!(check(path), Err(Refusal::Approval), "{path}");
            continue;
        }
        let ok = check(path).is_ok();
        let listed = refused.contains(&path.as_str());
        assert!(
            ok != listed,
            "router screen {id} ({path}) must be either allowed by show::check or listed in \
             show::REFUSED with a reason (allowed: {ok}, listed: {listed})"
        );
        if listed {
            assert_eq!(check(path), Err(Refusal::Refused), "{path}");
        }
    }
    let paths: Vec<&str> = rows.iter().map(|(_, p)| p.as_str()).collect();
    // only screens that exist, and every refusal names one
    for s in SCREENS {
        assert!(
            paths.contains(s),
            "show::SCREENS has {s}, the router does not"
        );
    }
    for r in &refused {
        assert!(
            paths.contains(r),
            "show::REFUSED has {r}, the router does not"
        );
    }
    for (p, why) in REFUSED {
        assert!(!why.is_empty(), "{p} needs a reason");
    }
}

/// The items of `export const NAME = [...] as const;` in followAllowed.ts.
fn ts_list(src: &str, name: &str) -> Vec<String> {
    let head = format!("export const {name} = [");
    let line = src
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("followAllowed.ts has no one-line {name}"));
    let inner = line[head.len()..].split(']').next().unwrap_or_default();
    inner
        .split(',')
        .map(|s| s.trim().trim_matches('\'').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The number in `[export ]const NAME = N;` in followAllowed.ts.
fn ts_number(src: &str, name: &str) -> usize {
    src.lines()
        .find_map(|l| {
            let l = l.strip_prefix("export ").unwrap_or(l);
            l.strip_prefix(&format!("const {name} = "))?
                .strip_suffix(';')?
                .parse()
                .ok()
        })
        .unwrap_or_else(|| panic!("followAllowed.ts has no {name}"))
}

#[test]
fn the_browser_twin_has_the_same_lists() {
    let src = read("../../web/src/lib/followAllowed.ts");
    let owned = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(ts_list(&src, "FOLLOW_SCREENS"), owned(SCREENS));
    assert_eq!(
        ts_list(&src, "FOLLOW_REFUSED_PREFIXES"),
        owned(REFUSED_PREFIXES)
    );
    assert_eq!(ts_list(&src, "VIEWS_KEYS"), owned(VIEWS_KEYS));
    assert_eq!(ts_number(&src, "MAX_PATH_BYTES"), MAX_PATH_BYTES);
    assert_eq!(ts_number(&src, "MAX_LABEL_CHARS"), MAX_LABEL_CHARS);
    assert_eq!(ts_number(&src, "MAX_VALUE_BYTES"), MAX_VALUE_BYTES);
    assert_eq!(ts_number(&src, "MAX_PARAMS"), MAX_PARAMS);
}

#[test]
fn labels_are_plain_short_and_honest() {
    assert_eq!(clean_label(""), "");
    assert_eq!(clean_label("  Pump\tA\n\n history  "), "Pump A history");
    // control characters are dropped, not turned into spaces
    assert_eq!(clean_label("Pu\u{0}mp\u{7} A\u{1b}[31m"), "Pump A[31m");
    // bidi overrides and invisible characters are dropped
    assert_eq!(clean_label("\u{202e}evil\u{202c} txt"), "evil txt");
    assert_eq!(clean_label("a\u{200b}b\u{feff}c\u{2066}d"), "abcd");
    // markup stays text: the page shows it as text, never as HTML
    assert_eq!(clean_label("<b>Pump</b>"), "<b>Pump</b>");
    // cut by characters, not bytes, and never ending in a space
    let long = "\u{e9}".repeat(200);
    assert_eq!(clean_label(&long).chars().count(), MAX_LABEL_CHARS);
    let edge = format!("{} y", "x".repeat(MAX_LABEL_CHARS - 1));
    assert_eq!(clean_label(&edge), "x".repeat(MAX_LABEL_CHARS - 1));
    assert_eq!(clean_label("\u{85}\u{a0}\u{3000}"), "");
}

#[test]
fn a_show_request_carries_only_a_checked_path() {
    assert_eq!(
        ShowRequest::new("/security", "Look here").unwrap_err(),
        Refusal::Refused
    );
    assert_eq!(
        ShowRequest::new("/approve/pl-1", "").unwrap_err(),
        Refusal::Approval
    );
    let r = ShowRequest::new("/i/FT-7", " Pump\nA ").unwrap();
    assert_eq!(r.path(), "/i/FT-7");
    assert_eq!(r.route().screen(), Screen::Item);
    assert_eq!(r.label(), "Pump A");
}

#[test]
fn refusal_codes_are_distinct() {
    let all = [
        Refusal::Empty,
        Refusal::TooLong,
        Refusal::BadCharacter,
        Refusal::NotAPath,
        Refusal::DotSegment,
        Refusal::Fragment,
        Refusal::Sheet,
        Refusal::Approval,
        Refusal::Refused,
        Refusal::BadId,
        Refusal::BadQuery,
        Refusal::Unknown,
    ];
    let mut codes: Vec<&str> = all.iter().map(|r| r.code()).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), all.len());
}
