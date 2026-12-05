//! `flynnos-junk`: write malformed and adversarial DISC files.
//!
//! ```text
//! flynnos-junk list
//! flynnos-junk ledger KIND|all|any --out DIR [--count N] [--seed S]
//! flynnos-junk store  KIND|all|any --out DIR [--count N] [--seed S]
//! ```
//!
//! `ledger` writes ledger exports (`.disc`, the bytes `disc::decode_all` reads);
//! `store` writes segment files (`.seg`, what `disc-store-file` opens). `KIND`
//! is one name from `list`, `all` (every kind, `--count` files each) or `any`
//! (`--count` files of random kinds). Files are named
//! `<target>-<kind>-<seed>-<n>.<ext>`; the same arguments write the same bytes.
//! Each written path is printed on its own line. Exit 0 on success, 2 on bad
//! usage.

#![forbid(unsafe_code)]

use flynnos_junk::{LEDGER_KINDS, Rng, STORE_KINDS, ledger, store};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage:\n  flynnos-junk list\n  flynnos-junk ledger|store KIND|all|any --out DIR [--count N] [--seed S]";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("flynnos-junk: {msg}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut it = args.into_iter();
    let target = it.next().ok_or(USAGE)?;
    if target == "list" {
        println!("ledger kinds: {}", LEDGER_KINDS.join(" "));
        println!("store kinds: {}", STORE_KINDS.join(" "));
        return Ok(());
    }
    let (kinds, ext): (&[&str], &str) = match target.as_str() {
        "ledger" => (LEDGER_KINDS, "disc"),
        "store" => (STORE_KINDS, "seg"),
        _ => return Err(format!("unknown target {target:?}\n{USAGE}")),
    };
    let kind = it.next().ok_or(USAGE)?;
    let (mut out, mut count, mut seed) = (None, 1usize, 1u64);
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--out" => out = Some(PathBuf::from(value()?)),
            "--count" => count = value()?.parse().map_err(|_| "bad --count")?,
            "--seed" => seed = value()?.parse().map_err(|_| "bad --seed")?,
            _ => return Err(format!("unknown flag {flag:?}\n{USAGE}")),
        }
    }
    let out = out.ok_or("--out DIR is required")?;
    if count == 0 || count > 100_000 {
        return Err("--count must be 1..=100000".into());
    }
    let names: Vec<&str> = match kind.as_str() {
        "all" | "any" => Vec::new(),
        k if kinds.contains(&k) => vec![k],
        k => return Err(format!("unknown kind {k:?} (try `flynnos-junk list`)")),
    };
    fs::create_dir_all(&out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let mut pick = Rng::new(seed ^ 0xA5A5_5A5A);
    let jobs: Vec<(&str, usize)> = match kind.as_str() {
        "all" => kinds
            .iter()
            .flat_map(|k| (0..count).map(move |n| (*k, n)))
            .collect(),
        "any" => (0..count)
            .map(|n| (kinds[pick.below(kinds.len())], n))
            .collect(),
        _ => (0..count).map(|n| (names[0], n)).collect(),
    };
    for (k, n) in jobs {
        let file_seed = seed.wrapping_add(n as u64);
        let mut rng = Rng::new(file_seed);
        let bytes = if target == "ledger" {
            ledger(k, &mut rng)
        } else {
            store(k, &mut rng)
        }
        .ok_or_else(|| format!("kind {k:?} has no generator"))?;
        let path = out.join(format!("{target}-{k}-{file_seed}-{n}.{ext}"));
        fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        println!("{}", path.display());
    }
    Ok(())
}
