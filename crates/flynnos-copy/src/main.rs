//! `flynnos-copy copy [--config FILE] [--machine NAME] [--mode verify|write]
//! [--against REV] [--report-dir DIR] [--date D] [--notify-door-json JSON]
//! -- <read door command...>` (and `verify`, the same with `--mode verify`):
//! the nightly copy. Stdout is a counts-only JSON summary (`copy/1`). Exit
//! codes: 0 done, 1 failure, 2 usage, 3 content diff (nothing pushed), 4 a
//! hand edit was left alone, 5 push refused after every retry, 75 busy.
//!
//! `flynnos-copy import --design DIR [--path OWNED_PATH] [--config FILE] [--machine NAME] [--public DIR] [--dry-run] [--state FILE]
//! [--report-dir DIR] [--date YYYY-MM-DD] [--timeout-s N] -- <door command...>`
//!
//! Prints a counts-only JSON summary. Exit codes: 0 done, 2 usage, 3 blockers
//! (nothing applied), 1 any other failure.
//!
//! `flynnos-copy pin DIR [--name NAME]... -- <door command...>` and
//! `flynnos-copy pin-verify DIR`: the workers' pinned procedures (FT-174,
//! [`flynnos_copy::pin`]).
//!
//! `flynnos-copy plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]...
//! [--timeout-s N] -- <door command...>`: the confirmed procedures as a Claude Code
//! plugin folder (FT-173, [`flynnos_copy::plugin`]). Render only: the push to the
//! private repo waits on FT-215.
//!
//! `flynnos-copy check [--config FILE] [--machine NAME] [--max-age-h N]`: is
//! the last good copy (a write run that exited 0) younger than N hours
//! (default 36), and did the latest write run succeed? Reads only the run
//! records in `state_dir`. Prints `copy-check/1`. Exit codes: 0 yes, 1 no, 2
//! usage or a config that does not parse.
//!
//! `flynnos-copy check-config [--config FILE] [--machine NAME] [--parse-only]`:
//! checks the `[copy]` settings and (unless `--parse-only`) the key, the pinned
//! known_hosts, the state dir and git they point to. Reads no key bytes, opens
//! no door, makes no network call. Prints `copy-config/1` (problem codes only).
//! Exit codes: 0 ready, 1 a problem was found, 2 the config does not parse.

use flynnos_copy::convert::Zone;
use flynnos_copy::door::LineRpc;
use flynnos_copy::import::{ImportError, Opts, run};
use flynnos_copy::source::load;
use flynnos_copy::state::LAST_GOOD_FILE;
use flynnos_copy::{check, config, copy, git};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!(
        "usage: flynnos-copy check|check-config|copy|verify|import|pin|pin-verify|plugin-render ...\n\
         usage: flynnos-copy plugin-render --out DIR [--config FILE] [--machine NAME] [--name NAME]... [--timeout-s N] -- <door command...>\n\
         usage: flynnos-copy pin DIR [--name NAME]... [--timeout-s N] -- <door command...>\n\
         usage: flynnos-copy pin-verify DIR [--expect NAME=DIGEST]... [--timeout-s N] [-- <door command...>]\n\
         usage: flynnos-copy import --design DIR [--path OWNED_PATH] [--config FILE] [--machine NAME] [--public DIR] [--dry-run] [--state FILE] \
         [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] \
         [--timeout-s N] -- <door command...>"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("import") => import_main(&args),
        Some("copy") => copy_main(&args, false),
        Some("verify") => copy_main(&args, true),
        Some("check-config") => check_main(&args),
        Some("check") => age_main(&args),
        Some("pin") => pin_main(&args),
        Some("pin-verify") => pin_verify_main(&args),
        Some("plugin-render") => plugin_render_main(&args),
        _ => usage(),
    }
}

