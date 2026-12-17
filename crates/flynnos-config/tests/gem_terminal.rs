//! `flynnos gem` (FT-710): the manual in the terminal. Synthetic data only:
//! the pages are the ones built into this program.

use flynnos_config::gem_render::{Line, SECTIONS, Style};
use flynnos_config::gem_term::{Doc, Failure, Term, execute};
use flynnos_mcp::gem_pages;
use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Command, Stdio};

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

fn show(words: &[&str], width: usize) -> Doc {
    match execute(&args(words), &Term::plain(width, "gem")) {
        Ok(d) => d,
        Err(f) => panic!("gem {words:?} at {width}: {f:?}"),
    }
}

fn fails(words: &[&str]) -> Failure {
    match execute(&args(words), &Term::plain(80, "gem")) {
        Ok(_) => panic!("gem {words:?} should fail"),
        Err(f) => f,
    }
}

fn lines(d: &Doc) -> Vec<String> {
    d.lines.iter().map(Line::text).collect()
}

fn is_code(l: &Line) -> bool {
    l.spans.iter().all(|(s, _)| *s == Style::Code)
}

/// Every top-level page: `(kind, slug)`.
fn pages() -> Vec<(String, String)> {
    gem_pages::all()
        .iter()
        .filter(|p| p.part_of.is_none())
        .map(|p| (p.kind.clone(), p.slug.clone()))
        .collect()
}

fn words(text: &str) -> BTreeMap<String, usize> {
    // link addresses are not words of the page
    let mut t = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("](") {
        t.push_str(&rest[..i + 1]);
        let after = &rest[i + 2..];
        rest = after.find(')').map_or("", |j| &after[j + 1..]);
    }
    t.push_str(rest);
    let mut out = BTreeMap::new();
    for w in t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        *out.entry(w.to_lowercase()).or_insert(0) += 1;
    }
    out
}

#[test]
fn every_page_fits_at_80_and_at_40_columns() {
    let all = pages();
    assert!(all.len() > 100, "the pages are built in: {}", all.len());
    for width in [80usize, 40] {
        for (kind, slug) in &all {
            let d = show(&[&format!("{kind}/{slug}")], width);
            for l in &d.lines {
                let t = l.text();
                let n = t.chars().count();
                if n <= width || is_code(l) {
                    continue;
                }
                // one name or address that cannot be broken (after a list sign)
                let mut w: Vec<&str> = t.split_whitespace().collect();
                let sign = |f: &str| {
                    f == "-"
                        || f.strip_suffix('.')
                            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
                };
                if w.first().is_some_and(|f| sign(f)) && w.len() > 1 {
                    w.remove(0);
                }
                assert!(
                    w.len() <= 1,
                    "{kind}/{slug} at {width}: a line of {n} columns that can be broken: {t:?}"
                );
            }
        }
    }
}

#[test]
fn no_markdown_signs_or_markers_are_left_outside_code() {
    for (kind, slug) in pages() {
        let d = show(&[&format!("{kind}/{slug}")], 80);
        // a double-backtick span is how a page writes a backtick that is itself text
        let literal_ticks = gem_pages::all()
            .iter()
            .any(|p| p.kind == kind && p.slug == slug && p.body.contains("``"));
        for l in d.lines.iter().filter(|l| !is_code(l)) {
            let t = l.text();
            for bad in ["**", "](", "<!--", "-->"] {
                assert!(!t.contains(bad), "{kind}/{slug}: {bad:?} in {t:?}");
            }
            assert!(
                literal_ticks || !t.contains('`'),
                "{kind}/{slug}: a backtick in {t:?}"
            );
            assert!(!t.starts_with('#'), "{kind}/{slug}: heading sign in {t:?}");
            let row = t.trim();
            assert!(
                !(row.starts_with('|') && row.ends_with('|')) && !row.starts_with("|--"),
                "{kind}/{slug}: table sign in {t:?}"
            );
        }
        let text = d.text(false);
        assert!(
            !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
            "{kind}/{slug}: a control character"
        );
        assert!(
            !text.contains(
                "
id: "
            ) && !text.starts_with("---"),
            "{kind}/{slug}: front matter shows"
        );
    }
}

