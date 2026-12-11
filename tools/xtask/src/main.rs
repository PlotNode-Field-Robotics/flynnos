//! `cargo xtask gem-combine [--check]`: the combined GEM pages for people
//! (`docs/gem/screens`), see `gem_check::combine`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("gem-combine") => {
            let root = repo_root();
            let actions = gem_check::surface::ui_actions();
            if std::env::args().nth(2).as_deref() == Some("--check") {
                match gem_check::combine::check(&root, &actions) {
                    Ok(bad) if bad.is_empty() => {
                        println!("gem-combine: the combined pages are current");
                        ExitCode::SUCCESS
                    }
                    Ok(bad) => {
                        for b in bad {
                            eprintln!("gem-combine: {b}");
                        }
                        eprintln!("run `cargo xtask gem-combine` and commit the result");
                        ExitCode::FAILURE
                    }
                    Err(e) => {
                        eprintln!("gem-combine: {e}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                match gem_check::combine::write(&root, &actions) {
                    Ok(n) => {
                        println!("gem-combine: wrote {n} combined pages to docs/gem/screens");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("gem-combine: {e}");
                        ExitCode::FAILURE
                    }
                }
            }
        }
        _ => {
            eprintln!("usage: cargo xtask gem-combine [--check]");
            ExitCode::from(2)
        }
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
