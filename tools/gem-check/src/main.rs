//! `gem-check`: see `docs/gem/README.md`.

use gem_check::{DIR, audit, base_page, check_pr, read_base, seed, stamp, surface};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "gem-check <command> [--base REF] [--root DIR]

commands:
  pr                 pull-request check: only things added or changed since --base
                     (default origin/main): page exists, spec_hash current, page
                     text updated, no stub left. Fails with what to create or update.
  audit [--summary FILE]
                     everything: missing, stale and orphan pages and the stub count.
                     Writes the Markdown report to FILE too. Exits 1 on any finding.
  list               every registered thing and its page path
  seed               write a stub page for every thing that has none
  --stamp KEY        after editing the page for KEY (`kind/id`, or a unique id),
                     rewrite its spec_hash. Refuses a stub and text equal to --base's;
                     [--text-unchanged \"reason\"] records a one-time exception in the
                     page (`pr` prints it for the reviewer).
  --stamp-kind KIND  the same for every stale page of one kind (e.g. `mcp-tool`), for
                     a spec change that touches them all; takes --text-unchanged too.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("gem-check: {e}");
            ExitCode::from(2)
        }
    }
}

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn run(args: &[String]) -> Result<ExitCode, String> {
    let root = PathBuf::from(opt(args, "--root").unwrap_or_else(|| ".".into()));
    let base = opt(args, "--base").unwrap_or_else(|| "origin/main".into());
    let items = surface::collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    match cmd {
        "pr" => {
            let b = read_base(&root, &base)?;
            let r = check_pr(&root, &items, &b);
            let mode = if b.initialized {
                ""
            } else {
                " (GEM not on base yet: existence and hashes only)"
            };
            println!(
                "gem-check pr: {} of {} things added or changed since {base}{mode}",
                r.touched,
                items.len()
            );
            for n in &r.notes {
                println!("  NOTE {n}");
            }
            for p in &r.problems {
                println!("  FAIL {}: {}", p.key, p.text);
            }
            // the combined pages must match the template (F-042)
            let mut stale = false;
            match gem_check::combine::check(&root, &surface::ui_actions()) {
                Ok(bad) => {
                    for b in &bad {
                        println!(
                            "  FAIL combined page {b}. Run `cargo xtask gem-combine` and commit the result"
                        );
                    }
                    stale = !bad.is_empty();
                }
                Err(e) if r.problems.is_empty() => {
                    println!("  FAIL combined pages: {e}");
                    stale = true;
                }
                Err(_) => {} // the page problems above say it already
            }
            Ok(if r.problems.is_empty() && !stale {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        "audit" => {
            let a = audit(&root, &items);
            let md = a.markdown();
            print!("{md}");
            if let Some(f) = opt(args, "--summary") {
                std::fs::write(&f, &md).map_err(|e| format!("{f}: {e}"))?;
            }
            Ok(if a.failed() {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            })
        }
        "list" => {
            for it in &items {
                println!("{}\t{}", it.key(), it.path());
            }
            Ok(ExitCode::SUCCESS)
        }
        "seed" => {
            let w = seed(&root, &items).map_err(|e| e.to_string())?;
            println!("wrote {} stub pages under {DIR}", w.len());
            Ok(ExitCode::SUCCESS)
        }
        "--stamp" => {
            let key = args.get(1).ok_or("--stamp needs KEY")?;
            let hits: Vec<_> = items
                .iter()
                .filter(|i| i.key() == *key || i.id == *key)
                .collect();
            let it = match hits.as_slice() {
                [one] => *one,
                [] => {
                    return Err(format!(
                        "no registered thing {key}; `gem-check list` shows them"
                    ));
                }
                many => {
                    let keys: Vec<_> = many.iter().map(|i| i.key()).collect();
                    return Err(format!("{key} is ambiguous: {}", keys.join(", ")));
                }
            };
            let basepage = base_page(&root, &base, &it.path());
            let rel = stamp(
                &root,
                it,
                basepage.as_deref(),
                opt(args, "--text-unchanged").as_deref(),
            )?;
            println!("stamped {rel}");
            Ok(ExitCode::SUCCESS)
        }
        "--stamp-kind" => {
            let kind = args.get(1).ok_or("--stamp-kind needs KIND")?;
            let reason = opt(args, "--text-unchanged");
            let lookup = |rel: &str| base_page(&root, &base, rel);
            let done = gem_check::stamp_stale(&root, &items, kind, &lookup, reason.as_deref())?;
            for rel in &done {
                println!("stamped {rel}");
            }
            println!("stamped {} stale {kind} pages", done.len());
            Ok(ExitCode::SUCCESS)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(ExitCode::from(2))
        }
    }
}
