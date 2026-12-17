//! The drift checks over this repository itself. `cargo test --workspace`
//! runs this in the existing `test` job of `ci`, so the checks gate every pull
//! request without a workflow of their own.

use portal_drift::check_repo;
use std::path::Path;

fn root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

#[test]
fn the_repo_has_no_portal_drift() {
    let r = check_repo(root());
    assert!(
        r.failed.is_empty(),
        "portal drift:\n{}\n(run `cargo run -p portal-drift` to see every check)",
        r.failed.join("\n")
    );
}

#[test]
fn the_checks_that_must_run_did_run() {
    // A renamed or deleted input must fail loudly, not turn a check into a
    // silent pass; only the renderer and override checks may be skipped, and
    // only while the renderer manifest does not exist.
    let r = check_repo(root());
    for must in [
        "registry data matches its schema",
        "committed schema is current",
        "views name real columns",
        "web page and daemon draw the same layouts",
        "web page shows every column",
        "design tokens are defined",
    ] {
        assert!(
            r.passed.iter().any(|p| p == must),
            "{must} did not pass: {r:?}"
        );
    }
    for (name, _) in &r.skipped {
        assert!(
            [
                "every field type has cell, display and editor",
                "every override is registered",
                "theme blocks define the same tokens"
            ]
            .contains(&name.as_str()),
            "unexpected skip: {name}"
        );
    }
}
