//! `privacy-scan`: look for the owner's private data in a repository.
//!
//! ```text
//! privacy-scan [--repo DIR] [--records FILE]... [--report FILE] [--status FILE] [--places FILE]
//! ```
//!
//! The hashes come from the environment variable `PRIVACY_HASHES` (a secret in
//! the workflow). Matches are reported as places, never as text:
//!
//! * `--repo DIR` (default `.`): every ref's commit messages, every file name
//!   and every file version in history;
//! * `--records FILE`: GitHub text as `label NUL text NUL` pairs (the workflow
//!   writes pull requests, issues and comments this way);
//! * `--report FILE`: the places, as markdown;
//! * `--places FILE`: the number of places (0 when clean or skipped);
//! * `--status FILE`: one word, `skipped` (no secret), `found`, `partial` (no
//!   match, but some files were not read) or `clean`.
//!
//! When files were skipped (binary or too large) their counts are printed on
//! stderr, whether or not anything matched.
//!
//! Exit 0 whenever the scan ran, matches or not: this never blocks anything,
//! the workflow reads the status. Exit 0 with a notice when the secret is not
//! set. Exit 2 on bad usage or a scan that could not run.

#![forbid(unsafe_code)]

use privacy_hash::Blob;
use privacy_hash::repo::{Scan, report, scan_records, scan_repo};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

const ENV: &str = "PRIVACY_HASHES";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("::error::privacy-scan: {msg}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut repo = PathBuf::from(".");
    let (mut records, mut report_path, mut status_path, mut places_path) =
        (Vec::new(), None, None, None);
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--repo" => repo = PathBuf::from(value()?),
            "--records" => records.push(PathBuf::from(value()?)),
            "--report" => report_path = Some(PathBuf::from(value()?)),
            "--status" => status_path = Some(PathBuf::from(value()?)),
            "--places" => places_path = Some(PathBuf::from(value()?)),
            _ => return Err(format!("unknown flag {flag:?}")),
        }
    }
    let write_status = |s: &str| -> Result<(), String> {
        match &status_path {
            Some(p) => fs::write(p, s).map_err(|e| format!("cannot write {}: {e}", p.display())),
            None => Ok(()),
        }
    };

    let write_places = |n: usize| -> Result<(), String> {
        match &places_path {
            Some(p) => fs::write(p, n.to_string())
                .map_err(|e| format!("cannot write {}: {e}", p.display())),
            None => Ok(()),
        }
    };

    let secret = std::env::var(ENV).unwrap_or_default();
    if secret.trim().is_empty() {
        println!(
            "::notice::{ENV} is not set, so the private-data check was skipped. Create the secret (see the README) to turn it on."
        );
        write_places(0)?;
        return write_status("skipped");
    }
    let blob = Blob::parse(&secret)?;

    let mut scan = Scan::default();
    scan_repo(&repo, &blob, &mut scan)?;
    for r in &records {
        let bytes = fs::read(r).map_err(|e| format!("cannot read {}: {e}", r.display()))?;
        scan_records(&bytes, &blob, &mut scan);
    }
    let text = report(&scan, 60_000);
    if let Some(p) = &report_path {
        fs::write(p, &text).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    }
    // Stderr, because the workflow discards stdout.
    let note = scan.not_scanned();
    if let Some(note) = &note {
        eprintln!("::notice::privacy-scan: {note}");
    }
    write_places(scan.places.len())?;
    write_status(match (scan.places.is_empty(), note) {
        (false, _) => "found",
        (true, Some(_)) => "partial",
        (true, None) => "clean",
    })
}
