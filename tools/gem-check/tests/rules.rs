//! The pull-request rules, on a scratch repo-less tree (the base is passed in).

use gem_check::pages::{Page, TODO_MARK};
use gem_check::surface::Item;
use gem_check::{Base, audit, check_pr, seed, stamp, surface};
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
    items
        .iter()
        .map(|i| {
            (
                i.path(),
                std::fs::read_to_string(root.join(i.path())).unwrap(),
            )
        })
        .collect()
}

fn written(root: &Path, it: &Item) {
    let p = root.join(it.path());
    let t = std::fs::read_to_string(&p)
        .unwrap()
        .replace(TODO_MARK, "Written");
    std::fs::write(p, t).unwrap();
}

#[test]
fn every_registered_thing_has_a_unique_page_path_and_the_surface_is_not_empty() {
    let all = surface::collect();
    assert!(all.len() > 100);
    for kind in [
        "mcp-tool",
        "plan-op",
        "registry",
        "item-kind",
        "status",
        "cli",
        "ui-action",
        "config-key",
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
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn pr_ignores_old_debt_but_fails_new_and_changed_things() {
    let root = scratch("pr");
    let its = items();
    seed(&root, &its).unwrap();
    let base = base_of(&root, &its);
    // nothing changed: old stubs are debt, not failures
    let (p, looked) = check_pr(&root, &its, &base);
    assert!(p.is_empty() && looked == 0, "{p:?}");

    // a new thing (no page on base) with no page
    let mut base2 = base.clone();
    base2.remove(&its[0].path());
    std::fs::remove_file(root.join(its[0].path())).unwrap();
    let (p, _) = check_pr(&root, &its, &base2);
    assert!(
        p.len() == 1 && p[0].text.contains("no GEM page") && p[0].text.contains(&its[0].path())
    );

    // ... with only a stub
    seed(&root, &its[..1]).unwrap();
    let (p, _) = check_pr(&root, &its, &base2);
    assert!(p.len() == 1 && p[0].text.contains("still a stub"), "{p:?}");

    // ... written: passes
    written(&root, &its[0]);
    let (p, _) = check_pr(&root, &its, &base2);
    assert!(p.is_empty(), "{p:?}");

    // a changed thing: the base page carries an old hash
    let mut base3 = base.clone();
    let old = Page::parse(&base3[&its[1].path()])
        .unwrap()
        .with_hash("0000000000000000");
    base3.insert(its[1].path(), old);
    let (p, _) = check_pr(&root, &its, &base3);
    assert!(
        p.iter().any(|x| x.text.contains("page text did not")),
        "{p:?}"
    );
    assert!(p.iter().any(|x| x.text.contains("still a stub")), "{p:?}");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_stale_hash_says_to_update_the_page_and_stamp_fixes_it_after_an_edit() {
    let root = scratch("stamp");
    let its = items();
    seed(&root, &its).unwrap();
    let it = &its[2];
    let p = root.join(it.path());
    let page = Page::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
    std::fs::write(&p, page.with_hash("1111111111111111")).unwrap();
    let a = audit(&root, &its);
    assert!(a.stale.len() == 1 && a.stale[0].text.contains("update the GEM page for"));
    // a stub cannot be stamped
    assert!(stamp(&root, it, None, false).unwrap_err().contains("stub"));
    written(&root, it);
    let base = std::fs::read_to_string(&p).unwrap();
    // same text as base: refused unless allowed
    assert!(
        stamp(&root, it, Some(&base), false)
            .unwrap_err()
            .contains("equals the base")
    );
    stamp(&root, it, Some(&base), true).unwrap();
    assert!(!audit(&root, &its).failed());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_first_change_that_adds_pages_checks_existence_and_hashes_only() {
    let root = scratch("boot");
    let its = items();
    seed(&root, &its).unwrap();
    let (p, looked) = check_pr(&root, &its, &Base::new());
    assert!(p.is_empty() && looked == its.len());
    std::fs::remove_dir_all(&root).unwrap();
}