/// `pin DIR [--name N]... [--timeout-s N] -- <door...>`: the workers'
/// pinned procedures (FT-174). Prints `{"pinned":[{name,version,digest}]}`;
/// exit 0 done, 1 refused (nothing written), 2 usage.
fn pin_main(args: &[String]) -> ExitCode {
    let (mut dir, mut names, mut timeout, mut door) = (None, Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" if i + 1 < args.len() => {
                names.push(args[i + 1].clone());
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            a if dir.is_none() && !a.starts_with('-') => dir = Some(PathBuf::from(a)),
            _ => return usage(),
        }
        i += 1;
    }
    let (Some(dir), false) = (dir, door.is_empty()) else {
        return usage();
    };
    let mut rpc = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("flynnos-copy pin: the door does not open: {e}");
            return ExitCode::from(1);
        }
    };
    let pins = match flynnos_copy::pin::fetch(&mut rpc, &names) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("flynnos-copy pin: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    let now = format!("{}", now_secs());
    if let Err(e) = flynnos_copy::pin::write(&dir, &pins, &now, names.is_empty()) {
        eprintln!("flynnos-copy pin: {e}");
        return ExitCode::from(1);
    }
    if let Err(errs) = flynnos_copy::pin::verify(&dir, None, Some(&mut rpc)) {
        for e in errs {
            eprintln!("flynnos-copy pin: written but does not verify: {e}");
        }
        return ExitCode::from(1);
    }
    let list: Vec<serde_json::Value> = pins
        .iter()
        .map(|(p, _)| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
        .collect();
    println!("{}", serde_json::json!({"pinned": list}));
    ExitCode::SUCCESS
}

/// `plugin-render --out DIR [--config FILE] [--machine NAME] [--name N]...
/// [--timeout-s N] -- <door...>`: render the confirmed desk procedures as a
/// Claude Code plugin folder. The connector URL is `[copy] plugin_connector_url`
/// from the config file. Prints `{"rendered":[...],"skipped":[...],"tree_digest":..}`;
/// exit 0 done, 1 refused (nothing new is written), 2 usage.
fn plugin_render_main(args: &[String]) -> ExitCode {
    let (mut out, mut config, mut machine) = (None, None, None);
    let (mut names, mut timeout, mut door) = (Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "--config" | "--machine" | "--name" if i + 1 < args.len() => {
                let v = args[i + 1].clone();
                match args[i].as_str() {
                    "--out" => out = Some(PathBuf::from(v)),
                    "--config" => config = Some(PathBuf::from(v)),
                    "--machine" => machine = Some(v),
                    _ => names.push(v),
                }
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            _ => return usage(),
        }
        i += 1;
    }
    let (Some(out), Some(config), false) = (out, config, door.is_empty()) else {
        return usage();
    };
    let cfg = match std::fs::read_to_string(&config)
        .map_err(|_| "cannot read the config file".to_string())
        .and_then(|t| copy::config_from_text(&t, machine.as_deref()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("flynnos-copy plugin-render: {e}");
            return ExitCode::from(copy::exit::USAGE);
        }
    };
    let mut rpc = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("flynnos-copy plugin-render: the door does not open: {e}");
            return ExitCode::from(1);
        }
    };
    let got = match flynnos_copy::plugin::fetch(&mut rpc, &names) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("flynnos-copy plugin-render: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    let tree = match flynnos_copy::plugin::render(&got.procs, &cfg.plugin_connector_url) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("flynnos-copy plugin-render: refused, nothing written: {e}");
            return ExitCode::from(1);
        }
    };
    if let Err(e) = flynnos_copy::plugin::write(&out, &tree) {
        eprintln!("flynnos-copy plugin-render: {e}");
        return ExitCode::from(1);
    }
    let rendered: Vec<serde_json::Value> = got
        .procs
        .iter()
        .map(|(p, _)| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
        .collect();
    let skipped: Vec<serde_json::Value> = got
        .skipped
        .iter()
        .map(|(n, why)| serde_json::json!({"name": n, "reason": why}))
        .collect();
    println!(
        "{}",
        serde_json::json!({"rendered": rendered, "skipped": skipped,
            "tree_digest": tree.digest, "version": tree.version})
    );
    ExitCode::SUCCESS
}

