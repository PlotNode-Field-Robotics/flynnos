//! `portal-drift`: see `lib.rs` and `docs/gem/cli/portal-drift.md`.

use portal_drift::{USAGE, check_repo, schema, write_schema};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let schema_cmd = args.first().map(String::as_str) == Some("schema");
    if schema_cmd {
        args.remove(0);
    }
    let mut root = PathBuf::from(".");
    let (mut strict, mut write) = (false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => match it.next() {
                Some(v) => root = PathBuf::from(v),
                None => return usage("--root needs a directory"),
            },
            "--strict" if !schema_cmd => strict = true,
            "--write" if schema_cmd => write = true,
            s => return usage(&format!("unknown argument {s}")),
        }
    }
    if schema_cmd {
        if write {
            return match write_schema(&root) {
                Ok(p) => {
                    println!("wrote {}", p.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("portal-drift: {e}");
                    ExitCode::from(2)
                }
            };
        }
        print!("{}", schema::registry_schema_text());
        return ExitCode::SUCCESS;
    }
    let r = check_repo(&root);
    for p in &r.passed {
        println!("ok   {p}");
    }
    for (name, why) in &r.skipped {
        println!("SKIP {name}: {why}");
    }
    for f in &r.failed {
        println!("FAIL {f}");
    }
    if r.ok(strict) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("portal-drift: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}
