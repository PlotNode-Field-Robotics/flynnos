//! `flynnos-copy import --design DIR [--public DIR] [--dry-run] [--state FILE]
//! [--report-dir DIR] [--date YYYY-MM-DD] [--timeout-s N] -- <door command...>`
//!
//! Prints a counts-only JSON summary. Exit codes: 0 done, 2 usage, 3 blockers
//! (nothing applied), 1 any other failure.

use flynnos_copy::convert::Zone;
use flynnos_copy::door::LineRpc;
use flynnos_copy::import::{ImportError, Opts, run};
use flynnos_copy::source::load;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!(
        "usage: flynnos-copy import --design DIR [--public DIR] [--dry-run] [--state FILE] \
         [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] \
         [--timeout-s N] -- <door command...>"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("import") {
        return usage();
    }
    let (mut design, mut public, mut state, mut report_dir) = (None, None, None, None);
    let (mut dry, mut date, mut timeout) = (false, None, 300u64);
    let mut zone = Zone::default();
    let mut door: Vec<String> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            door = args[i + 1..].to_vec();
            break;
        }
        if a == "--dry-run" {
            dry = true;
            i += 1;
            continue;
        }
        let Some(v) = args.get(i + 1).cloned() else {
            return usage();
        };
        match a {
            "--design" => design = Some(PathBuf::from(v)),
            "--public" => public = Some(PathBuf::from(v)),
            "--state" => state = Some(PathBuf::from(v)),
            "--report-dir" => report_dir = Some(PathBuf::from(v)),
            "--date" => date = Some(v),
            "--zone-offset" => zone.offset = v,
            "--zone-name" => zone.name = v,
            "--timeout-s" => match v.parse() {
                Ok(n) => timeout = n,
                Err(_) => return usage(),
            },
            _ => return usage(),
        }
        i += 2;
    }
    let (Some(design), false) = (design, door.is_empty()) else {
        return usage();
    };
    let src = match load(&design, public.as_deref()) {
        Ok(s) => s,
        Err(_) => {
            eprintln!("flynnos-copy: cannot read the checkout");
            return ExitCode::from(1);
        }
    };
    let opts = Opts {
        dry_run: dry,
        zone,
        date: date.unwrap_or_else(flynnos_copy::util::today_utc),
        state_path: state,
    };
    let mut rpc = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("flynnos-copy: {e}");
            return ExitCode::from(1);
        }
    };
    let out = match run(&mut rpc, &src, &opts) {
        Ok(o) => o,
        Err(ImportError::Blocked(n)) => {
            eprintln!(
                "flynnos-copy: {n} blocker(s); nothing applied (run --dry-run for the report)"
            );
            return ExitCode::from(3);
        }
        Err(e) => {
            eprintln!("flynnos-copy: {e}");
            return ExitCode::from(1);
        }
    };
    if dry {
        let dir = report_dir.unwrap_or_else(|| design.join("docs/import"));
        let path = dir.join(format!("{}-report.md", opts.date));
        if std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&path, out.report.render()))
            .is_err()
        {
            eprintln!("flynnos-copy: cannot write the report");
            return ExitCode::from(1);
        }
    }
    let mut s = out.report.summary_json();
    s["ops_sent"] = out.ops_sent.into();
    s["batches"] = out.batches.into();
    println!("{s}");
    if out.report.blockers.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(3)
    }
}