/// `pin-verify DIR [--expect NAME=DIGEST]... [--timeout-s N] [-- <door...>]`:
/// exit 0 when the pinned copy is whole and matches what is expected
/// (`--expect`, else `FLYNNOS_PIN_EXPECT`) and/or what the server confirmed
/// (the door); 1 with every problem on stderr; 2 usage.
fn pin_verify_main(args: &[String]) -> ExitCode {
    let (mut dir, mut expect, mut timeout, mut door) = (None, Vec::new(), 120u64, Vec::new());
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--expect" if i + 1 < args.len() => {
                expect.push(args[i + 1].clone());
                i += 1;
            }
            "--timeout-s" if i + 1 < args.len() => match args[i + 1].parse() {
                Ok(n) => {
                    timeout = n;
                    i += 1;
                }
                Err(_) => return usage(),
            },
            "--" => {
                door = args[i + 1..].to_vec();
                break;
            }
            a if dir.is_none() && !a.starts_with('-') => dir = Some(PathBuf::from(a)),
            _ => return usage(),
        }
        i += 1;
    }
    let Some(dir) = dir else {
        return usage();
    };
    if expect.is_empty()
        && let Ok(e) = std::env::var(flynnos_copy::pin::EXPECT_ENV)
    {
        expect.push(e);
    }
    let expect = if expect.is_empty() {
        None
    } else {
        match flynnos_copy::pin::parse_expect(&expect) {
            Ok(e) => Some(e),
            Err(e) => {
                eprintln!("flynnos-copy pin-verify: {e}");
                return ExitCode::from(2);
            }
        }
    };
    let mut rpc = if door.is_empty() {
        None
    } else {
        match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("flynnos-copy pin-verify: the door does not open: {e}");
                return ExitCode::from(1);
            }
        }
    };
    let r = flynnos_copy::pin::verify(
        &dir,
        expect.as_deref(),
        rpc.as_mut().map(|d| d as &mut dyn flynnos_copy::door::Door),
    );
    match r {
        Ok(pins) => {
            let list: Vec<serde_json::Value> = pins
                .iter()
                .map(|p| serde_json::json!({"name": p.name, "version": p.version, "digest": p.digest}))
                .collect();
            println!("{}", serde_json::json!({"verified": list}));
            ExitCode::SUCCESS
        }
        Err(errs) => {
            for e in errs {
                eprintln!("flynnos-copy pin-verify: {e}");
            }
            ExitCode::from(1)
        }
    }
}

/// The git the copy runs. Not from the shared config: a setting in
/// `flynnos.toml` must not choose which program runs with the deploy key.
const GIT_PROGRAM: &str = "/usr/bin/git";

fn check_main(args: &[String]) -> ExitCode {
    let (mut config, mut machine, mut parse_only) = (None, None, false);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--parse-only" => {
                parse_only = true;
                i += 1;
                continue;
            }
            "--config" | "--machine" => {
                let Some(v) = args.get(i + 1).cloned() else {
                    return check_usage();
                };
                if args[i] == "--config" {
                    config = Some(PathBuf::from(v));
                } else {
                    machine = Some(v);
                }
            }
            _ => return check_usage(),
        }
        i += 2;
    }
    let cfg = match &config {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|_| "cannot read the config file".to_string())
            .and_then(|t| copy::config_from_text(&t, machine.as_deref()))
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("flynnos-copy: {e}");
                return ExitCode::from(copy::exit::USAGE);
            }
        },
        None => config::CopyConfig::default(),
    };
    if parse_only {
        println!(
            "{}",
            serde_json::json!({"schema": check::SCHEMA, "ok": true, "mode": cfg.mode.as_str(), "problems": []})
        );
        return ExitCode::SUCCESS;
    }
    let r = check::check(&cfg, GIT_PROGRAM);
    println!("{}", r.summary_json());
    if r.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(copy::exit::FAILED)
    }
}

/// `check [--config FILE] [--machine NAME] [--max-age-h N]`.
fn age_main(args: &[String]) -> ExitCode {
    let (mut config, mut machine, mut max_age) = (None, None, check::MAX_AGE_HOURS);
    let mut i = 1;
    while i < args.len() {
        let Some(v) = args.get(i + 1).cloned() else {
            return age_usage();
        };
        match args[i].as_str() {
            "--config" => config = Some(PathBuf::from(v)),
            "--machine" => machine = Some(v),
            "--max-age-h" => match v.parse() {
                Ok(n) => max_age = n,
                Err(_) => return age_usage(),
            },
            _ => return age_usage(),
        }
        i += 2;
    }
    let cfg = match &config {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|_| "cannot read the config file".to_string())
            .and_then(|t| copy::config_from_text(&t, machine.as_deref()))
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("flynnos-copy: {e}");
                return ExitCode::from(copy::exit::USAGE);
            }
        },
        None => config::CopyConfig::default(),
    };
    let r = check::age(&cfg.state_dir, now_secs(), max_age);
    println!("{}", r.summary_json());
    if r.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(copy::exit::FAILED)
    }
}

