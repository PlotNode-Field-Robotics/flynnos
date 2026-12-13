//! The check's rules, on scratch trees (the base is passed in, no git).

use gem_check::pages::{Page, TODO_MARK};
use gem_check::surface::Item;
use gem_check::{Base, Report, audit, check_pr, seed, stamp, stamp_stale, surface};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn scratch(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let p = std::env::temp_dir().join(format!("gem-check-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn items() -> Vec<Item> {
    surface::collect().into_iter().take(6).collect()
}

fn base_of(root: &Path, items: &[Item]) -> Base {
    let pages: BTreeMap<String, String> = items
        .iter()
        .map(|i| {
            (
                i.path(),
                std::fs::read_to_string(root.join(i.path())).unwrap(),
            )
        })
        .collect();
    Base {
        pages,
        initialized: true,
    }
}

fn write_text(root: &Path, it: &Item, from: &str, to: &str) {
    let p = root.join(it.path());
    let t = std::fs::read_to_string(&p).unwrap().replace(from, to);
    std::fs::write(p, t).unwrap();
}

fn written(root: &Path, it: &Item) {
    write_text(root, it, TODO_MARK, "Written");
}

fn texts(r: &Report) -> String {
    r.problems
        .iter()
        .map(|p| p.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A base whose page for `it` has an old hash (so `it` counts as changed),
/// optionally with the page rewritten by `edit`.
fn changed_base(root: &Path, its: &[Item], it: &Item) -> Base {
    let mut b = base_of(root, its);
    let old = Page::parse(&b.pages[&it.path()])
        .unwrap()
        .with_hash("0000000000000000");
    b.pages.insert(it.path(), old);
    b
}

#[test]
fn the_surface_covers_every_kind_with_unique_paths() {
    let all = surface::collect();
    assert!(all.len() > 100);
    for kind in [
        "mcp-tool",
        "plan-op",
        "registry",
        "item-kind",
        "status",
        "cli",
        "config-key",
        "web-screen",
        "mcp-prompt",
        "mcp-resource",
    ] {
        assert!(all.iter().any(|i| i.kind == kind), "no {kind} items");
    }
}

#[test]
fn seed_then_audit_finds_only_stubs_and_orphans_are_caught() {
    let root = scratch("seed");
    let its = items();
    assert_eq!(seed(&root, &its).unwrap().len(), its.len());
    assert!(
        seed(&root, &its).unwrap().is_empty(),
        "seed never overwrites"
    );
    let a = audit(&root, &its);
    assert!(!a.failed());
    assert_eq!(a.todo_total(), its.len());
    std::fs::create_dir_all(root.join("docs/gem/cli")).unwrap();
    std::fs::write(root.join("docs/gem/cli/gone.md"), "x").unwrap();
    assert_eq!(audit(&root, &its).orphans.len(), 1);
    assert!(!audit(&root, &its).markdown().contains("@system\n"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn pr_ignores_old_debt_but_fails_new_things_without_a_written_page() {
    let root = scratch("pr");
    let its = items();
    seed(&root, &its).unwrap();
    let base = base_of(&root, &its);
    let r = check_pr(&root, &its, &base);
    assert!(r.problems.is_empty() && r.touched == 0, "{r:?}");

    // new thing (no page on base), no page
    let mut b2 = base_of(&root, &its);
    b2.pages.remove(&its[0].path());
    std::fs::remove_file(root.join(its[0].path())).unwrap();
    let r = check_pr(&root, &its, &b2);
    assert!(
        r.problems.len() == 1 && texts(&r).contains(&its[0].path()),
        "{r:?}"
    );
    // only a stub
    seed(&root, &its[..1]).unwrap();
    assert!(texts(&check_pr(&root, &its, &b2)).contains("still a stub"));
    // written
    written(&root, &its[0]);
    assert!(check_pr(&root, &its, &b2).problems.is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn every_item_needs_a_present_matching_page_with_the_current_hash() {
    let root = scratch("every");
    let its = items();
    seed(&root, &its).unwrap();
    let base = base_of(&root, &its);
    // delete an untouched thing's page
    let p = root.join(its[3].path());
    let text = std::fs::read_to_string(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("no GEM page"));
    // a page that parses but names another thing
    std::fs::write(&p, text.replace(&format!("id: {}", its[3].id), "id: other")).unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("front matter says"));
    // an unparseable page
    std::fs::write(&p, "not a page").unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("front-matter"));
    // a hand-edited hash on an untouched thing
    std::fs::write(
        &p,
        Page::parse(&text).unwrap().with_hash("2222222222222222"),
    )
    .unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("update the GEM page for"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_changed_thing_needs_new_text_unless_it_says_why_once() {
    let root = scratch("changed");
    let its = items();
    seed(&root, &its).unwrap();
    let it = &its[1];
    written(&root, it);
    let base = changed_base(&root, &its, it);
    // base page is a written page with the same text: text unchanged -> fail
    let mut b = base;
    let t = b.pages[&it.path()].clone();
    b.pages.insert(it.path(), t);
    let r = check_pr(&root, &its, &b);
    assert!(texts(&r).contains("page text did not"), "{r:?}");

    // stamping with a reason records it and `pr` passes, printing it
    let mut base_text = Page::parse(&b.pages[&it.path()]).unwrap();
    base_text.spec_hash = "0000000000000000".into();
    let base_page = base_text.with_hash("0000000000000000");
    assert!(
        stamp(&root, it, Some(&base_page), None)
            .unwrap_err()
            .contains("equals the base")
    );
    assert!(stamp(&root, it, Some(&base_page), Some("  ")).is_err());
    stamp(&root, it, Some(&base_page), Some("a typo fix in code only")).unwrap();
    let r = check_pr(&root, &its, &b);
    assert!(r.problems.is_empty(), "{r:?}");
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("a typo fix in code only"))
    );

    // the same reason already on the base does not excuse a second change
    let mut b2 = b.clone();
    let on_base = std::fs::read_to_string(root.join(it.path()))
        .unwrap()
        .replace(&it.spec_hash(), "0000000000000000");
    b2.pages.insert(it.path(), on_base);
    assert!(texts(&check_pr(&root, &its, &b2)).contains("page text did not"));

    // real text change: passes, and a later stamp drops the reason
    write_text(&root, it, "Written", "Written, and now it says more");
    assert!(check_pr(&root, &its, &b).problems.is_empty());
    stamp(&root, it, Some(&base_page), None).unwrap();
    assert!(
        Page::parse(&std::fs::read_to_string(root.join(it.path())).unwrap())
            .unwrap()
            .text_unchanged
            .is_none()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_changed_thing_with_a_stub_page_fails() {
    let root = scratch("stubchg");
    let its = items();
    seed(&root, &its).unwrap();
    let base = changed_base(&root, &its, &its[1]);
    let r = check_pr(&root, &its, &base);
    assert!(texts(&r).contains("still a stub"), "{r:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_empty_or_unreadable_base_is_an_error_once_gem_is_on_main() {
    let root = scratch("base");
    let its = items();
    seed(&root, &its).unwrap();
    let empty = Base {
        pages: BTreeMap::new(),
        initialized: true,
    };
    assert!(texts(&check_pr(&root, &its, &empty)).contains("reading it failed"));
    let mut bad = base_of(&root, &its);
    bad.pages.insert(its[0].path(), "garbage".into());
    assert!(texts(&check_pr(&root, &its, &bad)).contains("does not parse"));
    // a base page of a thing that no longer exists is compared with nothing
    let mut gone = base_of(&root, &its);
    gone.pages
        .insert("docs/gem/removed-kind/x.md".into(), "garbage".into());
    assert!(check_pr(&root, &its, &gone).problems.is_empty());
    // before GEM is on the base: first run, existence and hashes only
    let r = check_pr(&root, &its, &Base::default());
    assert!(r.problems.is_empty() && r.touched == its.len());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn crlf_pages_parse_like_lf_pages() {
    let root = scratch("crlf");
    let its = items();
    seed(&root, &its).unwrap();
    let p = root.join(its[0].path());
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, t.replace('\n', "\r\n")).unwrap();
    assert!(!audit(&root, &its).failed());
    assert_eq!(
        Page::parse(&t).unwrap(),
        Page::parse(&t.replace('\n', "\r\n")).unwrap()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn stamp_fixes_a_stale_hash_after_an_edit_and_refuses_a_stub() {
    let root = scratch("stamp");
    let its = items();
    seed(&root, &its).unwrap();
    let it = &its[2];
    let p = root.join(it.path());
    let page = Page::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
    std::fs::write(&p, page.with_hash("1111111111111111")).unwrap();
    let a = audit(&root, &its);
    assert!(a.stale.len() == 1 && a.stale[0].text.contains("update the GEM page for"));
    assert!(stamp(&root, it, None, None).unwrap_err().contains("stub"));
    written(&root, it);
    stamp(&root, it, None, None).unwrap();
    assert!(!audit(&root, &its).failed());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn stamp_stale_restamps_one_kind_with_one_reason_and_skips_current_pages() {
    let root = scratch("stampkind");
    let its = items();
    seed(&root, &its).unwrap();
    for it in &its {
        written(&root, it);
        stamp(&root, it, None, None).unwrap();
    }
    let base = base_of(&root, &its);
    let kind = its[0].kind;
    let same_kind: Vec<&Item> = its.iter().filter(|i| i.kind == kind).collect();
    // a spec change on every page of the kind: all hashes go stale
    for it in &same_kind {
        let p = root.join(it.path());
        let page = Page::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        std::fs::write(&p, page.with_hash("1111111111111111")).unwrap();
    }
    let lookup = |rel: &str| base.pages.get(rel).cloned();
    // the text equals the base's, so a reason is required
    assert!(stamp_stale(&root, &its, kind, &lookup, None).is_err());
    let done = stamp_stale(&root, &its, kind, &lookup, Some("additive property")).unwrap();
    assert_eq!(done.len(), same_kind.len());
    assert!(!audit(&root, &its).failed());
    for it in &same_kind {
        let page = Page::parse(&std::fs::read_to_string(root.join(it.path())).unwrap()).unwrap();
        assert_eq!(page.text_unchanged.as_deref(), Some("additive property"));
    }
    // nothing stale left: a second run stamps nothing
    assert!(
        stamp_stale(&root, &its, kind, &lookup, None)
            .unwrap()
            .is_empty()
    );
    assert!(stamp_stale(&root, &its, "no-such-kind", &lookup, None).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

/// The orient prompt and every wake resource (FT-178 follow-up).
fn wake_items() -> Vec<Item> {
    surface::collect()
        .into_iter()
        .filter(|i| i.kind == "mcp-prompt" || i.kind == "mcp-resource")
        .collect()
}

#[test]
fn the_wake_kinds_list_orient_and_the_resources() {
    let its = wake_items();
    let orient = its.iter().find(|i| i.key() == "mcp-prompt/orient").unwrap();
    assert_eq!(orient.path(), "docs/gem/mcp-prompt/orient.md");
    assert!(its.iter().any(|i| i.kind == "mcp-resource"));
}

#[test]
fn a_wake_item_with_no_page_or_a_stale_hash_is_flagged() {
    let root = scratch("wake");
    let its = wake_items();
    seed(&root, &its).unwrap();
    let base = base_of(&root, &its);
    assert!(check_pr(&root, &its, &base).problems.is_empty());
    for it in &its {
        let p = root.join(it.path());
        let text = std::fs::read_to_string(&p).unwrap();
        // a stale hash
        std::fs::write(
            &p,
            Page::parse(&text).unwrap().with_hash("3333333333333333"),
        )
        .unwrap();
        let r = check_pr(&root, &its, &base);
        assert!(
            texts(&r).contains(&format!("update the GEM page for {}", it.key())),
            "{r:?}"
        );
        // a missing page
        std::fs::remove_file(&p).unwrap();
        let r = check_pr(&root, &its, &base);
        assert!(
            texts(&r).contains(&format!("no GEM page. Create {}", it.path())),
            "{r:?}"
        );
        std::fs::write(&p, text).unwrap();
    }
    std::fs::remove_dir_all(&root).unwrap();
}
