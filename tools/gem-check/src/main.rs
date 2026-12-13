//! `gem-check`: see `docs/gem/README.md`.

use gem_check::pages::Tree;
use gem_check::{audit, check_pr, layout, mark_checked, pages, quality, read_base, stamp, surface};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "gem-check <command> [--base REF] [--root DIR]

commands:
  pr                 pull-request check: only things added or changed since --base
                     (default origin/main): page exists, spec_hash current, page
                     text updated, good enough (README), and checked by a second AI.
  audit [--summary FILE]
                     everything: missing, stale and orphan pages and the stub count.
                     Writes the Markdown report to FILE too. Exits 1 on any finding.
  list               every registered thing, its page path, and the page it is a
                     section of
  rules [START]      what today's rules say about every page, old ones too, or
                     about the keys that start with START
  outline KEY        print what to fill in for a new page or section. Nothing is
                     written: an unfinished page never goes into the repo
  review FILE        for an AI that did not write the page: how to judge it, what
                     the code says, and the page
  --checked FILE --by NAME
                     that AI found the page right: record it in the page. Any later
                     change to the text needs a new check
  --stamp KEY        after editing the page for KEY (`kind/id`, or a unique id),
                     rewrite its spec_hash and the line the code fills in. Refuses a stub and text equal to --base's;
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

/// The thing called `key` (`kind/id`, or an id only one thing has).
fn find(items: &[surface::Item], key: &str) -> Result<surface::Item, String> {
    let hits: Vec<_> = items
        .iter()
        .cloned()
        .chain(layout::hosts())
        .filter(|i| i.key() == *key || i.id == *key)
        .collect();
    match hits.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "no registered thing {key}; `gem-check list` shows them"
        )),
        many => {
            let keys: Vec<_> = many.iter().map(|i| i.key()).collect();
            Err(format!("{key} is ambiguous: {}", keys.join(", ")))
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
                r.touched, r.checked
            );
            for n in &r.notes {
                println!("  NOTE {n}");
            }
            for p in &r.problems {
                println!("  FAIL {}: {}", p.key, p.text);
            }
            Ok(if r.problems.is_empty() {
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
                match layout::home(it) {
                    None => println!("{}\t{}", it.key(), it.path()),
                    Some((k, id)) => println!("{}\t{}\tsection of {k}/{id}", it.key(), it.path()),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "rules" => {
            let start = args.get(1).filter(|a| !a.starts_with("--"));
            let v = gem_check::rules(&root, &items, start.map_or("", String::as_str));
            for p in &v {
                println!("{}: {}", p.key, p.text);
            }
            Ok(if v.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        "outline" => {
            let key = args.get(1).ok_or("outline needs KEY")?;
            print!("{}", pages::outline(&find(&items, key)?));
            Ok(ExitCode::SUCCESS)
        }
        "review" => {
            let file = args.get(1).ok_or("review needs FILE")?;
            let tree = Tree::read(&root);
            let text = tree
                .files
                .get(file)
                .ok_or_else(|| format!("no page {file}"))?;
            print!("{}", quality::packet(file, text, &tree, &items));
            Ok(ExitCode::SUCCESS)
        }
        "--checked" => {
            let file = args.get(1).ok_or("--checked needs FILE")?;
            let who = opt(args, "--by").ok_or("--checked needs --by NAME")?;
            mark_checked(&root, file, &who)?;
            println!("{file}: checked by {who}");
            Ok(ExitCode::SUCCESS)
        }
        "--stamp" => {
            let key = args.get(1).ok_or("--stamp needs KEY")?;
            let it = &find(&items, key)?;
            let old = Tree::new(&read_base(&root, &base)?.pages);
            let rel = stamp(
                &root,
                it,
                old.page(it),
                opt(args, "--text-unchanged").as_deref(),
            )?;
            println!("stamped {rel}");
            Ok(ExitCode::SUCCESS)
        }
        "--stamp-kind" => {
            let kind = args.get(1).ok_or("--stamp-kind needs KIND")?;
            let reason = opt(args, "--text-unchanged");
            let old = read_base(&root, &base)?;
            let done = gem_check::stamp_stale(&root, &items, kind, &old, reason.as_deref())?;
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