fn age_usage() -> ExitCode {
    eprintln!("usage: flynnos-copy check [--config FILE] [--machine NAME] [--max-age-h N]");
    ExitCode::from(copy::exit::USAGE)
}

fn check_usage() -> ExitCode {
    eprintln!("usage: flynnos-copy check-config [--config FILE] [--machine NAME] [--parse-only]");
    ExitCode::from(copy::exit::USAGE)
}

fn copy_usage() -> ExitCode {
    eprintln!(
        "usage: flynnos-copy copy|verify [--allow-local-remote] [--git-program PATH] [--config FILE] [--machine NAME] [--mode verify|write] \
         [--against REV] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] \
         [--zone-name NAME] [--timeout-s N] [--notify-door-json '[\"prog\",\"arg\"]'] \
         -- <read door command...>"
    );
    ExitCode::from(copy::exit::USAGE)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn copy_main(args: &[String], verify_only: bool) -> ExitCode {
    let (mut config, mut machine, mut mode, mut against) = (None, None, None, None);
    let mut git_program = GIT_PROGRAM.to_string();
    let mut allow_local_remote = false;
    let (mut report_dir, mut date, mut timeout) = (None, None, 300u64);
    let mut zone = Zone::default();
    let (mut notify_json, mut door): (Option<String>, Vec<String>) = (None, Vec::new());
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            door = args[i + 1..].to_vec();
            break;
        }
        if a == "--allow-local-remote" {
            allow_local_remote = true;
            i += 1;
            continue;
        }
        let Some(v) = args.get(i + 1).cloned() else {
            return copy_usage();
        };
        match a {
            "--git-program" => git_program = v,
            "--config" => config = Some(PathBuf::from(v)),
            "--machine" => machine = Some(v),
            "--mode" => mode = Some(v),
            "--against" => against = Some(v),
            "--report-dir" => report_dir = Some(PathBuf::from(v)),
            "--date" => date = Some(v),
            "--zone-offset" => zone.offset = v,
            "--zone-name" => zone.name = v,
            "--notify-door-json" => notify_json = Some(v),
            "--timeout-s" => match v.parse() {
                Ok(n) => timeout = n,
                Err(_) => return copy_usage(),
            },
            _ => return copy_usage(),
        }
        i += 2;
    }
    if door.is_empty() {
        return copy_usage();
    }
    let mut cfg = match &config {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|_| "cannot read the config file".to_string())
            .and_then(|t| copy::config_from_text(&t, machine.as_deref()))
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("flynnos-copy: {e}");
                return ExitCode::from(copy::exit::USAGE);
            }
        },
        None => config::CopyConfig::default(),
    };
    if let Some(m) = mode {
        match config::Mode::parse(&m) {
            Some(m) => cfg.mode = m,
            None => return copy_usage(),
        }
    }
    if verify_only {
        cfg.mode = config::Mode::Verify;
    }
    let ssh = match (&cfg.deploy_key_path, &cfg.known_hosts_path) {
        (Some(k), Some(h)) => match git::ssh_command(k, h) {
            Some(s) => Some(s),
            None => {
                eprintln!("flynnos-copy: the key or known_hosts path is not a plain path");
                return ExitCode::from(copy::exit::USAGE);
            }
        },
        (None, None) => None,
        _ => {
            eprintln!(
                "flynnos-copy: deploy_key_path needs known_hosts_path (and the other way round)"
            );
            return ExitCode::from(copy::exit::USAGE);
        }
    };
    let notify_cmd: Option<Vec<String>> = match notify_json {
        Some(j) => match serde_json::from_str(&j) {
            Ok(v) => Some(v),
            Err(_) => return copy_usage(),
        },
        None => None,
    };
    let now = now_secs();
    // the lock comes before any door is opened
    let lock = match copy::acquire(&cfg) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("flynnos-copy: {e}");
            return ExitCode::from(e.exit_code());
        }
    };
    let opts = copy::Opts {
        zone,
        date: date.unwrap_or_else(flynnos_copy::util::today_utc),
        report_dir: report_dir.clone(),
        against,
        allow_local_remote,
        allow_case_insensitive: false,
    };
    let last_path = cfg.state_dir.join("last.json");
    let mut git = git::Git::new(&git_program, &cfg.repo_dir, ssh, now);
    git.allow_file = allow_local_remote;
    let result = match LineRpc::spawn(&door, Duration::from_secs(timeout)) {
        Ok(mut rpc) => copy::run(&mut rpc, &cfg, &opts, &mut git, &lock),
        Err(e) => Err(copy::CopyError::Door(e)),
    };
    let (code, status, error, counts) = match &result {
        Ok(o) => {
            if let Some(dir) = &report_dir {
                let path = dir.join(format!("{}-copy-{}.md", opts.date, o.mode.as_str()));
                if std::fs::create_dir_all(dir)
                    .and_then(|()| copy::write_private(&path, &o.report))
                    .is_err()
                {
                    eprintln!("flynnos-copy: cannot write the report");
                }
            }
            println!("{}", o.summary_json());
            (
                o.status.exit_code(),
                o.status.word().to_string(),
                None,
                o.counts.clone(),
            )
        }
        Err(e) => {
            eprintln!("flynnos-copy: {e}");
            (
                e.exit_code(),
                "failed".to_string(),
                Some(e.label()),
                Default::default(),
            )
        }
    };
    let last = match &result {
        Ok(o) => o.last(now),
        Err(_) => flynnos_copy::state::LastRun {
            status: status.clone(),
            mode: cfg.mode.as_str().into(),
            marker: String::new(),
            counts: counts.clone(),
            error: error.clone(),
            at: now,
        },
    };
    if last.save(&last_path).is_err() {
        eprintln!("flynnos-copy: cannot write last.json");
    }
    if code == copy::exit::OK
        && cfg.mode == config::Mode::Write
        && last.save(&cfg.state_dir.join(LAST_GOOD_FILE)).is_err()
    {
        eprintln!("flynnos-copy: cannot write {LAST_GOOD_FILE}");
    }
    if code != copy::exit::OK
        && !cfg.sea_ticket.is_empty()
        && let Some(cmd) = notify_cmd
    {
        let text = copy::failure_text(&status, error.as_deref(), &counts);
        if let Ok(mut d) = LineRpc::spawn(&cmd, Duration::from_secs(timeout)) {
            let _ = copy::notify(&mut d, &cfg.sea_ticket, &text, now);
        }
    }
    ExitCode::from(code)
}

