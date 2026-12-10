//! `skill-check`: see `lib.rs` and `docs/gem/cli/skill-check.md`.

use skill_check::{USAGE, check_tree};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let mut root = PathBuf::from(".");
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--root" => match it.next() {
                Some(v) => root = PathBuf::from(v),
                None => {
                    eprintln!("skill-check: --root needs a directory\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            s if s.starts_with('-') => {
                eprintln!("skill-check: unknown flag {s}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            s => paths.push(PathBuf::from(s)),
        }
    }
    match check_tree(&root, &paths) {
        Err(e) => {
            eprintln!("skill-check: {e}");
            ExitCode::from(2)
        }
        Ok(r) => {
            for f in &r.findings {
                println!("FAIL {f}");
            }
            println!(
                "skill-check: {} skill folder(s) checked, {} problem(s)",
                r.skills,
                r.findings.len()
            );
            if r.findings.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
    }
}
