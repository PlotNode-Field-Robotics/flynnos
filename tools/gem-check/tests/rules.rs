//! The check's rules, on scratch trees (the base is passed in, no git).

use gem_check::pages::{Page, TODO_MARK};
use gem_check::surface::Item;
use gem_check::{
    Base, Report, audit, check_pr, mark_checked, quality, stamp, stamp_stale, surface,
};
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

fn page_of(it: &Item, summary: &str, body: &str) -> String {
    format!(
        "---\nid: {}\nkind: {}\nsummary: {summary}\nspec_hash: {}\n---\n{body}",
        it.id,
        it.kind,
        it.spec_hash()
    )
}

/// An unfinished page, as they were written before today's rules.
fn stub(it: &Item) -> String {
    page_of(
        it,
        &it.summary,
        &format!("\n# {}\n\n{TODO_MARK}: a line.\n", it.id),
    )
}

/// A stub for every thing without a page.
fn seed(root: &Path, its: &[Item]) {
    for it in its {
        let p = root.join(it.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        if !p.exists() {
            std::fs::write(p, stub(it)).unwrap();
        }
    }
}

/// The outline of `it` with every open spot filled in.
fn filled(it: &Item) -> String {
    let name = surface::slug(&it.id);
    let mut s = quality::outline(it)
        .replace(
            "TODO: write: what it is or does, in one or two plain sentences.",
            "Zebras read this offline, and after a restart.\n\nChanges: nothing, it only looks",
        )
        .replace(
            "TODO: write: links, like [task](../item-kind/task.md)",
            &format!("[this](../{}/{name}.md)", it.kind),
        );
    while let Some(i) = s.find("TODO: write: an example with ") {
        s.replace_range(i..i + "TODO: write: an example with ".len(), "");
    }
    s.replace(TODO_MARK, "Some words")
}

/// The same as a page of its own.
fn good(it: &Item) -> String {
    let body: String = filled(it)
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("<!-- gem:"))
        .collect();
    page_of(it, "Something zebras look at", &body)
}

fn check(root: &Path, rel: &str) {
    mark_checked(root, rel, "a tester").unwrap();
}