#[test]
fn no_page_loses_a_word() {
    for (kind, slug) in pages() {
        let p = gem_pages::all()
            .iter()
            .find(|p| p.kind == kind && p.slug == slug)
            .unwrap();
        for width in [80usize, 40] {
            let out = words(&show(&[&format!("{kind}/{slug}")], width).text(false));
            // the name of a language after a fence is not text of the page
            let body: String = p
                .body
                .lines()
                .map(|l| {
                    let t = l.trim_start();
                    if t.starts_with("```") || t.starts_with("~~~") {
                        ""
                    } else {
                        l
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let src = words(&format!("{}\n{}", p.summary.trim_matches('"'), body));
            for (w, n) in &src {
                let got = out.get(w).copied().unwrap_or(0);
                assert!(
                    got >= *n,
                    "{kind}/{slug} at {width}: the word {w:?} is in the page {n} times and in the output {got}"
                );
            }
        }
    }
}

#[test]
fn code_blocks_keep_their_lines_exactly() {
    // the write example of the bug page, copied from the source
    let p = gem_pages::all()
        .iter()
        .find(|p| p.kind == "item-kind" && p.slug == "bug")
        .unwrap();
    let mut in_code = false;
    let mut code: Vec<&str> = Vec::new();
    for l in p.body.lines() {
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
        } else if in_code && !l.is_empty() {
            code.push(l);
        }
    }
    assert!(code.len() >= 4);
    for width in [80usize, 40] {
        let out = lines(&show(&["bug"], width));
        for c in &code {
            assert!(
                out.contains(&format!("       {c}")),
                "at {width}: the code line {c:?} was changed"
            );
        }
    }
}

#[test]
fn a_page_has_the_man_page_shape() {
    let d = show(&["bug"], 80);
    let t = lines(&d);
    assert!(
        t[0].starts_with("BUG(records)") && t[0].ends_with("BUG(records)"),
        "{:?}",
        t[0]
    );
    assert!(t[0].contains("GEM · FlynnOS Manual"));
    assert_eq!(t[0].chars().count(), 80);
    assert_eq!(t[2], "NAME");
    assert!(t[3].starts_with("       bug: "));
    let last = t.last().unwrap();
    assert!(
        last.starts_with("BUG(records)")
            && last.contains(&format!("version {}", env!("CARGO_PKG_VERSION"))),
        "{last:?}"
    );
    assert!(t.contains(&"STATUSES".to_string()));
    // the markers of the sections are hidden, their headings stay
    assert!(t.contains(&"   fixing".to_string()));
    assert!(!t.iter().any(|l| l.contains("gem:")));
}

#[test]
fn a_name_finds_its_page_old_names_included() {
    let bug = lines(&show(&["bug"], 80));
    for name in [
        "item-kind/bug",
        "BUG",
        "status/bug.fixing",
        "bug.fixing",
        "@gem/status/bug.fixing",
    ] {
        assert_eq!(lines(&show(&[name], 80)), bug, "{name}");
    }
    // a command, with its words typed as they are or as several words
    for name in [
        &["flynnosd owner show"][..],
        &["flynnosd", "owner", "show"][..],
    ] {
        let t = lines(&show(name, 80));
        assert!(t[0].starts_with("FLYNNOSD OWNER(terminal)"), "{:?}", t[0]);
    }
    // a setting
    let t = lines(&show(&["flynnosd.ha_read"], 80));
    assert!(t[0].starts_with("FLYNNOSD.HA_READ(terminal)"), "{:?}", t[0]);
    // the word of a tool
    let t = lines(&show(&["apply"], 80));
    assert!(t[0].starts_with("APPLY(agents)"), "{:?}", t[0]);
}

#[test]
fn a_part_opens_the_page_at_that_line() {
    let top = show(&["bug"], 80);
    assert_eq!(top.start, 0);
    let by_part = show(&["bug", "fixing"], 80);
    let old = show(&["status/bug.fixing"], 80);
    assert!(by_part.start > 0);
    assert_eq!(by_part.start, old.start);
    assert_eq!(lines(&by_part)[by_part.start], "   fixing");
    // the whole page is still there
    assert_eq!(lines(&by_part), lines(&top));
    // a part by the end of its title, in any case
    let w = show(&["bug", "WONT FIX"], 80);
    assert_eq!(lines(&w)[w.start], "   wont_fix");
    // a part that is not there says which are
    let f = fails(&["bug", "nosuchpart"]);
    assert_eq!(f.code, 1);
    assert!(
        f.msg.contains("no part called") && f.msg.contains("fixing"),
        "{}",
        f.msg
    );
    // a setting opens its page at its part
    let s = show(&["flynnosd.portal.listen"], 80);
    assert!(s.start > 0, "a setting is a part of its page");
}

#[test]
fn an_unknown_name_suggests_and_fails() {
    let f = fails(&["bugg"]);
    assert_eq!(f.code, 1);
    assert!(f.msg.contains("no page called \"bugg\""), "{}", f.msg);
    assert!(
        f.msg.contains("Did you mean") && f.msg.contains("bug"),
        "{}",
        f.msg
    );
    let f = fails(&["zzzzzzzz-qq"]);
    assert_eq!(f.code, 1);
    assert!(f.msg.contains("find"), "{}", f.msg);
}

#[test]
fn an_ambiguous_name_lists_the_choices() {
    // `flynnos` is a command page and the settings of its file
    let f = fails(&["flynnos"]);
    assert_eq!(f.code, 1);
    assert!(
        f.msg.contains("command/flynnos") && f.msg.contains("settings/flynnos"),
        "{}",
        f.msg
    );
    // and each of them can be asked for
    assert!(lines(&show(&["command/flynnos"], 80))[0].starts_with("FLYNNOS("));
    assert!(lines(&show(&["settings/flynnos"], 80))[0].starts_with("FLYNNOS("));
}

#[test]
fn the_front_page_counts_the_real_pages() {
    let t = lines(&show(&[], 80)).join("\n");
    for (name, _, kinds) in SECTIONS {
        let n = gem_pages::all()
            .iter()
            .filter(|p| p.part_of.is_none() && kinds.contains(&p.kind.as_str()))
            .count();
        assert!(
            t.contains(&format!("{name} ")) && t.contains(&format!("{n} pages")),
            "{name} {n}\n{t}"
        );
    }
    assert!(t.contains("G U I D E · E X A M P L E S · M A N U A L"));
    assert!(t.contains("██████╗"));
    assert!(t.contains("gem bug fixing"));
    // narrow: no line over the width, no big letters
    let n = lines(&show(&[], 40));
    assert!(n.iter().all(|l| l.chars().count() <= 40), "{n:?}");
    assert!(!n.join("\n").contains("██"));
}

#[test]
fn find_shows_the_page_the_part_and_the_line() {
    let d = show(&["find", "passkey"], 80);
    let t = lines(&d).join("\n");
    assert!(t.contains("FOUND"));
    assert!(t.to_lowercase().contains("passkey"));
    // a hit under a heading names the heading after the page
    assert!(t.contains(" > "), "{t}");
    for l in lines(&d) {
        assert!(l.chars().count() <= 80, "{l:?}");
    }
    // several words must all be there
    let two = lines(&show(&["find", "passkey", "owner"], 80)).join("\n");
    assert!(two.contains("owner"));
    let none = fails(&["find", "zzzqqqxxxyyy"]);
    assert_eq!(none.code, 1);
    assert_eq!(fails(&["find"]).code, 2);
}

#[test]
fn list_shows_one_section_or_all() {
    let t = lines(&show(&["list", "terminal"], 80)).join("\n");
    assert!(t.contains("TERMINAL") && t.contains("flynnosd.ha_read") && t.contains("flynnos-mcp"));
    assert!(!t.contains("\nSCREENS"));
    let all = lines(&show(&["list"], 80)).join("\n");
    let mut total = 0;
    for (name, _, kinds) in SECTIONS {
        let n = gem_pages::all()
            .iter()
            .filter(|p| p.part_of.is_none() && kinds.contains(&p.kind.as_str()))
            .count();
        total += n;
        assert!(all.contains(&name.to_uppercase()), "{name}");
        assert!(all.contains(&format!(": {n} pages")), "{name} {n}");
    }
    assert_eq!(total, pages().len());
    let f = fails(&["list", "nosuch"]);
    assert_eq!(f.code, 1);
    assert!(
        f.msg.contains("screens, records, terminal, agents"),
        "{}",
        f.msg
    );
    assert_eq!(fails(&["list", "a", "b"]).code, 2);
}

#[test]
fn an_unknown_option_is_a_usage_error() {
    let f = fails(&["--wide"]);
    assert_eq!(f.code, 2);
    assert!(
        f.msg.contains("flynnos gem") || f.msg.contains("gem find"),
        "{}",
        f.msg
    );
    assert!(
        lines(&show(&["help"], 80))
            .join("\n")
            .contains("gem find WORDS")
    );
}

#[test]
fn the_notes_place_is_clean_for_now() {
    // nothing about notes is printed until they exist (GEM 11)
    let t = lines(&show(&["bug"], 80)).join("\n").to_lowercase();
    assert!(!t.contains("your notes"));
}

fn flynnos() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_flynnos"));
    // nothing of the developer's own: no terminal tricks, no config file
    c.env_remove("NO_COLOR")
        .env_remove("COLUMNS")
        .env("TERM", "xterm-256color")
        .env_remove("FLYNNOS_CONFIG")
        .env("HOME", std::env::temp_dir());
    c
}

#[test]
fn piped_output_is_plain_text() {
    let out = flynnos().args(["gem", "bug"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains('\x1b'), "an escape code in piped output");
    assert!(text.starts_with("BUG(records)"));
    // the same text the library gives
    assert_eq!(text, show(&["bug"], 80).text(false));
    // COLUMNS narrows it
    let out = flynnos()
        .args(["gem", "bug"])
        .env("COLUMNS", "50")
        .output()
        .unwrap();
    let narrow = String::from_utf8(out.stdout).unwrap();
    assert_eq!(narrow, show(&["bug"], 50).text(false));
    assert!(
        narrow
            .lines()
            .filter(|l| !l.contains('{'))
            .all(|l| l.chars().count() <= 50)
    );
}

#[test]
fn the_front_page_works_with_nothing_set_up() {
    // no config file, no service, no network, an empty home
    let out = flynnos().args(["gem"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("flynnos gem bug fixing"));
    assert!(out.stderr.is_empty());
}

#[test]
fn a_link_named_gem_acts_as_flynnos_gem() {
    let dir = std::env::temp_dir().join(format!("gem-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("gem");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flynnos"), &link).unwrap();
    let short = Command::new(&link)
        .args(["bug", "fixing"])
        .env("TERM", "xterm")
        .env_remove("COLUMNS")
        .output()
        .unwrap();
    let long = flynnos().args(["gem", "bug", "fixing"]).output().unwrap();
    assert!(short.status.success());
    assert_eq!(short.stdout, long.stdout);
    // the front page says how to type it, under that name
    let front = Command::new(&link).output().unwrap();
    let text = String::from_utf8(front.stdout).unwrap();
    assert!(text.contains("  gem bug "), "{text}");
    assert!(!text.contains("flynnos gem"));
    // an unknown name fails with a code, under either name
    let bad = Command::new(&link).arg("nosuchpage").output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).starts_with("gem: no page called"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_names_exit_non_zero_with_the_message_on_stderr() {
    let out = flynnos().args(["gem", "nosuchpage"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no page called"));
    let out = flynnos().args(["gem", "--nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_closed_pipe_ends_quietly() {
    // the reader leaves at once, like `gem list | head -1`
    let mut child = flynnos()
        .args(["gem", "list"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = [0u8; 1];
    child.stdout.take().unwrap().read_exact(&mut first).unwrap();
    // the read end is dropped here
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_flynnos_usage_names_the_command() {
    let out = flynnos().arg("help").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("flynnos gem [NAME [PART]] | gem find WORDS | gem list [SECTION]"));
}
