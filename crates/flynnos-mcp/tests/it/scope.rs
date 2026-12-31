//! Tests of ledger lane 2A.

use flynnos_mcp::scope::paths_overlap;

#[test]
fn a_dir_entry_covers_what_is_under_it_and_nothing_beside_it() {
    let s = |l: &[&str]| l.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
    let hit = |a: &str, b: &str| !paths_overlap(&s(&[a]), &s(&[b])).is_empty();
    assert!(hit("src/a.rs", "src/a.rs"));
    assert!(hit("src/**", "src/a.rs"));
    assert!(hit("src/deep/a.rs", "src/**"));
    assert!(hit("src/**", "src/deep/**"));
    assert!(!hit("src/**", "src2/a.rs"));
    assert!(!hit("src/a.rs", "src/b.rs"));
}