/// Gives `it` a good page that a second reader has checked.
fn written(root: &Path, it: &Item) {
    std::fs::write(root.join(it.path()), good(it)).unwrap();
    check(root, &it.path());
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
    seed(&root, &its);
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
    seed(&root, &its);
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
    seed(&root, &its[..1]);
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
    seed(&root, &its);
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
    seed(&root, &its);
    let it = &its[1];
    written(&root, it);
    let base = changed_base(&root, &its, it);
    // base page is a written page with the same text: text unchanged -> fail
    let mut b = base;
    let t = b.pages[&it.path()].clone();
    b.pages.insert(it.path(), t);
    let r = check_pr(&root, &its, &b);
    assert!(texts(&r).contains("page text did not"), "{r:?}");

    // stamping with a reason records it and `pr` passes, printing it, once
    // the second reader agrees
    let mut base_text = Page::parse(&b.pages[&it.path()]).unwrap();
    base_text.spec_hash = "0000000000000000".into();
    assert!(
        stamp(&root, it, Some(&base_text), None)
            .unwrap_err()
            .contains("equals the base")
    );
    assert!(stamp(&root, it, Some(&base_text), Some("  ")).is_err());
    stamp(&root, it, Some(&base_text), Some("a typo fix in code only")).unwrap();
    assert!(texts(&check_pr(&root, &its, &b)).contains("no second AI has checked"));
    check(&root, &it.path());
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
    edit(
        &root.join(it.path()),
        "Zebras read",
        "Lions and zebras read",
    );
    check(&root, &it.path());
    assert!(check_pr(&root, &its, &b).problems.is_empty());
    stamp(&root, it, Some(&base_text), None).unwrap();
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
    seed(&root, &its);
    let base = changed_base(&root, &its, &its[1]);
    let r = check_pr(&root, &its, &base);
    assert!(texts(&r).contains("still a stub"), "{r:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_empty_or_unreadable_base_is_an_error_once_gem_is_on_main() {
    let root = scratch("base");
    let its = items();
    seed(&root, &its);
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
    seed(&root, &its);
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
    seed(&root, &its);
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
    seed(&root, &its);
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
    // the text equals the base's, so a reason is required
    assert!(stamp_stale(&root, &its, kind, &base, None).is_err());
    let done = stamp_stale(&root, &its, kind, &base, Some("additive property")).unwrap();
    assert_eq!(done.len(), same_kind.len());
    assert!(!audit(&root, &its).failed());
    for it in &same_kind {
        let page = Page::parse(&std::fs::read_to_string(root.join(it.path())).unwrap()).unwrap();
        assert_eq!(page.text_unchanged.as_deref(), Some("additive property"));
    }
    // nothing stale left: a second run stamps nothing
    assert!(
        stamp_stale(&root, &its, kind, &base, None)
            .unwrap()
            .is_empty()
    );
    assert!(stamp_stale(&root, &its, "no-such-kind", &base, None).is_err());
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
    seed(&root, &its);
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

const BUG: &str = "docs/gem/item-kind/bug.md";

/// `bug` and its statuses, written as one page with sections. Returns the
/// root, the items, and the page's path.
fn bug_page(tag: &str) -> (PathBuf, Vec<Item>, PathBuf) {
    use flynnos_gem_pages::section::marker;
    let root = scratch(tag);
    let its: Vec<Item> = surface::collect()
        .into_iter()
        .filter(|i| i.key() == "item-kind/bug" || i.id.starts_with("bug."))
        .collect();
    let bug = its.iter().find(|i| i.id == "bug").unwrap();
    let mut text = good(bug) + "\n## Statuses\n\n";
    for s in its.iter().filter(|i| i.kind == "status") {
        text += &format!(
            "### {}\n{}\n\nWritten.\n\n",
            s.id,
            marker(s.kind, &s.id, &s.spec_hash(), None)
        );
    }
    let p = root.join(bug.path());
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
    check(&root, BUG);
    (root, its, p)
}

fn edit(p: &Path, from: &str, to: &str) {
    let t = std::fs::read_to_string(p).unwrap();
    assert!(t.contains(from), "{from}");
    std::fs::write(p, t.replacen(from, to, 1)).unwrap();
}

/// The base with the old layout: a stub page per thing.
fn old_layout(tag: &str, its: &[Item]) -> Base {
    let old = scratch(tag);
    seed(&old, its);
    let b = base_of(&old, its);
    std::fs::remove_dir_all(&old).unwrap();
    b
}

#[test]
fn sections_answer_for_their_things_and_moving_them_in_passes() {
    let (root, its, _) = bug_page("sec");
    assert!(its.len() > 5);
    let a = audit(&root, &its);
    assert!(!a.failed() && a.todo_total() == 0, "{}", a.markdown());
    let r = check_pr(&root, &its, &old_layout("secold", &its));
    assert!(r.problems.is_empty(), "{r:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_blank_status_cannot_move_into_a_page() {
    let (root, its, p) = bug_page("secstub");
    edit(&p, "Written.", "TODO: write this");
    let r = check_pr(&root, &its, &old_layout("secstubold", &its));
    assert!(texts(&r).contains("still a stub"));
    let a = audit(&root, &its);
    assert_eq!(a.todo.get("status"), Some(&1));
    assert_eq!(a.todo.get("item-kind"), None, "the page itself is written");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_section_with_only_a_heading_fails() {
    let (root, its, p) = bug_page("secblank");
    edit(&p, "Written.", "");
    check(&root, BUG);
    let r = check_pr(&root, &its, &old_layout("secblankold", &its));
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert!(texts(&r).contains("nothing under it"));
    assert!(audit(&root, &its).failed());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_stale_section_fails_until_it_is_rewritten_and_stamped() {
    let (root, its, p) = bug_page("secstale");
    let it = its.iter().find(|i| i.id == "bug.fixing").unwrap();
    let hash = it.spec_hash();
    edit(&p, &hash, "0000000000000000");
    let old = std::fs::read_to_string(&p).unwrap();
    let base = Base {
        pages: [("docs/gem/item-kind/bug.md".to_string(), old)].into(),
        initialized: true,
    };
    let t = texts(&check_pr(&root, &its, &base));
    assert!(
        t.contains("update the GEM page for status/bug.fixing"),
        "{t}"
    );
    // only a new hash is not an update
    edit(&p, "0000000000000000", &hash);
    let t = texts(&check_pr(&root, &its, &base));
    assert!(t.contains("page text did not"), "{t}");
    let tree = gem_check::pages::Tree::new(&base.pages);
    assert!(stamp(&root, it, tree.page(it), None).is_err());
    // a reason, once
    stamp(&root, it, tree.page(it), Some("same meaning")).unwrap();
    check(&root, BUG);
    let r = check_pr(&root, &its, &base);
    assert!(r.problems.is_empty() && r.notes.len() == 1, "{r:?}");
    // or new text; the other sections and the page are left alone
    let before = std::fs::read_to_string(&p).unwrap();
    edit(&p, "### bug.fixing", "### bug.fixing now");
    stamp(&root, it, tree.page(it), None).unwrap();
    check(&root, BUG);
    let after = std::fs::read_to_string(&p).unwrap();
    assert!(check_pr(&root, &its, &base).problems.is_empty());
    assert_eq!(before.lines().count(), after.lines().count());
    assert!(!after.contains("same meaning"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_section_in_the_wrong_place_missing_twice_or_unknown_fails() {
    let (root, its, p) = bug_page("secwrong");
    let good = std::fs::read_to_string(&p).unwrap();
    let base = Base {
        pages: [("docs/gem/item-kind/bug.md".to_string(), good.clone())].into(),
        initialized: true,
    };
    let check = || texts(&check_pr(&root, &its, &base));
    assert_eq!(check(), "");
    // unknown, and the real one is then missing
    edit(&p, "status/bug.new |", "status/bug.nwe |");
    let t = check();
    assert!(t.contains("about nothing registered"), "{t}");
    assert!(
        t.contains("no GEM section. Add one to docs/gem/item-kind/bug.md"),
        "{t}"
    );
    std::fs::write(&p, &good).unwrap();
    // twice
    std::fs::create_dir_all(root.join("docs/gem/status")).unwrap();
    let own = its.iter().find(|i| i.id == "bug.new").unwrap();
    std::fs::write(root.join(own.path()), stub(own)).unwrap();
    assert!(check().contains("written twice"));
    std::fs::remove_file(root.join(own.path())).unwrap();
    // a marker nobody can read
    edit(&p, "status/bug.new |", "bug.new |");
    assert!(check().contains("cannot read the marker"));
    std::fs::write(&p, &good).unwrap();
    // in another page
    let cut = good.find("### bug.new").unwrap();
    let end = good[cut + 1..].find("\n### ").map(|i| cut + 2 + i).unwrap();
    std::fs::write(&p, format!("{}{}", &good[..cut], &good[end..])).unwrap();
    let task = surface::collect()
        .into_iter()
        .find(|i| i.key() == "item-kind/task")
        .unwrap();
    std::fs::write(
        root.join(task.path()),
        format!(
            "---\nid: task\nkind: item-kind\nsummary: s\nspec_hash: {}\n---\n\nText.\n\n{}",
            task.spec_hash(),
            &good[cut..end]
        ),
    )
    .unwrap();
    assert!(
        check().contains("is a section of docs/gem/item-kind/bug.md, not of"),
        "{}",
        check()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_thing_with_its_own_page_cannot_hide_as_a_section() {
    let (root, mut its, p) = bug_page("sechide");
    let home = surface::collect()
        .into_iter()
        .find(|i| i.key() == "web-screen/home")
        .unwrap();
    let mark = flynnos_gem_pages::section::marker("web-screen", "home", &home.spec_hash(), None);
    let t = std::fs::read_to_string(&p).unwrap();
    std::fs::write(&p, format!("{t}## home\n{mark}\n\nText.\n")).unwrap();
    its.push(home);
    let a = audit(&root, &its);
    assert!(
        a.stale
            .iter()
            .any(|x| x.text.contains("needs a page of its own")),
        "{}",
        a.markdown()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_page_that_only_holds_sections_is_checked_once_it_exists() {
    let root = scratch("host");
    let its = items();
    seed(&root, &its);
    let base = base_of(&root, &its);
    let host = gem_check::layout::hosts().remove(0);
    let p = root.join(host.path());
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, stub(&host)).unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("still a stub"));
    written(&root, &host);
    let r = check_pr(&root, &its, &base);
    assert!(r.problems.is_empty(), "{r:?}");
    assert!(audit(&root, &its).orphans.is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

/// Every kind of thing: the outline as printed fails, and filled in it passes.
#[test]
fn an_outline_fails_as_it_is_and_passes_when_filled_in() {
    let all = surface::collect();
    let hosts = gem_check::layout::hosts();
    let names = quality::Names::new(&all);
    for it in all.iter().chain(&hosts) {
        let section = gem_check::layout::home(it).is_some();
        for (body, bad) in [(quality::outline(it), true), (filled(it), false)] {
            let (file, text) = if section {
                let host = "---\nid: x\nkind: x\nsummary: x\nspec_hash: x\n---\n# x\n\nText.\n\n";
                ("docs/gem/x/x.md".to_string(), format!("{host}{body}"))
            } else {
                (it.path(), page_of(it, "Something zebras look at", &body))
            };
            let tree = gem_check::pages::Tree::new(
                &[(file, text.clone())]
                    .into_iter()
                    .collect::<BTreeMap<_, _>>(),
            );
            let found = &tree.found[&it.path()];
            let page = found.page.as_ref().unwrap();
            let v = quality::problems(it, found, page, &text, &names);
            assert_eq!(!v.is_empty(), bad, "{}: {v:?}\n{text}", it.key());
            if !bad {
                // putting the line in and taking it out gives the same text back
                let bare = quality::without_fact(&page.body);
                let again = quality::with_fact(&bare, it);
                assert_eq!(quality::without_fact(&again), bare, "{}", it.key());
                // a second stamp changes nothing
                assert_eq!(quality::with_fact(&page.body, it), page.body);
            }
        }
    }
}

/// One good page, changed in one way each time, and what the check says.
#[test]
fn each_lazy_habit_is_named() {
    let all = surface::collect();
    let root = scratch("lazy");
    let of = |key: &str| all.iter().find(|i| i.key() == key).unwrap();
    for (key, from, to, want) in [
        (
            "plan-op/close",
            "## When it fails",
            "## Other",
            "`## When it fails` is missing",
        ),
        (
            "plan-op/close",
            "Something zebras look at",
            "The plan op close",
            "the summary",
        ),
        (
            "plan-op/close",
            "Zebras read this offline, and after a restart.",
            "This is the close op.",
            "only repeats the name",
        ),
        (
            "plan-op/close",
            "```\nclose\n```",
            "```\nopen\n```",
            "no example uses `close`",
        ),
        (
            "plan-op/close",
            "```\nclose\n```",
            "```\n{\"op\":\"close\"}\n{\"op\":\"shut\"}\n```",
            "no change called `shut`",
        ),
        (
            "plan-op/close",
            "```\nclose\n```",
            "```\n{\"op\":\"create\",\"kind\":\"bugg\"}\nclose\n```",
            "no kind of record called `bugg`",
        ),
        (
            "plan-op/close",
            "[this](../plan-op/close.md)",
            "nothing",
            "needs a link",
        ),
        (
            "plan-op/close",
            "(../plan-op/close.md)",
            "(../plan-op/shut.md)",
            "leads nowhere",
        ),
        (
            "plan-op/close",
            "Zebras",
            "Coming soon. Zebras",
            "is not help",
        ),
        (
            "plan-op/close",
            "```\nclose\n```",
            "```\nflynnosd grants frob close\n```",
            "is not a command",
        ),
        (
            "plan-op/close",
            "```\nclose\n```",
            "```\nflynnosd grants --frob close\n```",
            "has no option `--frob`",
        ),
        (
            "mcp-tool/find",
            "Writes: nothing, it only reads",
            "Writes: yes",
            "is missing or old",
        ),
        (
            "mcp-tool/find",
            "- `queries`",
            "- `things`",
            "`queries` is not explained",
        ),
        ("web-screen/home", "offline", "away", "offline"),
    ] {
        let it = of(key);
        let p = root.join(it.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, good(it)).unwrap();
        assert!(
            gem_check::rules(&root, &all, key)
                .iter()
                .all(|x| x.key != key),
            "{key}"
        );
        edit(&p, from, to);
        let v = gem_check::rules(&root, &all, key);
        let t: Vec<&str> = v.iter().map(|x| x.text.as_str()).collect();
        assert!(t.join("\n").contains(want), "{want}: {t:?}");
        std::fs::remove_file(&p).unwrap();
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_setting_that_does_not_exist_and_a_copied_page_are_caught() {
    let all = surface::collect();
    let names = quality::Names::new(&all);
    let toml = |t: &str| names.unreal("settings", "flynnosd.log", &format!("```\n{t}\n```\n"));
    assert!(toml("[log]\nlevel = \"info\"").is_empty());
    assert!(toml("[log]\nlevell = \"info\"")[0].contains("no setting `flynnosd.log.levell`"));

    let root = scratch("copy");
    let its: Vec<Item> = all
        .into_iter()
        .filter(|i| i.kind == "plan-op")
        .take(2)
        .collect();
    let long = "Zebras walk to the river at dawn, drink for a while, look around for lions, and then \
        go back up the hill where the grass is long and nobody bothers them until the evening comes. ";
    for it in &its {
        let p = root.join(it.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, good(it).replace("Zebras", &format!("{long}Zebras"))).unwrap();
    }
    let v = gem_check::rules(&root, &its, &its[0].key());
    assert!(
        v.iter().any(|p| p.text.contains("nearly the same")),
        "{v:?}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_edit_needs_a_new_check_and_blanks_never_grow() {
    let root = scratch("second");
    let its = items();
    for it in &its {
        std::fs::create_dir_all(root.join(it.path()).parent().unwrap()).unwrap();
        written(&root, it);
    }
    let base = base_of(&root, &its);
    assert!(check_pr(&root, &its, &base).problems.is_empty());
    let p = root.join(its[0].path());
    // the thing did not change, its text did
    edit(&p, "Zebras", "Lions");
    let t = texts(&check_pr(&root, &its, &base));
    assert!(t.contains("no second AI has checked"), "{t}");
    check(&root, &its[0].path());
    assert!(check_pr(&root, &its, &base).problems.is_empty());
    assert!(mark_checked(&root, &its[0].path(), " ").is_err());
    // a good page turned back into a stub
    std::fs::write(&p, stub(&its[0])).unwrap();
    let t = texts(&check_pr(&root, &its, &base));
    assert!(
        t.contains("may only go down") && t.contains("still a stub"),
        "{t}"
    );
    assert!(mark_checked(&root, &its[0].path(), "x").is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

/// The line the code fills in: put in by the stamp, kept true by the check,
/// and never counted as new text.
#[test]
fn the_stamp_brings_the_codes_own_line_up_to_date() {
    let root = scratch("fact");
    let its = items();
    seed(&root, &its);
    let it = &its[0];
    let fact = quality::fact(it).unwrap();
    written(&root, it);
    let p = root.join(it.path());
    edit(&p, &fact, "Use: `something old`");
    let old = Page::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
    assert!(stamp(&root, it, Some(&old), None).is_err(), "no new text");
    stamp(&root, it, None, None).unwrap();
    let t = std::fs::read_to_string(&p).unwrap();
    assert!(t.contains(&fact) && !t.contains("something old"), "{t}");
    std::fs::remove_dir_all(&root).unwrap();
}

/// "No text change needed" also works for a page from before today's rules,
/// once the second reader agrees.
#[test]
fn an_older_page_may_stay_as_it_is_with_a_reason() {
    let root = scratch("older");
    let its = items();
    seed(&root, &its);
    let it = &its[0];
    let p = root.join(it.path());
    edit(&p, TODO_MARK, "An old thin text");
    let base = changed_base(&root, &its, it);
    let old = Page::parse(&base.pages[&it.path()]).unwrap();
    stamp(&root, it, Some(&old), Some("a new option")).unwrap();
    assert!(texts(&check_pr(&root, &its, &base)).contains("no second AI"));
    check(&root, &it.path());
    let r = check_pr(&root, &its, &base);
    assert!(r.problems.is_empty() && r.notes.len() == 1, "{r:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn names_in_a_text_are_read_the_way_people_write_them() {
    let all = surface::collect();
    let names = quality::Names::new(&all);
    let bad = |t: &str| names.unreal("plan-op", "close", t).join("; ");
    for fine in [
        "[site](https://example.com/a.md) and [t](../item-kind/task.md \"Task\") and [p](../item-kind/task.md#fields)",
        "```\nflynnosd --help\nflynnosd --version\n```",
        "Not a command: `flynnosd` alone, `flynnosd.toml`, 100 % caf\u{e9}",
    ] {
        assert_eq!(bad(fine), "", "{fine}");
    }
    assert!(bad("```\nflynnosd grants \\\n  --frob\n```").contains("--frob"));
    assert!(bad("[x](task.md)").contains("../folder/name.md"));
}