fn import_main(args: &[String]) -> ExitCode {
    let (mut design, mut public, mut state, mut report_dir) = (None, None, None, None);
    let (mut dry, mut date, mut timeout) = (false, None, 300u64);
    let mut zone = Zone::default();
    let (mut config, mut machine, mut only): (Option<PathBuf>, Option<String>, Option<String>) =
        (None, None, None);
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
            "--config" => config = Some(PathBuf::from(v)),
            "--machine" => machine = Some(v),
            "--path" => only = Some(v),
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
    // the importer and the nightly copy never run at the same time
    let cfg = match &config {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|_| "cannot read the config file".to_string())
            .and_then(|t| copy::config_from_text(&t, machine.as_deref()))
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("flynnos-copy: {e}");
                return ExitCode::from(copy::exit::USAGE);
            }
        },
        None => config::CopyConfig::default(),
    };
    let _lock = match copy::acquire(&cfg) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("flynnos-copy: {e}");
            return ExitCode::from(e.exit_code());
        }
    };
    let mut src = match load(&design, public.as_deref()) {
        Ok(s) => s,
        Err(_) => {
            eprintln!("flynnos-copy: cannot read the checkout");
            return ExitCode::from(1);
        }
    };
    if let Some(p) = &only {
        // bring one hand-edited owned path into FlynnOS (spec 9.6)
        if !copy::safe_owned(p) {
            eprintln!("flynnos-copy: --path must be an owned path");
            return usage();
        }
        src = flynnos_copy::source::only_path(src, p);
    }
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
            .and_then(|()| copy::write_private(&path, &out.report.render()))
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
